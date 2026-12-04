using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;
using EfootballBot.Core;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.Config;
using EfootballBot.Core.Input;
using EfootballBot.Core.Logging;
using EfootballBot.Core.UI;
using EfootballBot.Core.Vision;
using EfootballBot.Views;

// ===========================================================================
// 设置搜索与「仅看已修改」（MainWindow.SettingsSearch.cs）：
//   · 关键字搜索（空格分隔多词全命中）→ 列出命中卡片 → 点击切到对应二级页签、滚动并高亮闪烁。
//   · 「仅看已修改」对比当前 _cfg 与 new AppConfig() 默认值，列出已改动项并提供单项「恢复默认」。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private sealed record SettingsHit(string Title, string Section, string Tag, FrameworkElement Card);
    private sealed record ModifiedSetting(string Label, string Current, string Default, Action Reset);

    private void TxtSettingsSearch_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (!IsLoaded || SettingsSearchResults is null) return;
        StartSettingsSearchDebounce();
    }

    private void ChkSettingsModifiedOnly_Changed(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || SettingsSearchResults is null) return;
        StartSettingsSearchDebounce();
    }

    // 设置搜索防抖：每键只重启 150ms 计时器，停稳后才全量 CollectText 刷新；
    // 与 LogViewerPage 的搜索防抖同款写法。
    private System.Windows.Threading.DispatcherTimer? _settingsSearchDebounce;

    private void StartSettingsSearchDebounce()
    {
        _settingsSearchDebounce ??= new System.Windows.Threading.DispatcherTimer
        {
            Interval = TimeSpan.FromMilliseconds(150),
        };
        _settingsSearchDebounce.Stop();
        _settingsSearchDebounce.Tick -= OnSettingsSearchDebounceTick;
        _settingsSearchDebounce.Tick += OnSettingsSearchDebounceTick;
        _settingsSearchDebounce.Start();
    }

    private void OnSettingsSearchDebounceTick(object? sender, EventArgs e)
    {
        _settingsSearchDebounce?.Stop();
        if (!IsLoaded || SettingsSearchResults is null) return;
        RefreshSettingsSearchPanel();
    }

    private void RefreshSettingsSearchPanel()
    {
        string q = TxtSettingsSearch.Text.Trim();
        TxtSettingsSearchHint.Visibility = TxtSettingsSearch.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        bool modOnly = ChkSettingsModifiedOnly?.IsChecked == true;
        SettingsSearchResults.Children.Clear();

        if (modOnly)
        {
            // 搜索刷新只读 _cfg，不触发保存：每键一次 SaveUiToConfig() 会做两次全量 JSON 序列化；
            // 尚未落盘的文本框改动在下次导航/开始保存后才会进入本列表。
            var diffs = GetModifiedSettings().ToList();
            SettingsSearchResults.Visibility = Visibility.Visible;
            if (diffs.Count == 0)
            {
                SettingsSearchResults.Children.Add(new TextBlock
                {
                    Text = "常用设置中无改动（本功能仅覆盖 75 项设置，不含主题外观等）。",
                    FontSize = Typography.Size12,
                    Foreground = (System.Windows.Media.Brush)FindResource("TextMuted"),
                });
                return;
            }
            foreach (var d in diffs)
            {
                var item = d;
                var row = new DockPanel { Margin = new Thickness(0, 0, 0, 4) };
                var resetBtn = new Button
                {
                    Content = "恢复默认",
                    Style = (Style)FindResource("LinkBtn"),
                    Margin = new Thickness(12, 0, 0, 0),
                };
                DockPanel.SetDock(resetBtn, Dock.Right);
                resetBtn.Click += (_, _) =>
                {
                    bool monitorWasEnabled = _cfg.Monitor.Enabled;
                    int monitorOldPort = _cfg.Monitor.Port;
                    string monitorOldToken = _cfg.Monitor.Token;

                    item.Reset();
                    LoadConfigToUi();
                    PersistConfigSafe("恢复默认");
                    ApplyLogCardVisibility();

                    bool monitorChanged = _cfg.Monitor.Enabled != monitorWasEnabled ||
                                          (_cfg.Monitor.Enabled && (_cfg.Monitor.Port != monitorOldPort || _cfg.Monitor.Token != monitorOldToken));
                    if (monitorChanged)
                    {
                        try { _monitor?.Dispose(); } catch { }
                        _monitor = null;
                        if (_cfg.Monitor.Enabled) StartMonitorIfEnabled();
                        else AppendLog("局域网监控页已关闭。", LogLevel.Info);
                    }
                    _ = _workerHost?.SendReloadConfigAsync();

                    RefreshSettingsSearchPanel();
                    AppendLog($"[设置] 已将「{item.Label}」恢复为默认值（{item.Default}）。", LogLevel.Info);
                };
                row.Children.Add(resetBtn);
                row.Children.Add(new TextBlock
                {
                    Text = $"{item.Label}：{item.Current}（默认：{item.Default}）",
                    FontSize = Typography.Size12,
                    VerticalAlignment = VerticalAlignment.Center,
                    Foreground = (System.Windows.Media.Brush)FindResource("TextSecondary"),
                });
                SettingsSearchResults.Children.Add(row);
            }
            return;
        }

        if (q.Length == 0) { SettingsSearchResults.Visibility = Visibility.Collapsed; return; }

        var terms = q.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        var hits = FindSettingsHits(terms).Take(8).ToList();
        SettingsSearchResults.Visibility = Visibility.Visible;
        if (hits.Count == 0)
        {
            SettingsSearchResults.Children.Add(new TextBlock
            {
                Text = "没有匹配的设置项，换个关键字试试（如：热键、OCR、节奏）",
                FontSize = Typography.Size12,
                Foreground = (System.Windows.Media.Brush)FindResource("TextMuted"),
                Margin = new Thickness(2, 0, 0, 0),
            });
            return;
        }
        foreach (var h in hits)
        {
            var hit = h;
            var btn = new Button
            {
                Content = $"{hit.Title}　·　{hit.Section}",
                Style = (Style)FindResource("LinkBtn"),
                HorizontalAlignment = HorizontalAlignment.Left,
                Margin = new Thickness(0, 0, 0, 2),
            };
            btn.Click += (_, _) => GoToSettingsHit(hit);
            SettingsSearchResults.Children.Add(btn);
        }
    }

    // 「仅看已修改」覆盖项总数 = 75（空态文案里的 N 与此同步；增减项时一起改）。
    // 未覆盖：主题外观（Theme/World/Backdrop/GlassTint，LoadConfigToUi 不回填，重置后界面不会刷新）、
    // 无界面控件的高级字段（作息整日休息概率、采样上限、sidecar 细节等）、日志查看器过滤。
    private IEnumerable<ModifiedSetting> GetModifiedSettings()
    {
        var def = new AppConfig();
        static string OnOff(bool b) => b ? "开启" : "关闭";
        static string MotionModeName(MotionPreference m) => m switch
        {
            MotionPreference.ForceOn => "强制开启",
            MotionPreference.ForceOff => "强制关闭",
            _ => "跟随系统",
        };
        static string Ms(int v) => $"{v}毫秒";
        static string Minutes(int v) => $"{v}分钟";
        static string StopMatches(int v) => v == 0 ? "无限跑" : $"{v}场";
        static string SetOrEmpty(string s) => string.IsNullOrEmpty(s) ? "（空）" : s;
        // Webhook URL / 监控 Token 可能含密钥：列表与恢复日志里只写「已设置」，不印原文。
        static string SetOrUnset(string s) => string.IsNullOrEmpty(s) ? "（未设置）" : "已设置";
        static string DailyCapDisplay(double v) => v == 0 ? "不限" : v.ToString("0.#", System.Globalization.CultureInfo.InvariantCulture) + "小时";
        static string HotkeySpecDisplay(HotkeyConfig h)
        {
            string s = h.DisplayString();
            if (h.ResumeVirtualKey != 0) s += "；恢复：" + h.ResumeDisplayString();
            return s;
        }
        static string AfterModuleDisplay(string id)
            => string.IsNullOrEmpty(id) ? "停止" : (BotModuleCatalog.Find(id)?.DisplayName ?? id);
        static string TeachingModeName(string m) => m switch
        {
            "Record" => "录制",
            "ReplaySequential" => "按序复现",
            "ReplayRuleBook" => "规则复现",
            _ => "关闭",
        };
        static string LogFilterName(string f) => f switch
        {
            "Key" => "仅关键",
            "Warn" => "仅报错与提醒",
            _ => "全部",
        };
        static string OcrPerfName(int v) => v > 0 ? "提速（检测长边 640）" : "默认";
        static string SkillCardDisplay(StudTrainingConfig s) => s.SkillCardAll ? "全部" : $"{s.SkillCardCount}张";
        if (_cfg.BackgroundParking.Enabled != def.BackgroundParking.Enabled)
            yield return new("后台停靠", OnOff(_cfg.BackgroundParking.Enabled), OnOff(def.BackgroundParking.Enabled), () => _cfg.BackgroundParking.Enabled = def.BackgroundParking.Enabled);
        if (_cfg.Timing.HumanPacingEnabled != def.Timing.HumanPacingEnabled)
            yield return new("拟人节奏", OnOff(_cfg.Timing.HumanPacingEnabled), OnOff(def.Timing.HumanPacingEnabled), () => _cfg.Timing.HumanPacingEnabled = def.Timing.HumanPacingEnabled);
        if (_cfg.VirtualDisplayPark.Enabled != def.VirtualDisplayPark.Enabled)
            yield return new("虚拟显示器后台", OnOff(_cfg.VirtualDisplayPark.Enabled), OnOff(def.VirtualDisplayPark.Enabled), () => _cfg.VirtualDisplayPark.Enabled = def.VirtualDisplayPark.Enabled);
        if (_cfg.Schedule.Enabled != def.Schedule.Enabled)
            yield return new("作息调度", OnOff(_cfg.Schedule.Enabled), OnOff(def.Schedule.Enabled), () => _cfg.Schedule.Enabled = def.Schedule.Enabled);
        if (_cfg.CaptureMode != def.CaptureMode)
            yield return new("画面捕获方式", _cfg.CaptureMode.ToString(), def.CaptureMode.ToString(), () => _cfg.CaptureMode = def.CaptureMode);
        if (_cfg.VisionSidecar.Enabled != def.VisionSidecar.Enabled)
            yield return new("Rust 侧车捕获", OnOff(_cfg.VisionSidecar.Enabled), OnOff(def.VisionSidecar.Enabled), () => _cfg.VisionSidecar.Enabled = def.VisionSidecar.Enabled);
        if (_cfg.OcrEngine != def.OcrEngine)
            yield return new("OCR 识别引擎", _cfg.OcrEngine.ToString(), def.OcrEngine.ToString(), () => _cfg.OcrEngine = def.OcrEngine);
        if (_cfg.OcrTier != def.OcrTier)
            yield return new("OCR 识别档", _cfg.OcrTier == OcrModelTier.Small ? "small" : "tiny",
                def.OcrTier == OcrModelTier.Small ? "small" : "tiny", () => _cfg.OcrTier = def.OcrTier);
        if (_cfg.Appearance.MotionMode != def.Appearance.MotionMode)
            yield return new("页面切换动效", MotionModeName(_cfg.Appearance.MotionMode), MotionModeName(def.Appearance.MotionMode), () => _cfg.Appearance.MotionMode = def.Appearance.MotionMode);
        if (_cfg.Hotkey.Enabled != def.Hotkey.Enabled)
            yield return new("全局热键", OnOff(_cfg.Hotkey.Enabled), OnOff(def.Hotkey.Enabled), () => _cfg.Hotkey.Enabled = def.Hotkey.Enabled);
        if (_cfg.ShowRuntimeLog != def.ShowRuntimeLog)
            yield return new("右侧运行日志", OnOff(_cfg.ShowRuntimeLog), OnOff(def.ShowRuntimeLog), () => _cfg.ShowRuntimeLog = def.ShowRuntimeLog);
        if (_cfg.AutoCloseWhenDone != def.AutoCloseWhenDone)
            yield return new("完成后自动关机/退出", OnOff(_cfg.AutoCloseWhenDone), OnOff(def.AutoCloseWhenDone), () => _cfg.AutoCloseWhenDone = def.AutoCloseWhenDone);

        // —— 挂机节奏与画面（原先只覆盖了拟人节奏开关，数值项全漏）——
        if (_cfg.Timing.OcrIntervalMs != def.Timing.OcrIntervalMs)
            yield return new("OCR 识别频率", Ms(_cfg.Timing.OcrIntervalMs), Ms(def.Timing.OcrIntervalMs), () => _cfg.Timing.OcrIntervalMs = def.Timing.OcrIntervalMs);
        if (_cfg.Timing.IdleTapMinMs != def.Timing.IdleTapMinMs)
            yield return new("挂机点按最短间隔", FormatIdleSeconds(_cfg.Timing.IdleTapMinMs) + "秒", FormatIdleSeconds(def.Timing.IdleTapMinMs) + "秒", () => _cfg.Timing.IdleTapMinMs = def.Timing.IdleTapMinMs);
        if (_cfg.Timing.IdleTapMaxMs != def.Timing.IdleTapMaxMs)
            yield return new("挂机点按最长间隔", FormatIdleSeconds(_cfg.Timing.IdleTapMaxMs) + "秒", FormatIdleSeconds(def.Timing.IdleTapMaxMs) + "秒", () => _cfg.Timing.IdleTapMaxMs = def.Timing.IdleTapMaxMs);
        if (_cfg.PreviewIntervalMs != def.PreviewIntervalMs)
            yield return new("预览刷新间隔", Ms(_cfg.PreviewIntervalMs), Ms(def.PreviewIntervalMs), () => _cfg.PreviewIntervalMs = def.PreviewIntervalMs);
        if (_cfg.OcrPerf.DetLimitSideLength != def.OcrPerf.DetLimitSideLength)
            yield return new("OCR 性能档", OcrPerfName(_cfg.OcrPerf.DetLimitSideLength), OcrPerfName(def.OcrPerf.DetLimitSideLength), () => _cfg.OcrPerf.DetLimitSideLength = def.OcrPerf.DetLimitSideLength);
        if (_cfg.UnlimitedOcr.Endpoint != def.UnlimitedOcr.Endpoint)
            yield return new("Unlimited-OCR 服务地址", SetOrEmpty(_cfg.UnlimitedOcr.Endpoint), SetOrEmpty(def.UnlimitedOcr.Endpoint), () => _cfg.UnlimitedOcr.Endpoint = def.UnlimitedOcr.Endpoint);
        // —— 手柄与输入 ——
        if (_cfg.Pad.Backend != def.Pad.Backend)
            yield return new("虚拟手柄后端", PadBackendInfo.DisplayName(_cfg.Pad.Backend), PadBackendInfo.DisplayName(def.Pad.Backend), () => _cfg.Pad.Backend = def.Pad.Backend);
        if (_cfg.HidHide.HidePhysicalGamepad != def.HidHide.HidePhysicalGamepad)
            yield return new("挂机禁用真实手柄", OnOff(_cfg.HidHide.HidePhysicalGamepad), OnOff(def.HidHide.HidePhysicalGamepad), () => _cfg.HidHide.HidePhysicalGamepad = def.HidHide.HidePhysicalGamepad);
        if (_cfg.Hotkey.VirtualKey != def.Hotkey.VirtualKey
            || _cfg.Hotkey.Modifiers != def.Hotkey.Modifiers
            || _cfg.Hotkey.IsMouse != def.Hotkey.IsMouse
            || _cfg.Hotkey.ResumeVirtualKey != def.Hotkey.ResumeVirtualKey
            || _cfg.Hotkey.ResumeModifiers != def.Hotkey.ResumeModifiers
            || _cfg.Hotkey.ResumeIsMouse != def.Hotkey.ResumeIsMouse)
            yield return new("全局热键按键", HotkeySpecDisplay(_cfg.Hotkey), HotkeySpecDisplay(def.Hotkey),
                () =>
                {
                    _cfg.Hotkey.VirtualKey = def.Hotkey.VirtualKey;
                    _cfg.Hotkey.Modifiers = def.Hotkey.Modifiers;
                    _cfg.Hotkey.IsMouse = def.Hotkey.IsMouse;
                    _cfg.Hotkey.ResumeVirtualKey = def.Hotkey.ResumeVirtualKey;
                    _cfg.Hotkey.ResumeModifiers = def.Hotkey.ResumeModifiers;
                    _cfg.Hotkey.ResumeIsMouse = def.Hotkey.ResumeIsMouse;
                    // LoadConfigToUi 只同步热键开关，键位显示由 RefreshHotkeyUi 负责。
                    RefreshHotkeyUi();
                });
        // —— 游戏模块页：我的联赛 ——
        if (_cfg.MyLeague.BuyExpBoost != def.MyLeague.BuyExpBoost)
            yield return new("购买经验值加成", OnOff(_cfg.MyLeague.BuyExpBoost), OnOff(def.MyLeague.BuyExpBoost), () => _cfg.MyLeague.BuyExpBoost = def.MyLeague.BuyExpBoost);
        if (_cfg.MyLeague.ExpBoostLevel != def.MyLeague.ExpBoostLevel)
            yield return new("经验值加成档位", _cfg.MyLeague.ExpBoostLevel, def.MyLeague.ExpBoostLevel, () => _cfg.MyLeague.ExpBoostLevel = def.MyLeague.ExpBoostLevel);
        if (_cfg.MyLeague.BuyCoachBoost != def.MyLeague.BuyCoachBoost)
            yield return new("购买教练强化", OnOff(_cfg.MyLeague.BuyCoachBoost), OnOff(def.MyLeague.BuyCoachBoost), () => _cfg.MyLeague.BuyCoachBoost = def.MyLeague.BuyCoachBoost);
        if (_cfg.MyLeague.BuyConditionBoost != def.MyLeague.BuyConditionBoost)
            yield return new("购买状态加成", OnOff(_cfg.MyLeague.BuyConditionBoost), OnOff(def.MyLeague.BuyConditionBoost), () => _cfg.MyLeague.BuyConditionBoost = def.MyLeague.BuyConditionBoost);
        if (_cfg.MyLeague.ConditionLevel != def.MyLeague.ConditionLevel)
            yield return new("状态加成档位", _cfg.MyLeague.ConditionLevel, def.MyLeague.ConditionLevel, () => _cfg.MyLeague.ConditionLevel = def.MyLeague.ConditionLevel);
        if (_cfg.MyLeague.Difficulty != def.MyLeague.Difficulty)
            yield return new("比赛难度", _cfg.MyLeague.Difficulty, def.MyLeague.Difficulty, () => _cfg.MyLeague.Difficulty = def.MyLeague.Difficulty);
        if (_cfg.MyLeague.AutoSwapMaxLevel != def.MyLeague.AutoSwapMaxLevel)
            yield return new("满级自动换人", OnOff(_cfg.MyLeague.AutoSwapMaxLevel), OnOff(def.MyLeague.AutoSwapMaxLevel), () => _cfg.MyLeague.AutoSwapMaxLevel = def.MyLeague.AutoSwapMaxLevel);
        if (_cfg.MyLeague.AutoSwapEveryMatches != def.MyLeague.AutoSwapEveryMatches)
            yield return new("自动换人间隔", $"每{_cfg.MyLeague.AutoSwapEveryMatches}场", $"每{def.MyLeague.AutoSwapEveryMatches}场", () => _cfg.MyLeague.AutoSwapEveryMatches = def.MyLeague.AutoSwapEveryMatches);
        if (_cfg.MyLeague.OnlyKeyMatches != def.MyLeague.OnlyKeyMatches)
            yield return new("只打关键比赛", OnOff(_cfg.MyLeague.OnlyKeyMatches), OnOff(def.MyLeague.OnlyKeyMatches), () => _cfg.MyLeague.OnlyKeyMatches = def.MyLeague.OnlyKeyMatches);
        if (_cfg.MyLeague.StopAfterMatches != def.MyLeague.StopAfterMatches)
            yield return new("完成场次停止（我的联赛）", StopMatches(_cfg.MyLeague.StopAfterMatches), StopMatches(def.MyLeague.StopAfterMatches), () => _cfg.MyLeague.StopAfterMatches = def.MyLeague.StopAfterMatches);
        if (_cfg.MyLeague.StopAfterKeyMatches != def.MyLeague.StopAfterKeyMatches)
            yield return new("关键比赛停止", StopMatches(_cfg.MyLeague.StopAfterKeyMatches), StopMatches(def.MyLeague.StopAfterKeyMatches), () => _cfg.MyLeague.StopAfterKeyMatches = def.MyLeague.StopAfterKeyMatches);
        // —— 游戏模块页：周活动 ——
        if (_cfg.Weekly.EventLevel != def.Weekly.EventLevel)
            yield return new("赛事等级", _cfg.Weekly.EventLevel, def.Weekly.EventLevel, () => _cfg.Weekly.EventLevel = def.Weekly.EventLevel);
        if (_cfg.Weekly.StopAfterMatches != def.Weekly.StopAfterMatches)
            yield return new("完成场次停止（周活动）", StopMatches(_cfg.Weekly.StopAfterMatches), StopMatches(def.Weekly.StopAfterMatches), () => _cfg.Weekly.StopAfterMatches = def.Weekly.StopAfterMatches);
        if (_cfg.Weekly.AfterCompleteModule != def.Weekly.AfterCompleteModule)
            yield return new("全部完成后接力", AfterModuleDisplay(_cfg.Weekly.AfterCompleteModule), AfterModuleDisplay(def.Weekly.AfterCompleteModule), () => _cfg.Weekly.AfterCompleteModule = def.Weekly.AfterCompleteModule);
        // —— 游戏模块页：AI天梯联赛 ——
        if (_cfg.AiLadder.StopAtDivision != def.AiLadder.StopAtDivision)
            yield return new("达到组别停止", _cfg.AiLadder.StopAtDivision == 0 ? "不启用" : $"组别{_cfg.AiLadder.StopAtDivision}", def.AiLadder.StopAtDivision == 0 ? "不启用" : $"组别{def.AiLadder.StopAtDivision}", () => _cfg.AiLadder.StopAtDivision = def.AiLadder.StopAtDivision);
        if (_cfg.AiLadder.StopAfterMatches != def.AiLadder.StopAfterMatches)
            yield return new("完成场次停止（AI天梯）", StopMatches(_cfg.AiLadder.StopAfterMatches), StopMatches(def.AiLadder.StopAfterMatches), () => _cfg.AiLadder.StopAfterMatches = def.AiLadder.StopAfterMatches);
        if (_cfg.AiLadder.StopAtRating != def.AiLadder.StopAtRating)
            yield return new("达到实力评分停止", _cfg.AiLadder.StopAtRating == 0 ? "不启用" : _cfg.AiLadder.StopAtRating.ToString(), def.AiLadder.StopAtRating == 0 ? "不启用" : def.AiLadder.StopAtRating.ToString(), () => _cfg.AiLadder.StopAtRating = def.AiLadder.StopAtRating);
        // —— 游戏模块页：种马球员培训 ——
        if (_cfg.StudTraining.BuyGoalkeeperCount != def.StudTraining.BuyGoalkeeperCount)
            yield return new("门将数量", $"{_cfg.StudTraining.BuyGoalkeeperCount}个", $"{def.StudTraining.BuyGoalkeeperCount}个", () => _cfg.StudTraining.BuyGoalkeeperCount = def.StudTraining.BuyGoalkeeperCount);
        if (_cfg.StudTraining.BuyOutfieldCount != def.StudTraining.BuyOutfieldCount)
            yield return new("非门将数量", $"{_cfg.StudTraining.BuyOutfieldCount}个", $"{def.StudTraining.BuyOutfieldCount}个", () => _cfg.StudTraining.BuyOutfieldCount = def.StudTraining.BuyOutfieldCount);
        if (_cfg.StudTraining.TrainGoalkeepers != def.StudTraining.TrainGoalkeepers)
            yield return new("培训门将种马", OnOff(_cfg.StudTraining.TrainGoalkeepers), OnOff(def.StudTraining.TrainGoalkeepers), () => _cfg.StudTraining.TrainGoalkeepers = def.StudTraining.TrainGoalkeepers);
        if (_cfg.StudTraining.SkillCardAll != def.StudTraining.SkillCardAll
            || (!_cfg.StudTraining.SkillCardAll && _cfg.StudTraining.SkillCardCount != def.StudTraining.SkillCardCount))
            yield return new("技能卡培训个数", SkillCardDisplay(_cfg.StudTraining), SkillCardDisplay(def.StudTraining),
                () => { _cfg.StudTraining.SkillCardAll = def.StudTraining.SkillCardAll; _cfg.StudTraining.SkillCardCount = def.StudTraining.SkillCardCount; });
        // —— 游戏模块页：其他 ——
        if (_cfg.PostMatchActivity.AutoAdvanceWeeklyTasks != def.PostMatchActivity.AutoAdvanceWeeklyTasks)
            yield return new("自动完成周任务", OnOff(_cfg.PostMatchActivity.AutoAdvanceWeeklyTasks), OnOff(def.PostMatchActivity.AutoAdvanceWeeklyTasks), () => _cfg.PostMatchActivity.AutoAdvanceWeeklyTasks = def.PostMatchActivity.AutoAdvanceWeeklyTasks);
        if (_cfg.Audio.MuteGame != def.Audio.MuteGame)
            yield return new("挂机时静音游戏", OnOff(_cfg.Audio.MuteGame), OnOff(def.Audio.MuteGame),
                () =>
                {
                    _cfg.Audio.MuteGame = def.Audio.MuteGame;
                    // LoadConfigToUi 不回填各模块页的静音复选框（只在启动期 InitGameMute 同步），
                    // 这里直接同步，否则重置后复选框仍显示旧值。
                    _syncingMuteUi = true;
                    foreach (var c in MuteCheckboxes()) c.IsChecked = def.Audio.MuteGame;
                    _syncingMuteUi = false;
                });
        // —— 作息调度（原先只覆盖了总开关）——
        if (_cfg.Schedule.StartTime != def.Schedule.StartTime)
            yield return new("作息开始时间", _cfg.Schedule.StartTime, def.Schedule.StartTime, () => _cfg.Schedule.StartTime = def.Schedule.StartTime);
        if (_cfg.Schedule.EndTime != def.Schedule.EndTime)
            yield return new("作息结束时间", _cfg.Schedule.EndTime, def.Schedule.EndTime, () => _cfg.Schedule.EndTime = def.Schedule.EndTime);
        if (_cfg.Schedule.DailyCapHours != def.Schedule.DailyCapHours)
            yield return new("每日上限小时", DailyCapDisplay(_cfg.Schedule.DailyCapHours), DailyCapDisplay(def.Schedule.DailyCapHours), () => _cfg.Schedule.DailyCapHours = def.Schedule.DailyCapHours);
        if (_cfg.Schedule.DriftMinutes != def.Schedule.DriftMinutes)
            yield return new("启停漂移分钟", Minutes(_cfg.Schedule.DriftMinutes), Minutes(def.Schedule.DriftMinutes), () => _cfg.Schedule.DriftMinutes = def.Schedule.DriftMinutes);
        // —— 通知 ——
        if (_cfg.Notify.WebhookUrl != def.Notify.WebhookUrl)
            yield return new("通知 Webhook", SetOrUnset(_cfg.Notify.WebhookUrl), SetOrUnset(def.Notify.WebhookUrl), () => _cfg.Notify.WebhookUrl = def.Notify.WebhookUrl);
        if (_cfg.Notify.InstanceName != def.Notify.InstanceName)
            yield return new("通知实例名", SetOrEmpty(_cfg.Notify.InstanceName), SetOrEmpty(def.Notify.InstanceName), () => _cfg.Notify.InstanceName = def.Notify.InstanceName);
        if (_cfg.Notify.OnStop != def.Notify.OnStop)
            yield return new("完成时通知", OnOff(_cfg.Notify.OnStop), OnOff(def.Notify.OnStop), () => _cfg.Notify.OnStop = def.Notify.OnStop);
        if (_cfg.Notify.OnError != def.Notify.OnError)
            yield return new("异常时通知", OnOff(_cfg.Notify.OnError), OnOff(def.Notify.OnError), () => _cfg.Notify.OnError = def.Notify.OnError);
        if (_cfg.Notify.OnMatchDone != def.Notify.OnMatchDone)
            yield return new("每场完成通知", OnOff(_cfg.Notify.OnMatchDone), OnOff(def.Notify.OnMatchDone), () => _cfg.Notify.OnMatchDone = def.Notify.OnMatchDone);
        if (_cfg.Notify.OnMaxLevel != def.Notify.OnMaxLevel)
            yield return new("满级球员通知", OnOff(_cfg.Notify.OnMaxLevel), OnOff(def.Notify.OnMaxLevel), () => _cfg.Notify.OnMaxLevel = def.Notify.OnMaxLevel);
        if (_cfg.Notify.OnWarnLog != def.Notify.OnWarnLog)
            yield return new("警告/错误日志通知", OnOff(_cfg.Notify.OnWarnLog), OnOff(def.Notify.OnWarnLog), () => _cfg.Notify.OnWarnLog = def.Notify.OnWarnLog);
        if (_cfg.Notify.OnRunningSummary != def.Notify.OnRunningSummary)
            yield return new("运行摘要通知", OnOff(_cfg.Notify.OnRunningSummary), OnOff(def.Notify.OnRunningSummary), () => _cfg.Notify.OnRunningSummary = def.Notify.OnRunningSummary);
        if (_cfg.Notify.SummaryIntervalMinutes != def.Notify.SummaryIntervalMinutes)
            yield return new("摘要间隔分钟", Minutes(_cfg.Notify.SummaryIntervalMinutes), Minutes(def.Notify.SummaryIntervalMinutes), () => _cfg.Notify.SummaryIntervalMinutes = def.Notify.SummaryIntervalMinutes);
        if (_cfg.Notify.DailySendLimit != def.Notify.DailySendLimit)
            yield return new("每日通知上限", _cfg.Notify.DailySendLimit == 0 ? "不限" : $"{_cfg.Notify.DailySendLimit}条", def.Notify.DailySendLimit == 0 ? "不限" : $"{def.Notify.DailySendLimit}条", () => _cfg.Notify.DailySendLimit = def.Notify.DailySendLimit);
        if (_cfg.Notify.MergeMinutes != def.Notify.MergeMinutes)
            yield return new("合并分钟", Minutes(_cfg.Notify.MergeMinutes), Minutes(def.Notify.MergeMinutes), () => _cfg.Notify.MergeMinutes = def.Notify.MergeMinutes);
        // —— 局域网监控（原先只覆盖了总开关；端口/Token 重置后由恢复处理里已有的监控重启逻辑接管）——
        if (_cfg.Monitor.Port != def.Monitor.Port)
            yield return new("监控页端口", _cfg.Monitor.Port.ToString(), def.Monitor.Port.ToString(), () => _cfg.Monitor.Port = def.Monitor.Port);
        if (_cfg.Monitor.Token != def.Monitor.Token)
            yield return new("监控页 Token", SetOrUnset(_cfg.Monitor.Token), SetOrUnset(def.Monitor.Token), () => _cfg.Monitor.Token = def.Monitor.Token);
        // —— 日志 ——
        if (_cfg.FileLogEnabled != def.FileLogEnabled)
            yield return new("文件日志", OnOff(_cfg.FileLogEnabled), OnOff(def.FileLogEnabled),
                () => { _cfg.FileLogEnabled = def.FileLogEnabled; FileLogger.Instance.Initialize(_cfg.FileLogEnabled, _cfg.FileLogLevel, _cfg.MaxLogFiles, _cfg.LogRetentionDays); });
        if (_cfg.MaxLogFiles != def.MaxLogFiles)
            yield return new("日志保留数量", $"{_cfg.MaxLogFiles}个", $"{def.MaxLogFiles}个",
                () => { _cfg.MaxLogFiles = def.MaxLogFiles; FileLogger.Instance.Initialize(_cfg.FileLogEnabled, _cfg.FileLogLevel, _cfg.MaxLogFiles, _cfg.LogRetentionDays); });
        if (_cfg.LogRetentionDays != def.LogRetentionDays)
            yield return new("日志保留天数", $"{_cfg.LogRetentionDays}天", $"{def.LogRetentionDays}天",
                () => { _cfg.LogRetentionDays = def.LogRetentionDays; FileLogger.Instance.Initialize(_cfg.FileLogEnabled, _cfg.FileLogLevel, _cfg.MaxLogFiles, _cfg.LogRetentionDays); });
        if (_cfg.FileLogLevel != def.FileLogLevel)
            yield return new("文件日志级别", _cfg.FileLogLevel, def.FileLogLevel,
                () => { _cfg.FileLogLevel = def.FileLogLevel; FileLogger.Instance.Initialize(_cfg.FileLogEnabled, _cfg.FileLogLevel, _cfg.MaxLogFiles, _cfg.LogRetentionDays); });
        if (_cfg.RuntimeLogFilter != def.RuntimeLogFilter)
            yield return new("运行日志过滤", LogFilterName(_cfg.RuntimeLogFilter), LogFilterName(def.RuntimeLogFilter), () => _cfg.RuntimeLogFilter = def.RuntimeLogFilter);
        // —— 开发者与其他 ——
        if (_cfg.Learning.CollectSuspicious != def.Learning.CollectSuspicious)
            yield return new("可疑帧自动收集", OnOff(_cfg.Learning.CollectSuspicious), OnOff(def.Learning.CollectSuspicious), () => _cfg.Learning.CollectSuspicious = def.Learning.CollectSuspicious);
        if (_cfg.Learning.TeachingEnabled != def.Learning.TeachingEnabled)
            yield return new("自学习", OnOff(_cfg.Learning.TeachingEnabled), OnOff(def.Learning.TeachingEnabled), () => _cfg.Learning.TeachingEnabled = def.Learning.TeachingEnabled);
        if (_cfg.Learning.TeachingMode != def.Learning.TeachingMode)
            yield return new("自学习模式", TeachingModeName(_cfg.Learning.TeachingMode), TeachingModeName(def.Learning.TeachingMode), () => _cfg.Learning.TeachingMode = def.Learning.TeachingMode);
        if (_cfg.Learning.TeachingTraceName != def.Learning.TeachingTraceName)
            yield return new("轨迹名", SetOrEmpty(_cfg.Learning.TeachingTraceName), SetOrEmpty(def.Learning.TeachingTraceName), () => _cfg.Learning.TeachingTraceName = def.Learning.TeachingTraceName);
        if (_cfg.Learning.ThrottleSeconds != def.Learning.ThrottleSeconds)
            yield return new("同类节流", $"{_cfg.Learning.ThrottleSeconds}秒", $"{def.Learning.ThrottleSeconds}秒", () => _cfg.Learning.ThrottleSeconds = def.Learning.ThrottleSeconds);
        if (_cfg.DryRun != def.DryRun)
            yield return new("影子模式", OnOff(_cfg.DryRun), OnOff(def.DryRun), () => _cfg.DryRun = def.DryRun);
        if (_cfg.Update.CheckOnStartup != def.Update.CheckOnStartup)
            yield return new("启动时检查更新", OnOff(_cfg.Update.CheckOnStartup), OnOff(def.Update.CheckOnStartup), () => _cfg.Update.CheckOnStartup = def.Update.CheckOnStartup);
        if (_cfg.Update.IncludePrerelease != def.Update.IncludePrerelease)
            yield return new("使用测试版更新", OnOff(_cfg.Update.IncludePrerelease), OnOff(def.Update.IncludePrerelease), () => _cfg.Update.IncludePrerelease = def.Update.IncludePrerelease);
        if (_cfg.Update.AutoDownloadInstall != def.Update.AutoDownloadInstall)
            yield return new("自动下载安装更新", OnOff(_cfg.Update.AutoDownloadInstall), OnOff(def.Update.AutoDownloadInstall), () => _cfg.Update.AutoDownloadInstall = def.Update.AutoDownloadInstall);
        if (_cfg.Monitor.Enabled != def.Monitor.Enabled)
            yield return new("局域网监控页", OnOff(_cfg.Monitor.Enabled), OnOff(def.Monitor.Enabled), () => _cfg.Monitor.Enabled = def.Monitor.Enabled);
    }

    private IEnumerable<SettingsHit> FindSettingsHits(string[] terms)
    {
        var sections = new (Panel Tab, string Name, string? FixedTag)[]
        {
            (SetTabImportant, "重要设定", null),
            (SetTabDisplay, "画面与性能", "RbSetDisplay"),
            (SetTabInput, "手柄与输入", "RbSetInput"),
            (SetTabDaily, "挂机与日志", "RbSetDaily"),
            (SetTabDev, "开发者选项", "RbSetDev"),
        };
        foreach (var (tab, name, fixedTag) in sections)
        {
            foreach (UIElement child in tab.Children)
            {
                if (child is not FrameworkElement card) continue;
                string text = CollectText(card);
                if (text.Length == 0) continue;
                if (!terms.All(t => text.Contains(t, StringComparison.OrdinalIgnoreCase))) continue;
                string tag = fixedTag ?? (card.Tag as string ?? "Imp1");
                string sec = tag switch { "Imp1" => "防检测", "Imp2" => "赛后活动任务", "Imp3" => "挂机节奏", "Imp4" => "全局热键", _ => name };
                yield return new SettingsHit(CardTitle(card), sec, tag, card);
            }
        }
    }

    private static string CollectText(DependencyObject root)
    {
        var sb = new StringBuilder();
        void Walk(DependencyObject d)
        {
            switch (d)
            {
                // SettingRow 的 Label 只存在于依赖属性里：模板里的标签 TextBlock 在可视树、
                // 不在逻辑树，LogicalTreeHelper 走不到；这里直接把 Label 文本收进索引。
                // （SettingRow 本身也是 ContentControl，放 ContentControl 分支之前。）
                case SettingRow sr when !string.IsNullOrEmpty(sr.Label):
                    sb.Append(sr.Label).Append(' ');
                    break;
                case TextBlock tb: sb.Append(tb.Text).Append(' '); break;
                case ContentControl { Content: string s }: sb.Append(s).Append(' '); break;
            }
            foreach (var c in LogicalTreeHelper.GetChildren(d))
                if (c is DependencyObject dc) Walk(dc);
        }
        Walk(root);
        return sb.ToString();
    }

    private string CardTitle(DependencyObject card)
    {
        string? first = null;
        string? h2 = null;
        var h2Style = TryFindResource("H2") as Style;
        void Walk(DependencyObject d)
        {
            if (h2 is not null) return;
            if (d is TextBlock tb && !string.IsNullOrWhiteSpace(tb.Text))
            {
                first ??= tb.Text.Trim();
                if (h2Style is not null && ReferenceEquals(tb.Style, h2Style)) { h2 = tb.Text.Trim(); return; }
            }
            else if (d is ContentControl { Content: string s } && !string.IsNullOrWhiteSpace(s))
                first ??= s.Trim();
            foreach (var c in LogicalTreeHelper.GetChildren(d))
                if (c is DependencyObject dc) Walk(dc);
        }
        Walk(card);
        string t = h2 ?? first ?? "设置项";
        return t.Length > 28 ? t[..28] + "…" : t;
    }

    private void GoToSettingsHit(SettingsHit hit)
    {
        RadioButton? target = hit.Tag switch
        {
            "Imp1" => SubRbImp1,
            "Imp2" => SubRbImp2,
            "Imp3" => SubRbImp3,
            "Imp4" => SubRbImp1, // 全局热键与防检测共用 Imp1 镜像页签，段内再按 Tag 切（无独立页签，不新增 SubRbImp4）
            "RbSetDisplay" => SubRbSetDisplay,
            "RbSetInput" => SubRbSetInput,
            "RbSetDaily" => SubRbSetDaily,
            "RbSetDev" => RbSetDev,
            _ => null,
        };
        if (target is null) return;
        if (hit.Tag == "RbSetDev")
        {
            // 开发者页没有镜像页签（SubRbSetDev 不存在），也不走 ApplySettingsSection
            //（它会把 SetTabDev 强制收起）：直接点真实页签 RbSetDev，
            // SettingsTab_Checked 负责切显隐；已选中时 Checked 不再触发，手动显隐一次。
            // W8：只切显隐不够——_devMode 也要置位并同步搜索框显隐与左栏高亮，
            // 否则下次进设置页 ApplySettingsTabs 按旧 _devMode 把开发者内容收回去。
            _devMode = true;
            if (RbSetDev.IsChecked == true)
            {
                SetTabImportant.Visibility = Visibility.Collapsed;
                SetTabDisplay.Visibility = Visibility.Collapsed;
                SetTabInput.Visibility = Visibility.Collapsed;
                SetTabDaily.Visibility = Visibility.Collapsed;
                SetTabDev.Visibility = Visibility.Visible;
                SyncDevModeState();
            }
            else RbSetDev.IsChecked = true; // Checked → SettingsTab_Checked 同步 _devMode 与显隐
        }
        else
        {
            // 非开发者命中：清掉搜索跳开发者页留下的 _devMode（ApplySettingsSection
            // 本身在 Navigation.cs、不动它，这里在调用点清，防下次进设置页被旧态收回）。
            _devMode = false;
            if (target.IsChecked == true) ApplySettingsSection(hit.Tag);
            else target.IsChecked = true;
            SyncDevModeState();
        }
        // Imp4 与 Imp1 共用同一镜像页签：IsChecked=true 触发的 SecTab_Checked 只会切到 Imp1，须再显式切到 Imp4。
        if (hit.Tag == "Imp4") ApplySettingsSection("Imp4");

        Dispatcher.BeginInvoke(() =>
        {
            hit.Card.BringIntoView();
            if (_cfg.Appearance.AnimationsEnabled)
                hit.Card.BeginAnimation(OpacityProperty,
                    new DoubleAnimation(0.35, 1.0, MotionGate.NormalDuration) { EasingFunction = MotionGate.EaseOut() });
        }, System.Windows.Threading.DispatcherPriority.Loaded);
    }
}
