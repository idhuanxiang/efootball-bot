using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.System;
using EfootballBot.Core.Tools;
using EfootballBot.Core.UI;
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
    // 今日数字的去重 key（W1）：只含今日四格数字；曲线 key 另算。
    // 分钟进位只改今日数字时走轻量路径，不停开场、不重建曲线。
    private string _homeTodayKey = "";
    private int _selectedWeekIndex = -1;
    // 曲线开场动画：每次进入首页播一次（本字段只守本次进首页，进首页时重置，见 EnterHomeStats）；
    // 进行中的 Storyboard（重建 / 切页时停掉，不残留）。
    private bool _weekLineIntroPlayedThisVisit;
    // 开场是否已真正 Begin（R1）：标志只在 sb.Begin() 执行的那一刻置位；
    // 等待中（200ms 尾巴 + 数 2 帧）被 Stop 掉时不消耗本次开场，下次重建还能播。
    private bool _weekLineIntroBegun;
    private Storyboard? _weekLineIntro;
    // 开场动画的进度驱动：一个 0→1 的 DoubleAnimation（带 EaseInOut 缓动）作用在这个 DP 上，
    // 回调里统一更新线 dashoffset、行走圆点位置、气泡文字——圆点全程贴在线的笔尖上。
    // （DoubleAnimationUsingPath 没有 EasingFunction，线与圆点各走各的缓动会错位，所以改走单进度驱动。）
    private static readonly DependencyProperty WeekLineIntroProgressProperty =
        DependencyProperty.Register(nameof(WeekLineIntroProgress), typeof(double), typeof(MainWindow),
            new PropertyMetadata(0.0, OnWeekLineIntroProgressChanged));
    private double WeekLineIntroProgress
    {
        get => (double)GetValue(WeekLineIntroProgressProperty);
        set => SetValue(WeekLineIntroProgressProperty, value);
    }
    // 进行中开场动画的绘制状态（进度回调读取；动画结束 / 停掉后清空，不留旧元素引用）。
    private PathGeometry? _weekIntroFlatGeo;
    private double _weekIntroTotalLen;
    private double[]? _weekIntroFracs;
    private DayStat[]? _weekIntroWeek;
    private System.Windows.Shapes.Path? _weekIntroLine;
    private System.Windows.Shapes.Path? _weekIntroHalo;
    private TranslateTransform? _weekIntroTravel;
    private TextBlock? _weekIntroBubbleText;
    private int _weekIntroBubbleIndex = -1;
    // 停动画时要一次性写终态的元素（进度回调与 Storyboard 子动画不覆盖它们，见 StopWeekLineIntro）。
    private System.Windows.Shapes.Path? _weekIntroFill;
    private Canvas? _weekIntroTraveler;
    private List<System.Windows.Shapes.Ellipse>? _weekIntroDots;
    private IReadOnlyList<TextBlock>? _weekIntroLabels;
    private Border? _weekIntroBubble;
    // 曲线绘图区顶部：给顶部场次数字留位（与 RefreshHomeStats 的 plotTop 同值）。
    private const double WeekPlotTop = 26;

    // 准星（W15 股票图样式）：吸附在最近一天的数据点上，只改已有元素位置，不重建曲线。
    // 开场等待/进行中 _weekLineIntro 非空，准星不出现；重建时 Children.Clear() 会丢弃元素，
    // 引用在 RefreshHomeStats 里随重建清掉，DrawWeekLine 重建后重新赋值。
    private Point[]? _weekLinePts;
    private DayStat[]? _weekLineWeek;
    private double _weekLinePlotTop;
    private double _weekLineBaselineY;
    private int _weekCrossIndex = -1;
    private System.Windows.Shapes.Line? _weekCrossLine;
    private System.Windows.Shapes.Ellipse? _weekCrossHalo;
    private System.Windows.Shapes.Ellipse? _weekCrossDot;
    private Border? _weekCrossCapsule;
    private TextBlock? _weekCrossCapsuleText;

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

    /// <summary>进入首页：本次进首页重播一次曲线开场动画。数据没变也强制重画，
    /// 否则 RefreshHomeStats 的去重 key 会直接返回，动画永远等不到第二次播放。</summary>
    private void EnterHomeStats()
    {
        _weekLineIntroPlayedThisVisit = false;
        _weekLineIntroBegun = false;
        _homeStatsKey = string.Empty;
        _homeTodayKey = string.Empty;
        RefreshHomeStats();
    }

    /// <summary>刷新首页四格今日数字 + 近 7 天柱图 + 「上次模块」；内容没变不重建。</summary>
    private void RefreshHomeStats()
    {
        if (TxtTodayMatches is null) return;
        var today = DateTime.Now.Date;
        var d = Daily.GetDay(today);
        var week = Daily.GetRecent(today, 7);
        string last = Daily.LastMode;
        // W1 拆 key：今日数字（场次/关键/满级/分钟）只影响四格文本；曲线只看近 7 天场次 +
        // 上次模块 + 选中天。分钟进位不再触发 StopWeekLineIntro + 全量重建，开场不会被截断。
        string todayKey = $"{d.Matches}|{d.KeyMatches}|{d.PlayersMaxed}|{(int)(d.Seconds / 60)}";
        string key = $"{string.Join(",", week.Select(w => w.Matches))}|{last}|{_selectedWeekIndex}";
        if (key == _homeStatsKey && todayKey == _homeTodayKey) return;
        bool curveChanged = key != _homeStatsKey;
        _homeStatsKey = key;
        _homeTodayKey = todayKey;

        TxtTodayMatches.Text = d.Matches.ToString();
        TxtTodayTime.Text = FormatDur(d.Seconds);
        RefreshHomeStatusCards();

        TxtTodayTimeLabel.Text = "运行时间";

        if (!curveChanged)
        {
            // 轻量路径：只改数字与汇总行（周总时长随今日分钟变），不碰画布与开场。
            UpdateHomeWeekSummary(week, today);
            RefreshStatusBar();
            RefreshWeekCrosshairCapsule();
            return;
        }

        StopWeekLineIntro();
        HomeWeekBars.Children.Clear();
        CvWeekLine.Children.Clear();
        ClearWeekCrosshairRefs();
        int max = Math.Max(1, week.Max(w => w.Matches));
        if (_selectedWeekIndex >= week.Length) _selectedWeekIndex = -1;

        var numFont = TryFindResource("NumberFont") as FontFamily;
        var glowColor = (TryFindResource("AccentGlow") as SolidColorBrush)?.Color ?? Color.FromRgb(0xC0, 0x84, 0xFC);
        var accentColor = (TryFindResource("Accent") as SolidColorBrush)?.Color ?? Color.FromRgb(0x8B, 0x5C, 0xF6);

        // 折线点位：x 取列中心，y 按场次映射到 plotTop..plotBottom。
        // plotTop = 26：给顶部场次数字留位；plotBottom = 高 - 26：底部 22 留给星期行。
        double cw = CvWeekLine.ActualWidth;
        double ch = CvWeekLine.ActualHeight;
        var pts = new Point[week.Length];
        if (cw >= 10 && ch >= 10)
        {
            double plotTop = WeekPlotTop, plotBottom = ch - 26;
            for (int i = 0; i < week.Length; i++)
                pts[i] = new Point((i + 0.5) * cw / week.Length,
                                   plotBottom - (plotBottom - plotTop) * week[i].Matches / max);
        }

        var countLabels = new List<TextBlock>();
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
                Margin = new Thickness(2, 0, 2, 0),
                Padding = new Thickness(4, 4, 4, 4),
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
            cell.RowDefinitions.Add(new RowDefinition { Height = new GridLength(22) });

            var countTb = new TextBlock
            {
                Text = w.Matches > 0 ? w.Matches.ToString() : "",
                FontSize = Typography.Size10_5,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 0, 0, 2),
            };
            if (numFont is not null) countTb.FontFamily = numFont;
            countTb.SetResourceReference(TextBlock.ForegroundProperty, isToday || isSelected ? "AccentGlow" : "TextSecondary");
            Grid.SetRow(countTb, 0);
            countLabels.Add(countTb);

            // 柱子已删（改曲线图）：中间那行空着，只起占位作用，线画在 CvWeekLine 上。

            var dayTb = new TextBlock
            {
                Text = isToday ? "今天" : dayName,
                FontSize = Typography.Size11,
                FontWeight = isToday || isSelected ? FontWeights.SemiBold : FontWeights.Normal,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Bottom,
            };
            dayTb.SetResourceReference(TextBlock.ForegroundProperty,
                isToday ? "AccentGlow" : isSelected ? "TextPrimary" : "TextMuted");
            Grid.SetRow(dayTb, 2);

            cell.Children.Add(countTb);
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

        // 画线（循环结束后，汇总行之前）
        if (pts.Length >= 2 && cw >= 10 && ch >= 10)
            DrawWeekLine(pts, WeekPlotTop, ch - 26, accentColor, glowColor, week, countLabels);

        UpdateHomeWeekSummary(week, today);

        string? name = string.IsNullOrEmpty(last) ? null : BotModuleCatalog.Find(last)?.DisplayName;
        TxtHomeLast.Text = name is null ? "上次：暂无记录，先选一个模块开始" : $"上次：{name}";
        RefreshHomeQuickStartButtons();
        RefreshStatusBar(); // 状态栏的「今日已挂机」随汇总刷新
    }

    /// <summary>停掉正在跑的曲线开场动画（重建 / 切页离开时调用，不让 Storyboard 在已丢弃的元素上残留）。
    /// Stop 会把动画属性打回基础值（面积 0、圆点缩 0、标签 0、线 dashoffset 回满程），而进度回调
    /// 的守卫在引用清掉后会拦住更新，所以顺序必须是：先 Stop、再把终态直接写死到元素上、最后清引用。
    /// 重建路径（RefreshHomeStats 开头）随后就清掉重建，置终态在那条路径无害。</summary>
    private void StopWeekLineIntro()
    {
        if (_weekLineIntro is null) return;
        var sb = _weekLineIntro;
        _weekLineIntro = null;
        // R1：只有真正 Begin 过的开场才算“已播”；等待中（200ms 尾巴 + 数 2 帧）被杀时
        // 标志保持 false，下次重建还能播，不会把本次进首页的开场永久消耗掉。
        bool begun = _weekLineIntroBegun;
        _weekLineIntroBegun = false;
        try { sb.Stop(); } catch { /* 已卸载：直接丢弃 */ }
        FinishWeekLineIntro();
        ClearWeekIntroState();
        if (!begun) _weekLineIntroPlayedThisVisit = false;
    }

    /// <summary>首页「近 7 天」汇总行：选中某天显示那天，否则显示周总计。W1 轻量路径与全量重建共用。</summary>
    private void UpdateHomeWeekSummary(DayStat[] week, DateTime today)
    {
        if (TxtHomeWeekSummary is null) return;
        if (_selectedWeekIndex >= 0 && _selectedWeekIndex < week.Length)
        {
            var sw = week[_selectedWeekIndex];
            var sday = today.AddDays(_selectedWeekIndex - (week.Length - 1));
            TxtHomeWeekSummary.Text = $"{sday:MM-dd} {WeekDayCn(sday.DayOfWeek)} · {sw.Matches} 场 · {FormatDur(sw.Seconds)}";
            TxtHomeWeekSummary.SetResourceReference(TextBlock.ForegroundProperty, "TextPrimary");
        }
        else
        {
            int weekMatches = week.Sum(w => w.Matches);
            double weekSeconds = week.Sum(w => w.Seconds);
            TxtHomeWeekSummary.Text = weekMatches == 0 ? "暂无记录" : $"共 {weekMatches} 场 · {FormatDur(weekSeconds)}";
            TxtHomeWeekSummary.SetResourceReference(TextBlock.ForegroundProperty, "TextMuted");
        }
    }

    /// <summary>准星胶囊文字：与汇总行同一格式（日期 + 场次 + 时长，不新造格式）。</summary>
    private string WeekCrosshairText(int index)
    {
        var w = _weekLineWeek![index];
        var day = DateTime.Now.Date.AddDays(index - (_weekLineWeek.Length - 1));
        return $"{day:MM-dd} {WeekDayCn(day.DayOfWeek)} · {w.Matches} 场 · {FormatDur(w.Seconds)}";
    }

    /// <summary>准星胶囊定位：居中于数据点上方 34px，左右按当前画布宽夹紧，顶部不超画布上缘。</summary>
    private void PositionWeekCrosshairCapsule()
    {
        if (_weekCrossCapsule is null || _weekLinePts is null || CvWeekLine is null) return;
        int i = _weekCrossIndex;
        if (i < 0 || i >= _weekLinePts.Length) return;
        _weekCrossCapsule.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        double w = _weekCrossCapsule.DesiredSize.Width;
        double cw = CvWeekLine.ActualWidth;
        double left = Math.Clamp(_weekLinePts[i].X - w / 2, 0, Math.Max(0, cw - w));
        double top = Math.Max(0, _weekLinePts[i].Y - 34);
        Canvas.SetLeft(_weekCrossCapsule, left);
        Canvas.SetTop(_weekCrossCapsule, top);
    }

    /// <summary>准星显示到指定数据点：只改已有线/点/胶囊的位置与文字，不重建曲线。</summary>
    private void ShowWeekCrosshair(int index)
    {
        if (_weekCrossLine is null || _weekCrossHalo is null || _weekCrossDot is null
            || _weekCrossCapsule is null || _weekCrossCapsuleText is null
            || _weekLinePts is null || _weekLineWeek is null) return;
        _weekCrossIndex = index;
        var pt = _weekLinePts[index];
        _weekCrossLine.X1 = pt.X;
        _weekCrossLine.X2 = pt.X;
        _weekCrossLine.Y1 = _weekLinePlotTop;
        _weekCrossLine.Y2 = _weekLineBaselineY;
        Canvas.SetLeft(_weekCrossHalo, pt.X - 9);
        Canvas.SetTop(_weekCrossHalo, pt.Y - 9);
        Canvas.SetLeft(_weekCrossDot, pt.X - 5.5);
        Canvas.SetTop(_weekCrossDot, pt.Y - 5.5);
        _weekCrossCapsuleText.Text = WeekCrosshairText(index);
        PositionWeekCrosshairCapsule();
        _weekCrossLine.Visibility = Visibility.Visible;
        _weekCrossHalo.Visibility = Visibility.Visible;
        _weekCrossDot.Visibility = Visibility.Visible;
        _weekCrossCapsule.Visibility = Visibility.Visible;
    }

    private void HideWeekCrosshair()
    {
        _weekCrossIndex = -1;
        if (_weekCrossLine is not null) _weekCrossLine.Visibility = Visibility.Collapsed;
        if (_weekCrossHalo is not null) _weekCrossHalo.Visibility = Visibility.Collapsed;
        if (_weekCrossDot is not null) _weekCrossDot.Visibility = Visibility.Collapsed;
        if (_weekCrossCapsule is not null) _weekCrossCapsule.Visibility = Visibility.Collapsed;
    }

    /// <summary>重建时清掉准星引用（Children.Clear() 已丢弃元素，旧引用不能再碰）。</summary>
    private void ClearWeekCrosshairRefs()
    {
        _weekCrossIndex = -1;
        _weekCrossLine = null;
        _weekCrossHalo = null;
        _weekCrossDot = null;
        _weekCrossCapsule = null;
        _weekCrossCapsuleText = null;
        _weekLinePts = null;
        _weekLineWeek = null;
    }

    /// <summary>轻量刷新时若准星正停在某天，同步胶囊文字（今日分钟进位会改时长，鼠标不动也要跟上）。</summary>
    private void RefreshWeekCrosshairCapsule()
    {
        if (_weekCrossIndex < 0 || _weekCrossCapsuleText is null || _weekLineWeek is null) return;
        _weekCrossCapsuleText.Text = WeekCrosshairText(_weekCrossIndex);
        PositionWeekCrosshairCapsule();
    }

    /// <summary>准星跟随（W15）：鼠标在图表区移动时吸附到最近一天的数据点，不插值；
    /// 只改已有线/点/胶囊的位置，不重建曲线。开场等待/进行中（_weekLineIntro 非空）不出现；
    /// 减弱动态开时 _weekLineIntro 为空，准星照常可用（鼠标操作不是定时动画）。</summary>
    private void WeekLineGrid_MouseMove(object sender, MouseEventArgs e)
    {
        if (_weekLineIntro is not null) return;
        if (_weekLinePts is null || _weekLineWeek is null || CvWeekLine is null) return;
        if (!CvWeekLine.IsVisible) return;
        var p = e.GetPosition(CvWeekLine);
        if (p.X < 0 || p.X > CvWeekLine.ActualWidth || p.Y < 0 || p.Y > CvWeekLine.ActualHeight)
        {
            HideWeekCrosshair();
            return;
        }
        int best = 0;
        double bestD = double.MaxValue;
        for (int i = 0; i < _weekLinePts.Length; i++)
        {
            double d = Math.Abs(_weekLinePts[i].X - p.X);
            if (d < bestD) { bestD = d; best = i; }
        }
        ShowWeekCrosshair(best);
    }

    private void WeekLineGrid_MouseLeave(object sender, MouseEventArgs e) => HideWeekCrosshair();

    /// <summary>把开场动画涉及的全部属性一次性置为终态（线画满、面积/圆点/标签全显、行走圆点隐藏）。</summary>
    private void FinishWeekLineIntro()
    {
        if (_weekIntroLine is not null)
        {
            _weekIntroLine.StrokeDashArray = new DoubleCollection();
            _weekIntroLine.StrokeDashOffset = 0;
        }
        if (_weekIntroHalo is not null)
        {
            _weekIntroHalo.StrokeDashArray = new DoubleCollection();
            _weekIntroHalo.StrokeDashOffset = 0;
        }
        if (_weekIntroFill is not null) _weekIntroFill.Opacity = 1;
        if (_weekIntroDots is not null)
            foreach (var dot in _weekIntroDots)
                if (dot.RenderTransform is ScaleTransform st) { st.ScaleX = 1; st.ScaleY = 1; }
        if (_weekIntroLabels is not null)
            foreach (var label in _weekIntroLabels) label.Opacity = 1;
        if (_weekIntroTraveler is not null) _weekIntroTraveler.Visibility = Visibility.Collapsed;
    }

    /// <summary>清掉开场动画的进度回调状态（动画结束 / 停掉后调用，不留旧元素引用）。</summary>
    private void ClearWeekIntroState()
    {
        _weekIntroFlatGeo = null;
        _weekIntroFracs = null;
        _weekIntroWeek = null;
        _weekIntroLine = null;
        _weekIntroHalo = null;
        _weekIntroTravel = null;
        _weekIntroBubbleText = null;
        _weekIntroBubbleIndex = -1;
        _weekIntroFill = null;
        _weekIntroTraveler = null;
        _weekIntroDots = null;
        _weekIntroLabels = null;
        _weekIntroBubble = null;
    }

    /// <summary>开场动画进度回调：按同一进度统一更新线 dashoffset、行走圆点位置、气泡文字。</summary>
    private static void OnWeekLineIntroProgressChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is MainWindow w) w.UpdateWeekLineIntro((double)e.NewValue);
    }

    private void UpdateWeekLineIntro(double progress)
    {
        // 动画已停 / 已结束：不碰旧元素（Stop 时 DP 会弹回基值 0，会再触发一次回调）。
        if (_weekLineIntro is null) return;
        if (_weekIntroFlatGeo is null || _weekIntroLine is null || _weekIntroHalo is null
            || _weekIntroTravel is null || _weekIntroBubbleText is null
            || _weekIntroFracs is null || _weekIntroWeek is null) return;
        progress = Math.Clamp(progress, 0, 1);
        double offset = _weekIntroTotalLen * (1 - progress);
        _weekIntroLine.StrokeDashOffset = offset;
        _weekIntroHalo.StrokeDashOffset = offset;
        _weekIntroFlatGeo.GetPointAtFractionLength(progress, out Point pt, out _);
        _weekIntroTravel.X = pt.X;
        _weekIntroTravel.Y = pt.Y;
        if (_weekIntroBubble is not null && CvWeekLine is not null)
        {
            // 气泡跟圆点走：每帧按当前画布宽重夹紧，窗口窄时也不超左右缘、不顶出画布上缘。
            var (bubbleLeft, bubbleTop) = ClampWeekBubbleOffset(pt, CvWeekLine.ActualWidth);
            Canvas.SetLeft(_weekIntroBubble, bubbleLeft);
            Canvas.SetTop(_weekIntroBubble, bubbleTop);
        }
        int idx = 0;
        for (int i = 0; i < _weekIntroFracs.Length; i++)
            if (progress + 1e-6 >= _weekIntroFracs[i]) idx = i;
        if (idx == _weekIntroBubbleIndex) return;
        _weekIntroBubbleIndex = idx;
        _weekIntroBubbleText.Text = $"{_weekIntroWeek[idx].Matches} 场";
    }

    /// <summary>量一下展平后的折线总长，以及各数据点在折线上的弧长占比（气泡文字与圆点弹出用）。
    /// WPF 的 PathGeometry 没有 GetTotalLength，自己沿折线把相邻点距离加起来；
    /// 数据点就是折线的顶点（贝塞尔端点展平后保留），找最近的顶点下标即可。</summary>
    private static (double totalLen, double[] fracs) MeasureWeekLine(PathGeometry flatGeo, Point[] pts)
    {
        var poly = new List<Point>();
        foreach (PathFigure fig in flatGeo.Figures)
        {
            poly.Add(fig.StartPoint);
            foreach (PathSegment seg in fig.Segments)
            {
                switch (seg)
                {
                    case PolyLineSegment pls:
                        poly.AddRange(pls.Points);
                        break;
                    case LineSegment ls:
                        poly.Add(ls.Point);
                        break;
                    case BezierSegment bz:
                        poly.Add(bz.Point3); // 展平后不应出现，兜底按端点算
                        break;
                    case QuadraticBezierSegment qb:
                        poly.Add(qb.Point2);
                        break;
                    case ArcSegment arc:
                        poly.Add(arc.Point);
                        break;
                }
            }
        }
        var cum = new double[poly.Count];
        double total = 0;
        for (int i = 1; i < poly.Count; i++)
        {
            total += (poly[i] - poly[i - 1]).Length;
            cum[i] = total;
        }
        var fracs = new double[pts.Length];
        for (int i = 0; i < pts.Length; i++)
        {
            int best = 0;
            double bestD = double.MaxValue;
            for (int j = 0; j < poly.Count; j++)
            {
                double d = (poly[j] - pts[i]).LengthSquared;
                if (d < bestD) { bestD = d; best = j; }
            }
            fracs[i] = total > 0 ? cum[best] / total : 0;
        }
        return (total, fracs);
    }

    /// <summary>气泡偏移夹紧：气泡 44 宽、想居中于圆点、上方 40px；窗口窄时末点超右缘、
    /// 首点超左缘，最大值那天顶到 y=-14 压住上方数字行。左右按当前画布宽夹紧（画布比气泡
    /// 还窄时退到左缘贴 0），顶部不超出画布上缘。</summary>
    private static (double left, double top) ClampWeekBubbleOffset(Point pt, double canvasWidth)
    {
        double minLeft = -pt.X;
        double maxLeft = Math.Max(minLeft, canvasWidth - 44 - pt.X);
        double left = Math.Clamp(-22, minLeft, maxLeft);
        double top = Math.Max(-40, -pt.Y);
        return (left, top);
    }

    /// <summary>近 7 天曲线：水平切线三次贝塞尔平滑折线 + 面积填充 + 圆点 + 描绘展开。
    /// 平滑算法：控制点只水平拉（c1=(x_i+0.35dx, y_i)，c2=(x_{i+1}-0.35dx, y_{i+1})），
    /// 曲线过全部数据点、y 不超出数据范围，不会像 Catmull-Rom 那样在 0 场日附近越界。
    /// 面积填充（W15 已有，沿用）：沿曲线向下的 Accent 渐变（上 0x48 → 下 0x04 至底部接近透明），
    /// 复用现有线条色，深/浅主题共用，不写死只适合深色的颜色。
    /// 准星（W15 股票图样式）：鼠标在图表上移动时，垂直虚线 + 发光圆点吸附在最近一天的数据点上，
    /// 顶部等宽字体胶囊同步显示该天日期/场次/时长；只改已有元素位置，不重建曲线，不新增 BlurEffect。
    /// 开场描绘期间准星不出现（_weekLineIntro 非空即拦住），描绘结束后圆点停在最后一天、准星接管。
    /// 开场动画（每次进入首页播一次）：线与光晕 1000ms 从左往右描出，行走圆点带着
    /// 数值气泡沿同一几何走，面积从 35% 处淡入，7 个圆点依次弹出，数字标签末尾淡入。
    /// 减弱动态开时全部跳过、一次画到终态；已起播的开场被重建打断后不再重播。
    /// 画法照搬 ConnectionOverlay.DrawSpark（StreamGeometry + Freeze）。</summary>
    private void DrawWeekLine(Point[] pts, double plotTop, double baselineY, Color accent, Color glow,
                              DayStat[] week, IReadOnlyList<TextBlock> countLabels)
    {
        // 兜底：控制点 y 夹紧到绘图区（水平切线算法的控制点 y 本来就等于端点 y，不会越界）。
        var clamped = new Point[pts.Length];
        for (int i = 0; i < pts.Length; i++)
            clamped[i] = new Point(pts[i].X, Math.Clamp(pts[i].Y, plotTop, baselineY));
        pts = clamped;
        // W15：准星吸附用——记下本次曲线的点位/数据与绘图区上下界（重建时 RefreshHomeStats 先清引用）。
        _weekLinePts = pts;
        _weekLineWeek = week;
        _weekLinePlotTop = plotTop;
        _weekLineBaselineY = baselineY;

        var lineGeo = new StreamGeometry();
        var fillGeo = new StreamGeometry();
        using (var lctx = lineGeo.Open())
        using (var fctx = fillGeo.Open())
        {
            lctx.BeginFigure(pts[0], false, false);
            fctx.BeginFigure(new Point(pts[0].X, baselineY), true, true);
            fctx.LineTo(pts[0], false, false);
            for (int i = 0; i < pts.Length - 1; i++)
            {
                double k = (pts[i + 1].X - pts[i].X) * 0.35;
                Point c1 = new Point(pts[i].X + k, pts[i].Y);
                Point c2 = new Point(pts[i + 1].X - k, pts[i + 1].Y);
                lctx.BezierTo(c1, c2, pts[i + 1], true, false);
                fctx.BezierTo(c1, c2, pts[i + 1], false, false);
            }
            fctx.LineTo(new Point(pts[^1].X, baselineY), false, false);
        }
        lineGeo.Freeze();
        fillGeo.Freeze();

        var fillBrush = new LinearGradientBrush(
            Color.FromArgb(0x48, accent.R, accent.G, accent.B),
            Color.FromArgb(0x04, accent.R, accent.G, accent.B),
            new Point(0, 0), new Point(0, 1));
        fillBrush.Freeze();
        var fillPath = new System.Windows.Shapes.Path { Data = fillGeo, Fill = fillBrush };

        // 光晕：同几何、粗 5px、Accent 色、透明度 0.3（不新增 BlurEffect）
        var haloBrush = new SolidColorBrush(accent);
        haloBrush.Freeze();
        var haloPath = new System.Windows.Shapes.Path
        {
            Data = lineGeo, Stroke = haloBrush, StrokeThickness = 6, Opacity = 0.35,
            StrokeLineJoin = PenLineJoin.Round,
            StrokeStartLineCap = PenLineCap.Round,
            StrokeEndLineCap = PenLineCap.Round,
        };

        // 主线：2px、紫色渐变 #C084FC → #8B5CF6
        var lineBrush = new LinearGradientBrush(glow, accent, new Point(0, 0), new Point(1, 0));
        lineBrush.Freeze();
        var linePath = new System.Windows.Shapes.Path
        {
            Data = lineGeo, Stroke = lineBrush, StrokeThickness = 2.5,
            StrokeLineJoin = PenLineJoin.Round,
            StrokeStartLineCap = PenLineCap.Round,
            StrokeEndLineCap = PenLineCap.Round,
        };

        CvWeekLine.Children.Add(fillPath);
        CvWeekLine.Children.Add(haloPath);
        CvWeekLine.Children.Add(linePath);

        // 圆点：今日/选中更大更亮，0 场那天用淡色点，线不断
        var dots = new List<System.Windows.Shapes.Ellipse>(pts.Length);
        for (int i = 0; i < pts.Length; i++)
        {
            bool hot = i == week.Length - 1 || i == _selectedWeekIndex;
            bool empty = week[i].Matches == 0;
            double r = hot ? 5.5 : 4;
            var dot = new System.Windows.Shapes.Ellipse
            {
                Width = r * 2,
                Height = r * 2,
                Fill = new SolidColorBrush(empty ? Color.FromArgb(0x59, 0xFF, 0xFF, 0xFF)
                                                 : hot ? glow : accent),
                Stroke = hot ? new SolidColorBrush(Color.FromArgb(0xD9, 0xFF, 0xFF, 0xFF)) : null,
                StrokeThickness = hot ? 1.5 : 0,
            };
            Canvas.SetLeft(dot, pts[i].X - r);
            Canvas.SetTop(dot, pts[i].Y - r);
            CvWeekLine.Children.Add(dot);
            dots.Add(dot);
        }

        // 准星（W15）：垂直虚线 + 发光圆点 + 顶部等宽胶囊，初始隐藏，鼠标移动时吸附到最近数据点。
        // 与开场描绘共用同一条线色（accent/glow），虚线用 AccentGlow token 跟随主题，
        // 胶囊沿用开场气泡的深底白字（深/浅主题下都看得清）；不新增 BlurEffect。
        var crossLine = new System.Windows.Shapes.Line
        {
            StrokeThickness = 1,
            StrokeDashArray = new DoubleCollection { 4, 3 },
            Opacity = 0.8,
            Visibility = Visibility.Collapsed,
            IsHitTestVisible = false,
        };
        crossLine.SetResourceReference(System.Windows.Shapes.Shape.StrokeProperty, "AccentGlow");
        var crossHalo = new System.Windows.Shapes.Ellipse
        {
            Width = 18, Height = 18,
            Fill = new SolidColorBrush(Color.FromArgb(0x40, accent.R, accent.G, accent.B)),
            Visibility = Visibility.Collapsed,
            IsHitTestVisible = false,
        };
        var crossDot = new System.Windows.Shapes.Ellipse
        {
            Width = 11, Height = 11, Fill = Brushes.White,
            Stroke = new SolidColorBrush(glow), StrokeThickness = 2,
            Visibility = Visibility.Collapsed,
            IsHitTestVisible = false,
        };
        var crossCapsuleText = new TextBlock
        {
            FontSize = Typography.Size11, FontWeight = FontWeights.SemiBold,
            Foreground = Brushes.White,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        };
        var crossNumFont = TryFindResource("NumberFont") as FontFamily;
        if (crossNumFont is not null) crossCapsuleText.FontFamily = crossNumFont;
        var crossCapsule = new Border
        {
            Height = 20, CornerRadius = new CornerRadius(10),
            Padding = new Thickness(8, 0, 8, 0),
            Background = new SolidColorBrush(Color.FromArgb(0xF2, 0x12, 0x12, 0x1A)),
            BorderBrush = new SolidColorBrush(Color.FromArgb(0x4D, 0xFF, 0xFF, 0xFF)),
            BorderThickness = new Thickness(1),
            Visibility = Visibility.Collapsed,
            IsHitTestVisible = false,
            Child = crossCapsuleText,
        };
        CvWeekLine.Children.Add(crossLine);
        CvWeekLine.Children.Add(crossHalo);
        CvWeekLine.Children.Add(crossDot);
        CvWeekLine.Children.Add(crossCapsule);
        _weekCrossLine = crossLine;
        _weekCrossHalo = crossHalo;
        _weekCrossDot = crossDot;
        _weekCrossCapsule = crossCapsule;
        _weekCrossCapsuleText = crossCapsuleText;

        // 开场动画：每次进入首页播一次（进首页时重置标志，见 EnterHomeStats）。
        // 已起播的开场被重建打断后不再重播；尚在等待起播时被打断不消耗本次开场，下次重建还能播（R1）。
        // 减弱动态开时直接显示终态；画布不可见时不消耗这一次。
        PathGeometry flatGeo = lineGeo.GetFlattenedPathGeometry();
        (double totalLen, double[] pointFracs) = MeasureWeekLine(flatGeo, pts);
        // R1：这里只决定“是否建开场”，不置标志——减弱动态开、画布不可见、画布还没量出尺寸时
        // 直接返回，本次开场不被消耗（之后 SizeChanged 重画时还能播）；标志在真正 Begin 时才置位。
        bool playIntro = !_weekLineIntroPlayedThisVisit && MotionGate.AnimationsEnabled
                         && CvWeekLine.IsVisible && totalLen >= 1;
        if (!playIntro) return;
        // R1：标志不在这里置位——开场要等 200ms 尾巴 + 数满 2 帧才 Begin，
        // 在这里置位会被等待窗口内的 RefreshHomeStats 永久消耗掉。
        // 置位点在 BeginWeekLineIntroWhenPresented 里 sb.Begin() 真正执行的那一刻。

        // 柔和缓动：直接复用 MotionGate.EaseOut()（CubicEase EaseInOut，方法名未改）；
        // 不另造缓动，MotionGate 没就位时它回落为旧值也不影响编译。
        var ease = MotionGate.EaseOut();
        var sb = new Storyboard();
        const double introMs = 1000;

        // 1. 线与光晕描绘展开：dashoffset 由下面的进度动画统一驱动（totalLen → 0，1000ms），
        //    不再各建 DoubleAnimation——线与圆点必须共用同一个缓动后的进度，否则会错位。
        linePath.StrokeDashArray = new DoubleCollection { totalLen };
        linePath.StrokeDashOffset = totalLen;
        haloPath.StrokeDashArray = new DoubleCollection { totalLen };
        haloPath.StrokeDashOffset = totalLen;

        // 2. 面积淡入：从 35% 处开始，300ms
        fillPath.Opacity = 0;
        var areaFade = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(300))
        {
            BeginTime = TimeSpan.FromMilliseconds(introMs * 0.35),
            EasingFunction = ease,
        };
        Storyboard.SetTarget(areaFade, fillPath);
        Storyboard.SetTargetProperty(areaFade, new PropertyPath(UIElement.OpacityProperty));
        sb.Children.Add(areaFade);

        // 3. 行走圆点 + 数值气泡：沿同一几何走 1000ms，与描绘同步
        var travelTransform = new TranslateTransform(pts[0].X, pts[0].Y);
        var traveler = new Canvas { IsHitTestVisible = false, RenderTransform = travelTransform };
        var travelerHalo = new System.Windows.Shapes.Ellipse
        {
            Width = 20, Height = 20,
            Fill = new SolidColorBrush(Color.FromArgb(0x40, accent.R, accent.G, accent.B)),
        };
        Canvas.SetLeft(travelerHalo, -10);
        Canvas.SetTop(travelerHalo, -10);
        var travelerDot = new System.Windows.Shapes.Ellipse
        {
            Width = 11, Height = 11, Fill = Brushes.White,
            Stroke = new SolidColorBrush(glow), StrokeThickness = 2.5,
        };
        Canvas.SetLeft(travelerDot, -5.5);
        Canvas.SetTop(travelerDot, -5.5);
        var bubble = new Border
        {
            Width = 44, Height = 20, CornerRadius = new CornerRadius(10),
            Background = new SolidColorBrush(Color.FromArgb(0xF2, 0x12, 0x12, 0x1A)),
            BorderBrush = new SolidColorBrush(Color.FromArgb(0x4D, 0xFF, 0xFF, 0xFF)),
            BorderThickness = new Thickness(1),
        };
        var bubbleText = new TextBlock
        {
            Text = $"{week[0].Matches} 场",
            FontSize = Typography.Size11, FontWeight = FontWeights.SemiBold,
            Foreground = Brushes.White,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        };
        bubble.Child = bubbleText;
        var (bubbleLeft, bubbleTop) = ClampWeekBubbleOffset(pts[0], CvWeekLine.ActualWidth);
        Canvas.SetLeft(bubble, bubbleLeft);
        Canvas.SetTop(bubble, bubbleTop);
        traveler.Children.Add(travelerHalo);
        traveler.Children.Add(travelerDot);
        traveler.Children.Add(bubble);
        CvWeekLine.Children.Add(traveler);

        // 3b. 进度驱动：一个 0→1 的 DoubleAnimation（带 EaseInOut 缓动）作用在进度 DP 上，
        //     回调里统一更新线 dashoffset、行走圆点位置、气泡文字，圆点全程贴在线的笔尖上。
        _weekIntroFlatGeo = flatGeo;
        _weekIntroTotalLen = totalLen;
        _weekIntroFracs = pointFracs;
        _weekIntroWeek = week;
        _weekIntroLine = linePath;
        _weekIntroHalo = haloPath;
        _weekIntroTravel = travelTransform;
        _weekIntroBubbleText = bubbleText;
        _weekIntroBubbleIndex = -1;
        _weekIntroFill = fillPath;
        _weekIntroTraveler = traveler;
        _weekIntroDots = dots;
        _weekIntroLabels = countLabels;
        _weekIntroBubble = bubble;
        var progress = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(introMs))
        {
            EasingFunction = ease,
        };
        Storyboard.SetTarget(progress, this);
        Storyboard.SetTargetProperty(progress, new PropertyPath(WeekLineIntroProgressProperty));
        sb.Children.Add(progress);

        // 4. 气泡文字：由进度回调按弧长占比切换（见 UpdateWeekLineIntro），不用关键帧——
        //    关键帧按 x 占比估算到达时间，与线上实际位置对不上。

        // 5. 7 个静态圆点：行走圆点经过时依次弹出，200ms
        for (int i = 0; i < dots.Count; i++)
        {
            double frac = pointFracs[i];
            dots[i].RenderTransform = new ScaleTransform(0, 0);
            dots[i].RenderTransformOrigin = new Point(0.5, 0.5);
            foreach (var prop in new[] { "(UIElement.RenderTransform).(ScaleTransform.ScaleX)",
                                         "(UIElement.RenderTransform).(ScaleTransform.ScaleY)" })
            {
                var pop = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(200))
                {
                    BeginTime = TimeSpan.FromMilliseconds(introMs * frac),
                    EasingFunction = ease,
                };
                Storyboard.SetTarget(pop, dots[i]);
                Storyboard.SetTargetProperty(pop, new PropertyPath(prop));
                sb.Children.Add(pop);
            }
        }

        // 6. 数字标签：开场完成后再淡入，150ms——行走气泡在 1000ms 瞬间隐藏（见 6b），
        //    不再盖住正在淡入的峰值日数字（旧设计 0.8×750ms 开始会与气泡重叠约 150ms）。
        foreach (var label in countLabels)
        {
            label.Opacity = 0;
            var labFade = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(150))
            {
                BeginTime = TimeSpan.FromMilliseconds(introMs),
                EasingFunction = ease,
            };
            Storyboard.SetTarget(labFade, label);
            Storyboard.SetTargetProperty(labFade, new PropertyPath(UIElement.OpacityProperty));
            sb.Children.Add(labFade);
        }

        // 6b. 行走圆点在开场完成瞬间（1000ms）隐藏：数字标签同在 1000ms 开始淡入，
        //     气泡已不在，不会盖住峰值日的数字。Storyboard 因此跑到 1150ms 才 Completed，
        //     Completed 里再收一次尾（已隐藏则无操作）；
        //     中途 Stop 时 FinishWeekLineIntro 同样收尾。
        var hideTraveler = new ObjectAnimationUsingKeyFrames
        {
            BeginTime = TimeSpan.FromMilliseconds(introMs),
        };
        hideTraveler.KeyFrames.Add(new DiscreteObjectKeyFrame(Visibility.Collapsed, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        Storyboard.SetTarget(hideTraveler, traveler);
        Storyboard.SetTargetProperty(hideTraveler, new PropertyPath(UIElement.VisibilityProperty));
        sb.Children.Add(hideTraveler);

        sb.Completed += (_, _) =>
        {
            traveler.Visibility = Visibility.Collapsed;
            if (ReferenceEquals(_weekLineIntro, sb)) _weekLineIntro = null;
            ClearWeekIntroState();
        };
        // R1：新开场尚未 Begin（等待中被 Stop 不消耗标志，见 StopWeekLineIntro）。
        _weekLineIntroBegun = false;
        _weekLineIntro = sb;
        BeginWeekLineIntroWhenPresented(sb);
    }

    // 交错尾巴：开场在切页淡入结束（280ms，ScheduleDeferredEnter）时才重建，
    // 而曲线所在卡片是首页 StackPanel 第 5 个直接子元素、交错延迟 160ms、
    // 淡入 160→440ms；从重建时刻算交错还剩 160ms，留 40ms 余量再起，
    // 开场不再与卡片淡入重叠。
    private const int WeekLineIntroStaggerTailMs = 200;

    // 首帧已呈现后再起：数渲染帧，不数队列空闲。
    // ApplicationIdle 只是“消息队列排空”，渲染合成与 DWM 呈现是异步的，
    // Win11 窗口出现动画约 200–400ms，队列空闲时首帧未必已上屏。
    // 这里等交错尾巴走完后，在 CompositionTarget.Rendering 上数到 2 帧
    // 已渲染才 Begin——每帧都是一次真实渲染通道。
    // 窗口静止不再自然出帧时，定时器到点主动失效一次画布逼出一帧，
    // 回调里再续一帧，保证能数到 2 帧，不会无限等下去。
    // 中途切走 / 重建时 StopWeekLineIntro 已把 _weekLineIntro 置空，
    // 守卫会拦住并退订，不会误播。
    private const int WeekLineIntroPresentedFrames = 2;

    private void BeginWeekLineIntroWhenPresented(Storyboard sb)
    {
        int frames = 0;
        EventHandler? onRendering = null;
        DispatcherTimer? timer = null;
        void Cleanup()
        {
            timer?.Stop();
            if (onRendering is not null) CompositionTarget.Rendering -= onRendering;
            onRendering = null;
        }
        onRendering = (_, _) =>
        {
            if (!ReferenceEquals(_weekLineIntro, sb) || IsWindowClosing || !IsLoaded) { Cleanup(); return; }
            if (timer?.IsEnabled == true) return; // 尾巴未走完：只等，不计数
            if (++frames < WeekLineIntroPresentedFrames)
            {
                CvWeekLine?.InvalidateVisual(); // 续一帧，保证能数到第 2 帧
                return;
            }
            Cleanup();
            // R1 附带：2 帧数满后画布已空/不可见，既不 Begin 也不留残留——
            // 走 StopWeekLineIntro 收尾（置终态、清引用、标志保持 false），本次开场不被静默吞掉。
            if (_weekIntroLine is null || CvWeekLine is null || !CvWeekLine.IsVisible)
            {
                StopWeekLineIntro();
                return;
            }
            // R1：标志在 sb.Begin() 真正执行的那一刻才置位。
            _weekLineIntroPlayedThisVisit = true;
            _weekLineIntroBegun = true;
            sb.Begin();
        };
        timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(WeekLineIntroStaggerTailMs) };
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            if (!ReferenceEquals(_weekLineIntro, sb) || IsWindowClosing || !IsLoaded) { Cleanup(); return; }
            CvWeekLine?.InvalidateVisual(); // 尾巴走完：主动逼出一帧已呈现的渲染
        };
        CompositionTarget.Rendering += onRendering;
        timer.Start();
    }

    // 尺寸防抖定时器：拖动改窗口尺寸时 SizeChanged 连续触发，只在尺寸稳定 150ms 后重画一次。
    // 定时器每次重起，不丢最后一次尺寸；尺寸变化重建不重播（开场只在进入首页时播一次）。
    private DispatcherTimer? _weekLineResizeDebounce;

    /// <summary>窗口缩放时重画曲线：防抖后只清去重 key 就走正常刷新，不动数据。</summary>
    private void CvWeekLine_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (_weekLineResizeDebounce is null)
        {
            _weekLineResizeDebounce = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(150) };
            _weekLineResizeDebounce.Tick += (_, _) =>
            {
                _weekLineResizeDebounce.Stop();
                if (IsWindowClosing || !IsLoaded) return;
                _homeStatsKey = string.Empty;
                RefreshHomeStats();
            };
        }
        _weekLineResizeDebounce.Stop();
        _weekLineResizeDebounce.Start();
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
