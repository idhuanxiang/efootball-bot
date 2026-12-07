using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;
using EfootballBot.Core.Vision.Yolo;

// ===========================================================================
// 架构锁 · 共享层 Core/Bot/Match（v7.2）
// 本层职责：所有模块共用的能力 —— 界面分类、共享决策、赛中匹配 MatchPlay、流程记忆、像素探针、弹窗判定。
// 硬约束（构建期 tools/arch-guard/arch-guard.ps1 强制，违反即编译失败）：
//   · 本层不许 using / 引用 Core/Bot/Scenarios.*（共享层绝不能反向依赖模块）
//   · 场次记账（MatchesDone/KeyMatches）与比赛内挂机节奏只在本层实现，模块不许自己抄一份
// 新增共享能力：本层加文件；需要模块配合的用接口（如 IModuleLifecycle）反向交给模块。
// 除非用户明确要求更换写法，否则按本层约定写。
// ===========================================================================

namespace EfootballBot.Core.Bot.Match;

/// <summary>
/// 共享决策大脑（决策部分）：界面 + OCR + 连续轮数 → 手柄动作。
/// 各模块（各模块、天梯/周活动/我的联赛/种马）共用这一份；模块只在自己的
/// 状态机之前拦截「本模块自有界面」，其余全部交这里——改一次全模块生效。
/// </summary>
public static partial class MatchBrain
{
    // The engine may call this ahead of scene handlers for an explicit replay prompt.
    internal static MatchAction? TryDecideProtectedPopup(MatchScreen screen, OcrResult ocr, FrameData? frame,
        IReadOnlyList<PopupButton>? precomputedButtons = null,
        IReadOnlyList<YoloDetection>? detections = null)
    {
        if (screen is not (MatchScreen.InMatch or MatchScreen.HasConfirm or MatchScreen.Unknown) ||
            InputLivenessProbe.IsWatermarkPage(ocr) || IsDifficultyChoice(ocr) || IsGameSettingsDialog(ocr))
            return null;
        var buttons = precomputedButtons ?? PopupBrain.FindButtons(frame, ocr);
        bool cancelKnown = buttons.Any(b => !b.IsConfirm) || ocr.ContainsJoined("取消") || ocr.ContainsJoined("稍后");
        if (buttons.Count < 2 && !cancelKnown)
        {
            // Detection boxes do not identify which choice is safe. They can only veto a blind A.
            bool modalContext = screen == MatchScreen.HasConfirm || IsReplayCutscene(ocr) || IsSkipOverlay(ocr) ||
                (frame is not null && !HasLiveMatchHud(ocr) && !ScreenProbe.LooksLikePitch(frame));
            return modalContext && HasCompetingButtonBoxes(detections) ? MatchAction.Wait(500) : null;
        }
        // Settlement pages sometimes contain several words for the same single forward action.
        if (!cancelKnown && IsSettlementEvidence(ocr))
            return null;
        return PopupBrain.DecideVerifiedFocus(frame, buttons, out var note) switch
        {
            PopupAction.PressConfirm => new MatchAction(MatchActionKind.PadVerifiedConfirm, 2000, note),
            PopupAction.MoveUp => new MatchAction(MatchActionKind.PadMoveUpForFocus, 350, note),
            PopupAction.MoveDown => new MatchAction(MatchActionKind.PadMoveDownForFocus, 350, note),
            PopupAction.MoveLeft => new MatchAction(MatchActionKind.PadMoveLeftForFocus, 350, note),
            PopupAction.MoveRight => new MatchAction(MatchActionKind.PadMoveRightForFocus, 350, note),
            _ => MatchAction.Wait(500),
        };
    }

    internal static bool HasCompetingButtonBoxes(IReadOnlyList<YoloDetection>? detections)
    {
        if (detections is null)
            return false;
        var buttons = detections.Where(d =>
            (d.ClassName is "btn_confirm" or "btn_back") && d.Score >= MinScore &&
            d.CenterX is >= 0.16 and <= 0.84 && d.CenterY is >= 0.32 and <= 0.87 &&
            d.W >= 0.04 && d.H >= 0.018).ToArray();
        for (int i = 0; i < buttons.Length; i++)
        for (int j = i + 1; j < buttons.Length; j++)
        {
            var first = buttons[i];
            var other = buttons[j];
            if (Math.Abs(first.CenterX - other.CenterX) >= Math.Max(first.W, other.W) * 0.65 ||
                Math.Abs(first.CenterY - other.CenterY) >= Math.Max(first.H, other.H) * 0.65)
                return true;
        }
        return false;
    }

