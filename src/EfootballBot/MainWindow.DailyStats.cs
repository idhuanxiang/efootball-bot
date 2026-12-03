using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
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
    private int _selectedWeekIndex = -1;
    // 曲线开场动画：只播一次；进行中的 Storyboard（重建 / 切页时停掉，不残留）。
    private bool _weekLineIntroPlayed;
    private Storyboard? _weekLineIntro;
    // 曲线绘图区顶部：给顶部场次数字留位（与 RefreshHomeStats 的 plotTop 同值）。
    private const double WeekPlotTop = 26;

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

        StopWeekLineIntro();
        HomeWeekBars.Children.Clear();
        CvWeekLine.Children.Clear();
        int max = Math.Max(1, week.Max(w => w.Matches));
        int weekMatches = week.Sum(w => w.Matches);
        double weekSeconds = week.Sum(w => w.Seconds);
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
                FontSize = 10.5,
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
                FontSize = 11,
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

    /// <summary>停掉正在跑的曲线开场动画（重建 / 切页离开时调用，不让 Storyboard 在已丢弃的元素上残留）。</summary>
    private void StopWeekLineIntro()
    {
        if (_weekLineIntro is null) return;
        var sb = _weekLineIntro;
        _weekLineIntro = null;
        try { sb.Stop(); } catch { /* 已卸载：直接丢弃 */ }
    }

    /// <summary>近 7 天曲线：水平切线三次贝塞尔平滑折线 + 面积填充 + 圆点 + 首次描绘展开。
    /// 平滑算法：控制点只水平拉（c1=(x_i+0.35dx, y_i)，c2=(x_{i+1}-0.35dx, y_{i+1})），
    /// 曲线过全部数据点、y 不超出数据范围，不会像 Catmull-Rom 那样在 0 场日附近越界。
    /// 开场动画（只播一次、只在首次显示时）：线与光晕 750ms 从左往右描出，行走圆点带着
    /// 数值气泡沿同一几何走，面积从 35% 处淡入，7 个圆点依次弹出，数字标签末尾淡入。
    /// 减弱动态开时全部跳过、一次画到终态；重建（数据刷新/尺寸变化）不再重播。
    /// 画法照搬 ConnectionOverlay.DrawSpark（StreamGeometry + Freeze）。</summary>
    private void DrawWeekLine(Point[] pts, double plotTop, double baselineY, Color accent, Color glow,
                              DayStat[] week, IReadOnlyList<TextBlock> countLabels)
    {
        // 兜底：控制点 y 夹紧到绘图区（水平切线算法的控制点 y 本来就等于端点 y，不会越界）。
        var clamped = new Point[pts.Length];
        for (int i = 0; i < pts.Length; i++)
            clamped[i] = new Point(pts[i].X, Math.Clamp(pts[i].Y, plotTop, baselineY));
        pts = clamped;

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
            Data = lineGeo, Stroke = haloBrush, StrokeThickness = 5, Opacity = 0.3,
            StrokeLineJoin = PenLineJoin.Round,
            StrokeStartLineCap = PenLineCap.Round,
            StrokeEndLineCap = PenLineCap.Round,
        };

        // 主线：2px、紫色渐变 #C084FC → #8B5CF6
        var lineBrush = new LinearGradientBrush(glow, accent, new Point(0, 0), new Point(1, 0));
        lineBrush.Freeze();
        var linePath = new System.Windows.Shapes.Path
        {
            Data = lineGeo, Stroke = lineBrush, StrokeThickness = 2,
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

        // 开场动画：只在首次显示时播一次。数据刷新/尺寸变化重建不再重播；
        // 减弱动态开时直接显示终态；画布不可见时不消耗这一次。
        PathGeometry flatGeo = lineGeo.GetFlattenedPathGeometry();
        double totalLen = flatGeo.GetTotalLength();
        bool firstDraw = !_weekLineIntroPlayed;
        _weekLineIntroPlayed = true;
        bool playIntro = firstDraw && MotionGate.AnimationsEnabled
                         && CvWeekLine.IsVisible && totalLen >= 1;
        if (!playIntro) return;

        var ease = MotionGate.EaseOut();
        var sb = new Storyboard();
        const double introMs = 750;

        // 1. 线与光晕描绘展开：dashoffset totalLen → 0，750ms
        linePath.StrokeDashArray = new DoubleCollection { totalLen };
        linePath.StrokeDashOffset = totalLen;
        haloPath.StrokeDashArray = new DoubleCollection { totalLen };
        haloPath.StrokeDashOffset = totalLen;
        foreach (var target in new[] { linePath, haloPath })
        {
            var draw = new DoubleAnimation(totalLen, 0, TimeSpan.FromMilliseconds(introMs))
            {
                EasingFunction = ease,
            };
            Storyboard.SetTarget(draw, target);
            Storyboard.SetTargetProperty(draw, new PropertyPath(System.Windows.Shapes.Path.StrokeDashOffsetProperty));
            sb.Children.Add(draw);
        }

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

        // 3. 行走圆点 + 数值气泡：沿同一几何走 750ms，与描绘同步
        var travelTransform = new TranslateTransform(pts[0].X, pts[0].Y);
        var traveler = new Canvas { IsHitTestVisible = false, RenderTransform = travelTransform };
        var travelerHalo = new System.Windows.Shapes.Ellipse
        {
            Width = 16, Height = 16,
            Fill = new SolidColorBrush(Color.FromArgb(0x40, accent.R, accent.G, accent.B)),
        };
        Canvas.SetLeft(travelerHalo, -8);
        Canvas.SetTop(travelerHalo, -8);
        var travelerDot = new System.Windows.Shapes.Ellipse
        {
            Width = 9, Height = 9, Fill = Brushes.White,
            Stroke = new SolidColorBrush(glow), StrokeThickness = 2,
        };
        Canvas.SetLeft(travelerDot, -4.5);
        Canvas.SetTop(travelerDot, -4.5);
        var bubble = new Border
        {
            Width = 44, Height = 20, CornerRadius = new CornerRadius(10),
            Background = new SolidColorBrush(Color.FromArgb(0xEB, 0x12, 0x12, 0x1A)),
            BorderBrush = new SolidColorBrush(Color.FromArgb(0x2E, 0xFF, 0xFF, 0xFF)),
            BorderThickness = new Thickness(1),
        };
        var bubbleText = new TextBlock
        {
            Text = $"{week[0].Matches} 场",
            FontSize = 11, FontWeight = FontWeights.SemiBold,
            Foreground = Brushes.White,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        };
        bubble.Child = bubbleText;
        Canvas.SetLeft(bubble, -22);
        Canvas.SetTop(bubble, -40);
        traveler.Children.Add(travelerHalo);
        traveler.Children.Add(travelerDot);
        traveler.Children.Add(bubble);
        CvWeekLine.Children.Add(traveler);

        var moveX = new DoubleAnimationUsingPath
        {
            Duration = TimeSpan.FromMilliseconds(introMs),
            PathGeometry = flatGeo,
            Source = PathAnimationSource.X,
            EasingFunction = ease,
        };
        Storyboard.SetTarget(moveX, traveler);
        Storyboard.SetTargetProperty(moveX, new PropertyPath("(UIElement.RenderTransform).(TranslateTransform.X)"));
        sb.Children.Add(moveX);
        var moveY = new DoubleAnimationUsingPath
        {
            Duration = TimeSpan.FromMilliseconds(introMs),
            PathGeometry = flatGeo,
            Source = PathAnimationSource.Y,
            EasingFunction = ease,
        };
        Storyboard.SetTarget(moveY, traveler);
        Storyboard.SetTargetProperty(moveY, new PropertyPath("(UIElement.RenderTransform).(TranslateTransform.Y)"));
        sb.Children.Add(moveY);

        // 4. 气泡文字：行走圆点经过某天时切换为该天场次（按各点 x 占比估算到达时间）
        double spanX = pts[^1].X - pts[0].X;
        var textKeys = new ObjectAnimationUsingKeyFrames();
        for (int i = 0; i < week.Length; i++)
        {
            double frac = spanX > 0 ? (pts[i].X - pts[0].X) / spanX : 0;
            textKeys.KeyFrames.Add(new DiscreteObjectKeyFrame(
                $"{week[i].Matches} 场",
                KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(introMs * frac))));
        }
        Storyboard.SetTarget(textKeys, bubbleText);
        Storyboard.SetTargetProperty(textKeys, new PropertyPath(TextBlock.TextProperty));
        sb.Children.Add(textKeys);

        // 5. 7 个静态圆点：行走圆点经过时依次弹出，200ms
        for (int i = 0; i < dots.Count; i++)
        {
            double frac = spanX > 0 ? (pts[i].X - pts[0].X) / spanX : 0;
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

        // 6. 数字标签：末尾淡入，150ms
        foreach (var label in countLabels)
        {
            label.Opacity = 0;
            var labFade = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(150))
            {
                BeginTime = TimeSpan.FromMilliseconds(introMs * 0.8),
                EasingFunction = ease,
            };
            Storyboard.SetTarget(labFade, label);
            Storyboard.SetTargetProperty(labFade, new PropertyPath(UIElement.OpacityProperty));
            sb.Children.Add(labFade);
        }

        sb.Completed += (_, _) =>
        {
            traveler.Visibility = Visibility.Collapsed;
            if (ReferenceEquals(_weekLineIntro, sb)) _weekLineIntro = null;
        };
        _weekLineIntro = sb;
        sb.Begin();
    }

    /// <summary>窗口缩放时重画曲线：只清去重 key 就走正常刷新，不动数据。</summary>
    private void CvWeekLine_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        _homeStatsKey = string.Empty;
        RefreshHomeStats();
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
