using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.System;
using EfootballBot.Core.Tools;
using EfootballBot.Shell;

// ===========================================================================
// 首页「今日」看板 + 快速开始（MainWindow.DailyStats.cs）：
//   · 数据源 DailyStatsStore（data\daily-stats.json，本地、不上传）；
//   · 运行中每秒随 UpdateStats 喂入统计快照，结束/关窗时落盘；
//   · 「继续上次配置 / 切换模块 / 赛前设置」复用既有模块启停与工具流程，不绕过任何守卫。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private DailyStatsStore? _daily;
    private string _homeStatsKey = "";
    private int _selectedWeekIndex = -1;

    private DailyStatsStore Daily => _daily ??= new DailyStatsStore(Path.Combine(AppPaths.DataDir, "daily-stats.json"));

    /// <summary>独立会话（换人测试 / 手动采样）不计入日汇总与「上次模块」。</summary>
    private static bool CountsForDaily(string mode)
        => !string.IsNullOrEmpty(mode)
           && mode != ModuleIds.IntlSwapTest && mode != ModuleIds.IntlManualSample;

    private void ObserveDailyStats(BotStats s)
    {
        try
        {
            // 独立会话（满级换人测试 / 手动采样）不计入今日汇总：它们同样会推进 StartedAt 与计时，
            // 若照常喂给 Observe，会把「今日运行时长」和场次一起算进来，与口径相反。
            if (!string.IsNullOrEmpty(_activeMode) && !CountsForDaily(_activeMode)) return;
            Daily.Observe(DateTime.Now, s.StartedAt, s.MatchesDone, s.KeyMatches, s.PlayersMaxed, _activeMode);
            RefreshHomeStats();
        }
        catch (Exception ex) { AppendLog($"[汇总] 记录今日数据失败：{ex.Message}", LogLevel.Warn); }
    }

    private void EndDailySession()
    {
        try { Daily.EndSession(DateTime.Now); RefreshHomeStats(); }
        catch (Exception ex) { AppendLog($"[汇总] 保存今日数据失败：{ex.Message}", LogLevel.Warn); }
    }

    private static string FormatDur(double seconds)
    {
        int m = (int)(seconds / 60);
        return m < 60 ? $"{m}分" : $"{m / 60}h{m % 60:00}m";
    }

    /// <summary>刷新首页四格今日数字 + 近 7 天柱图 + 「上次模块」；内容没变不重建。</summary>
    private void RefreshHomeStats()
    {
        if (TxtTodayMatches is null) return;
        var today = DateTime.Now.Date;
        var d = Daily.GetDay(today);
        var week = Daily.GetRecent(today, 7);
        string last = Daily.LastMode;
        string key = $"{d.Matches}|{d.KeyMatches}|{d.PlayersMaxed}|{(int)(d.Seconds / 60)}|{string.Join(",", week.Select(w => w.Matches))}|{last}";
        if (key == _homeStatsKey) return;
        _homeStatsKey = key;

        TxtTodayMatches.Text = d.Matches.ToString();
        TxtTodayTime.Text = FormatDur(d.Seconds);
        RefreshHomeStatusCards();

        TxtTodayTimeLabel.Text = "运行时间";

        HomeWeekBars.Children.Clear();
        int max = Math.Max(1, week.Max(w => w.Matches));
        int weekMatches = week.Sum(w => w.Matches);
        double weekSeconds = week.Sum(w => w.Seconds);
        if (_selectedWeekIndex >= week.Length) _selectedWeekIndex = -1;

        var numFont = TryFindResource("NumberFont") as FontFamily;
        var glowColor = (TryFindResource("AccentGlow") as SolidColorBrush)?.Color ?? Color.FromRgb(0xC0, 0x84, 0xFC);
        var accentColor = (TryFindResource("Accent") as SolidColorBrush)?.Color ?? Color.FromRgb(0x8B, 0x5C, 0xF6);

        for (int i = 0; i < week.Length; i++)
        {
            int idx = i;
            var w = week[i];
            var day = today.AddDays(i - (week.Length - 1));
            bool isToday = i == week.Length - 1;
            bool isSelected = i == _selectedWeekIndex;
            string dayName = WeekDayCn(day.DayOfWeek);

            var colWrap = new Border
            {
                CornerRadius = new CornerRadius(8),
                Margin = new Thickness(3, 0, 3, 0),
                Padding = new Thickness(4, 6, 4, 6),
                Cursor = Cursors.Hand,
                Background = Brushes.Transparent,
                ToolTip = $"{day:MM-dd}（{dayName}）：{w.Matches} 场 · {FormatDur(w.Seconds)}",
            };
            if (isSelected)
                colWrap.SetResourceReference(Border.BackgroundProperty, "SubTabSelFill");
            colWrap.MouseEnter += (_, _) =>
            {
                if (!isSelected) colWrap.SetResourceReference(Border.BackgroundProperty, "HoverOverlay");
            };
            colWrap.MouseLeave += (_, _) =>
            {
                if (!isSelected) colWrap.Background = Brushes.Transparent;
            };

            var cell = new Grid();
            cell.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            cell.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            cell.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

            var countTb = new TextBlock
            {
                Text = w.Matches > 0 ? w.Matches.ToString() : "",
                FontSize = 10.5,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 0, 0, 3),
            };
            if (numFont is not null) countTb.FontFamily = numFont;
            countTb.SetResourceReference(TextBlock.ForegroundProperty, isToday || isSelected ? "AccentGlow" : "TextSecondary");
            Grid.SetRow(countTb, 0);

            var trackHost = new Grid
            {
                Height = 48,
                VerticalAlignment = VerticalAlignment.Bottom,
                HorizontalAlignment = HorizontalAlignment.Stretch,
            };
            var ghostTrack = new Border
            {
                CornerRadius = new CornerRadius(7),
                Background = new SolidColorBrush(Color.FromArgb(0x16, 0xFF, 0xFF, 0xFF)),
                BorderBrush = new SolidColorBrush(Color.FromArgb(0x10, 0xFF, 0xFF, 0xFF)),
                BorderThickness = new Thickness(1),
            };
            var bar = new Border
            {
                HorizontalAlignment = HorizontalAlignment.Stretch,
                VerticalAlignment = VerticalAlignment.Bottom,
            };
            if (w.Matches > 0)
            {
                bool bright = isToday || isSelected;
                bar.CornerRadius = new CornerRadius(7);
                bar.Height = Math.Max(10, 48.0 * w.Matches / max);
                bar.Background = new LinearGradientBrush(
                    bright ? glowColor : Color.FromArgb(0xD8, accentColor.R, accentColor.G, accentColor.B),
                    bright ? Color.FromArgb(0x8C, accentColor.R, accentColor.G, accentColor.B) : Color.FromArgb(0x59, accentColor.R, accentColor.G, accentColor.B),
                    new Point(0, 0), new Point(0, 1));
            }
            else
            {
                bar.CornerRadius = new CornerRadius(0, 0, 7, 7);
                bar.Height = 4;
                bar.Background = new SolidColorBrush(isToday
                    ? Color.FromArgb(0x8C, glowColor.R, glowColor.G, glowColor.B)
                    : Color.FromArgb(0x24, 0xFF, 0xFF, 0xFF));
            }
            trackHost.Children.Add(ghostTrack);
            trackHost.Children.Add(bar);
            Grid.SetRow(trackHost, 1);

            var dayTb = new TextBlock
            {
                Text = isToday ? "今天" : dayName,
                FontSize = 11,
                FontWeight = isToday || isSelected ? FontWeights.SemiBold : FontWeights.Normal,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 6, 0, 0),
            };
            dayTb.SetResourceReference(TextBlock.ForegroundProperty, isToday || isSelected ? "TextPrimary" : "TextMuted");
            Grid.SetRow(dayTb, 2);

            cell.Children.Add(countTb);
            cell.Children.Add(trackHost);
            cell.Children.Add(dayTb);
            colWrap.Child = cell;
            colWrap.MouseLeftButtonUp += (_, _) =>
            {
                _selectedWeekIndex = _selectedWeekIndex == idx ? -1 : idx;
                _homeStatsKey = "";
                RefreshHomeStats();
            };
            HomeWeekBars.Children.Add(colWrap);
        }

        if (TxtHomeWeekSummary is not null)
        {
            if (_selectedWeekIndex >= 0 && _selectedWeekIndex < week.Length)
            {
                var sw = week[_selectedWeekIndex];
                var sday = today.AddDays(_selectedWeekIndex - (week.Length - 1));
                TxtHomeWeekSummary.Text = $"{sday:MM-dd} {WeekDayCn(sday.DayOfWeek)} · {sw.Matches} 场 · {FormatDur(sw.Seconds)}";
                TxtHomeWeekSummary.SetResourceReference(TextBlock.ForegroundProperty, "TextPrimary");
            }
            else
            {
                TxtHomeWeekSummary.Text = weekMatches == 0 ? "暂无记录" : $"共 {weekMatches} 场 · {FormatDur(weekSeconds)}";
                TxtHomeWeekSummary.SetResourceReference(TextBlock.ForegroundProperty, "TextMuted");
            }
        }

        string? name = string.IsNullOrEmpty(last) ? null : BotModuleCatalog.Find(last)?.DisplayName;
        TxtHomeLast.Text = name is null ? "上次：暂无记录，先选一个模块开始" : $"上次：{name}";
        RefreshHomeQuickStartButtons();
        RefreshStatusBar(); // 状态栏的「今日已挂机」随汇总刷新
    }

    private static string WeekDayCn(DayOfWeek d) => d switch
    {
        DayOfWeek.Monday => "周一",
        DayOfWeek.Tuesday => "周二",
        DayOfWeek.Wednesday => "周三",
        DayOfWeek.Thursday => "周四",
        DayOfWeek.Friday => "周五",
        DayOfWeek.Saturday => "周六",
        _ => "周日",
    };

    /// <summary>模块 id → 首页磁贴 Tag（与 BtnHomeTile_Click 的分支保持一致）。</summary>
    private static string HomeTagForMode(string mode) => mode switch
    {
        ModuleIds.IntlWeekly => "Weekly",
        ModuleIds.IntlAiLadder => "AiLadder",
        ModuleIds.IntlStudBuy or ModuleIds.IntlStudTrain => "Stud",
        _ => "League",
    };

    private Button ResolveStartButtonForMode(string mode) => mode switch
    {
        ModuleIds.IntlWeekly => BtnStartWeekly,
        ModuleIds.IntlAiLadder => BtnStartAiLadder,
        ModuleIds.IntlStudBuy or ModuleIds.IntlStudTrain => BtnStartStud,
        _ => BtnStartMyLeague,
    };

    private void RefreshHomeQuickStartButtons()
    {
        if (BtnHomeContinue is null) return;

        bool running = _workerHost is { ScenarioRunning: true };
        bool busy = _starting || _stopping || _manualStopBusy;

        if (_starting)
        {
            BtnHomeContinue.Content = "启动中…";
            BtnHomeContinue.IsEnabled = false;
            BtnHomeContinue.ToolTip = "正在启动挂机，请稍候";
        }
        else if (_stopping || _manualStopBusy)
        {
            BtnHomeContinue.Content = "停止中…";
            BtnHomeContinue.IsEnabled = false;
            BtnHomeContinue.ToolTip = "正在停止挂机并恢复状态";
        }
        else if (running && _paused)
        {
            BtnHomeContinue.Content = "▶ 恢复挂机";
            BtnHomeContinue.IsEnabled = true;
            BtnHomeContinue.ToolTip = "恢复当前已暂停的挂机";
        }
        else if (running)
        {
            BtnHomeContinue.Content = "⏹ 停止挂机";
            BtnHomeContinue.IsEnabled = true;
            BtnHomeContinue.ToolTip = "停止当前正在运行的挂机";
        }
        else
        {
            string targetMode = string.IsNullOrEmpty(Daily.LastMode) ? ModuleIds.IntlMyLeague : Daily.LastMode;
            string targetName = BotModuleCatalog.Find(targetMode)?.DisplayName ?? "我的联赛";
            BtnHomeContinue.Content = $"▶ 开始：{targetName}";
            BtnHomeContinue.IsEnabled = true;
            BtnHomeContinue.ToolTip = $"切换到「{targetName}」并立即启动挂机";
        }

        if (BtnHomeSwitch is not null)
            BtnHomeSwitch.IsEnabled = !busy;
    }

    private async void BtnHomeContinue_Click(object sender, RoutedEventArgs e)
    {
        if (_starting || _stopping || _manualStopBusy) return;

        if (_workerHost is { ScenarioRunning: true })
        {
            try
            {
                if (_paused)
                {
                    await TogglePauseAsync();
                }
                else if (_activeStartBtn is { } activeBtn)
                {
                    activeBtn.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                }
                else
                {
                    await StopScenarioAsync();
                }
            }
            catch (Exception ex)
            {
                AppendLogError($"[首页] 操作挂机失败：{ex.Message}", ex);
            }
            return;
        }

        string targetMode = string.IsNullOrEmpty(Daily.LastMode) ? ModuleIds.IntlMyLeague : Daily.LastMode;
        OpenHomeTarget(HomeTagForMode(targetMode));
        if (targetMode == ModuleIds.IntlStudTrain) RbStudTrain.IsChecked = true;
        else if (targetMode == ModuleIds.IntlStudBuy) RbStudBuy.IsChecked = true;
        ResolveStartButtonForMode(targetMode).RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
    }

    private void BtnHomeSwitch_Click(object sender, RoutedEventArgs e)
    {
        if (_starting || _stopping || _manualStopBusy) return;

        bool running = _workerHost is { ScenarioRunning: true };
        string lastTag = string.IsNullOrEmpty(Daily.LastMode) ? "" : HomeTagForMode(Daily.LastMode);

        var menu = new ContextMenu { PlacementTarget = BtnHomeSwitch, Placement = PlacementMode.Bottom };
        foreach (var m in _moduleRuns.Where(m => m.CanSwitch))
        {
            var run = m;
            string title = ModuleTitle(run);
            if (running && _activeStartBtn == run.Start)
                title += "（运行中）";
            else if (!running && !string.IsNullOrEmpty(lastTag) && HomeTagForMode(run.Mode) == lastTag)
                title += "（上次）";

            var item = new MenuItem { Header = title };
            item.Click += (_, _) =>
            {
                OpenHomeTarget(HomeTagForMode(run.Mode));
                if (_workerHost is { ScenarioRunning: true } && run.Start != _activeStartBtn)
                {
                    AppendLog($"[首页] 切换模块 → {ModuleTitle(run)}", LogLevel.Info);
                    run.Start.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                }
            };
            menu.Items.Add(item);
        }
        if (menu.Items.Count == 0) return;
        menu.IsOpen = true;
    }

    private void BtnHomePreMatch_Click(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu { PlacementTarget = BtnHomePreMatch, Placement = PlacementMode.Bottom };

        var launchItem = new MenuItem { Header = "启动游戏" };
        launchItem.Click += (_, _) => BtnHomeLaunchGame_Click(sender, e);
        menu.Items.Add(launchItem);

        var settingsItem = new MenuItem { Header = "打开游戏 Settings.exe（分辨率/窗口化）" };
        settingsItem.Click += async (_, _) => await RunToolAsync(ToolIds.PreMatch, ToolAction.OpenSettingsTool, null);
        menu.Items.Add(settingsItem);

        var dirItem = new MenuItem { Header = "打开游戏安装目录" };
        dirItem.Click += async (_, _) => await RunToolAsync(ToolIds.PreMatch, ToolAction.OpenGameDirectory, null);
        menu.Items.Add(dirItem);

        menu.Items.Add(new Separator());

        var pageItem = new MenuItem { Header = "进入赛前设置页…" };
        pageItem.Click += (_, _) =>
        {
            RbIntl.IsChecked = true;
            NavigateTo(NavMode.Game);
            RbPreMatch.IsChecked = true;
            SyncSubTabs();
        };
        menu.Items.Add(pageItem);

        menu.IsOpen = true;
    }

    private async void BtnHomeLaunchGame_Click(object sender, RoutedEventArgs e)
    {
        await RunToolAsync(ToolIds.PreMatch, ToolAction.LaunchGame, null);
        foreach (int delayMs in new[] { 3000, 5000, 7000 })
        {
            await Task.Delay(delayMs);
            if (IsWindowClosing || !IsLoaded || _homeVm.GameFound) break;
            await PollGameWindowAsync();
        }
    }

    /// <summary>首页顶部前两格：挂机状态 + 环境状态（与运行条和就绪检查同源）。</summary>
    private void RefreshHomeStatusCards()
    {
        if (TxtHomeRunState is null || TxtHomeEnvCount is null) return;

        TxtHomeRunState.Text = _runState.StateText;
        TxtHomeRunState.Foreground = _runState.IsPaused || _runState.IsStarting || _runState.IsStopping
            ? BrushWarn
            : _runState.IsRunning
                ? BrushOk
                : (System.Windows.Media.Brush)FindResource("TextPrimary");
        TxtHomeRunSub.Text = _runState.IsVisible ? $"挂机状态 · {_runState.ModeDisplayName}" : "挂机状态 · 待机中";

        int ok = (_homeVm.PadOk ? 1 : 0) + (_homeVm.CaptureOk ? 1 : 0) + (_homeVm.OcrOk ? 1 : 0) + (_homeVm.GameFound ? 1 : 0);
        var (allOk, hard, _) = _homeVm.Readiness();
        TxtHomeEnvCount.Text = $"{ok}/4";
        TxtHomeEnvCount.Foreground = allOk ? BrushOk : hard ? BrushBad : BrushWarn;
        TxtHomeEnvSub.Text = allOk ? "环境状态 · 全部就绪"
            : !_homeVm.CaptureOk ? "环境状态 · 捕获不可用"
            : !_homeVm.OcrOk ? "环境状态 · OCR 不可用"
            : !_homeVm.PadOk ? "环境状态 · 缺手柄驱动"
            : "环境状态 · 未找到游戏";
        RefreshHomeQuickStartButtons();
    }
}
