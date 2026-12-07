using EfootballBot.Core.Input;

// 迭代观察需要取消令牌（ObserveAsync 签名要求）


// ===========================================================================
// 架构锁 · 共享层 Core/Bot/Match（v7.2）
// 本层职责：所有模块共用的能力 —— 界面分类、共享决策、赛中匹配 MatchPlay、流程记忆、像素探针、弹窗判定。
// 硬约束（构建期 tools/arch-guard/arch-guard.ps1 强制，违反即编译失败）：
//   · 本层不许 using / 引用 Core/Bot/Scenarios.*（共享层绝不能反向依赖模块）
//   · 场次记账（MatchesDone/KeyMatches）与比赛内挂机节奏只在本层实现，模块不许自己抄一份
// ===========================================================================

namespace EfootballBot.Core.Bot.Match;

/// <summary>
/// 共享手柄动作分发与主菜单进「比赛」磁贴导航：
/// 把此前在 5 个模块里逐字复制的 <c>switch (action.Kind)</c> 与主菜单定位逻辑收敛到此一处，
/// 改一次全模块生效，避免修补一处漏改四处。
/// </summary>
public static class MatchActionExecutor
{
    /// <summary>
    /// 主菜单进「比赛」磁贴：饱和下×4 到底部磁贴行 → OCR 定位「比赛」格位 → 饱和左归位 → 按需右移 → A。
    /// ★不能用「底部行是否可见」判断该不该下移：实机（2026-11-26 截图）底部磁贴常驻可见，
    /// 但焦点还在顶部页签行，「可见」就跳过下移会导致左×6+A 落在页签上进不去比赛。
    /// 下×4 到底多按无害（到头停住），是唯一可靠把焦点从任意位置压到底部卡行的方式。
    /// </summary>
    public static async Task EnterMatchFromMainMenuAsync(
        BotEngine engine, Observation obs, Action<string, LogLevel> log, string module, CancellationToken ct = default)
    {
        await engine.Pad.DpadRepeat(PadDir.Down, 4); // 饱和下按到底部卡行（到底停住，防下少了按错）
        Observation navObs = obs;
        try { navObs = await engine.ObserveAsync(ct, forceOcr: true); }
        catch (Exception ex) when (ex is not OperationCanceledException) { navObs = obs; } // 观察失败用手头帧，导航配方本身不依赖 OCR
        if (HubTileLocator.FindMainMenuMatchOffset(navObs.Ocr) is int matchOff)
        {
            string rightPart = matchOff > 0 ? $"→右×{matchOff}" : "";
            log($"[{module}] 主菜单导航：下×4→归位最左{rightPart}→A（OCR 定位比赛在第 {matchOff + 1} 格）", LogLevel.Info);
            await engine.Pad.DpadRepeat(PadDir.Left, 6);
            if (matchOff > 0) await engine.Pad.DpadRepeat(PadDir.Right, matchOff);
        }
        else
        {
            log($"[{module}] 主菜单导航：下×4→左×6→A（OCR 未读全底部磁贴，回退饱和归位）", LogLevel.Info);
            engine.DumpSuspiciousFrame(navObs.Frame, "menu_tile_ocr_incomplete", "主菜单底部磁贴 OCR 读不全，回退固定左×6 导航");
            await engine.Pad.DpadRepeat(PadDir.Left, 6);
        }
        await engine.Pad.Confirm();
    }

