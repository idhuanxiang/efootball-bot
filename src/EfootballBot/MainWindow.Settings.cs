using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Input;
using EfootballBot.Core.System;
using EfootballBot.Core.Logging;
using EfootballBot.Core.UI;
using EfootballBot.Shell;
using EfootballBot.Core.Vision;

namespace EfootballBot;

public partial class MainWindow
{
    /// <summary>比赛难度选项（与游戏内「选择赛事等级」一一对应，顺序=游戏列表行序）。</summary>
    private static readonly string[] MyLeagueDifficulties =
        { "新手", "业余", "标准", "职业", "顶尖球员", "超级球星", "传奇" };

    /// <summary>场次计数停止固定档位（索引=下拉序，0=无限跑）；索引 6 = 自定义（读输入框）。</summary>
    private static readonly int[] StopAfterPresets = { 0, 1, 3, 5, 10, 20 };

    /// <summary>种马购买数量档位（索引=下拉序）；索引 4 = 自定义（读输入框）。</summary>
    private static readonly int[] StudBuyCountPresets = { 0, 1, 5, 10 };

    /// <summary>技能卡消耗数量档位；索引 4 = 自定义，索引 5 = 全部（单独存 SkillCardAll）。</summary>
    private static readonly int[] StudSkillCountPresets = { 0, 1, 5, 10 };

    /// <summary>
    /// 周活动「全部完成后接力」候选模块（索引=下拉序；首项空串 = 不跳转，停止挂机）。
    /// 候选来自 <see cref="BotModuleCatalog.HandoffCandidates"/>：可接力 + 排除周活动自己。
    /// 以前这两张表是手写的字面量，和引擎的白名单是两份——加模块时漏改一处就「选了没反应」。
    /// </summary>
    private static readonly string[] WeeklyAfterModules =
        new[] { "" }.Concat(BotModuleCatalog
            .HandoffCandidates(ModuleIds.IntlWeekly).Select(d => d.Id)).ToArray();

    /// <summary>
    /// 周活动「全部完成后」下拉由注册表动态生成（首项空串 = 不跳转）。
    /// 显示名查 <see cref="BotModuleCatalog"/>：以前 XAML 里写死三项，注册表新增
    /// 可接力模块时下拉跟不上，Load 按索引映射还会越界丢配置。
    /// </summary>
    private void RefreshWeeklyAfterItems()
    {
        CmbWeeklyAfter.Items.Clear();
        CmbWeeklyAfter.Items.Add(new ComboBoxItem { Content = "不跳转（停止）", Tag = "" });
        foreach (string id in WeeklyAfterModules.Skip(1))
        {
            string name = BotModuleCatalog.Find(id)?.DisplayName ?? id;
            CmbWeeklyAfter.Items.Add(new ComboBoxItem { Content = name, Tag = id });
        }
    }

    /// <summary>按 id 找接力下拉索引；未知/已下线 id 回落 0（不跳转），不按索引越界。</summary>
    private static int WeeklyAfterIndex(string? id)
    {
        if (string.IsNullOrEmpty(id)) return 0;
        int idx = Array.IndexOf(WeeklyAfterModules, id);
        return idx >= 0 ? idx : 0;
    }

    /// <summary>满级自动换人间隔档位（索引=下拉序）；非档位值载入时就近收敛，缺省每 5 场。</summary>
    private static readonly int[] AutoSwapEveryPresets = { 1, 2, 3, 5, 10 };

    /// <summary>把换人间隔场次映射到下拉索引（越界值收敛到最近档位；≤0 回落默认每 5 场 = 索引 3）。</summary>
    private static int AutoSwapEveryIndex(int value)
    {
        if (AutoSwapEveryPresets.Contains(value)) return Array.IndexOf(AutoSwapEveryPresets, value);
        return value <= 0 ? 3 : AutoSwapEveryPresets.Select((p, i) => (p, i))
            .OrderBy(t => Math.Abs(t.p - value)).First().i;
    }

    private static int AutoSwapEveryValue(int index) =>
        index >= 0 && index < AutoSwapEveryPresets.Length ? AutoSwapEveryPresets[index] : 5;

    /// <summary>把任意数值映射到最近的预设档位索引；等距时取靠前（数值较小）的那档。</summary>
    private static int NearestPresetIndex(int[] presets, int value)
    {
        int best = 0;
        long min = long.MaxValue;
        for (int i = 0; i < presets.Length; i++)
        {
            long d = Math.Abs((long)presets[i] - value);
            if (d < min) { min = d; best = i; }
        }
        return best;
    }

    /// <summary>把计数值映射到下拉/自定义输入框（非预设值进自定义并回填数字）。</summary>
    private static void LoadStopAfterUi(ComboBox cmb, TextBox txt, int value, int[]? presets = null)
    {
        presets ??= StopAfterPresets;
        int idx = Array.IndexOf(presets, value);
        if (idx >= 0)
        {
            cmb.SelectedIndex = idx;
            txt.Visibility = Visibility.Collapsed;
        }
        else
        {
            cmb.SelectedIndex = presets.Length; // 自定义
            txt.Text = value.ToString();
            txt.Visibility = Visibility.Visible;
        }
    }

    /// <summary>下拉+自定义输入框 → 计数值。自定义输入非法/非正数回退 0（无限）。</summary>
    private static int SaveStopAfterUi(ComboBox cmb, TextBox txt, int[]? presets = null)
    {
        presets ??= StopAfterPresets;
        if (cmb.SelectedIndex >= 0 && cmb.SelectedIndex < presets.Length)
            return presets[cmb.SelectedIndex];
        return int.TryParse(txt.Text.Trim(), out int v) && v > 0 ? v : 0;
    }

    /// <summary>种马数量回填：预设值选对应档，其他值进「自定义」并显示输入框。</summary>
    private static void LoadStudCountUi(ComboBox cmb, TextBox txt, int value, int[] presets)
    {
        value = Math.Clamp(value, 0, 999);
        int idx = Array.IndexOf(presets, value);
        if (idx >= 0)
        {
            cmb.SelectedIndex = idx;
            txt.Visibility = Visibility.Collapsed;
        }
        else
        {
            cmb.SelectedIndex = presets.Length; // 自定义
            txt.Text = value.ToString();
            txt.Visibility = Visibility.Visible;
        }
    }

    /// <summary>种马数量读取：自定义输入非法时回退 0（不买）。</summary>
    private static int SaveStudCountUi(ComboBox cmb, TextBox txt, int[] presets)
    {
        if (cmb.SelectedIndex >= 0 && cmb.SelectedIndex < presets.Length)
            return presets[cmb.SelectedIndex];
        return int.TryParse(txt.Text.Trim(), out int v) ? Math.Clamp(v, 0, 999) : 0;
    }

