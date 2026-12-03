using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using ShapePath = System.Windows.Shapes.Path;
using ShapeLine = System.Windows.Shapes.Line;
using ShapeEllipse = System.Windows.Shapes.Ellipse;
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
    private int _hoverWeekIndex = -1;
    private WeekPoint[] _weekPoints = Array.Empty<WeekPoint>();

    private readonly record struct WeekPoint(DateTime Date, int Matches, double Seconds);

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

    /// <summary>刷新首页四格今日数字 + 近 7 天曲线图 + 「上次模块」；内容没变不重建。</summary>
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

        HomeWeekHits.Children.Clear();
        int weekMatches = week.Sum(w => w.Matches);
        double weekSeconds = week.Sum(w => w.Seconds);
        if (_selectedWeekIndex >= week.Length) _selectedWeekIndex = -1;
        _hoverWeekIndex = -1;

        _weekPoints = new WeekPoint[week.Length];
        for (int i = 0; i < week.Length; i++)
            _weekPoints[i] = new WeekPoint(today.AddDays(i - (week.Length - 1)), week[i].Matches, week[i].Seconds);

        for (int i = 0; i < week.Length; i++)
        {
            int idx = i;
            var w = week[i];
            var day = _weekPoints[i].Date;
            bool isToday = i == week.Length - 1;
            bool isSelected = i == _selectedWeekIndex;
            string dayName = WeekDayCn(day.DayOfWeek);

            var colWrap = new Border
            {
                CornerRadius = new CornerRadius(8),
                Margin = new Thickness(2, 0, 2, 0),
                Cursor = Cursors.Hand,
                Background = Brushes.Transparent,
                ToolTip = $"{day:MM-dd}（{dayName}）：{w.Matches} 场 · {FormatDur(w.Seconds)}",
            };
            if (isSelected)
                colWrap.SetResourceReference(Border.BackgroundProperty, "SubTabSelFill");
            colWrap.MouseEnter += (_, _) =>
            {
                _hoverWeekIndex = idx;
                if (!isSelected) colWrap.SetResourceReference(Border.BackgroundProperty, "HoverOverlay");
                RedrawWeekChart();
            };
            colWrap.MouseLeave += (_, _) =>
            {
                if (_hoverWeekIndex == idx) _hoverWeekIndex = -1;
                if (!isSelected) colWrap.Background = Brushes.Transparent;
                RedrawWeekChart();
            };
            colWrap.MouseLeftButtonUp += (_, _) =>
            {
                _selectedWeekIndex = _selectedWeekIndex == idx ? -1 : idx;
                _homeStatsKey = "";
                RefreshHomeStats();
            };

            var cell = new Grid();
            cell.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            cell.RowDefinitions.Add(new RowDefinition { Height = new GridLength(22) });

            var dayTb = new TextBlock
            {
                Text = isToday ? "今天" : dayName,
                FontSize = 11,
                FontWeight = isToday || isSelected ? FontWeights.SemiBold : FontWeights.Normal,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Bottom,
                IsHitTestVisible = false,
            };
            dayTb.SetResourceReference(TextBlock.ForegroundProperty,
                isToday ? "AccentGlow" : isSelected ? "TextPrimary" : "TextMuted");
            Grid.SetRow(dayTb, 1);

            cell.Children.Add(dayTb);
            colWrap.Child = cell;
            HomeWeekHits.Children.Add(colWrap);
        }

        RedrawWeekChart();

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

    private void HomeWeekCanvas_SizeChanged(object sender, SizeChangedEventArgs e) => RedrawWeekChart();

    /// <summary>
    /// 近 7 天曲线：面积渐变 + 平滑折线 + 数据点 + 顶部场次数字。
    /// 只画在 HomeWeekCanvas 上，命中/悬停由上层 UniformGrid 的 7 个透明列负责。
    /// </summary>
    private void RedrawWeekChart()
    {
        if (HomeWeekCanvas is null) return;
        var canvas = HomeWeekCanvas;
        canvas.Children.Clear();
        double w = canvas.ActualWidth, h = canvas.ActualHeight;
        if (w < 24 || h < 12 || _weekPoints.Length == 0) return;

        var accent = (TryFindResource("Accent") as SolidColorBrush)?.Color ?? Color.FromRgb(0xF2, 0xF2, 0xF7);
        var glow = (TryFindResource("AccentGlow") as SolidColorBrush)?.Color ?? accent;
        var divider = (TryFindResource("Divider") as SolidColorBrush)?.Color ?? Color.FromArgb(0x24, 0xFF, 0xFF, 0xFF);
        var numFont = TryFindResource("NumberFont") as FontFamily;

        int n = _weekPoints.Length;
        double baseline = h - 1;
        double amp = Math.Max(1, h - 18);
        int max = Math.Max(1, _weekPoints.Max(p => p.Matches));
        double step = w / n;
        var pts = new Point[n];
        for (int i = 0; i < n; i++)
        {
            double x = step * (i + 0.5);
            double v = _weekPoints[i].Matches;
            pts[i] = new Point(x, v <= 0 ? baseline - 2 : baseline - amp * v / max);
        }

        // 悬停或选中的日期画一条竖向参考线（在曲线下方）
        int guide = _hoverWeekIndex >= 0 ? _hoverWeekIndex : _selectedWeekIndex;
        if (guide >= 0 && guide < n)
        {
            canvas.Children.Add(new ShapeLine
            {
                X1 = pts[guide].X,
                X2 = pts[guide].X,
                Y1 = pts[guide].Y,
                Y2 = baseline,
                Stroke = new SolidColorBrush(Color.FromArgb(0x66, glow.R, glow.G, glow.B)),
                StrokeThickness = 1,
                StrokeDashArray = new DoubleCollection { 2, 3 },
                IsHitTestVisible = false,
            });
        }

        bool hasData = _weekPoints.Any(p => p.Matches > 0);

        // 曲线下面积
        if (hasData)
        {
            var area = new StreamGeometry();
            using (var ctx = area.Open())
            {
                ctx.BeginFigure(new Point(pts[0].X, baseline), true, true);
                ctx.LineTo(pts[0], false, false);
                AddSmoothSegments(ctx, pts);
                ctx.LineTo(new Point(pts[n - 1].X, baseline), false, false);
            }
            area.Freeze();
            canvas.Children.Add(new ShapePath
            {
                Data = area,
                Fill = new LinearGradientBrush(
                    Color.FromArgb(0x52, accent.R, accent.G, accent.B),
                    Color.FromArgb(0x00, accent.R, accent.G, accent.B), 90),
                IsHitTestVisible = false,
            });
        }

        // 曲线本体
        var lineGeo = new StreamGeometry();
        using (var ctx = lineGeo.Open())
        {
            ctx.BeginFigure(pts[0], false, false);
            AddSmoothSegments(ctx, pts);
        }
        lineGeo.Freeze();
        canvas.Children.Add(new ShapePath
        {
            Data = lineGeo,
            Stroke = new SolidColorBrush(Color.FromArgb(hasData ? (byte)0xE6 : (byte)0x59, accent.R, accent.G, accent.B)),
            StrokeThickness = 2,
            StrokeLineJoin = PenLineJoin.Round,
            StrokeStartLineCap = PenLineCap.Round,
            StrokeEndLineCap = PenLineCap.Round,
            IsHitTestVisible = false,
        });

        // 数据点与顶部场次数字
        for (int i = 0; i < n; i++)
        {
            bool zero = _weekPoints[i].Matches <= 0;
            bool hot = i == _selectedWeekIndex || i == _hoverWeekIndex || i == n - 1;
            double cx = pts[i].X, cy = pts[i].Y;
            double r = zero ? 2.0 : hot ? 3.6 : 2.4;

            if (hot && !zero)
            {
                var halo = new ShapeEllipse
                {
                    Width = 16,
                    Height = 16,
                    Fill = new SolidColorBrush(Color.FromArgb(0x2E, glow.R, glow.G, glow.B)),
                    IsHitTestVisible = false,
                };
                Canvas.SetLeft(halo, cx - 8);
                Canvas.SetTop(halo, cy - 8);
                canvas.Children.Add(halo);
            }

            var dot = new ShapeEllipse
            {
                Width = r * 2,
                Height = r * 2,
                Fill = new SolidColorBrush(zero
                    ? Color.FromArgb(0x59, divider.R, divider.G, divider.B)
                    : hot ? glow : accent),
                IsHitTestVisible = false,
            };
            Canvas.SetLeft(dot, cx - r);
            Canvas.SetTop(dot, cy - r);
            canvas.Children.Add(dot);

            if (zero) continue;
            var tb = new TextBlock
            {
                Text = _weekPoints[i].Matches.ToString(),
                FontSize = 10.5,
                IsHitTestVisible = false,
            };
            if (numFont is not null) tb.FontFamily = numFont;
            tb.SetResourceReference(TextBlock.ForegroundProperty,
                i == n - 1 || i == _selectedWeekIndex ? "AccentGlow" : "TextSecondary");
            tb.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            Canvas.SetLeft(tb, cx - tb.DesiredSize.Width / 2);
            Canvas.SetTop(tb, Math.Max(0, cy - tb.DesiredSize.Height - 4));
            canvas.Children.Add(tb);
        }
    }

    /// <summary>Catmull-Rom 转三次贝塞尔，得到不过冲的平滑折线。</summary>
    private static void AddSmoothSegments(StreamGeometryContext ctx, IReadOnlyList<Point> pts)
    {
        for (int i = 0; i < pts.Count - 1; i++)
        {
            var p0 = i == 0 ? pts[0] : pts[i - 1];
            var p1 = pts[i];
            var p2 = pts[i + 1];
            var p3 = i + 2 < pts.Count ? pts[i + 2] : p2;
            var c1 = new Point(p1.X + (p2.X - p0.X) / 6, p1.Y + (p2.Y - p0.Y) / 6);
            var c2 = new Point(p2.X - (p3.X - p1.X) / 6, p2.Y - (p3.Y - p1.Y) / 6);
            ctx.BezierTo(c1, c2, p2, true, false);
        }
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