    /// <summary>
    /// 执行 <see cref="MatchBrain.Decide"/> 返回的共享动作；支持场景通过委托覆盖
    /// <see cref="MatchActionKind.PadEnterMatch"/> 与 <see cref="MatchActionKind.PadConfirm"/>
    /// （如旧客户端 RT→A→鼠标、我的联赛盲归位等）。委托返回非 null 时直接作为本轮延时返回，
    /// 返回 null 时继续返回 <see cref="MatchAction.WaitMs"/>。
    /// </summary>
    public static async Task<int> ExecuteAsync(
        BotEngine engine,
        MatchPlay matchPlay,
        MatchAction action,
        Observation obs,
        Action<string, LogLevel> log,
        string module,
        CancellationToken ct,
        Func<Task<int?>>? onEnterMatch = null,
        Func<Task<int?>>? onConfirm = null,
        string? backLogOverride = null,
        string? moveRightLog = null)
    {
        switch (action.Kind)
        {
            case MatchActionKind.PadEnterMatch:
                if (onEnterMatch is not null)
                {
                    if (await onEnterMatch() is int enterWait) return enterWait;
                    break;
                }
                await EnterMatchFromMainMenuAsync(engine, obs, log, module, ct);
                break;

            case MatchActionKind.PadConfirm:
                if (onConfirm is not null)
                {
                    if (await onConfirm() is int confirmWait) return confirmWait;
                    break;
                }
                log($"[{module}] 手柄 A：{action.Target}", LogLevel.Info);
                await engine.Pad.Confirm();
                break;

            case MatchActionKind.PadVerifiedConfirm:
            case MatchActionKind.PadMoveUpForFocus:
            case MatchActionKind.PadMoveDownForFocus:
            case MatchActionKind.PadMoveLeftForFocus:
            case MatchActionKind.PadMoveRightForFocus:
                await ExecuteProtectedPopupAsync(engine, action, log, module);
                break;

            case MatchActionKind.PadUpConfirm:
                log($"[{module}] 弹窗上移确认：{action.Target}", LogLevel.Info);
                await engine.Pad.Dpad(PadDir.Up);
                await Task.Delay(250, ct); // 上移后留时给游戏刷新焦点，否则 A 落在旧焦点(取消)
                await engine.Pad.Confirm();
                break;

            case MatchActionKind.PadDownConfirm:
                log($"[{module}] 弹窗下移确认：{action.Target}", LogLevel.Info);
                await engine.Pad.Dpad(PadDir.Down);
                await engine.Pad.Confirm();
                break;

            case MatchActionKind.PadStartPress:
                log($"[{module}] {action.Target}", LogLevel.Info);
                await engine.Pad.Start();
                break;

            case MatchActionKind.PadXPress:
                log($"[{module}] {action.Target}", LogLevel.Info);
                await engine.Pad.X();
                break;

            case MatchActionKind.PadLoginNav:
                // eFootball 2027 标题页与未登录页共用登录序列：下→右→A（A 落在「登录」上）
                log($"[{module}] {action.Target}", LogLevel.Info);
                await engine.Pad.Dpad(PadDir.Down);
                await engine.Pad.Dpad(PadDir.Right);
                await engine.Pad.Confirm();
                break;

            case MatchActionKind.GamepadBack:
                // 例行导航回退（目标含"→B 返回"）只是正常导航，记 Info；自愈/逃生/超时类
                // 仍是 Warn（会进"最近事件"并推微信警告）。其余未分类目标默认保留 Warn。
                string backText = backLogOverride ?? action.Target;
                bool backIsRoutine = !backText.Contains("自愈", StringComparison.Ordinal)
                    && !backText.Contains("逃生", StringComparison.Ordinal)
                    && !backText.Contains("超时", StringComparison.Ordinal)
                    && backText.Contains("→B 返回", StringComparison.Ordinal);
                log($"[{module}] {backText}", backIsRoutine ? LogLevel.Info : LogLevel.Warn);
                await engine.Pad.Back();
                break;

            case MatchActionKind.GamepadBackAfterConfirm:
                log($"[{module}] {action.Target}", LogLevel.Warn);
                await engine.Pad.Dpad(PadDir.Up); // B 多次无效：先上移把焦点从「取消」移到确认键
                // 上移后必须留时给游戏刷新焦点（与 PadUpConfirm 保持一致），
                // 否则 A 仍落在旧的「取消」上，换招等于没换（审查修复）
                await Task.Delay(250, ct);
                await engine.Pad.Confirm(); // 再 A 确认（直接 A 可能落在取消键上继续死循环）
                await engine.Pad.Back(); // 最后 B 返回
                break;

            case MatchActionKind.MatchIdleTap:
                // 比赛中挂机点击：按 A + 用户「挂机节奏」区间随机间隔（共享层 MatchPlay，拟人化）
                return await matchPlay.IdleTapAsync(ct);

            case MatchActionKind.PadMoveRight:
                if (!string.IsNullOrEmpty(moveRightLog))
                    log($"[{module}] {moveRightLog}", LogLevel.Info);
                await engine.Pad.Dpad(PadDir.Right);
                break;
        }
        return action.WaitMs;
    }
    // A verified action bypasses the general scene confirmation callback: the callback might
    // move focus or use another input. Wait is intentionally a no-op.
    internal static async Task ExecuteProtectedPopupAsync(
        BotEngine engine, MatchAction action, Action<string, LogLevel> log, string module)
    {
        if (action.Kind == MatchActionKind.Wait)
            return;
        log($"[{module}] {action.Target}", LogLevel.Info);
        switch (action.Kind)
        {
            case MatchActionKind.PadVerifiedConfirm: await engine.Pad.Confirm(); break;
            case MatchActionKind.PadMoveUpForFocus: await engine.Pad.Dpad(PadDir.Up); break;
            case MatchActionKind.PadMoveDownForFocus: await engine.Pad.Dpad(PadDir.Down); break;
            case MatchActionKind.PadMoveLeftForFocus: await engine.Pad.Dpad(PadDir.Left); break;
            case MatchActionKind.PadMoveRightForFocus: await engine.Pad.Dpad(PadDir.Right); break;
        }
    }

}