    /// <summary>
    /// 按当前界面 + OCR + 连续轮数决策。<paramref name="inMatchRecently"/> 来自流程帧记忆
    /// （最近刚见过比赛特征）：为 true 时无特征界面按比赛过场处理，延长 B 逃生耐心。
    /// <paramref name="frame"/> 用于「跳过比赛✅」横幅的绿勾像素核验（同位置还有无勾的
    /// 目标提示 toast，见 InMatch 分支），调用方尽量传入。
    /// <paramref name="allowMatchSkip"/> 为 false 时禁用「跳过比赛」全链路（横幅不按暂停、
    /// 暂停菜单不点对局获胜）。2026-10-31 曾按「跳过的对局不计积分」对挑战赛整体禁用；
    /// 2026-11-06 用户决定挑战赛也放开，改由调用方按"本场已试过一次"动态关闭
    /// （见 MyLeagueScenario._skipBlockedThisMatch），保留这个开关作为最后的安全阀。
    /// <paramref name="postMatchChain"/> 为 true 表示已判到终场、但还没回到菜单（赛后结算链）：
    /// 结算页（全场/评分）禁用周期性 B 逃生——B 会退回上一页，下一轮 A 又点回来，形成死循环。
    /// </summary>
    public static MatchAction Decide(MatchScreen screen, OcrResult ocr, int screenStreak,
        bool inMatchRecently = false, FrameData? frame = null, bool allowMatchSkip = true,
        bool postMatchChain = false, IReadOnlyList<YoloDetection>? detections = null)
    {
        // ★右下角「下一步」快通道——2026-11-25 实机收紧（用户回报「右下角不是下一步」+「弹窗和
        // 设置的优先级比下一步高」）：
        //   旧版把 InMatchPushWords 里的「确定 / 确认 / OK」也算进这条快通道，于是「奖励已发放至
        //   收件箱」这类**屏幕中央的单键弹窗**（一枚蓝色「确定」）被判成"右下角下一步"，
        //   日志连刷「右下角下一步：立刻点」、RT/A 却一动不动（这页只有鼠标点「确定」关得掉），
        //   整晚空转。
        //   现在的判定顺序（用户定的优先级）：**弹窗 > 设置/难度面板 > 右下角下一步**。
        //   · 「下一步 / 继续」= 纯推进覆盖层 → 仍然立刻点（这是本快通道存在的理由）；
        //   · 「确定 / 确认 / OK」只在**不是弹窗**（PopupBrain 挑不出按钮候选、也没有设置/难度
        //     面板词）时才当快通道，否则交回下面的 HasConfirm 分支走弹窗阶梯（上移/单键确认），
        //     旧客户端场景的 onConfirm 会按 RT → A → 后台鼠标点「确定」三级推进。
        // ★2026-12-05 用户实机：比赛中的进球庆祝/回放等过程动画——「时间不显示」或
        // 「球场不显示」就是动画，哪怕时钟还在（进球动画常保留比分板）。这类画面**不要干等**：
        // 直接按 A 跳过（提示可能几秒后才出现，出现前按也有效；出现后立刻生效）。
        // 只拦「无球场绿地 / 无比赛 HUD」且**没有推进词、不是结算页、不是跳过比赛
        // 横幅、屏幕分类是比赛/确认/未知**的帧——菜单页不在此列，赛后结算有「全场/评分/下一步」
        // 也会被排除，避免把正常的 A 推进改成连点。开赛加载水印页（只剩游戏名+版本号）也不走这条，
        // 交回 Unknown 的等待（在加载页按 A 会把开赛流程取消）。
        // ★时间条不作为判据（2026-12-05 用 20 张实机比赛帧标定）：底部球员姓名条/白线会在
        //   30%~90% 宽度上形成亮段，误报率太高；“时间不显示 / 球场不显示”已经覆盖庆祝动画。
        var cachedPopupButtons = PopupBrain.FindButtons(frame, ocr);
        // 多按钮优先于赛中过场的 A 快捷通道。
        if (inMatchRecently && TryDecideProtectedPopup(screen, ocr, frame, cachedPopupButtons, detections) is { } popupAction)
            return popupAction;

        bool cutsceneWaiting =
            inMatchRecently && !postMatchChain && frame is not null &&
            screen is MatchScreen.InMatch or MatchScreen.HasConfirm or MatchScreen.Unknown &&
            !IsSettlementEvidence(ocr) && !InputLivenessProbe.IsWatermarkPage(ocr) &&
            !ocr.ContainsJoined("下一步") && !ocr.ContainsJoined("继续") &&
            !ocr.ContainsJoined("确定") && !ocr.ContainsJoined("确认") &&
            !ocr.ContainsJoined("跳过比赛") &&
            (!ScreenProbe.LooksLikePitch(frame) || !HasLiveMatchHud(ocr));
        if (cutsceneWaiting)
            return new MatchAction(MatchActionKind.PadConfirm, 600,
                ocr.ContainsJoined("跳过") ? "比赛中过场：按 A 跳过" : "比赛中过场/庆祝动画：按 A 跳过");
        {
            bool nextStepWord = ocr.ContainsJoined("下一步") || ocr.ContainsJoined("继续");
            bool blueAdvance = ScreenProbe.HasBlueAdvanceButton(frame);
            bool popupHasCancel = ocr.ContainsJoined("取消") || ocr.ContainsJoined("关闭") ||
                                  ocr.ContainsJoined("稍后") || ocr.ContainsJoined("离开") ||
                                  ocr.ContainsJoined("退出") || cachedPopupButtons.Count >= 2;
            bool dialogButtons = cachedPopupButtons.Count > 0;
            bool settingsLike = IsDifficultyChoice(ocr) || IsGameSettingsDialog(ocr);
            bool quickAdvance = nextStepWord ||
                (blueAdvance && !dialogButtons && !settingsLike && !popupHasCancel);
            // skipReady 必须与下方 InMatch 分支跳过链路的触发条件同源，否则快通道与跳过链路互相抢跑：
            // · 「跳过比赛」词 + 非挑战 toast 是**前提**（与 InMatch 分支第 312 行逐字一致）；
            // · frame 非空时再叠加像素绿勾核验（SkipBannerHasCheck 含 OCR 漏读小字、仅剩蓝底的实机帧）；
            // · frame 为 null（纯函数单测/无帧降级）：词证据已经足够，不再让 SkipBannerHasCheck
            //   的"保守 true"把快通道整体关掉（v9.3.1 首发挂过 RecogWalkHardeningTests 两个用例）。
            // ★2026-12 修正：旧版在 frame 非空时**只**调 SkipBannerHasCheck(frame, ocr)，没有要求
            //   「跳过比赛」词。而 SkipBannerHasCheck 的固定窗 (0.930~0.990, 0.015~0.095) 只有 30 个
            //   绿像素的低门槛——球场/回放帧右上角是一整片草绿（G>100 且压过 R/B），轻松达标 →
            //   skipReady 被误置 true → 右下角「下一步/跳过」的 200ms 快通道被静默关掉，退到 350~400ms。
            //   现在加上词前提，与 InMatch 分支同源，绿草背景不再误拦。
            bool skipReady = screen == MatchScreen.InMatch && allowMatchSkip &&
                ocr.ContainsJoined("跳过比赛") && !IsChallengeGoalToast(ocr) &&
                (frame is null || SkipBannerHasCheck(frame, ocr));
            bool screenAllowsQuick = !skipReady && (screen == MatchScreen.InMatch
                || (screen == MatchScreen.HasConfirm && (inMatchRecently || (!dialogButtons && nextStepWord)))
                || (screen == MatchScreen.Unknown && inMatchRecently && !InputLivenessProbe.IsWatermarkPage(ocr)));
            // 交回各分支原有规则（含菜单弹窗的 B 逃生），绝不在这里无限空点。
            if (quickAdvance && !popupHasCancel && !settingsLike &&
                screenStreak < ConfirmEscapeStreak && screenAllowsQuick)
                return new MatchAction(MatchActionKind.PadConfirm, 200, "右下角下一步：立刻点");
        }
        switch (screen)
        {
            case MatchScreen.MainMenu:
            {
                // 复合导航：Dpad 下×2（新 UI：第 1 下离开页签行、第 2 下进底部卡片行，
                // 用户 2026-10-19 实测）→ 左 ×6（推到最左"比赛"，到头多按无害）→ A 进入。
                // 超过 StuckStreak 只放慢继续导航；到 NavEscapeStreak 仍无效说明有识别不到的盖层/
                // 焦点异常，按 B 清一次盖层（主菜单 B 最坏情况是弹退出确认窗 → HasConfirm 上移+确认
                // 退出 → 标题画面 X 重进，仍可自愈），此后每 5 轮一次——好过静默死等。
                if (screenStreak >= NavEscapeStreak && (screenStreak - NavEscapeStreak) % 5 == 0)
                    return PeriodicBackAction(screenStreak, NavEscapeStreak, "主菜单导航失效，B 清盖层重试");
                return new MatchAction(MatchActionKind.PadEnterMatch,
                    screenStreak >= StuckStreak ? 5000 : 3000, "主菜单→比赛卡片");
            }
            case MatchScreen.MatchHub:
            {
                // 右移选中「我的联赛」磁贴：进入比赛页后默认焦点在最左卡。
                // ★ v8.2.0 修复（用户 2026-11-23 实机）：旧逻辑拿「标题词可读」当焦点确认——
                // 但卡排滚动后标题可见、焦点仍停在锦标赛卡上时按 A 会误进锦标赛。改为以
                // 焦点白框为准（frame 可用时）；白框明确在目标卡才按 A，明确在别卡则右移，
                // 白框读不出（闪烁暗相位）才退回标题词判据。frame 不可用（纯函数单测）时
                // 保持旧标题词判据，不改变无像素场景的行为。
                if (screenStreak >= NavEscapeStreak && (screenStreak - NavEscapeStreak) % 5 == 0)
                    return PeriodicBackAction(screenStreak, NavEscapeStreak, "比赛页导航失效，B 回主菜单重导航");

                bool? frameFocused = frame is not null
                    ? HubTileLocator.IsFocusedOnTarget(ocr, frame, "我的联赛")
                    : null;
                bool focused = frameFocused ?? ocr.Lines.Any(l => l.Text.Contains("我的联赛"));
                if (focused)
                    return new MatchAction(MatchActionKind.PadConfirm,
                        screenStreak >= StuckStreak ? 5000 : 2500, "比赛页→我的联赛");
                // 焦点不在目标卡 → 继续右移。删掉旧的「读不到词就按 A 试进当前卡」兜底：
                // 那正是误入第一张锦标赛卡的根源；改为到 NavEscapeStreak 走上面的周期 B 重导航。
                return new MatchAction(MatchActionKind.PadMoveRight,
                    screenStreak >= StuckStreak ? 5000 : 1500, "比赛页右移→我的联赛");
            }
            case MatchScreen.ItemList:
            {
                // 物品列表：A 选中当前焦点行；多轮无效（≥NavEscapeStreak）B 退出由购买状态机重导航
                if (screenStreak >= NavEscapeStreak && (screenStreak - NavEscapeStreak) % 5 == 0)
                    return PeriodicBackAction(screenStreak, NavEscapeStreak, "物品列表多轮无进展，B 退出重进");
                return new MatchAction(MatchActionKind.PadConfirm,
                    screenStreak >= StuckStreak ? 5000 : 2500, "物品列表焦点行");
            }
            case MatchScreen.HasConfirm:
            {
                // ★比赛上下文优先（用户 2026-11-25 实机）：比赛进行中右下角弹出的「下一步」
                // 大蓝条覆盖层，会被 btn_confirm/确认词判成 HasConfirm。旧路径在这里走
                // 2s → 5s 退避，还可能 上移+A（比赛里 Dpad 是战术调整）甚至到 ConfirmEscapeStreak
                // 按 B 逃生（B 是铲球键）——用户看到的就是「右下角有下一步弹窗，反倒不一直点了」。
                // 比赛内这条链只做一件事：0.6s 一拍连按 A，直到弹窗消失；绝不挪格、绝不 B。
                // ★2026-11-25 二次收紧（用户：「弹窗和设置的优先级比下一步高」）：必须**真的在比赛里**
                // （画面还有比赛 HUD/时钟）才走这条连点。赛后的单键弹窗（「奖励已发放至收件箱」
                // 这类，一枚蓝色「确定」）也含"确定"字样，旧条件只要"最近 2 分钟见过比赛"就成立，
                // 于是赛外弹窗也在这里被 RT 连点、永远关不掉——现在交给下面的弹窗阶梯
                // （PopupBrain 判单键/高光 → 场景 onConfirm 走 RT → A → 后台鼠标点「确定」）。
                if (inMatchRecently && HasLiveMatchHud(ocr) && IsInMatchAdvance(ocr) &&
                    !IsDifficultyChoice(ocr) && !IsGameSettingsDialog(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 600, "比赛中弹窗推进键：连点 A 直到消失");
                // 比赛内没有推进词、但左上时钟还在（真在踢）：这一帧是被 btn_confirm 误判成弹窗的
                // 比赛画面（2026-11-25 实机：比分板/小地图被 YOLO 当确认按钮）→ 按挂机节奏随机点，
                // 不许走下面的弹窗退避链（2s→5s，最后还会 B 铲球）
                if (inMatchRecently && HasLiveMatchHud(ocr))
                    return new MatchAction(MatchActionKind.MatchIdleTap, 0, "比赛中随机点击（弹窗误判纠正）");
                if (inMatchRecently && screenStreak < ConfirmEscapeStreak &&
                    !ocr.ContainsJoined("取消") && !ocr.ContainsJoined("关闭") &&
                    !ocr.ContainsJoined("稍后") && !ocr.ContainsJoined("离开") &&
                    !ocr.ContainsJoined("退出") && !ocr.ContainsJoined("返回") &&
                    (cachedPopupButtons is null || cachedPopupButtons.Count < 2) &&
                    (ocr.ContainsJoined("今天的进球") || ocr.ContainsJoined("比赛回放") ||
                     IsReplayCutscene(ocr) || IsSkipOverlay(ocr)))
                    return new MatchAction(MatchActionKind.PadConfirm, 600, "过场/回放动画：连点 A 跳过");
                // 带取消类按钮的弹窗（关键比赛 P3：OK 在上、取消在下且是默认焦点；购买弹窗
                // 同型；跳过比赛确认弹窗默认焦点在关闭）：盲按 A 正好按在取消/关闭上把弹窗
                // 关掉。★统一规则（用户 2026-10-18）：弹窗出现 取消/关闭 类字眼一律先上移
                // 把光标挪到 下一步/确定/进入 等推进键上再按 A——单按钮弹窗上移无害，双按钮
                // 弹窗恰好从取消/关闭挪到推进键。难度选择页除外（其确认键就是默认焦点，上移
                // 反而进选项列表改难度）；启动设定窗除外（按 A 保留设置继续）。
                // 超过退避轮数只放慢不停手：弹窗链的第 9+ 页仍需要 A 推进（见 StuckStreak 注释）。
                // 到 ConfirmEscapeStreak 仍无进展（A 永不生效的 RT 型页）：B 退出该页自愈。
                // ★2026-12-05 用户实机（周活动赛后全场评分页）：这一页 B 只是退回上一页，
                //   下一轮 A 又点回结算页，日志看起来「A 一直在按」，页面永远不前进。
                //   赛后结算链上的全场/评分页只允许 A；真卡死由场景层的画面静止看门狗报警。
                bool settlementChain = postMatchChain && IsSettlementEvidence(ocr);
                if (!settlementChain &&
                    screenStreak >= ConfirmEscapeStreak && (screenStreak - ConfirmEscapeStreak) % 5 == 0)
                    return PeriodicBackAction(screenStreak, ConfirmEscapeStreak, "弹窗久按无效，B 逃生");
                bool slow = screenStreak >= StuckStreak;
                // 弹窗按键规则（用户 2026-11-10）：单按钮直接 A；多按钮看白底高光那枚是不是
                // 确认/进行/OK/下一步 这类推进键，是 → 直接 A，不是 → 按上下关系挪一格再 A。
                // 难度选择页/启动设定窗仍走旧判定（它们的确认键本来就是默认焦点，挪格反而进列表）。
                if (!IsDifficultyChoice(ocr) && !IsGameSettingsDialog(ocr))
                {
                    var popup = PopupBrain.Decide(frame, ocr, cachedPopupButtons, out var popupNote);
                    // 画面不变 → 换招：挪格失效就退回「直接 A」（见 ConfirmRepositionRounds 的说明）
                    if (popup is PopupAction.UpThenConfirm or PopupAction.DownThenConfirm &&
                        screenStreak >= ConfirmRepositionRounds)
                        return new MatchAction(MatchActionKind.PadConfirm, slow ? 5000 : 2000,
                            $"高光挪格 {ConfirmRepositionRounds} 轮以上画面未变，改用直接 A（{popupNote}）");
                    switch (popup)
                    {
                        case PopupAction.DownThenConfirm:
                            return new MatchAction(MatchActionKind.PadDownConfirm, slow ? 5000 : 2000, popupNote);
                        case PopupAction.UpThenConfirm:
                            return new MatchAction(MatchActionKind.PadUpConfirm, slow ? 5000 : 2000, popupNote);
                        case PopupAction.PressConfirm:
                            return new MatchAction(MatchActionKind.PadConfirm, slow ? 5000 : 2000, popupNote);
                    }
                }
                if ((ocr.ContainsJoined("取消") || ocr.ContainsJoined("关闭")) &&
                    !IsDifficultyChoice(ocr) && !IsGameSettingsDialog(ocr))
                    return new MatchAction(MatchActionKind.PadUpConfirm, slow ? 5000 : 2000, "弹窗确认（上移避开取消/关闭）");
                return new MatchAction(MatchActionKind.PadConfirm, slow ? 5000 : 2000, "确定/下一步");
            }
            case MatchScreen.LeaguePage:
            {
                // v8.0.16 双保险：共享分类已把周活动/合约页排除出 LeaguePage，但万一有
                // 其它模块页仍被判进来，这些页底栏也印「进入/开始/继续」，直接按 A 会误进活动。
                // ★v8.0.16.1 放宽（用户确认「真联赛子页只印继续/进入时该按 A」）：
                //   旧版要求必须读到联赛词才推进，把只印「继续」的联赛子页也挡成 Wait→B；
                //   现改为「证据拦截」——只有读到其它模块的证据词（周活动胶囊/赛事等级/
                //   Team Effort/合约页专有词/锦标赛词）才拦，其余照旧按 A 推进。
                // ★放行词仍含类别选择页（v8.0.9 修的「对阵AI类别」卡死），且类别词优先于
                //   证据词（「对阵AI类别」同时含胶囊词「对阵AI」）。
                bool leagueContext =
                    ocr.ContainsJoined("我的联赛") || ocr.ContainsJoined("前往比赛") ||
                    ocr.ContainsJoined("下个赛季") || ocr.ContainsJoined("赛程表") ||
                    ocr.ContainsJoined("比赛记录") || ocr.ContainsJoined("排名") ||
                    ocr.ContainsJoined("兑换积分") || ocr.ContainsJoined("赛季纪") ||
                    ocr.ContainsJoined("对阵AI类别") || ocr.ContainsJoined("对阵玩家类别") ||
                    ocr.ContainsJoined("AI类别") || ocr.ContainsJoined("玩家类别") ||
                    // 联赛流程专属的强推进词：周活动卡片页底栏用的是「进入/开始/继续」，
                    // 这些词不放行；但「下一步」是联赛起始/结算页的历史契约（见
                    // MyLeagueBrainTests.Decide_LeaguePage_NextStep_Confirms），必须保留。
                    ocr.ContainsJoined("下一步") || ocr.ContainsJoined("开始比赛") ||
                    ocr.ContainsJoined("开赛") || ocr.ContainsJoined("进入比赛");
                if (!leagueContext && HasOtherModuleEvidence(ocr))
                    return screenStreak >= StuckStreak
                        ? new MatchAction(MatchActionKind.GamepadBack, 3000, "其它模块证据页，B 返回自愈")
                        : MatchAction.Wait(2500);
                // 「前往比赛」= 联赛主页主按钮；「下个赛季」= 赛季结束替换词（实机 next_season：
                // 前往比赛位置变为"下个赛季"，另有"前往下个赛季"，含"下个赛季"即覆盖）
                // 「对阵AI类别/对阵玩家类别」= eFootball™联赛类别选择页（实机 2026-11-22：
                // 我的联赛从比赛页按 A 进到该页后，OCR 只有「eFootball™联赛|对阵AI类别」，
                // 旧词表无匹配 → 一直 Wait 卡死。本模块无前置 Brain，此页落到 LeaguePage，
                // 补上类别词即可按 A 进入；AI天梯有自己的 AiLadderBrain 先认，不受此影响。）
                var go = FindLine(ocr, "下一步", "开始比赛", "开赛", "继续", "前往比赛",
                    "进入比赛", "下个赛季", "开始",
                    "对阵AI类别", "对阵玩家类别", "AI类别", "玩家类别");
                if (go is not null)
                    return new MatchAction(MatchActionKind.PadConfirm, 2500, go);
                // 关键词里没有、但底栏确实印着一枚推进键（新版换了文案/整行被并读成本页
                // 识别不出的词）：看见按钮就按，别干等到 B 逃生——这一步就是「不自动开始比赛」
                // 最常见的僵局（主页停在原地，A 一次也没发出去）。
                if (FindBottomPushWord(ocr) is { } push)
                    return new MatchAction(MatchActionKind.PadConfirm, 2500, $"主页底部推进键「{push}」");
                // 无任何可推进关键词（赛程表/联赛子页等，实机 2026-10-10 21:18 卡死 4 分钟）：
                // 连续多轮无关键词 → 按 B 返回上一页自愈，绝不无限等待
                return screenStreak >= StuckStreak
                    ? new MatchAction(MatchActionKind.GamepadBack, 3000, "联赛页无关键词，B 返回自愈")
                    : MatchAction.Wait(2500);
            }
            case MatchScreen.LeagueSquadPage:
            {
                // 首发站位页：B 返回联赛主页，由正常流程继续（前往比赛→难度→开赛）。
                // 满级换人巡检激活时不走此分支（场景层 hook 先行接管并在该页直接开跑）。
                return new MatchAction(MatchActionKind.GamepadBack, 2500, "首发站位页→B 返回联赛主页");
            }
            case MatchScreen.FullTime:
            {
                // 终场：脱离比赛状态，立即按 A（下一步）。结算/里程碑多页链同理退避只放慢
                return new MatchAction(MatchActionKind.PadConfirm,
                    screenStreak >= StuckStreak ? 5000 : 2000, "全场结束→下一步");
            }
            case MatchScreen.KeyMatchDialog:
            {
                // 关键比赛弹窗：光标上移一格点 OK（实机 P2/P3：OK 上方/下方默认位不对齐）。
                // 上移+A 是唯一关法，退避只放慢不停手
                return new MatchAction(MatchActionKind.PadUpConfirm,
                    screenStreak >= StuckStreak ? 5000 : 2500, "关键比赛→OK");
            }
            case MatchScreen.MatchStartPage:
            {
                // 起始页：按 A（下一步）开赛；比赛画面出现后由比分框时钟进入 InMatch（自动点击）
                return new MatchAction(MatchActionKind.PadConfirm,
                    screenStreak >= StuckStreak ? 5000 : 3000, "起始页→下一步开赛");
            }
            case MatchScreen.TitleScreen:
            {
                // 标题画面：进入键是手柄 X（A 无效），按 X 进入主菜单。
                // 场景层的 30s 宽限（区分加载画面）期间不按键，宽限后必须持续按 X——
                // 退避停手会让真标题（掉线/游戏重启）永久卡死
                return new MatchAction(MatchActionKind.PadXPress,
                    screenStreak >= StuckStreak ? 5000 : 3000, "标题画面→X");
            }
            case MatchScreen.LeagueInfoPage:
            {
                // 误入「我的联赛」说明页：B 返回联赛主页。连测 2 轮（streak≥1）再退，
                // 防界面切换的白屏过渡帧误判后误按 B 退出联赛。
                if (screenStreak < 1) return MatchAction.Wait(1200);
                return new MatchAction(MatchActionKind.GamepadBack, 2500, "说明页→B 返回主页");
            }
            case MatchScreen.MatchHistory:
            {
                // 误入比赛历史页：B 回主页（主页焦点随之回到「比赛历史」面板，主流程会再按 A
                // 开赛；周活动模块另有焦点归位档位处理）。连测 1 轮再退，防过渡帧误判。
                if (screenStreak < 1) return MatchAction.Wait(1200);
                return new MatchAction(MatchActionKind.GamepadBack, 2500, "比赛历史页→B 返回主页");
            }
            case MatchScreen.PurchaseDialog:
            {
                // 购买弹窗：焦点默认在「取消」→ 上移一格点上方带数字（积分价）的确认按钮。
                // 上移+A 是买法；上移与 A 之间需留延时让游戏刷新焦点（见各模块 PadUpConfirm 执行）。
                // 连续 ConfirmEscapeStreak 轮仍停在弹窗（上移+A 也不生效，焦点可能不在取消上）→
                // B 关掉弹窗让购买状态机重新走一遍，别死在该页（2026-11-23 用户实机「覆盖弹窗只
                // 按到取消」的兜底：即使判断错了也要能退出，而不是无限重按）。
                if (screenStreak >= ConfirmEscapeStreak && (screenStreak - ConfirmEscapeStreak) % 5 == 0)
                    return PeriodicBackAction(screenStreak, ConfirmEscapeStreak, "购买弹窗久按无效，B 关掉重来");
                return new MatchAction(MatchActionKind.PadUpConfirm,
                    screenStreak >= StuckStreak ? 5000 : 2500, "购买确认（上移→数字按钮）");
            }
            case MatchScreen.PointsPage:
            {
                // 积分页：进入「我的联赛物品」（右选项）。导航序列由场景层校验重试；
                // ≥NavEscapeStreak 按 B 回退重新导航（此前永久等待）
                if (screenStreak >= NavEscapeStreak && (screenStreak - NavEscapeStreak) % 5 == 0)
                    return PeriodicBackAction(screenStreak, NavEscapeStreak, "积分页导航失效，B 回退重导航");
                return new MatchAction(MatchActionKind.PadConfirm,
                    screenStreak >= StuckStreak ? 5000 : 2500, "积分页→我的联赛物品");
            }
            case MatchScreen.InMatch:
            {
                // 比赛中超时兜底：远超一场比赛时长仍停留（重播暂停等）才 B 逃生
                if (screenStreak >= InMatchEscapeStreak)
                    return new MatchAction(MatchActionKind.GamepadBack, 3000, "比赛超时 B 逃生");
                // 右上角「跳过比赛✅」横幅（2026-10-17 实机）：按暂停键打开暂停菜单。
                // 能否真跳由菜单里的「对局获胜」小字二次把关（见 MatchPause 分支）。
                // ★同位置还会弹「跳过比赛 / 累计进球N/3个或以上」挑战目标提示 toast（用户
                //   2026-10-17 实机）——那只是目标提醒、不可跳，横幅与 toast 的区别是右端
                //   绿勾，必须绿勾像素核验通过（+排除 累计进球 词）才按暂停，否则空开菜单
                if (allowMatchSkip && ocr.ContainsJoined("跳过比赛") && !IsChallengeGoalToast(ocr) &&
                    SkipBannerHasCheck(frame, ocr))
                    return new MatchAction(MatchActionKind.PadStartPress, 3000, "跳过比赛✅→暂停菜单");
                // 过场动画（进球回放 / 庆祝 / 入场）：屏幕出现「跳过」提示就快节奏连按 A。
                // 用户 2026-11-13 国际服反馈：一场要 20 分钟、动画基本都看完了、把挂机节奏
                // 改成 1~2 秒也没用——旧逻辑始终按挂机节奏（1~4 秒）点 A，过场提示在两次
                // 点击之间一闪就过，等于整段播完。这里把提示出现时的节奏压到 300ms，
                // 提示消失立即回到原节奏（见 IsSkipOverlay 的排除项，不碰旧客户端「跳过比赛」链路）。
                if (IsSkipOverlay(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 300, "过场回放：快按 A 跳过");
                // 回放/过场「标题词」兜底（2026-12 用户回报「回放/过场不会被跳过」）：新版把跳过提示
                // 做成右下角一枚 12px 蓝底白字按钮，OCR 常整块漏读（见 HasBlueAdvanceButton 的标定），
                // 整屏只剩标题字可读（今天的进球 / 精彩回放 / 进球回放 / 集锦 / 全场最佳）。
                // 这类帧旧逻辑落到最后一行 MatchIdleTap（1~4 秒随机点），提示一闪就过的动画基本照播完。
                // 处置：快节奏按 A。**只按 A**——比赛中 A 是传球/跳过，B 才是铲球，绝不 B。
                if (IsReplayCutscene(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 350, "回放/过场动画（标题词）：快按 A 跳过");
                // 右下角挂着一枚推进键但 OCR 读丢小字（实机 2026-11-25 进球庆祝帧：
                // 「跳过 A ▶」蓝底白字 12px，OCR 常整块漏读）→ 用像素探针补一刀。
                // 标定：带这枚按钮的帧右下蓝占比 0.374，其他比赛帧 0.000~0.002。
                if (ScreenProbe.HasBlueAdvanceButton(frame))
                    return new MatchAction(MatchActionKind.PadConfirm, 350, "右下推进键（像素探针）：快按 A 跳过");
                // 比赛中覆盖层上的推进键（下一步/继续/确认/OK）：新版把回放/中场提示做成
                // 带「下一步」的小弹窗，旧逻辑只在 Unknown 分支认这些词、节奏 2.5s，
                // 用户报的「比赛中下一步不会点击」正是这一层——按 A 也快一拍（400ms）
                // ★2026-11-25 追加（用户：「右下角有下一步弹窗反倒不一直点了」）：
                //   ① 词表命中（下一步/继续/确认/确定/OK）→ 400ms 一拍连点；
                //   ② 词表没整词命中但底栏确实印着一枚推进键（新版换文案/整行并读，
                //      如「继续比赛」「点击继续」「进入」）→ 同样 400ms 连点，别干等；
                //   两种情况都只按 A：比赛中 A 是传球/逼抢，连点无副作用。
                if (IsInMatchAdvance(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 400, "比赛中推进键：快按 A");
                if (FindBottomPushWord(ocr, 0.78) is { } push)
                    return new MatchAction(MatchActionKind.PadConfirm, 400, $"比赛中底栏推进键「{push}」：快按 A");
                // 「无时钟时刻」快跳（用户 2026-12 回报）：进球庆祝、中场过渡、开球前的球场全景
                // 这些帧满屏草地、左上比分框整块消失（时钟与比分都没有），也没有任何跳过提示或
                // 推进键可读。旧逻辑落到最后一行 MatchIdleTap（1~4 秒随机点），跳过提示一闪就过
                // 的过场基本照播完。
                //
                // ★判据为什么用 HasLiveMatchHud 而不是「有没有时钟」：2026-11-25 有过一次事故——
                //   时钟被 OCR 读成全角冒号、整场被判「无时钟过场」，每秒连按 A 把球乱传，那版
                //   补丁因此整体撤掉。HasLiveMatchHud 比时钟宽一档（队名 + 数字拍、冒号被吞、
                //   比分拆成两词都算），真在踢的帧几乎不可能整块读不到；它不成立 = 这一屏确实
                //   没有比赛 HUD，是过场而不是踢球。
                // ★三道护栏：① 0 词（黑屏/捕获退化）只等待，绝不按键；② 词数 ≤ 8 才认过场——
                //   中场数据页/赛后统计动辄二十词以上，仍走前面的标题词与本条之外的路径；
                //   ③ 只发 A，不碰 B（比赛中 B 是铲球键）。
                if (!HasLiveMatchHud(ocr) && ocr.Words.Count > 0 && ocr.Words.Count <= 8)
                    return new MatchAction(MatchActionKind.PadConfirm, 600, "比赛中无时钟过场：快按 A 跳过");
                // 没有任何弹窗/跳过提示 = 真在踢（用户 2026-11-25 定：回到最初行为）：
                // 按设置里的「挂机节奏」随机点（默认 1~4s），既不干等也不连点乱传。
                // ★2026-12 补充：上面那条「无时钟过场」是 11-25 撤掉那版的安全重做——旧版只看
                // 「有没有时钟」，时钟本就读不稳；新版看「整块比赛 HUD 在不在」，宽一档才敢按。
                return new MatchAction(MatchActionKind.MatchIdleTap, 0, "比赛中随机点击");
            }
            case MatchScreen.MatchPause:
            {
                // 跳过确认弹窗（盖在暂停菜单上：确认跳过/关闭，焦点默认在关闭）。必须先于
                // 对局获胜判定——弹窗文案「以当前比分跳过，对局获胜」也含对局获胜，盲按 A
                // 会按在关闭上永远进不去。上移光标点「确认跳过」
                if (ocr.ContainsJoined("确认跳过"))
                    return allowMatchSkip
                        ? new MatchAction(MatchActionKind.PadUpConfirm, 2600, "跳过比赛→确认跳过")
                        : new MatchAction(MatchActionKind.GamepadBack, 2600, "积分制禁跳，B 关确认弹窗返回比赛");
                // 暂停菜单：默认光标就在「跳过比赛」上，仅当其下有绿色小字「对局获胜」才可跳
                // （用户 2026-10-17 实机规则：不是这几个字就返回比赛并继续挂机）
                if (allowMatchSkip && ocr.ContainsJoined("对局获胜"))
                    return new MatchAction(MatchActionKind.PadConfirm, 2600, "跳过比赛（对局获胜）");
                return new MatchAction(MatchActionKind.GamepadBack, 2600, "不可跳过，B 返回比赛继续");
            }
            case MatchScreen.BootSplash:
            {
                // eFootball 2027 标题页（掉线/重启回落，防掉线恢复入口）：前几轮 下→右→A
                // （用户实机登录序列），之后改持续按 A（页面提示按「确认」按钮）。
                // 转圈加载帧同判此处，加载期按键无效但无害。★绝不放弃——这是真标题
                // （掉线）恢复的唯一入口，退避停手会让挂机永久卡死（同 TitleScreen 持续按 X 先例）
                return screenStreak < BootLoginNavRounds
                    ? new MatchAction(MatchActionKind.PadLoginNav, screenStreak == 0 ? 7500 : 4000, "标题页→下右A 登录")
                    : new MatchAction(MatchActionKind.PadConfirm, 4500, "标题页→A 确认登录");
            }
            case MatchScreen.GachaPage:
            {
                // 抽取界面：绝不消费金币——按 B 退出该页（右上角即 B 关闭）。退避只放慢
                return new MatchAction(MatchActionKind.GamepadBack,
                    screenStreak >= StuckStreak ? 5000 : 2600, "抽取界面→B 退出");
            }
            case MatchScreen.PaymentConfirmDialog:
            {
                // 付款确认弹窗：光标默认在「取消」——直接按 A 即取消付款。
                // ★绝不上移：上方是 eFootball 金币付款键（与购买弹窗方向相反）
                return new MatchAction(MatchActionKind.PadConfirm, 2600, "付款确认→A 取消");
            }
            case MatchScreen.CampaignGridPage:
            {
                // New Playing Style 活动奖励网格页（登录后弹窗链成员）：底部「继续」即默认
                // 焦点（白底高亮）——直接 A 推进领奖，绝不上移（左下角 Y=详情，无关）。
                // 退避只放慢不停手（弹窗链页通用）；久按无效周期 B 逃生（A 被吞时自愈）
                if (screenStreak >= ConfirmEscapeStreak && (screenStreak - ConfirmEscapeStreak) % 5 == 0)
                    return PeriodicBackAction(screenStreak, ConfirmEscapeStreak, "活动奖励页久按无效，B 逃生");
                return new MatchAction(MatchActionKind.PadConfirm,
                    screenStreak >= StuckStreak ? 5000 : 2200, "活动奖励页→A 继续");
            }
            case MatchScreen.NotLoggedIn:
            {
                // 未登录页（实机 2026-10-21 用户视频逐帧）：默认焦点在顶部页签「游戏主菜单」，
                // 不是右侧按钮——直接 A 无效；先按右会切到「学院」页签（错误页面）。
                // 正确序列：下（落到「友谊赛」卡）→右（落到「登录」键）→A。
                // ★绝不按 B/逃生（此页 B 无效，会空转卡死）。
                // ★焦点探针（见 DetectNotLoggedInFocus）保证重试幂等：登录失败后焦点仍在
                // 「登录」时只按 A；若焦点落到「退出游戏」（聚焦键变白）则上移一格再 A。
                // 绝不盲目重跑下→右→A——第二次的「下」会落到退出游戏键上，A 即退出游戏。
                var focus = DetectNotLoggedInFocus(frame);
                if (focus == LoginButtonFocus.ExitGame)
                    return new MatchAction(MatchActionKind.PadUpConfirm, 2600, "未登录→焦点在退出游戏，上移登录");
                if (focus == LoginButtonFocus.Login)
                    return new MatchAction(MatchActionKind.PadConfirm,
                        screenStreak >= StuckStreak ? 5000 : 2600, "未登录→A 登录（焦点已在登录键）");
                return new MatchAction(MatchActionKind.PadLoginNav,
                    screenStreak >= StuckStreak ? 5000 : 3500, "未登录→下右A 登录");
            }
            case MatchScreen.AnnouncementPage:
            {
                // 登录后公告白页（eFootball™积分官方网站问题，实机 2026-10-21）：页面右上角
                // 明示「B 关闭」，无 A 推进键。退避只放慢不停手（B 偶发被吞）
                return new MatchAction(MatchActionKind.GamepadBack,
                    screenStreak >= StuckStreak ? 5000 : 2400, "公告页→B 关闭");
            }
            default:
            {
                // 比赛上下文中的弹窗（用户实测 2026-10-10：右上角通知/满级提示等带
                // 「下一步/OK/确认」按钮）→ 直接按 A 推进，不等待
                // 2026-11-18：词表扩到 InMatchPushWords + 整词 OK，节奏 2500→1500ms。
                // 覆盖层只闪一瞬，旧节奏下这一拍经常落在两次点击之间（"下一步不会点击"）。
                if (inMatchRecently && IsInMatchAdvance(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 500, "比赛弹窗→下一步：连点 A");
                // 整词表没命中但底栏确实印着推进键（新版变体文案）：同样连点，别等到 4s 逃生节奏
                if (inMatchRecently && FindBottomPushWord(ocr, 0.78) is { } unknownPush)
                    return new MatchAction(MatchActionKind.PadConfirm, 500, $"比赛底栏推进键「{unknownPush}」：连点 A");
                // 比赛/过场/加载：连续多轮无特征时按 B 逃生。
                // 完全无感知（OCR 0 词，典型：捕获黑屏/驱动异常）时绝不盲按 B
                // （2026-10-10 15:48 实机：黑帧下盲按 B 9 次），只等待。
                // 比赛上下文（最近见过比赛特征）：多为镜头切换丢时钟，延长逃生耐心防铲球。
                // 加载/过场的「水印页」（实机 2026-11-20 00:51：开赛加载停在球场全景，OCR 只剩
                // 「eFootball | X | 版本号…」）不吃任何键，按 A/B 只会把还没走完的开赛流程取消掉：
                // 那一晚在加载页上按了 1 次 A 试探 + 15 次 B 逃生，最后被输入自检判成「手柄已死」停机。
                // 这类页面一律等它自己走完（WatermarkWaitGraceStreak 轮后仍不动才交回常规逃生）。
                // 水印页宽限：只等固定轮数就交回常规逃生（不能无限干等——测试与实机都要求有上限）。
                // 注意 screenStreak 是"连续同界面帧数"，黑帧先行会提前耗尽宽限，属已知取舍。
                if (screenStreak <= WatermarkWaitGraceStreak && InputLivenessProbe.IsWatermarkPage(ocr))
                    return MatchAction.Wait(screenStreak >= UnknownProbeAStreak ? 6000 : 3000);
                int escapeAt = inMatchRecently ? UnknownEscapeStreakInMatch : UnknownEscapeStreak;
                // 过场回放（带「跳过」提示的加载/回放帧）：快按 A 跳过，别等到 4 秒的逃生节奏
                if (inMatchRecently && IsSkipOverlay(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 350, "过场回放：快按 A 跳过");
                // 回放/过场「标题词」证据（今天的进球 / 精彩回放 / 集锦 / 全场最佳）：
                // 跳过提示被 OCR 漏读时靠标题字认，同样快按 A（只 A，绝不 B——B 是铲球键）
                if (inMatchRecently && IsReplayCutscene(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 350, "回放/过场动画（标题词）：快按 A 跳过");
                // 右下角挂着推进键、但 OCR 把小字读丢（与 InMatch 分支同一个像素探针）。
                // 这条分支只在上面 200ms 快通道被弹窗按钮判定挡住时才用得上——仍先排除
                // 取消/关闭类弹窗词，绝不盲按（多按钮弹窗交 PopupBrain / ConfirmEscapeStreak）。
                if (inMatchRecently && !ocr.ContainsJoined("取消") && !ocr.ContainsJoined("关闭") &&
                    !ocr.ContainsJoined("稍后") && !ocr.ContainsJoined("离开") &&
                    !ocr.ContainsJoined("退出") && !ocr.ContainsJoined("返回") &&
                    ScreenProbe.HasBlueAdvanceButton(frame))
                    return new MatchAction(MatchActionKind.PadConfirm, 350, "右下推进键（像素探针）：快按 A 跳过");
                // 开赛过渡期避免死等 4 秒：比赛上下文下画面认不出且词少（入场、分镜切换），
                // 快节奏按 A 跳过入场。与 InMatch 分支的过场快跳同一意图，但不碰 B（B 是铲球键）。
                // ★2026-12 放宽：旧版是「8 拍以内 + ≤5 词」。过场字幕一旦带球员名/比分条就超 5 词，
                //   8 拍之后整段掉进底部 Wait(4000) 干等 4 秒（用户回报的「照播」另一半根因）。
                //   现改为 ≤UnknownCutsceneMaxWords(12) 词，窗口到逃生阈值为止（不遮蔽下方 B 逃生）。
                if (inMatchRecently && screenStreak < escapeAt && ocr.Words.Count > 0 &&
                    ocr.Words.Count <= UnknownCutsceneMaxWords)
                    return new MatchAction(MatchActionKind.PadConfirm, 400, "开赛过场过渡：按 A 跳过");
                // 认不出的普通界面（非比赛上下文）：等 UnknownProbeAStreak 轮还认不出，就按一次 A
                // 试探。此前只等到 B 逃生，若 B 这条链路也被吞（网页层页面常见），画面就永远不动；
                // A 是各页共有的"选中/推进"，先动一下比空等更接近人手，误进由 B 逃生收尾。
                if (!inMatchRecently && screenStreak >= UnknownProbeAStreak &&
                    screenStreak < escapeAt && ocr.Words.Count > 0)
                    return new MatchAction(MatchActionKind.PadConfirm, 2000, "认不出的界面：按 A 试探");
                if (screenStreak >= escapeAt && ocr.Words.Count > 0)
                {
                    // 与其它逃生点一致：每 5 轮才真正按一次 B（审查修复）。旧的裸调用会让
                    // PeriodicBackAction 每轮都返回 GamepadBack，等于每秒盲按 B，把返回键压成连发。
                    if ((screenStreak - escapeAt) % 5 != 0)
                        return MatchAction.Wait(1200);
                    // 用周期换招替代裸 B：非比赛 6 轮起、比赛上下文 30 轮起，每 2 轮计数一次，
                    // 第 3 次（非比赛约 10 轮）升级为「上→A→B」。水印/加载页已在前面 return，不会误触发。
                    return PeriodicBackAction(screenStreak, escapeAt, "B 键逃生", period: 2);
                }
                // 比赛上下文里认不出、但画面确实有字（球员名 + 比分条 + 统计字，典型的中场数据页
                // 与庆祝镜头）：一律当过场处理快按 A，绝不掉进 Wait(4000) 干等 4 秒。
                // ★三条安全边界：① 0 词不在此列（黑屏/捕获退化只等待，见最下方注释）；
                //   ② 能认出比赛中 HUD 时不算过场——那是真在踢，交回 InMatch 分支的挂机节奏，
                //      不退化成全场连点 A；③ 先连看 3 拍再动手（UnknownProbeAStreak），
                //      给切页/加载后的第一帧留出分类收敛的时间，避免单帧误判就盲按。
                if (inMatchRecently && screenStreak >= UnknownProbeAStreak &&
                    ocr.Words.Count > 0 && !HasLiveMatchHud(ocr))
                    return new MatchAction(MatchActionKind.PadConfirm, 600, "过场画面（无提示词）：按 A 跳过");
                // 0 词界面一律 Wait（不盲按 B）：黑屏/捕获退化时按键只会雪上加霜，
                // 这是有意设计（见测试「完全无感知时绝不盲按B」与 2026-10-10 实机事故），
                // 真硬件故障由输入自检兜底停机，不需要在这里加超时逃生。
                return MatchAction.Wait(4000);
            }
        }
    }

    /// <summary>
    /// 周期性 B 逃生动作：每 Period(5) 轮按一次 B；连续按 B 失败（界面/分类一直没变，
    /// 表现为 screenStreak 持续增长）达到 BackFailEscalations 次后，升级为「上 → A → B」换招
    /// ——先上移把焦点从「取消」移到确认键（直接 A 会落在取消上继续死循环），再 A 确认、最后 B 退出。
    /// 之后每 3 次 B 再换一次，避免一直重复换招。
    /// 纯函数、复用 screenStreak，不引入 OCR 复核开销。
    /// </summary>
    /// <summary>
    /// 其它模块页的 OCR 证据（v8.0.16.1）：这些词只在周活动/合约/锦标赛板块出现，
    /// 联赛流程任何页面都不带 —— 判成 LeaguePage 却读到这些词，说明是别的模块页误判进来，
    /// 底栏「进入/开始/继续」不能盲按 A（周活动卡片页就是这样误进活动的）。
    /// 词源：周活动（MyLeagueScenario eventFeature / WeeklyBrain 特征）、
    /// 合约页（Classify v8.0.16 排除词）、锦标赛（MyLeagueScenario tournamentPage）。
    /// 注意「对阵AI类别/对阵玩家类别」是联赛类别页，调用方必须先判联赛词再看本方法。
    /// </summary>
    /// <summary>
    /// 周活动板块页的 OCR 证据（胶囊词 + 活动特征词，排除联赛类别页）。
    /// 被 HasOtherModuleEvidence（联赛门控）与 CollectTrainingFrame（训练帧识别）共用，
    /// 词表只此一份——这些词是历次实机调优的结果，复制多处会漏改（v8.1.1 审查发现）。
    /// 注意「对阵AI类别/对阵玩家类别」是联赛类别页，必须先排除。
    /// </summary>
    internal static bool HasWeeklyEvidence(OcrResult ocr)
        => (ocr.ContainsJoined("对阵AI") && !ocr.ContainsJoined("对阵AI类别"))
           || (ocr.ContainsJoined("对阵玩家") && !ocr.ContainsJoined("对阵玩家类别"))
           || ocr.ContainsJoined("赛事等级") || ocr.ContainsJoined("Team Effort")
           || ocr.ContainsJoined("巡回活动") || ocr.ContainsJoined("结束倒数");

    private static bool HasOtherModuleEvidence(OcrResult ocr)
        => HasWeeklyEvidence(ocr)
           || ocr.ContainsJoined("特殊球员名单") || ocr.ContainsJoined("组合包")
           // 锦标赛板块页（实机 2026-11-23 用户截图）：标题「锦标赛」+ 卡片
           // 「Championship Club Event / 已结束 / Round 3 Ranking Event」+ 卡上「查看」，
           // 页面根本没有「淘汰赛/小组赛」词 —— 只靠赛事阶段词会漏，必须认标题词。
           // 「锦标赛」已覆盖「自定义锦标赛/参加锦标赛」；英文卡名兜住标题 OCR 漏读。
           || ocr.ContainsJoined("锦标赛")
           || ocr.ContainsJoined("Championship")
           || ocr.ContainsJoined("淘汰赛") || ocr.ContainsJoined("小组赛");

    private static MatchAction PeriodicBackAction(int screenStreak, int threshold, string backTarget, int period = 5)
    {
        int k = (screenStreak - threshold) / Math.Max(1, period); // 第几次周期 B（0 起）
        bool escalate = k >= BackFailEscalations - 1 && (k - (BackFailEscalations - 1)) % BackFailEscalations == 0;
        return escalate
            ? new MatchAction(MatchActionKind.GamepadBackAfterConfirm, 3000, backTarget + "（B 多次无效，上→A→B 换招）")
            : new MatchAction(MatchActionKind.GamepadBack, 2400, backTarget);
    }

    /// <summary>
    /// 落在右上角横幅区（中心 x&gt;0.85 / y&lt;0.15）的 btn_confirm 检测数。
    /// 「跳过比赛✅」横幅右端的绿勾会被 YOLO 当成确认按钮（2026-11-06 实机 0.84~0.89），
    /// 而真正的确认按钮永远在画面中部/底部——按位置剔除，避免它把整帧从 InMatch 抢成 HasConfirm。
    /// </summary>
    internal static int BannerCornerConfirms(IReadOnlyList<YoloDetection> dets)
        => dets.Count(d => d.ClassName == "btn_confirm" && d.Score >= MinScore &&
                           d.CenterX > 0.85 && d.CenterY < 0.15);
    /// <summary>
    /// 「跳过比赛」横幅 vs 挑战目标提示 toast 的排除词：两者字面都含「跳过比赛」，
    /// toast 还带着目标行（「累计进球0/3个或以上」/ 2026-11-25 实机的新文案
    /// 「至少打进0/3球且领先」）。真正的可跳横幅只有「跳过比赛」+ 右端绿勾。
    /// </summary>
    private static bool IsChallengeGoalToast(OcrResult ocr)
        => ocr.ContainsJoined("累计进球") || ocr.ContainsJoined("至少打进");

    /// <summary>赛后结算页证据（全场比分/球员评分/本场最佳/比赛数据）。只用于 postMatchChain
    /// 下禁用 B 逃生：这类页面 B 会退回上一页而不是离开结算，越按越回不去。</summary>
    private static bool IsSettlementEvidence(OcrResult ocr)
        => ocr.ContainsJoined("全场") || ocr.ContainsJoined("球员评分") ||
           ocr.ContainsJoined("本场最佳") || ocr.ContainsJoined("比赛数据");

    /// <summary>
    /// 「跳过比赛」横幅右端绿勾核验：绿像素足够多 = 这枚横幅是「可跳」的真横幅。
    /// ★同位置会弹「跳过比赛 / 累计进球N/3个或以上」挑战目标提示 toast——外观与横幅几乎
    /// 一样但没有绿勾，只是目标提醒、不可跳。frame 为 null（旧调用/部分单测）时只按词判
    /// （toast 由 累计进球/至少打进 词排除）。
    /// <para>
    /// ★2026-11-25 实机（周活动，MIL 6-0 BAR，横幅全程挂着却从不按暂停键）：
    /// 旧实现只有一个写死的归一化窗 (0.930~0.990, 0.015~0.095)，那是按 <b>1280×720 内容帧</b>
    /// 标的。实机 FrameData 是 WGC 整窗帧（客户区 + 标题栏/边框：客户区 1280×720 → 帧
    /// 1282×759；客户区 1024×576 → 帧 1026×615），游戏内容整体下移约 30px（≈帧高 4~5%），
    /// 绿勾从内容坐标 y≈0.062 漂到 y≈0.10~0.11，直接掉出窗口下沿——同一张图实测：
    /// 内容 1280×720 计 104，帧 1282×759 计 42，帧 1026×615 只剩 6（阈值 30 → 判定失败，
    /// 跳过链路整条哑火）。窗口越小/边框占比越大，漂移越致命。
    /// 现在多一条<b>随词框自适应</b>的窗口：绿勾一定在「跳过比赛」这四个字的右端，
    /// 用 OCR 词框推位置（与帧几何无关），两处取最大，任一达标即认为可跳。
    /// </para>
    /// </summary>
    public static bool SkipBannerHasCheck(FrameData? frame, OcrResult? ocr = null)
    {
        if (frame is null) return true;
        if (CountGreen(frame, 0.930, 0.990, 0.015, 0.095) >= 30) return true;
        if (ocr is null) return false;
        // 自适应窗：词框右端那一截（绿勾直径≈词高的 1.2 倍，横向落在字后 0~0.16）
        foreach (var w in ocr.Words.Concat(ocr.MergedWords.Where(m => m.W < 0.30)))
        {
            if (!w.Text.Replace(" ", "").Contains("跳过比赛")) continue;
            double x0 = Math.Clamp(w.X + w.W, 0, 1);
            double x1 = Math.Clamp(w.X + w.W + 0.16, 0, 1);
            double y0 = Math.Clamp(w.Y - 0.04, 0, 1);
            double y1 = Math.Clamp(w.Y + w.H + 0.06, 0, 1);
            if (x1 - x0 < 0.03 || y1 - y0 < 0.03) continue;
            // 自适应窗贴着绿勾，面积只有旧窗的 1/3；阈值按密度取 15（旧窗 30 等价于约 1/6 密度）
            if (CountGreen(frame, x0, x1, y0, y1) >= 15) return true;
        }
        return false;
    }

    /// <summary>区域内绿色像素计数（共享实现见 <see cref="RegionProbe.CountGreen"/>）。</summary>
    private static int CountGreen(FrameData f, double x0, double x1, double y0, double y1)
        => RegionProbe.CountGreenRef(f, x0, x1, y0, y1);
    /// <summary>未登录页右侧按钮列的焦点位置（见 <see cref="DetectNotLoggedInFocus"/>）。</summary>
    public enum LoginButtonFocus
    {
        /// <summary>两键都未聚焦（默认焦点在顶部页签「游戏主菜单」）。</summary>
        None,
        Login,
        ExitGame,
    }

    /// <summary>
    /// 未登录页焦点探针（实机 2026-10-21 用户视频逐帧）：右侧「登录/退出游戏」两键，
    /// 被聚焦的键整块变白（未聚焦为 #333 深灰），而页面默认焦点在顶部页签行——
    /// 这正是「直接按 A 无效、先按右会切到学院页签」的原因。
    /// 按行统计右半区（x 0.52~0.77 / y 0.47~0.70 覆盖两键）平均亮度，取最长亮行带：
    /// 亮带中心在按钮对上半 = 登录、下半 = 退出游戏、无亮带 = 默认。
    /// 用途：让 NotLoggedIn 的导航幂等——登录失败重试时按焦点状态选择 A / 上移+A /
    /// 下→右→A，避免盲目重跑序列时「下」落到退出游戏上被 A 触发。
    /// frame 为 null（部分单测）时按默认处理。
    /// </summary>
    public static LoginButtonFocus DetectNotLoggedInFocus(FrameData? frame)
    {
        if (frame is null) return LoginButtonFocus.None;
        var bgra = frame.Bgra;
        int w = frame.Width, h = frame.Height;
        if (w < 100 || h < 100 || bgra.Length < w * h * 4) return LoginButtonFocus.None;
        int x0 = (int)(w * 0.52), x1 = (int)(w * 0.77);
        int y0 = (int)(h * 0.47), y1 = (int)(h * 0.70);
        int span = Math.Max(1, x1 - x0);
        int bestStart = -1, bestLen = 0, runStart = -1;
        for (int y = y0; y < y1; y++)
        {
            long sum = 0;
            for (int x = x0; x < x1; x++)
            {
                int i = (y * w + x) * 4;
                sum += (bgra[i] * 114 + bgra[i + 1] * 587 + bgra[i + 2] * 299) / 1000;
            }
            bool bright = sum / span >= 140;
            if (bright)
            {
                if (runStart < 0) runStart = y;
                int len = y - runStart + 1;
                if (len > bestLen) { bestLen = len; bestStart = runStart; }
            }
            else
            {
                runStart = -1;
            }
        }
        // 聚焦按钮高约 5% 帧高；亮行太短多半是杂光/其他白色元素，按默认处理
        if (bestLen < (y1 - y0) / 10) return LoginButtonFocus.None;
        double centerY = (bestStart + bestLen / 2.0) / h;
        return centerY < 0.58 ? LoginButtonFocus.Login : LoginButtonFocus.ExitGame;
    }
}