    /// <summary>购买/技能卡数量下拉选中「自定义」时显示输入框（父容器内就地配对，避免初始化空引用）。</summary>
    private void CmbStudCount_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (sender is not ComboBox cmb || cmb.Parent is not StackPanel panel) return;
        int i = panel.Children.IndexOf(cmb);
        for (int j = i + 1; j < panel.Children.Count; j++)
        {
            if (panel.Children[j] is TextBox txt)
            {
                txt.Visibility = cmb.SelectedIndex == 4 ? Visibility.Visible : Visibility.Collapsed;
                return;
            }
        }
    }

    /// <summary>选「自定义」时显示手动输入框（两个下拉共用，按容器内位置配对）。
    /// 注意：XAML 解析给 SelectedIndex 赋初值时本事件即触发，此时同级控件可能尚未创建——
    /// 必须从 sender 自己的容器就地找配对输入框，引用 x:Name 字段会 NullReferenceException
    /// （实机 2026-10-11 v1.1.8：启动即崩，gui-error.log 可查）。</summary>
    private void CmbStopAfter_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (sender is not ComboBox cmb || cmb.Parent is not StackPanel panel) return;
        int i = panel.Children.IndexOf(cmb);
        for (int j = i + 1; j < panel.Children.Count; j++)
        {
            if (panel.Children[j] is TextBox txt)
            {
                // 按 ComboBox 自身项数判断最后一项「自定义」——评分停止预设数是 5，
                // 场次停止是 6，不能统一用 StopAfterPresets.Length（否则评分永不出输入框）
                txt.Visibility = cmb.SelectedIndex == cmb.Items.Count - 1
                    ? Visibility.Visible
                    : Visibility.Collapsed;
                return;
            }
        }
    }

    // ---------------- 配置 ----------------

    /// <summary>OCR 引擎下拉切换：Unlimited-OCR 才显示外部服务地址（其余引擎用不上）。</summary>
    private void CmbOcrEngine_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (PnlUnlimitedOcr is null) return; // XAML 初始化早期可能尚未建好
        PnlUnlimitedOcr.Visibility = Visibility.Collapsed; // 普通界面只保留 Tiny/Small 两个离线档
    }

    /// <summary>按当前勾选状态刷新侧车提示（勾选/启用后不再一直显示“已关闭”）。</summary>
    private void RefreshVisionSidecarState()
    {
        bool enabled = ChkVisionSidecar.IsChecked == true;
        var sidecarExe = EfootballBot.Core.Vision.Sidecar.SidecarInstaller.Resolve(_cfg.VisionSidecar.ExePath);
        var health = EfootballBot.Core.Vision.Sidecar.VisionSidecarSelfCheck.Health;
        TxtVisionSidecarState.Text = !enabled
            ? "已关闭（捕获/检测走进程内）"
            : health is { Usable: false } h
                ? $"上次自检未通过：{h.Reason}（已回退进程内）"
                : health is { Usable: true }
                    ? "自检通过（exe/模型齐全，开始挂机时验证出帧）"
                    : sidecarExe is null
                        ? EfootballBot.Core.Vision.Sidecar.SidecarInstaller.LastError is { } err
                            ? $"侧车释放失败：{err}"
                            : EfootballBot.Core.Vision.Sidecar.SidecarInstaller.IsEmbedded
                                ? "侧车未就绪（勾选后会自动释放，失败请看日志）"
                                : "未找到 vision-svc.exe（本地构建请先 cargo build，或使用完整包）"
                        : "已就绪（开始挂机时自检）";
    }

    private void ChkVisionSidecar_Changed(object sender, RoutedEventArgs e)
    {
        if (_loadingConfig || _cfg is null || TxtVisionSidecarState is null) return;
        // 勾上时清掉上次自检结论（下一步 Refresh 会把内嵌侧车按需释放出来）
        if (ChkVisionSidecar.IsChecked == true)
            EfootballBot.Core.Vision.Sidecar.VisionSidecarSelfCheck.Reset();
        RefreshVisionSidecarState();
    }

    private void LoadConfigToUi()
    {
        bool prevLoading = _loadingConfig;
        _loadingConfig = true;
        try
        {
        // 设置面板
        ChkAutoClose.IsChecked = _cfg.AutoCloseWhenDone;
        ChkMinimizeTray.IsChecked = false;

        // 智能采样收集
        ChkCollectSuspicious.IsChecked = _cfg.Learning.CollectSuspicious;
        // 自学习（录制/复现）
        ChkTeachingEnabled.IsChecked = _cfg.Learning.TeachingEnabled;
        CmbTeachingMode.SelectedIndex = _cfg.Learning.TeachingMode switch
        {
            "Record" => 1,
            "ReplaySequential" => 2,
            "ReplayRuleBook" => 3,
            _ => 0,
        };
        TxtTeachingTrace.Text = _cfg.Learning.TeachingTraceName;
        int[] suspendSecValues = { 10, 30, 60, 120, 300 };
        int suspendIdx = Array.IndexOf(suspendSecValues, _cfg.Learning.ThrottleSeconds);
        CmbSuspiciousThrottle.SelectedIndex = suspendIdx >= 0 ? suspendIdx : 2; // 缺省 60 秒

        // 画面捕获方式（0=WGC 默认 / 1=DXGI 桌面复制）
        CmbCaptureMode.SelectedIndex = _cfg.CaptureMode == EfootballBot.Core.Config.CaptureMode.Dxgi ? 1 : 0;
        CmbMotionMode.SelectedIndex = (int)_cfg.Appearance.MotionMode;

        // OCR 引擎：下拉只提供两个离线档位（0=Tiny 更快 / 1=Small 默认）；
        // 旧配置里的 RapidV6/Windows 会在保存时归位到 SimdPaddle + 所选档位；
        // Sidecar/Unlimited 保持原引擎，只有用户主动改档位时才切回离线档。
        CmbOcrEngine.SelectedIndex = _cfg.OcrTier == OcrModelTier.Small ? 1 : 0;
        TxtUnlimitedOcrEndpoint.Text = _cfg.UnlimitedOcr.Endpoint;
        PnlUnlimitedOcr.Visibility = Visibility.Collapsed;

        // 手柄后端（进程内代理 / ViGEmBus）：由外层 LoadConfigToUi 的 _loadingConfig 统一屏蔽
        LoadPadBackendUi();
        if (_currentNav == EfootballBot.Shell.NavMode.Game)
            SetRightPanelCollapsed(_rightUserCollapsed);

        // OCR 性能档（0=默认 / 1=提速：检测长边 640）
        CmbOcrPerf.SelectedIndex = _cfg.OcrPerf.DetLimitSideLength > 0 ? 1 : 0;

        // Rust 视觉 sidecar：开关 + 就绪/自检状态（只做提示，找不到或自检失败时引擎自动回退）
        ChkVisionSidecar.IsChecked = _cfg.VisionSidecar.Enabled;
        RefreshVisionSidecarState();

        // OCR 频率 / 预览间隔：配置值可能是手改的（不在预设档位里）。原来匹配不到就什么都不设，
        // 界面停在上一次的选中项上——用户以为生效的是显示的那个值。改为落到最接近的档位。
        int[] ocrMsValues = { 500, 900, 1500, 2500, 5000 };
        CmbOcrInterval.SelectedIndex = NearestPresetIndex(ocrMsValues, _cfg.Timing.OcrIntervalMs);

        int[] previewMsValues = { 50, 100, 200, 500, 1000 };
        CmbPreviewInterval.SelectedIndex = NearestPresetIndex(previewMsValues, _cfg.PreviewIntervalMs);

        // 挂机节奏：加载期间屏蔽 TextChanged，避免逐框赋值的中间态触发校验/保存
        TxtIdleMin.Text = FormatIdleSeconds(_cfg.Timing.IdleTapMinMs);
        TxtIdleMax.Text = FormatIdleSeconds(_cfg.Timing.IdleTapMaxMs);

        // 防检测保护（★重要设定）
        ChkBackgroundParking.IsChecked = _cfg.BackgroundParking.Enabled;
        ChkVirtualDisplay.IsChecked = _cfg.VirtualDisplayPark.Enabled;
        ChkHumanPacing.IsChecked = _cfg.Timing.HumanPacingEnabled;
        // 赛后活动任务（★重要设定，仅国际服）：默认关闭
        ChkPmAutoAdvance.IsChecked = _cfg.PostMatchActivity.AutoAdvanceWeeklyTasks;
        ChkScheduleEnabled.IsChecked = _cfg.Schedule.Enabled;
        TxtScheduleStart.Text = _cfg.Schedule.StartTime;
        TxtScheduleEnd.Text = _cfg.Schedule.EndTime;
        TxtScheduleCap.Text = _cfg.Schedule.DailyCapHours.ToString("0.#", System.Globalization.CultureInfo.InvariantCulture);
        TxtScheduleDrift.Text = _cfg.Schedule.DriftMinutes.ToString();
        TxtScheduleError.Visibility = Visibility.Collapsed;

        // 我的联赛道具
        ChkBuyExpBoost.IsChecked = _cfg.MyLeague.BuyExpBoost;
        string[] expLevels = { "2x", "3x", "4x" };
        int expIdx = Array.IndexOf(expLevels, _cfg.MyLeague.ExpBoostLevel);
        CmbExpBoostLevel.SelectedIndex = expIdx >= 0 ? expIdx : 0;
        ChkBuyCoachBoost.IsChecked = _cfg.MyLeague.BuyCoachBoost;
        ChkBuyConditionBoost.IsChecked = _cfg.MyLeague.BuyConditionBoost;
        string[] condLevels = { "普通+", "好+", "杰出" };
        int condIdx = Array.IndexOf(condLevels, _cfg.MyLeague.ConditionLevel);
        CmbConditionLevel.SelectedIndex = condIdx >= 0 ? condIdx : 0;
        int diffIdx = Array.IndexOf(MyLeagueDifficulties, _cfg.MyLeague.Difficulty);
        CmbDifficulty.SelectedIndex = diffIdx >= 0 ? diffIdx : 0;
        ChkAutoSwapMaxLevel.IsChecked = _cfg.MyLeague.AutoSwapMaxLevel;
        CmbAutoSwapEvery.SelectedIndex = AutoSwapEveryIndex(_cfg.MyLeague.AutoSwapEveryMatches);
        ChkOnlyKeyMatches.IsChecked = _cfg.MyLeague.OnlyKeyMatches;

        // 场次计数停止（0=无限；预设 1/3/5/10/20，其他值进自定义输入框）
        StopMyLeagueMatches.Value = _cfg.MyLeague.StopAfterMatches;
        StopMyLeagueKeyMatches.Value = _cfg.MyLeague.StopAfterKeyMatches;

        // 周活动（国际服）：赛事等级默认传奇（索引 6）；场次停止同款档位；全部完成后接力
        int weeklyLevelIdx = Array.IndexOf(MyLeagueDifficulties, _cfg.Weekly.EventLevel);
        CmbWeeklyLevel.SelectedIndex = weeklyLevelIdx >= 0 ? weeklyLevelIdx : 6;
        StopWeeklyMatches.Value = _cfg.Weekly.StopAfterMatches;
        RefreshWeeklyAfterItems();
        CmbWeeklyAfter.SelectedIndex = WeeklyAfterIndex(_cfg.Weekly.AfterCompleteModule);

        // AI天梯联赛（国际服）：达到组别停止（索引 0=不启用，1~10 对应 组别10~组别1）+ 场次停止
        int aiDiv = _cfg.AiLadder.StopAtDivision;
        CmbAiStopAtDivision.SelectedIndex = aiDiv is >= 1 and <= 10 ? 11 - aiDiv : 0;
        StopAiMatches.Value = _cfg.AiLadder.StopAfterMatches;
        TxtAiStopAtRating.Text = _cfg.AiLadder.StopAtRating > 0 ? _cfg.AiLadder.StopAtRating.ToString() : "0";

        // 种马球员培训（购买）：两类买入数量 + 培训开关 + 技能卡消耗数量
        LoadStudCountUi(CmbStudGkCount, TxtStudGkCount, _cfg.StudTraining.BuyGoalkeeperCount, StudBuyCountPresets);
        LoadStudCountUi(CmbStudOutfieldCount, TxtStudOutfieldCount, _cfg.StudTraining.BuyOutfieldCount, StudBuyCountPresets);
        ChkStudTrainGk.IsChecked = _cfg.StudTraining.TrainGoalkeepers;
        if (_cfg.StudTraining.SkillCardAll)
        {
            CmbStudSkillCount.SelectedIndex = 5;
            TxtStudSkillCount.Visibility = Visibility.Collapsed;
        }
        else
        {
            LoadStudCountUi(CmbStudSkillCount, TxtStudSkillCount, _cfg.StudTraining.SkillCardCount, StudSkillCountPresets);
        }

        // 日志设置
        ChkFileLog.IsChecked = _cfg.FileLogEnabled;
        TxtMaxLogFiles.Text = _cfg.MaxLogFiles.ToString();
        TxtLogRetentionDays.Text = _cfg.LogRetentionDays.ToString();
        string[] levelOptions = { "Info", "Warn", "Error", "Debug" };
        for (int i = 0; i < levelOptions.Length; i++)
            if (_cfg.FileLogLevel.Equals(levelOptions[i], StringComparison.OrdinalIgnoreCase)) { CmbFileLogLevel.SelectedIndex = i; break; }

        ChkShowRuntimeLog.IsChecked = _cfg.ShowRuntimeLog;

        // 通知 / 监控 / 影子模式
        TxtWebhookUrl.Text = _cfg.Notify.WebhookUrl;
        TxtNotifyName.Text = _cfg.Notify.InstanceName;
        ChkNotifyStop.IsChecked = _cfg.Notify.OnStop;
        ChkNotifyError.IsChecked = _cfg.Notify.OnError;
        ChkNotifyMatch.IsChecked = _cfg.Notify.OnMatchDone;
        ChkNotifyMaxed.IsChecked = _cfg.Notify.OnMaxLevel;
        ChkNotifyWarn.IsChecked = _cfg.Notify.OnWarnLog;
        ChkNotifySummary.IsChecked = _cfg.Notify.OnRunningSummary;
        TxtNotifyMerge.Text = _cfg.Notify.MergeMinutes.ToString();
        TxtNotifyDaily.Text = _cfg.Notify.DailySendLimit.ToString();
        TxtNotifySummaryMin.Text = _cfg.Notify.SummaryIntervalMinutes.ToString();
        ChkMonitor.IsChecked = _cfg.Monitor.Enabled;
        TxtMonitorPort.Text = _cfg.Monitor.Port.ToString();
        TxtMonitorToken.Text = _cfg.Monitor.Token;
        ChkDryRun.IsChecked = _cfg.DryRun;

        // 运行日志显示过滤档（仅 UI 显示，文件日志不受影响）
        _runtimeLogFilter = _cfg.RuntimeLogFilter is "Key" or "Warn" ? _cfg.RuntimeLogFilter : "All";
        CmbRuntimeLogFilter.SelectedIndex = _runtimeLogFilter switch { "Key" => 1, "Warn" => 2, _ => 0 };
        // 日志历史过滤档（与运行日志同款三档，持久化）
        PageLogViewer.LoadFilterFromConfig(_cfg.HistoryLogFilter);

        // 热键（记录式配置，加载时只同步开关，键位显示由 RefreshHotkeyUi 负责）
        ChkHotkeyEnabled.IsChecked = _cfg.Hotkey.Enabled;

        // 自动更新
        TxtCurrentVersion.Text = "v" + Updater.FormatVersion(Updater.CurrentVersion);
        TxtUpdateRepo.Text = Updater.DefaultRepository;
        TxtUpdateChannel.Text = Updater.DescribeChannel() + "，自动选路 + SHA256 完整性校验";
        ChkCheckOnStartup.IsChecked = _cfg.Update.CheckOnStartup;
        ChkIncludePrerelease.IsChecked = _cfg.Update.IncludePrerelease;
        ChkAutoDownloadInstall.IsChecked = _cfg.Update.AutoDownloadInstall;
        InitChangelogHistory();

        // 手柄接管（赋值会触发 Changed：加载期间必须屏蔽）
        ChkPadTakeover.IsChecked = _cfg.HidHide.HidePhysicalGamepad;
        }
        finally
        {
            _loadingConfig = prevLoading;
        }
    }

    private void SaveUiToConfig()
    {
        // 先快照：导航/切页也会调用本方法，配置没变就不写盘，
        // 避免每次点页签都抢跨进程锁并整份重写 config.json。
        string before = JsonSerializer.Serialize(_cfg);

        // 设置面板
        _cfg.AutoCloseWhenDone = ChkAutoClose.IsChecked == true;

        // 通知 / 监控 / 影子模式
        _cfg.Notify.WebhookUrl = TxtWebhookUrl.Text.Trim();
        _cfg.Notify.InstanceName = TxtNotifyName.Text.Trim();
        _cfg.Notify.OnStop = ChkNotifyStop.IsChecked == true;
        _cfg.Notify.OnError = ChkNotifyError.IsChecked == true;
        _cfg.Notify.OnMatchDone = ChkNotifyMatch.IsChecked == true;
        _cfg.Notify.OnMaxLevel = ChkNotifyMaxed.IsChecked == true;
        _cfg.Notify.OnWarnLog = ChkNotifyWarn.IsChecked == true;
        _cfg.Notify.OnRunningSummary = ChkNotifySummary.IsChecked == true;
        if (int.TryParse(TxtNotifyMerge.Text.Trim(), out int mergeMin) && mergeMin is >= 0 and <= 120)
            _cfg.Notify.MergeMinutes = mergeMin;
        else
        {
            AppendLog($"[设置] 通知合并间隔无效（需 0–120 分钟），已保留原值 {_cfg.Notify.MergeMinutes}。", LogLevel.Warn);
            TxtNotifyMerge.Text = _cfg.Notify.MergeMinutes.ToString(); // 回写生效值，避免输入框显示的值与实际配置不一致
        }
        if (int.TryParse(TxtNotifyDaily.Text.Trim(), out int dailyLimit) && dailyLimit is >= 0 and <= 9999)
            _cfg.Notify.DailySendLimit = dailyLimit;
        else
        {
            AppendLog($"[设置] 每日通知上限无效（需 0–9999），已保留原值 {_cfg.Notify.DailySendLimit}。", LogLevel.Warn);
            TxtNotifyDaily.Text = _cfg.Notify.DailySendLimit.ToString();
        }
        if (int.TryParse(TxtNotifySummaryMin.Text.Trim(), out int summaryMin) && summaryMin is >= 5 and <= 1440)
            _cfg.Notify.SummaryIntervalMinutes = summaryMin;
        else
        {
            AppendLog($"[设置] 运行摘要间隔无效（需 5–1440 分钟），已保留原值 {_cfg.Notify.SummaryIntervalMinutes}。", LogLevel.Warn);
            TxtNotifySummaryMin.Text = _cfg.Notify.SummaryIntervalMinutes.ToString();
        }
        bool monitorWasEnabled = _cfg.Monitor.Enabled;
        int monitorOldPort = _cfg.Monitor.Port;
        string monitorOldToken = _cfg.Monitor.Token;
        _cfg.Monitor.Enabled = ChkMonitor.IsChecked == true;
        if (int.TryParse(TxtMonitorPort.Text.Trim(), out int monPort) && monPort is > 0 and < 65536)
            _cfg.Monitor.Port = monPort;
        else
        {
            AppendLog($"[设置] 监控页端口无效（需 1–65535），已保留原值 {_cfg.Monitor.Port}。", LogLevel.Warn);
            TxtMonitorPort.Text = _cfg.Monitor.Port.ToString();
        }
        _cfg.Monitor.Token = TxtMonitorToken.Text.Trim();
        _cfg.DryRun = ChkDryRun.IsChecked == true;
        // 监控页开关、端口或 Token 变更：即时重建监听
        bool monitorChanged = _cfg.Monitor.Enabled != monitorWasEnabled ||
                              (_cfg.Monitor.Enabled && (_cfg.Monitor.Port != monitorOldPort || _cfg.Monitor.Token != monitorOldToken));
        if (monitorChanged)
        {
            try { _monitor?.Dispose(); } catch { }
            _monitor = null;
            if (_cfg.Monitor.Enabled) StartMonitorIfEnabled();
            else AppendLog("局域网监控页已关闭。", LogLevel.Info);
        }

        // 智能采样收集
        _cfg.Learning.CollectSuspicious = ChkCollectSuspicious.IsChecked == true;
        // 自学习：模式与轨迹名（轨迹名只保留安全字符，防路径穿越）
        _cfg.Learning.TeachingEnabled = ChkTeachingEnabled.IsChecked == true;
        string[] teachingModes = { "Off", "Record", "ReplaySequential", "ReplayRuleBook" };
        _cfg.Learning.TeachingMode = teachingModes[Math.Clamp(CmbTeachingMode.SelectedIndex, 0, 3)];
        var safeTrace = new string((TxtTeachingTrace.Text ?? "").Trim()
            .Where(ch => char.IsAsciiLetterOrDigit(ch) || ch is '_' or '-').ToArray());
        _cfg.Learning.TeachingTraceName = safeTrace.Length == 0 ? "demo" : safeTrace;
        if (CmbSuspiciousThrottle.SelectedIndex >= 0)
        {
            int[] suspendSec = { 10, 30, 60, 120, 300 };
            _cfg.Learning.ThrottleSeconds = suspendSec[CmbSuspiciousThrottle.SelectedIndex];
        }
        // 画面捕获方式（0=WGC 默认 / 1=DXGI 桌面复制）
        _cfg.CaptureMode = CmbCaptureMode.SelectedIndex == 1
            ? EfootballBot.Core.Config.CaptureMode.Dxgi
            : EfootballBot.Core.Config.CaptureMode.Wgc;
        _cfg.Appearance.MotionMode = CmbMotionMode.SelectedIndex switch
        {
            1 => MotionPreference.ForceOn,
            2 => MotionPreference.ForceOff,
            _ => MotionPreference.FollowSystem,
        };
        // 旧版二态字段随新三态同步，降级到旧版时仍读得到等效值。
#pragma warning disable CS0618 // 旧配置兼容镜像：有意写旧二态字段，供降级旧版读取
        _cfg.Appearance.PageTransition = _cfg.Appearance.AnimationsEnabled;
#pragma warning restore CS0618

        // 下拉项 → 离线引擎档位（0=Tiny 更快 / 1=Small 默认，精度优先）。
        // 只有用户真的改了档位，或当前仍是旧的 RapidV6/Windows 引擎时才归位到 SimdPaddle；
        // 旧配置里的 Sidecar/Unlimited 不因保存无关设置而被静默清掉。
        var selectedTier = CmbOcrEngine.SelectedIndex == 1 ? OcrModelTier.Small : OcrModelTier.Tiny;
        bool tierChanged = selectedTier != _cfg.OcrTier;
        if (tierChanged || _cfg.OcrEngine is OcrEngineKind.SimdPaddle
                or OcrEngineKind.RapidV6 or OcrEngineKind.Windows)
        {
            _cfg.OcrEngine = OcrEngineKind.SimdPaddle;
            _cfg.OcrTier = selectedTier;
        }
        string endpoint = TxtUnlimitedOcrEndpoint.Text.Trim();
        if (endpoint.Length > 0) _cfg.UnlimitedOcr.Endpoint = endpoint;

        // 全权接管（下次开始挂机生效；停止挂机自动恢复真实手柄）
        _cfg.HidHide.HidePhysicalGamepad = ChkPadTakeover.IsChecked == true;

        if (CmbOcrInterval.SelectedIndex >= 0)
        {
            int[] ocrMs = { 500, 900, 1500, 2500, 5000 };
            _cfg.Timing.OcrIntervalMs = ocrMs[CmbOcrInterval.SelectedIndex];
        }
        // OCR 性能档：0=默认（0 = 用 Sdcb 默认 960）/ 1=提速（检测长边 640）
        _cfg.OcrPerf.DetLimitSideLength = CmbOcrPerf.SelectedIndex == 1 ? 640 : 0;
        // Rust 视觉 sidecar 开关（下次开始挂机生效；失败由引擎自动回退 WGC）
        _cfg.VisionSidecar.Enabled = ChkVisionSidecar.IsChecked == true;
        if (CmbPreviewInterval.SelectedIndex >= 0)
        {
            // 预览间隔只影响 Worker 推帧与捕获节奏（经 reloadConfig 热更新），
            // 不再顺带改 GUI 看门狗定时器——那个定时器只做「4 秒没帧重发」巡检。
            int[] pvMs = { 50, 100, 200, 500, 1000 };
            _cfg.PreviewIntervalMs = pvMs[CmbPreviewInterval.SelectedIndex];
        }

        // 挂机节奏兜底（导航离开/点开始时）：成功随末尾统一保存，失败保留旧值
        ApplyIdleTap(persist: false);

        // 防检测保护（★重要设定）
        _cfg.BackgroundParking.Enabled = ChkBackgroundParking.IsChecked == true;
        _cfg.VirtualDisplayPark.Enabled = ChkVirtualDisplay.IsChecked == true;
        _cfg.Timing.HumanPacingEnabled = ChkHumanPacing.IsChecked == true;
        _cfg.Schedule.Enabled = ChkScheduleEnabled.IsChecked == true;
        ApplySchedule(persist: false);
        _cfg.PostMatchActivity.AutoAdvanceWeeklyTasks = ChkPmAutoAdvance.IsChecked == true;
        // 挂机时静音游戏（各模块页共用一份；复选框改动时已即时保存，这里兜住"改完直接关窗"）
        if (ChkMuteMyLeague.IsChecked is bool mutePref) _cfg.Audio.MuteGame = mutePref;

        // 我的联赛道具
        _cfg.MyLeague.BuyExpBoost = ChkBuyExpBoost.IsChecked == true;
        if (CmbExpBoostLevel.SelectedIndex >= 0)
            _cfg.MyLeague.ExpBoostLevel = new[] { "2x", "3x", "4x" }[CmbExpBoostLevel.SelectedIndex];
        _cfg.MyLeague.BuyCoachBoost = ChkBuyCoachBoost.IsChecked == true;
        _cfg.MyLeague.BuyConditionBoost = ChkBuyConditionBoost.IsChecked == true;
        if (CmbConditionLevel.SelectedIndex >= 0)
            _cfg.MyLeague.ConditionLevel = new[] { "普通+", "好+", "杰出" }[CmbConditionLevel.SelectedIndex];
        if (CmbDifficulty.SelectedIndex >= 0)
            _cfg.MyLeague.Difficulty = MyLeagueDifficulties[CmbDifficulty.SelectedIndex];
        _cfg.MyLeague.AutoSwapMaxLevel = ChkAutoSwapMaxLevel.IsChecked == true;
        _cfg.MyLeague.AutoSwapEveryMatches = AutoSwapEveryValue(CmbAutoSwapEvery.SelectedIndex);
        _cfg.MyLeague.OnlyKeyMatches = ChkOnlyKeyMatches.IsChecked == true;
        _cfg.MyLeague.StopAfterMatches = StopMyLeagueMatches.Value;
        _cfg.MyLeague.StopAfterKeyMatches = StopMyLeagueKeyMatches.Value;

        // 周活动（国际服）
        if (CmbWeeklyLevel.SelectedIndex >= 0)
            _cfg.Weekly.EventLevel = MyLeagueDifficulties[CmbWeeklyLevel.SelectedIndex];
        _cfg.Weekly.StopAfterMatches = StopWeeklyMatches.Value;
        // 按选中项的 Tag（模块 id）保存，不按索引：下拉项由注册表动态生成，索引会变；
        // 非法 id（如下线模块残留）回落为空串 = 不跳转，引擎侧 HandoffTo 同样会拒绝。
        string afterId = CmbWeeklyAfter.SelectedItem is ComboBoxItem { Tag: string tag } ? tag : "";
        _cfg.Weekly.AfterCompleteModule = afterId.Length == 0 || BotModuleCatalog.IsHandoffTarget(afterId)
            ? afterId : "";

        // AI天梯联赛（国际服）：索引 1~10 对应 组别10~组别1（10 最低、1 最高）
        _cfg.AiLadder.StopAtDivision = CmbAiStopAtDivision.SelectedIndex is >= 1 and <= 10
            ? 11 - CmbAiStopAtDivision.SelectedIndex
            : 0;
        _cfg.AiLadder.StopAfterMatches = StopAiMatches.Value;
        // 用户直接填数字：0=无限；非法输入（负/非数字）按 0 处理，避免误停
        _cfg.AiLadder.StopAtRating = int.TryParse(TxtAiStopAtRating.Text.Trim(), out int stopRating) && stopRating > 0
            ? stopRating : 0;

        // 种马球员培训（购买）：两类数量分开保存，默认非门将 1、门将 0
        _cfg.StudTraining.BuyGoalkeeperCount =
            SaveStudCountUi(CmbStudGkCount, TxtStudGkCount, StudBuyCountPresets);
        _cfg.StudTraining.BuyOutfieldCount =
            SaveStudCountUi(CmbStudOutfieldCount, TxtStudOutfieldCount, StudBuyCountPresets);
        _cfg.StudTraining.TrainGoalkeepers = ChkStudTrainGk.IsChecked == true;
        _cfg.StudTraining.SkillCardAll = CmbStudSkillCount.SelectedIndex == 5;
        _cfg.StudTraining.SkillCardCount = _cfg.StudTraining.SkillCardAll
            ? 0
            : SaveStudCountUi(CmbStudSkillCount, TxtStudSkillCount, StudSkillCountPresets);

        // 文件日志配置：只有真变了才重新初始化。SaveUiToConfig 在每次点开始时都会执行，
        // 无条件 Initialize 会新建会话文件，把"应用启动/主界面就绪"留在上一个文件里
        // （用户回传的"日志只有一行"半数由此而来，v1.1.19 修复）
        bool newFileLogEnabled = ChkFileLog.IsChecked == true;
        int newMaxLogFiles;
        if (int.TryParse(TxtMaxLogFiles.Text.Trim(), out int mf) && mf >= 1 && mf <= 50)
            newMaxLogFiles = mf;
        else
        {
            AppendLog($"[设置] 日志保留数量无效（需 1–50），已保留原值 {_cfg.MaxLogFiles}。", LogLevel.Warn);
            TxtMaxLogFiles.Text = _cfg.MaxLogFiles.ToString(); // 回写生效值，避免输入框显示的值与实际配置不一致
            newMaxLogFiles = _cfg.MaxLogFiles;
        }
        int newRetention;
        if (int.TryParse(TxtLogRetentionDays.Text.Trim(), out int rd) && rd >= 1 && rd <= 365)
            newRetention = rd;
        else
        {
            AppendLog($"[设置] 日志保留天数无效（需 1–365），已保留原值 {_cfg.LogRetentionDays}。", LogLevel.Warn);
            TxtLogRetentionDays.Text = _cfg.LogRetentionDays.ToString(); // 回写生效值，避免输入框显示的值与实际配置不一致
            newRetention = _cfg.LogRetentionDays;
        }
        string newFileLogLevel = CmbFileLogLevel.SelectedItem is ComboBoxItem li ? (string)li.Content : _cfg.FileLogLevel;
        bool logCfgChanged = newFileLogEnabled != _cfg.FileLogEnabled
            || newMaxLogFiles != _cfg.MaxLogFiles
            || newRetention != _cfg.LogRetentionDays
            || newFileLogLevel != _cfg.FileLogLevel;
        _cfg.FileLogEnabled = newFileLogEnabled;
        _cfg.MaxLogFiles = newMaxLogFiles;
        _cfg.LogRetentionDays = newRetention;
        _cfg.FileLogLevel = newFileLogLevel;

        _cfg.ShowRuntimeLog = ChkShowRuntimeLog.IsChecked == true;
        // 实时生效：如果当前在游戏模块，同步更新 LogCard 可见性（兼顾右栏页签）
        ApplyLogCardVisibility();

        // 热键：键位由记录弹窗直接写配置并保存，这里只同步启用开关
        _cfg.Hotkey.Enabled = ChkHotkeyEnabled.IsChecked == true;

        // 文件日志配置变更 → 重新初始化（仅当上面检测到真变更）
        if (logCfgChanged)
            FileLogger.Instance.Initialize(_cfg.FileLogEnabled, _cfg.FileLogLevel, _cfg.MaxLogFiles, _cfg.LogRetentionDays);

        // 自动更新（仓库地址已硬编码，不持久化）
        _cfg.Update.CheckOnStartup = ChkCheckOnStartup.IsChecked == true;
        _cfg.Update.IncludePrerelease = ChkIncludePrerelease.IsChecked == true;
        _cfg.Update.AutoDownloadInstall = ChkAutoDownloadInstall.IsChecked == true;

        // 导航/切页也会调用本方法：配置没变就不写盘。
        if (!string.Equals(before, JsonSerializer.Serialize(_cfg), StringComparison.Ordinal))
            PersistConfigSafe("保存UI配置");
        if (_workerHost?.ScenarioRunning == true)
            _ = _workerHost.SendReloadConfigAsync();
    }

    private void ChkCollectSuspicious_Changed(object sender, RoutedEventArgs e)
    {
        if (_loadingConfig || _cfg is null || ChkCollectSuspicious is null) return;
        _cfg.Learning.CollectSuspicious = ChkCollectSuspicious.IsChecked == true;
        PersistConfigSafe("保存自动采样开关");
        if (_workerHost?.ScenarioRunning == true)
            _ = _workerHost.SendReloadConfigAsync();
    }

    private void CmbSuspiciousThrottle_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loadingConfig || _cfg is null || CmbSuspiciousThrottle is null) return;
        if (CmbSuspiciousThrottle.SelectedIndex >= 0)
        {
            int[] suspendSec = { 10, 30, 60, 120, 300 };
            _cfg.Learning.ThrottleSeconds = suspendSec[Math.Clamp(CmbSuspiciousThrottle.SelectedIndex, 0, suspendSec.Length - 1)];
        }
        PersistConfigSafe("保存采样节流");
        if (_workerHost?.ScenarioRunning == true)
            _ = _workerHost.SendReloadConfigAsync();
    }

    // ---------------- 挂机节奏 ----------------

    private bool _loadingConfig;

    /// <summary>毫秒转秒文本并去掉多余尾零：1000→"1"，500→"0.5"。</summary>
    private static string FormatIdleSeconds(int ms) =>
        (ms / 1000.0).ToString("0.##", System.Globalization.CultureInfo.InvariantCulture);

    private void IdleTap_TextChanged(object sender, TextChangedEventArgs e)
    {
        // InitializeComponent 按 XAML 顺序建控件，TxtIdleError 在两个输入框之后；
        // 框架给 Text 赋默认值触发本事件时它可能尚未创建。加载赋值阶段由 _loadingConfig 屏蔽。
        if (TxtIdleError is null || _loadingConfig || _cfg is null) return;
        ApplyIdleTap(persist: true);
    }

    /// <summary>
    /// 校验并应用挂机节奏。成功：写入配置、清除红框/错误；失败：红框+错误提示、保留旧值。
    /// persist=true（TextChanged）时立即保存；false（SaveUiToConfig）时交给调用方统一保存。
    /// </summary>
    private bool ApplyIdleTap(bool persist)
    {
        if (TimingConfig.TryParseSeconds(TxtIdleMin.Text, TxtIdleMax.Text,
                out int minMs, out int maxMs, out string error))
        {
            _cfg.Timing.IdleTapMinMs = minMs;
            _cfg.Timing.IdleTapMaxMs = maxMs;
            TxtIdleError.Visibility = Visibility.Collapsed;
            TxtIdleMin.ClearValue(Control.BorderBrushProperty);
            TxtIdleMax.ClearValue(Control.BorderBrushProperty);
            if (persist)
            {
                PersistConfigSafe("保存挂机节奏");
                if (_workerHost?.ScenarioRunning == true)
                    _ = _workerHost.SendReloadConfigAsync();
            }
            return true;
        }

        TxtIdleError.Text = error;
        TxtIdleError.Visibility = Visibility.Visible;
        TxtIdleMin.BorderBrush = (System.Windows.Media.Brush)FindResource("Danger");
        TxtIdleMax.BorderBrush = (System.Windows.Media.Brush)FindResource("Danger");
        return false;
    }

    // ---------------- 防检测保护（★重要设定） ----------------

    /// <summary>作息调度字段变更（TextChanged）：校验并立即保存，失败保留旧值并红框提示。</summary>
    private void ScheduleField_TextChanged(object sender, TextChangedEventArgs e)
    {
        // InitializeComponent 按 XAML 顺序建控件，错误提示框在输入框之后，加载期可能尚未创建
        if (TxtScheduleError is null || _loadingConfig || _cfg is null) return;
        ApplySchedule(persist: true);
    }

    private void ChkScheduleEnabled_Changed(object sender, RoutedEventArgs e)
    {
        if (_loadingConfig || _cfg is null) return;
        _cfg.Schedule.Enabled = ChkScheduleEnabled.IsChecked == true;
        PersistConfigSafe("保存作息调度开关");
        if (_workerHost?.ScenarioRunning == true)
            _ = _workerHost.SendReloadConfigAsync();
        RefreshStatusBar();
        RefreshHomeStats();
    }

    /// <summary>
    /// 校验并应用作息调度字段：时段 HH:mm（支持跨午夜）、每日上限 0~24 小时（0=不限）、
    /// 启停漂移 0~120 分钟。成功写入配置；失败红框+错误提示、保留旧值。
    /// </summary>
    private bool ApplySchedule(bool persist)
    {
        var ci = System.Globalization.CultureInfo.InvariantCulture;
        // 拆开解析再合并：&& 短路会让编译器无法确定 out 变量已赋值。
        // 时段兼容 9:30 / 09:30 / 9:05 等写法，保存时统一归一化为 HH:mm。
        string[] timeFormats = { @"hh\:mm", @"h\:mm", @"h\:m" };
        bool okStart = TimeSpan.TryParseExact(TxtScheduleStart.Text.Trim(), timeFormats, null, out var start);
        bool okEnd = TimeSpan.TryParseExact(TxtScheduleEnd.Text.Trim(), timeFormats, null, out var end);
        bool okCap = double.TryParse(TxtScheduleCap.Text.Trim(), System.Globalization.NumberStyles.Float, ci, out double cap)
                     && cap is >= 0 and <= 24;
        bool okDrift = int.TryParse(TxtScheduleDrift.Text.Trim(), out int drift) && drift is >= 0 and <= 120;
        bool ok = okStart && okEnd && okCap && okDrift;

        if (!ok)
        {
            TxtScheduleError.Text = "格式无效：时段需为 HH:mm（如 09:30 / 22:00），上限 0~24 小时，漂移 0~120 分钟";
            TxtScheduleError.Visibility = Visibility.Visible;
            return false;
        }

        TxtScheduleError.Visibility = Visibility.Collapsed;
        _cfg.Schedule.StartTime = start.ToString(@"hh\:mm");
        _cfg.Schedule.EndTime = end.ToString(@"hh\:mm");
        _cfg.Schedule.DailyCapHours = cap;
        _cfg.Schedule.DriftMinutes = drift;
        if (persist)
        {
            PersistConfigSafe("保存作息调度设置");
            if (_workerHost?.ScenarioRunning == true)
                _ = _workerHost.SendReloadConfigAsync();
            RefreshStatusBar();
            RefreshHomeStats();
        }
        return true;
    }

    /// <summary>通知「测试发送」：先落当前 UI 配置再发一条 Test（绕过分类开关与每日配额）。</summary>
    private async void BtnNotifyTest_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        BtnNotifyTest.IsEnabled = false;
        TxtNotifyTestResult.Text = "发送中…";
        string name = string.IsNullOrWhiteSpace(_cfg.Notify.InstanceName) ? "eFootballBot" : _cfg.Notify.InstanceName.Trim();
        bool ok = await EfootballBot.Core.System.Notifier.SendAsync(_cfg, "测试通知",
            $"{name} 的通知通道正常——收到本条即代表手机端配置成功。", EfootballBot.Core.System.NotifyKind.Test);
        TxtNotifyTestResult.Text = ok ? "✓ 发送成功，手机上应已收到" : "✗ 未发送（URL 为空，或网络/服务失败）";
        BtnNotifyTest.IsEnabled = true;
    }

    // ---------------- 设置页一级分类切换 ----------------

    /// <summary>五个分类模块（仿游戏内活动入口）切换二级页可见性。</summary>
    private void SettingsTab_Checked(object sender, RoutedEventArgs e)
    {
        // InitializeComponent 按 XAML 顺序建控件：首个 RadioButton 的 Checked 触发时其余元素可能尚未创建
        if (SetTabImportant is null || SetTabDisplay is null || SetTabInput is null
            || SetTabDaily is null || SetTabDev is null) return;

        SetTabImportant.Visibility = RbSetImportant.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        SetTabDisplay.Visibility = RbSetDisplay.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        SetTabInput.Visibility = RbSetInput.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        SetTabDaily.Visibility = RbSetDaily.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        SetTabDev.Visibility = RbSetDev.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;

        // 开发者页签与 _devMode 必须同步（W8）：否则搜一次开发者、再点左栏分类切走，
        // 下次进设置页 ApplySettingsTabs 仍按旧 _devMode 把开发者内容收回去。
        // 点 RbSetDev 时这里同时把搜索框、左栏高亮、三级页签条一次落到开发者态。
        _devMode = RbSetDev.IsChecked == true;
        SyncDevModeState();

        // 切到「手柄与输入」时重算代理投放状态（用户可能刚在资源管理器里删/加了文件）
        if (RbSetInput.IsChecked == true) RefreshPadBackendState();
    }

    /// <summary>
    /// 开发者模式的可见状态同步：搜索框显隐、左栏高亮、三级页签条与 _devMode 一次落定。
    /// 与 NavigateTo 里 _devMode=true 的那次落点一致（搜索框收起、左栏亮「开发者」、
    /// 三级页签条收起）；非开发者态则全部恢复。调用方：SettingsTab_Checked 与
    /// GoToSettingsHit——搜索跳转不走 NavigateTo，不在这里同步就会留下半套状态。
    /// 左栏高亮与页签条只在设置页内同步，切页时 NavigateTo 会按路由重算。
    /// </summary>
    private void SyncDevModeState()
    {
        if (SettingsSearchHost is not null)
            SettingsSearchHost.Visibility = _devMode ? Visibility.Collapsed : Visibility.Visible;
        if (_currentNav != NavMode.Settings) return;
        if (BtnSettings is not null) BtnSettings.Tag = _devMode ? null : "Active";
        if (BtnDevTools is not null) BtnDevTools.Tag = _devMode ? "Active" : null;
        if (SubMenuSettings is not null) SubMenuSettings.Visibility = _devMode ? Visibility.Collapsed : Visibility.Visible;
        if (SubMenuHost is not null) SubMenuHost.Visibility = _devMode ? Visibility.Collapsed : Visibility.Visible;
    }

    // ---------------- 手柄后端（v6.5：进程内代理 / ViGEmBus） ----------------

    /// <summary>填充后端下拉并刷新投放状态。</summary>
    private void LoadPadBackendUi()
    {
        if (CmbPadBackend is null) return;
        CmbPadBackend.Items.Clear();
        foreach (var kind in PadBackendInfo.UiOrder)
            CmbPadBackend.Items.Add(PadBackendInfo.DisplayName(kind));
        CmbPadBackend.SelectedIndex = PadBackendInfo.UiIndexOf(_cfg.Pad.Backend);
        // 启动期不做同步多盘扫描；切换到设置页时按需调用 RefreshPadBackendState()
    }

    private void CmbPadBackend_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loadingConfig || _cfg is null || CmbPadBackend is null) return;
        _cfg.Pad.Backend = PadBackendInfo.FromUiIndex(CmbPadBackend.SelectedIndex);
        PersistConfigSafe("保存手柄后端设置");
        AppendLog($"[设置] 手柄后端已切换为：{PadBackendInfo.DisplayName(_cfg.Pad.Backend)}", LogLevel.Info);
        RefreshPadBackendState();
    }

    private void BtnProxyRefresh_Click(object sender, RoutedEventArgs e) => RefreshPadBackendState();

    /// <summary>自动投放：按当前解析到的游戏目录写入代理。</summary>
    private void BtnProxyInstall_Click(object sender, RoutedEventArgs e)
    {
        var targets = ResolvePadTargets();
        if (targets.Count == 0)
        {
            TxtPadBackendState.Text = "未定位到游戏目录：先启动一次游戏（或打开一次设置工具）后重试，或点「手动选择目录…」。";
            return;
        }
        var report = new System.Text.StringBuilder();
        foreach (var (dir, exeName, targetId) in targets)
            DeployProxyTo(dir, exeName, targetId, report);
        RefreshPadBackendState();
        TxtPadBackendState.Text = report.ToString().TrimEnd() + Environment.NewLine + TxtPadBackendState.Text;
    }

    /// <summary>弹窗一键投放代理：自动定位游戏目录写入，并复检是否就绪后弹出对应提醒。</summary>
    private void DeployProxyWithFeedback()
    {
        var targets = ResolvePadTargets();
        if (targets.Count == 0)
        {
            var dlg = new Microsoft.Win32.OpenFolderDialog
            {
                Title = "选择游戏的 Binaries\\Win64 目录（里面有 eFootball.exe）",
                Multiselect = false,
            };
            if (dlg.ShowDialog(this) != true) return;
            string dir = dlg.FolderName;
            string exePath = Path.Combine(dir, "eFootball.exe");
            if (!File.Exists(exePath))
            {
                EfootballBot.Views.AppDialog.Warn(this, "目录不正确",
                    "所选目录里未找到 eFootball.exe，请重新选择游戏的 Binaries\\Win64 目录。");
                return;
            }
            _manualProxyDirs.Add(dir);
            targets = new List<(string Dir, string ExeName, int TargetId)> { (dir, "eFootball.exe", 1) };
        }

        var report = new System.Text.StringBuilder();
        foreach (var (dir, exeName, targetId) in targets)
            DeployProxyTo(dir, exeName, targetId, report);
        RefreshPadBackendState();

        string result = report.ToString().TrimEnd();
        TxtPadBackendState.Text = result + Environment.NewLine + TxtPadBackendState.Text;
        string resultSingleLine = result.Replace("\r\n", " ").Replace("\n", " ");

        // 投放成功不能只看 1_3 是否存在：1_4、ini 缺失或目录里是旧代理时，
        // 游戏仍可能接管失败，却提示“已解决”。
        static bool HasDeployedProxy(string dir)
        {
            string d13 = Path.Combine(dir, PadProxyAssets.Dll13);
            string d14 = Path.Combine(dir, PadProxyAssets.Dll14);
            string ini = Path.Combine(dir, PadProxyAssets.IniName);
            if (!File.Exists(d13) || !PadProxyAssets.IsOwnProxyDll(d13) || !File.Exists(ini))
                return false;
            // 构建里没有 1_4 源文件时跳过该检查；有源文件则必须一起投放成功。
            return !PadProxyAssets.HasSource(PadProxyAssets.Dll14)
                || (File.Exists(d14) && PadProxyAssets.IsOwnProxyDll(d14));
        }
        bool allPresent = targets.All(t => HasDeployedProxy(t.Dir));
        bool noErrorText = !result.Contains("失败", StringComparison.Ordinal)
            && !result.Contains("错误", StringComparison.Ordinal)
            && !result.Contains("无法", StringComparison.Ordinal)
            && !result.Contains("缺失", StringComparison.Ordinal);

        if (allPresent && noErrorText)
        {
            AppendLog($"[手柄代理] 投放并检测通过：{resultSingleLine}", LogLevel.Success);
            EfootballBot.Views.AppDialog.Info(this, "代理文件已就绪",
                $"已检测到游戏目录中的代理文件：\n{result}\n\n请完全退出 eFootball 后重新启动，进入主菜单再开始挂机。仍无法接管时，在 Steam 库右键 eFootball → 属性 → 控制器 → 禁用 Steam 输入，然后重启游戏。");
        }
        else
        {
            AppendLog($"[手柄代理] 投放后检测未通过：{resultSingleLine}", LogLevel.Warn);
            EfootballBot.Views.AppDialog.Warn(this, "投放未完全生效",
                $"检测未通过，可能原因：游戏正在运行占用了旧文件，或目录无写入权限。\n\n{result}\n\n请先完全退出游戏，再重新尝试「投放代理」。");
        }
    }

    /// <summary>手动选目录投放（自动定位失败/多副本时的逃生门）。</summary>
    private void BtnProxyPick_Click(object sender, RoutedEventArgs e)
    {
        var dlg = new Microsoft.Win32.OpenFolderDialog
        {
            Title = "选择游戏的 Binaries\\Win64 目录（里面有 eFootball.exe）",
            Multiselect = false,
        };
        if (dlg.ShowDialog(this) != true) return;

        string dir = dlg.FolderName;
        var exes = new[] { "eFootball.exe" }
            .Select(n => Path.Combine(dir, n))
            .Where(File.Exists)
            .ToList();
        if (exes.Count == 0)
        {
            TxtPadBackendState.Text = "该目录里没有 eFootball.exe，换个目录（要选 Binaries\\Win64 本身）。";
            return;
        }

        var report = new System.Text.StringBuilder();
        _manualProxyDirs.Add(dir);
        foreach (var exe in exes)
        {
            string name = Path.GetFileName(exe);
            // 目标位固定 1（PAD_TARGET_GLOBAL）：本仓库只认 eFootball.exe 一个进程
            DeployProxyTo(dir, name, 1, report);
        }
        RefreshPadBackendState();
        TxtPadBackendState.Text = report.ToString().TrimEnd() + Environment.NewLine + TxtPadBackendState.Text;
    }

    private readonly HashSet<string> _manualProxyDirs = new(StringComparer.OrdinalIgnoreCase);

    /// <summary>把程序目录的代理 DLL + ini 写到指定目录。</summary>
    private void DeployProxyTo(string dir, string exeName, int targetId, System.Text.StringBuilder report)
    {
        // 源 = exe 同级 dll（本地调试 / 手动换 DLL）或 exe 内嵌副本（只分发 exe 的机器，见 PadProxyAssets）。
        string? src = PadProxyAssets.ResolveSource(PadProxyAssets.Dll13);
        if (src is null)
        {
            report.AppendLine("代理 DLL 缺失：本次构建既没有 exe 同级 xinput1_3.dll，也没有内嵌副本"
                              + "（先在 tools\\xinput-proxy 跑 build.bat，再重新构建主程序）。");
            return;
        }
        try
        {
            Directory.CreateDirectory(dir);
            string dst = Path.Combine(dir, "xinput1_3.dll");
            string bak13 = dst + ".bak";
            if (File.Exists(dst) && !PadProxyAssets.IsOwnProxyDll(dst))
                File.Copy(dst, bak13, overwrite: true);
            try
            {
                File.Copy(src, dst, overwrite: true);
            }
            catch (IOException)
            {
                // 游戏正在运行 → DLL 被映射，直接覆盖会失败；改名让位再写（保留已有 .bak 原件，绝不把自身备份成 .bak）。
                if (File.Exists(dst))
                {
                    string moveTo = File.Exists(bak13) || PadProxyAssets.IsOwnProxyDll(dst)
                        ? $"{dst}.old.{Environment.TickCount64}"
                        : bak13;
                    File.Move(dst, moveTo, overwrite: true);
                }
                File.Copy(src, dst, overwrite: true);
            }

            // 记录投放时间：BotEngine 用它判断“游戏是不是在投放前就启动了”。
            // File.Copy 会保留源文件的写入时间（构建时间），必须改成当前时间才有意义。
            try { File.SetLastWriteTimeUtc(dst, DateTime.UtcNow); } catch { }

            // 同时投放 1_4：SDL2 / 中间件是动态 LoadLibrary("XInput1_4.dll")，
            // 只有 1_3 只能覆盖游戏自身的静态导入。
            string? src14 = PadProxyAssets.ResolveSource(PadProxyAssets.Dll14);
            if (src14 is not null)
            {
                string dst14 = Path.Combine(dir, "xinput1_4.dll");
                string bak14 = dst14 + ".bak";
                if (File.Exists(dst14) && !PadProxyAssets.IsOwnProxyDll(dst14))
                    File.Copy(dst14, bak14, overwrite: true);
                try { File.Copy(src14, dst14, overwrite: true); }
                catch (IOException)
                {
                    if (File.Exists(dst14))
                    {
                        string moveTo = File.Exists(bak14) || PadProxyAssets.IsOwnProxyDll(dst14)
                            ? $"{dst14}.old.{Environment.TickCount64}"
                            : bak14;
                        File.Move(dst14, moveTo, overwrite: true);
                    }
                    File.Copy(src14, dst14, overwrite: true);
                }
                try { File.SetLastWriteTimeUtc(dst14, DateTime.UtcNow); } catch { }
            }

            string ini = string.Join(Environment.NewLine, new[]
            {
                "[proxy]",
                "TargetProcess=" + exeName,
                "TargetId=" + targetId.ToString(),
                // 注意：这里是普通字符串（非逐字），\\ 会写成单个反斜杠；
                // 写成 @"...Local\\EfootballBot..." 会让 ini 里出现两个反斜杠，
                // 代理与 Worker 的映射名对不上 → 永远读不到状态（2026-11-11 实机踩到）。
                // 名字取自 AppIdentity，与 C 侧 PAD_SHM_NAME 一致；代理已不再信任 ini 里的
                // 自定义名（旧 ini 可能写着上游的名字，跟着它走会连到别人的映射上）。
                "SharedName=" + EfootballBot.Core.System.AppIdentity.PadSharedMemory,
                "Enable=1",
                "Log=1",
                "CounterHook=1",
                "HeartbeatTimeoutMs=1500",
                "",
            });
            File.WriteAllText(Path.Combine(dir, "xinput_proxy.ini"), ini, new System.Text.UTF8Encoding(false));
            report.AppendLine("已投放：" + dir + "（" + exeName + "，TargetId=" + targetId + "）");
        }
        catch (UnauthorizedAccessException)
        {
            report.AppendLine("投放失败（无写入权限）：" + dir + " —— 本程序需以管理员身份运行（Program Files 下的游戏必须提权写）。");
        }
        catch (Exception ex)
        {
            report.AppendLine("投放失败：" + dir + " → " + ex.Message);
        }
    }

    /// <summary>撤回：删掉代理文件与日志/旧备份（仅还原非本程序代理的原始 .bak）。</summary>
    private void BtnProxyRemove_Click(object sender, RoutedEventArgs e)
    {
        var report = new System.Text.StringBuilder();
        var dirs = new HashSet<string>(ResolvePadTargets().Select(t => t.Dir), StringComparer.OrdinalIgnoreCase);
        foreach (var d in _manualProxyDirs) dirs.Add(d);

        foreach (var dir in dirs)
        {
            if (!Directory.Exists(dir)) continue;
            // 1_4 也要撤：投放时一起写的，只删 1_3 会留下一个"半个代理"的目录
            foreach (var name in new[] { PadProxyAssets.Dll13, PadProxyAssets.Dll14, PadProxyAssets.IniName, "xinput_proxy.log" })
            {
                string path = Path.Combine(dir, name);
                try
                {
                    if (File.Exists(path)) { File.Delete(path); report.AppendLine("已删除：" + path); }
                    string bak = path + ".bak";
                    if (File.Exists(bak))
                    {
                        if ((name == PadProxyAssets.Dll13 || name == PadProxyAssets.Dll14) && PadProxyAssets.IsOwnProxyDll(bak))
                        {
                            File.Delete(bak);
                            report.AppendLine("已清理误备份的旧代理：" + bak);
                        }
                        else
                        {
                            File.Move(bak, path, overwrite: true);
                            report.AppendLine("已还原：" + path);
                        }
                    }
                }
                catch (Exception ex)
                {
                    report.AppendLine("删除失败：" + path + " → " + ex.Message);
                }
            }
            foreach (var pattern in new[] { $"{PadProxyAssets.Dll13}.old.*", $"{PadProxyAssets.Dll14}.old.*" })
            {
                try
                {
                    foreach (var oldFile in Directory.GetFiles(dir, pattern))
                    {
                        try { File.Delete(oldFile); report.AppendLine("已清理热替换残留：" + oldFile); }
                        catch { }
                    }
                }
                catch { }
            }
        }
        RefreshPadBackendState();
        TxtPadBackendState.Text = (report.Length == 0 ? "没有可撤回的文件。" : report.ToString().TrimEnd())
                                  + Environment.NewLine + TxtPadBackendState.Text;
    }

    /// <summary>刷新状态行：当前后端 + 投放情况 + 程序目录源文件。</summary>
    private void RefreshPadBackendState()
    {
        if (TxtPadBackendState is null) return;
        var sb = new System.Text.StringBuilder();
        sb.AppendLine("当前后端：" + PadBackendInfo.DisplayName(_cfg.Pad.Backend) + "（切换后下次开始挂机生效）");

        bool besideDll = File.Exists(Path.Combine(Core.System.AppPaths.ExeDir, PadProxyAssets.Dll13));
        bool embeddedDll = PadProxyAssets.IsEmbedded(PadProxyAssets.Dll13);
        sb.AppendLine(besideDll
            ? "程序目录代理：已就绪（exe 同级 dll）"
            : embeddedDll
                ? "程序目录代理：内嵌在 exe 里（首次投放自动解压，无需随包带 dll）"
                : "程序目录代理：缺失（本机构建时 tools\\xinput-proxy 未产出，需先构建代理再构建主程序）");

        // 游戏在跑：代理 DLL 已被映射，替换/首次投放都要重启游戏才生效
        bool gameRunning = false;
        try
        {
            gameRunning = System.Diagnostics.Process.GetProcessesByName("eFootball").Length > 0;
        }
        catch { }
        if (gameRunning)
            sb.AppendLine("游戏正在运行：投放/替换代理后需要重启游戏才会加载新的 xinput1_3.dll");

        AppendTarget("游戏", ResolveGameBinDir(_cfg.GamePaths.IntlSettingsTool));

        TxtPadBackendState.Text = sb.ToString().TrimEnd();

        void AppendTarget(string label, (string? Dir, string? ExeName) target)
        {
            if (string.IsNullOrEmpty(target.Dir))
            {
                sb.AppendLine(label + "：未定位到游戏目录");
                return;
            }
            bool installed = File.Exists(Path.Combine(target.Dir, "xinput1_3.dll"));
            sb.AppendLine(label + "：" + (installed ? "已投放" : "未投放") + " — " + target.Dir);
        }
    }

    /// <summary>Binaries\\Win64 目录（Steam 库打分 + 设置工具记忆）。</summary>
    private static (string? Dir, string? ExeName) ResolveGameBinDir(string? settingsToolPath)
    {
        string? hint = string.IsNullOrWhiteSpace(settingsToolPath) ? null : Path.GetDirectoryName(settingsToolPath);
        string? exe = GameSettingsLocator.LocateGameExe(hint);
        if (string.IsNullOrEmpty(exe)) return (null, null);
        return (Path.GetDirectoryName(exe), Path.GetFileName(exe));
    }

    /// <summary>需要投放的目标集合（能定位到才算）。</summary>
    private List<(string Dir, string ExeName, int TargetId)> ResolvePadTargets()
    {
        var list = new List<(string Dir, string ExeName, int TargetId)>();
        var game = ResolveGameBinDir(_cfg.GamePaths.IntlSettingsTool);
        if (game.Dir is not null && game.ExeName is not null) list.Add((game.Dir, game.ExeName, 1));
        return list;
    }
    // ---------------- 智能素材与路径采样 ----------------

    /// <summary>打开采样目录 data\samples\（不存在则先创建）。</summary>
    private void BtnOpenSamples_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            string dir = Path.Combine(Core.System.AppPaths.DataDir, "samples");
            Directory.CreateDirectory(dir);
            _ = OpenPathAsync(dir);
        }
        catch (Exception ex)
        {
            AppendLog($"打开采样目录失败：{ex.Message}", LogLevel.Warn);
        }
    }

    // ================= 一键诊断（原 DiagReport.bat 内置版） =================

    /// <summary>诊断报告输出根目录：data\DiagReport\（数据全部收在程序目录内）。</summary>
    private static string DiagRoot => Path.Combine(Core.System.AppPaths.DataDir, "DiagReport");

    private bool _diagBusy;

    private async void BtnDiagReport_Click(object sender, RoutedEventArgs e)
    {
        if (_diagBusy) return;
        _diagBusy = true;
        BtnDiagReport.IsEnabled = false;
        TxtDiagStatus.Text = "正在收集系统信息…（约 1~2 分钟，请勿关闭程序）";
        var progress = new Progress<string>(s => TxtDiagStatus.Text = s);
        try
        {
            string note = TxtDiagNote.Text;
            string result = await Task.Run(() => Core.System.DiagReporter.CollectAsync(
                s => ((IProgress<string>)progress).Report(s), userNote: note));
            TxtDiagStatus.Text = $"完成：{result}";
            AppendLog($"诊断报告已生成：{result}", LogLevel.Info);
            OpenDiagResult(result);
        }
        catch (Exception ex)
        {
            TxtDiagStatus.Text = $"生成失败：{ex.Message}";
            AppendLogError($"[诊断] 生成诊断报告失败：{ex.Message}", ex);
        }
        finally
        {
            _diagBusy = false;
            BtnDiagReport.IsEnabled = true;
        }
    }

    private void BtnOpenDiagFolder_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            Directory.CreateDirectory(DiagRoot);
            _ = OpenPathAsync(DiagRoot);
        }
        catch (Exception ex)
        {
            AppendLog($"打开诊断目录失败：{ex.Message}", LogLevel.Warn);
        }
    }

    /// <summary>在资源管理器中定位生成的 zip（打包失败返回目录时直接打开该目录）。
    /// 实现走工具层 ShellTool：界面层不再直接起进程（见 AGENTS.md / arch-guard）。</summary>
    private void OpenDiagResult(string result)
        => _ = OpenPathAsync(result, reveal: File.Exists(result));

    /// <summary>跳到项目的 Issue 新建页：仓库地址取自 Updater.DefaultRepository，
    /// 换仓库只改那一处常量，这里跟着走。</summary>
    private void BtnOpenIssue_Click(object sender, RoutedEventArgs e)
        => _ = OpenUrlAsync($"https://github.com/{Updater.DefaultRepository}/issues/new");

    // ================= 自动更新事件 =================

    private UpdateInfo? _pendingUpdate;
    // 下载/应用更新进行中：防止「立即更新」被重复点击（横幅与更新面板两个入口）
    // 在下载完成前再次触发，导致同一版本被下载两次。
    private bool _updateInProgress;

    private async void BtnCheckUpdate_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        BtnCheckUpdate.IsEnabled = false;
        TxtUpdateStatus.Text = "正在检查…";
        ChangelogBox.Visibility = Visibility.Collapsed;
        try
        {
            var result = await Task.Run(() => Updater.CheckAsync(includePrerelease: _cfg.Update.IncludePrerelease, force: true));
            TxtUpdateStatus.Text = result.Message;
            AppendLog($"检查更新：{result.Message}", result.IsError ? LogLevel.Warn : LogLevel.Info);
            BtnApplyUpdate.IsEnabled = result.IsAvailable;
            _pendingUpdate = result.Info;
            if (result.IsAvailable && result.Info is not null)
            {
                ShowUpdateBanner(result.Info);
                ShowChangelog(result.Info.Body);
            }
            else
            {
                HideUpdateBanner();
            }
        }
        catch (Exception ex)
        {
            TxtUpdateStatus.Text = $"检查失败：{ex.Message}";
        }
        finally
        {
            BtnCheckUpdate.IsEnabled = true;
        }
    }

    private void ShowChangelog(string? body)
    {
        if (string.IsNullOrWhiteSpace(body)) return;
        TxtChangelog.Text = body.Trim();
        ChangelogBox.Visibility = Visibility.Visible;
    }

    // ================= 更新日志（内置全部历史版本） =================

    /// <summary>初始化期间屏蔽下拉框 SelectionChanged，避免填充过程中反复刷新文本。</summary>
    private bool _loadingChangelogHistory;

    /// <summary>
    /// 用程序集内嵌的 CHANGELOG.md 填充「更新日志」模块：下拉框列出全部历史版本，
    /// 默认选中当前运行版本（没有对应段落时选最新一条）。
    /// </summary>
    private void InitChangelogHistory()
    {
        var entries = ChangelogDoc.Entries;
        _loadingChangelogHistory = true;
        try
        {
            CmbChangelogVersion.Items.Clear();
            if (entries.Count == 0)
            {
                CmbChangelogVersion.IsEnabled = false;
                TxtChangelogHistory.Text = "当前构建未内置更新日志。";
                return;
            }
            CmbChangelogVersion.IsEnabled = true;

            // 当前版本可能写成三段（## v5.1）也可能四段（## v5.0.8.1），统一交给 FindCurrent 匹配
            string? currentVersion = ChangelogDoc.FindCurrent()?.Version;
            int selected = 0;
            for (int i = 0; i < entries.Count; i++)
            {
                bool isCurrent = currentVersion is not null &&
                    string.Equals(entries[i].Version, currentVersion, StringComparison.OrdinalIgnoreCase);
                if (isCurrent) selected = i;
                CmbChangelogVersion.Items.Add(new ComboBoxItem
                {
                    Content = isCurrent ? $"v{entries[i].Version}（当前版本）" : $"v{entries[i].Version}",
                });
            }
            CmbChangelogVersion.SelectedIndex = selected;
        }
        finally
        {
            _loadingChangelogHistory = false;
        }
        ShowChangelogHistory(CmbChangelogVersion.SelectedIndex);
    }

    private void CmbChangelogVersion_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loadingChangelogHistory) return;
        ShowChangelogHistory(CmbChangelogVersion.SelectedIndex);
    }

    private void ShowChangelogHistory(int index)
    {
        var entries = ChangelogDoc.Entries;
        if (index < 0 || index >= entries.Count)
        {
            TxtChangelogHistory.Text = "";
            return;
        }
        var entry = entries[index];
        TxtChangelogHistory.Text = string.IsNullOrWhiteSpace(entry.Body)
            ? $"v{entry.Version}\n\n（该版本未填写更新说明）"
            : $"v{entry.Version}\n\n{entry.Body}";
        TxtChangelogHistory.ScrollToHome();
    }

    private bool _v2UpgradeNoticeShown;
    private static string V2ReleasePage => $"https://github.com/{Updater.DefaultRepository}/releases/latest";
    private const string FinalVersionQqInvite =
        "https://qun.qq.com/universal-share/share?ac=1&authKey=hH64yvUJJdViFALh6QJf17CMnEHYk%2B5JlzUCSL30NeorAbpj1tslTkXCR1gxLz5x&busi_data=eyJncm91cENvZGUiOiI3MDIyOTU1NjAiLCJ0b2tlbiI6Im56dHY1UUZReGFCeCtFUk40U3FubXByamUxeDZscTA2UzErS3VyRzI0NzgzK29LMTBIc1hHcm15RU0rb3RocEIiLCJ1aW4iOiIyMDYwMzM5OTA1In0%3D&data=-pKftzACSAyyl0oZDAwVGP8ThZ0rajGAZmEho89X94XtBlfAqKdGSrwQR5NIzEXwA4EW43P9B_46lAmP7g4QpA&svctype=4&tempid=h5_group_info";

    private void QueueV2UpgradeNotice()
    {
        if (_v2UpgradeNoticeShown) return;
        Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle, new Action(() =>
        {
            if (_v2UpgradeNoticeShown || !IsLoaded || IsWindowClosing) return;
            _v2UpgradeNoticeShown = true;
            EfootballBot.Views.AppDialog.InfoWithLinks(this, "V1 最终版提醒",
                "这是 eFootball Bot V1（C 版）的最后一个版本，请尽快升级到 V2。点「确定」可关闭提醒并继续使用；打开下载页不会自动安装或替换 C 版。",
                ("下载 V2 正式版", () => { _ = OpenV2DownloadAsync(); }),
                ("加入 QQ 群：eFootball2026PC国际服", () => { _ = OpenFinalVersionQqGroupAsync(); }));
        }));
    }

    private async void BtnGetV2_Click(object sender, RoutedEventArgs e)
        => await OpenV2DownloadAsync();

    private async Task OpenFinalVersionQqGroupAsync()
    {
        var result = await OpenUrlAsync(FinalVersionQqInvite);
        if (!result.Ok)
            EfootballBot.Views.AppDialog.Warn(this, "未能打开 QQ 群邀请",
                "可在 QQ 中搜索群号 702295560，加入「eFootball2026PC国际服」。");
    }

    private async Task OpenV2DownloadAsync()
    {
        var result = await OpenUrlAsync(V2ReleasePage);
        if (!result.Ok)
            EfootballBot.Views.AppDialog.Warn(this, "未能打开 V2 下载页",
                $"请在浏览器中手动打开：\n{V2ReleasePage}");
    }

    private void TxtUpdateRepo_MouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        _ = OpenUrlAsync($"https://github.com/{Updater.DefaultRepository}");
    }

    private void BtnBannerUpdate_Click(object sender, RoutedEventArgs e)
    {
        // 下载中忽略重复点击（横幅入口）
        if (_updateInProgress) return;
        // 先跳转到更新面板，再执行更新
        NavigateTo(NavMode.Update);
        BtnApplyUpdate_Click(sender, e);
    }

    // O4：更新进度条平滑（复用同一个 DoubleAnimation，回调只改 To，不排队）。
    private DoubleAnimation? _pbUpdateAnim;
    private double _pbUpdateAnimTarget;
    private DateTime _pbUpdateLastReportAt = DateTime.MinValue;
    private bool _pbUpdateAnimating;

    /// <summary>
    /// O4：进度条平滑。180ms CubicEase EaseInOut（DurationNormal）。
    /// 只在 |Δ| &gt; Maximum 的 2% 或距上次回调 ≥200ms 时播；高频小步进直接跟上。
    /// 播着时新回调到达只改动画目标（To），不新建 Storyboard、不排队。
    /// 门控关时直接赋值。播完把 Value 落到最新目标值。
    /// </summary>
    private void SetUpdateProgressSmooth(long bytes, long total)
    {
        double max = Math.Max(1, total > 0 ? total : PbUpdate.Maximum);
        if (total > 0) PbUpdate.Maximum = total;
        double target = Math.Clamp(bytes, 0, max);
        if (!_cfg.Appearance.AnimationsEnabled)
        {
            if (_pbUpdateAnimating)
            {
                PbUpdate.BeginAnimation(ProgressBar.ValueProperty, null);
                _pbUpdateAnimating = false;
            }
            PbUpdate.Value = target;
            return;
        }
        _pbUpdateAnimTarget = target;
        var now = DateTime.Now;
        double delta = Math.Abs(target - PbUpdate.Value);
        bool bigJump = delta > max * 0.02;
        bool quietGap = (now - _pbUpdateLastReportAt).TotalMilliseconds >= 200;
        _pbUpdateLastReportAt = now;
        if (_pbUpdateAnimating)
        {
            // 已在播：只改目标，不新建动画/不排队
            if (_pbUpdateAnim is not null) _pbUpdateAnim.To = target;
            return;
        }
        if (!bigJump && !quietGap)
        {
            PbUpdate.Value = target; // 高频小步进：直接跟上，不起动画
            return;
        }
        if (_pbUpdateAnim is null)
        {
            _pbUpdateAnim = new DoubleAnimation
            {
                Duration = MotionGate.NormalDuration,
                EasingFunction = MotionGate.EaseOut(),
            };
            _pbUpdateAnim.Completed += (_, _) =>
            {
                _pbUpdateAnimating = false;
                PbUpdate.BeginAnimation(ProgressBar.ValueProperty, null);
                PbUpdate.Value = _pbUpdateAnimTarget;
            };
        }
        _pbUpdateAnim.From = null; // 从当前显示值起
        _pbUpdateAnim.To = target;
        _pbUpdateAnimating = true;
        PbUpdate.BeginAnimation(ProgressBar.ValueProperty, _pbUpdateAnim);
    }

    private async void BtnApplyUpdate_Click(object sender, RoutedEventArgs e)
    {
        // 守卫：正在下载/应用时再次点击（横幅或面板任一入口）直接忽略，
        // 否则会重复调用 UpdateApplier.ApplyAsync 把同一版本下载两次。
        if (_updateInProgress) return;
        if (_pendingUpdate is null) return;
        _updateInProgress = true;
        BtnCheckUpdate.IsEnabled = false;
        BtnApplyUpdate.IsEnabled = false;
        BtnBannerUpdate.IsEnabled = false;
        HideUpdateBanner(); // 下载期间隐藏横幅，避免出现「还在提示更新」的误导
        PbUpdate.Visibility = Visibility.Visible;
        // 先按整包大小定好量程：连接/等首字节阶段进度条也是「有刻度」的，
        // 而不是停在默认的 100 空槽上看着像坏了。差量补丁会按补丁实际大小重置。
        PbUpdate.Maximum = Math.Max(1, _pendingUpdate.TotalBytes);
        PbUpdate.BeginAnimation(ProgressBar.ValueProperty, null);
        _pbUpdateAnimating = false;
        PbUpdate.Value = 0;
        TxtUpdateStatus.Text = $"下载 v{_pendingUpdate.Version}…";

        var progress = new Progress<(long Bytes, long Total)>(p =>
        {
            SetUpdateProgressSmooth(p.Bytes, p.Total);
            // 差量流程会先下补丁再本地应用：下满后到进程重启之间还有一段校验/打补丁，
            // 不能一直显示“下载中 100%”。
            TxtUpdateStatus.Text = p.Total > 0 && p.Bytes >= p.Total
                ? "下载完成，正在校验并应用更新…"
                : p.Total > 0
                    ? $"下载中 {p.Bytes / 1048576.0:F1} MB / {p.Total / 1048576.0:F1} MB"
                    : $"下载中 {p.Bytes / 1024} KB";
        });

        try
        {
            // 记录下载来源域名（Gitee/GitHub）与体积——国内下载慢/失败时反馈包里可据此定位
            try
            {
                string host = new Uri(_pendingUpdate.DownloadUrls[0]).Host;
                AppendLog($"开始下载 v{_pendingUpdate.Version}（来源 {host}，约 {_pendingUpdate.TotalBytes / 1024 / 1024} MB）", LogLevel.Info);
            }
            catch { }
            var result = await Task.Run(() => UpdateApplier.ApplyAsync(_pendingUpdate, progress));
            TxtUpdateStatus.Text = result.Message;
            AppendLog($"应用更新：{result.Message}", result.IsError ? LogLevel.Error : LogLevel.Success);
            if (result.Applied)
            {
                AppendLog("新版本已启动，本窗口即将退出（旧版本已自动备份，可回退）。", LogLevel.Success);
                if (_workerHost is { ScenarioRunning: true })
                {
                    AppendLog("正在优雅停止当前挂机任务以保存会话记录…", LogLevel.Info);
                    try { Core.Input.PadPanicGate.Panic(); } catch { }
                    try { await Task.WhenAny(_workerHost.StopAsync(), Task.Delay(3000)); } catch { }
                }
                // 给用户 2 秒看到状态，然后优雅退出（存配置→停 Worker→释放单实例锁），
                // 已启动的新实例等锁接管
                await Task.Delay(2000);
                Application.Current.Shutdown();
            }
        }
        catch (Exception ex)
        {
            TxtUpdateStatus.Text = $"更新失败：{ex.Message}";
        }
        finally
        {
            _updateInProgress = false;
            PbUpdate.Visibility = Visibility.Collapsed;
            BtnCheckUpdate.IsEnabled = true;
            BtnApplyUpdate.IsEnabled = _pendingUpdate is not null;
            // 更新失败时 _pendingUpdate 仍在，恢复横幅让用户能重试；
            // 成功时进程马上退出，这里恢复与否都无影响。
            BtnBannerUpdate.IsEnabled = _pendingUpdate is not null;
            if (_pendingUpdate is not null) ShowUpdateBanner(_pendingUpdate);
        }
    }

    /// <summary>启动时自动检查（异步，不阻塞）。</summary>
    public async Task AutoCheckUpdateOnStartupAsync()
    {
        if (!_cfg.Update.CheckOnStartup) return;
        try
        {
            var result = await Task.Run(() => Updater.CheckAsync(includePrerelease: _cfg.Update.IncludePrerelease));
            if (result.IsAvailable && result.Info is not null)
            {
                Dispatcher.Invoke(() =>
                {
                    if (_updateInProgress || IsWindowClosing) return;
                    _pendingUpdate = result.Info;
                    TxtUpdateStatus.Text = $"发现新版本 v{result.Info.Version}";
                    BtnApplyUpdate.IsEnabled = true;
                    ShowChangelog(result.Info.Body);
                    ShowUpdateBanner(result.Info);
                    AppendLog($"自动更新：发现 v{result.Info.Version}。", LogLevel.Info);

                    // 如果勾选了「自动下载安装」，直接开始下载替换
                    if (_cfg.Update.AutoDownloadInstall)
                    {
                        AppendLog("已开启自动下载安装，正在下载…", LogLevel.Info);
                        BtnApplyUpdate_Click(this, new RoutedEventArgs());
                    }
                });
            }
        }
        catch { /* 启动时自动检查失败不打扰用户 */ }
    }

    /// <summary>显示顶部更新提醒横幅。</summary>
    private void ShowUpdateBanner(UpdateInfo info)
    {
        TxtUpdateBannerTitle.Text = $"发现新版本 v{info.Version}";
        TxtUpdateBannerDesc.Text = $"当前 v{Updater.FormatVersion(Updater.CurrentVersion)} → v{info.Version}，点击右侧立即更新";
        UpdateBanner.Visibility = Visibility.Visible;
    }

    /// <summary>隐藏更新横幅。</summary>
    private void HideUpdateBanner()
    {
        UpdateBanner.Visibility = Visibility.Collapsed;
    }

    // ================= 手柄接管 =================

    private void ChkPadTakeover_Changed(object sender, RoutedEventArgs e)
    {
        if (_loadingConfig || _cfg is null || ChkPadTakeover is null) return;
        _cfg.HidHide.HidePhysicalGamepad = ChkPadTakeover.IsChecked == true;
        PersistConfigSafe("保存手柄接管设置");
        AppendLog($"[设置] 物理手柄接管：{(_cfg.HidHide.HidePhysicalGamepad ? "已开启" : "已关闭")}", LogLevel.Info);
    }
}


