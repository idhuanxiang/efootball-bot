using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using EfootballBot.Core.Tools;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Input;
using EfootballBot.Core.System;
using EfootballBot.Core.Logging;
using EfootballBot.Core.UI;
using EfootballBot.Core.Vision;
using EfootballBot.Shell;

namespace EfootballBot;

public partial class MainWindow
{
    // 用户要求：每次开启软件默认停在「更新」页（不再默认游戏模块）。
    private NavMode _currentNav = NavMode.Home;

    private NavMode _lastToolNav = NavMode.Settings;
    private bool _suppressTopNav;
    private bool _suppressSubTab;

    /// <summary>首页功能磁贴：直接跳到对应模块（模块胶囊 + 三级页签一起切好）。</summary>
    private void BtnHomeTile_Click(object sender, MouseButtonEventArgs e)
    {
        if (sender is not FrameworkElement { Tag: string tag }) return;
        OpenHomeTarget(tag);
    }

    /// <summary>首页功能磁贴的键盘操作路径：回车/空格与鼠标点击同一入口。</summary>
    private void BtnHomeTile_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key is not (Key.Enter or Key.Space)) return;
        if (sender is not FrameworkElement { Tag: string tag }) return;
        e.Handled = true;
        OpenHomeTarget(tag);
    }

    /// <summary>首页磁贴 / 「继续上次配置」共用的跳转入口。</summary>
    private void OpenHomeTarget(string tag)
    {
        switch (tag)
        {
            case "League":
                RbIntl.IsChecked = true;
                NavigateTo(NavMode.Game);
                RbMyLeague.IsChecked = true;
                break;
            case "Weekly":
                RbIntl.IsChecked = true;
                NavigateTo(NavMode.Game);
                RbWeekly.IsChecked = true;
                break;
            case "AiLadder":
                RbIntl.IsChecked = true;
                NavigateTo(NavMode.Game);
                RbAiLadder.IsChecked = true;
                break;
            case "Stud":
                RbIntl.IsChecked = true;
                NavigateTo(NavMode.Game);
                RbStud.IsChecked = true;
                break;
            case "Network":
                NavigateTo(NavMode.Network);
                return;
            case "Settings":
                _devMode = false;
                NavigateTo(NavMode.Settings);
                return;
        }
        SyncSubTabs();
    }

    private void BtnHomeFeedback_Click(object sender, RoutedEventArgs e) => NavigateTo(NavMode.Feedback);

    private void TopNav_Checked(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || _suppressTopNav) return;
        if (sender is not RadioButton { Tag: string tag }) return;
        SaveUiToConfig();
        switch (tag)
        {
            case "Home": NavigateTo(NavMode.Home); break;
            case "Game": NavigateTo(NavMode.Game); break;
            case "About": NavigateTo(NavMode.About); break;
            default:
                NavigateTo(_lastToolNav is NavMode.Game or NavMode.About ? NavMode.Settings : _lastToolNav);
                break;
        }
    }

    /// <summary>三级菜单点击 → 转发给面板里原来的隐藏页签（它才是真正的状态机）。</summary>
    private void SubTab_Checked(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || _suppressSubTab) return;
        if (sender is not RadioButton { Tag: string target }) return;
        // 直接按 Tag 切换内容面板：镜像页签转发不可靠（目标本来就是选中态时 Checked 不触发），
        // 单选框只作为视觉状态，内容可见性由这里统一决定。
        ShowByTag(target);

        RadioButton? src = target switch
        {
            "RbPreMatch" => RbPreMatch,
            "RbMyLeague" => RbMyLeague,
            "RbWeekly" => RbWeekly,
            "RbAiLadder" => RbAiLadder,
            "RbStud" => RbStud,
            _ => FindName(target) as RadioButton,
        };
        if (src is null) return;
        if (src.IsChecked == true)
        {
            // 目标页签本来就是选中态（默认页）：先复位再置位，强制触发一次 Checked，
            // 否则「我的联赛」这类默认页点了没反应，看起来像按钮失效。
            src.IsChecked = false;
        }
        src.IsChecked = true;
    }

    /// <summary>设置页子分段：只显示 Tag 指定的那块（防检测 / 赛后活动 / 挂机节奏）。</summary>
    private void SecTab_Checked(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded) return;
        if (sender is not RadioButton { Tag: string target }) return;

        // 形如 "UpdatePanel:1" → 按索引切段（统一走 ShowSection：可见性、滚动条策略、切页动效一处决定）
        if (target.Contains(':'))
        {
            var parts = target.Split(':');
            if (!int.TryParse(parts[1], out var idx)) return;
            ShowSection(parts[0], idx);
            // 对战线路段：每次切进来都实读一次状态（防火墙规则 / hosts 可能被别的软件或上一次会话改过）
            if (parts[0] == "NetworkPanel" && idx == 2) RefreshLineState();
            return;
        }

        // 设置页镜像页签：Imp1/2/3 走 Important 块内的子分段；
        // RbSetDisplay/Input/Daily 走各自独立的内容块。之前后三个误用 SubTab_Checked，
        // 其 ShowByTag 不认识 RbSet*，导致内容不切换、选中态也不常驻 —— 这里统一处理。
        ApplySettingsSection(target);
    }

    /// <summary>按设置二级页签 Tag 同步显示设置内容区。</summary>
    private void ApplySettingsSection(string target)
    {
        // W8 纵深防御：本方法恒收起 SetTabDev（见下），走到这里即在显示非开发者段，
        // _devMode 必须为 false——以后新增调用方也由本体兜底，不依赖调用点逐个清。
        _devMode = false;
        bool isImp = target.StartsWith("Imp");
        SetTabImportant.Visibility = isImp ? Visibility.Visible : Visibility.Collapsed;
        SetTabDisplay.Visibility = target == "RbSetDisplay" ? Visibility.Visible : Visibility.Collapsed;
        SetTabInput.Visibility = target == "RbSetInput" ? Visibility.Visible : Visibility.Collapsed;
        SetTabDaily.Visibility = target == "RbSetDaily" ? Visibility.Visible : Visibility.Collapsed;
        SetTabDev.Visibility = Visibility.Collapsed;
        if (isImp)
        {
            foreach (UIElement child in SetTabImportant.Children)
                if (child is FrameworkElement fe2 && fe2.Tag is string tg && tg.StartsWith("Imp"))
                    fe2.Visibility = tg == target ? Visibility.Visible : Visibility.Collapsed;
        }
        if (target == "RbSetInput")
            RefreshPadBackendState();
    }

    /// <summary>只显示某个工具页滚动内容里的第 idx 段。</summary>
    private void ShowSection(string panelName, int idx)
    {
        ScrollViewer? sv = panelName switch
        {
            "FeedbackPanel" => FeedbackPanel.RootScroll,
            "GitHubPanel" => GitHubPanel.RootScroll,
            "UpdatePanel" => UpdatePanel.RootScroll,
            "NetworkPanel" => NetworkPanel.RootScroll,
            _ => FindName(panelName) as ScrollViewer,
        };
        if (sv is null || sv.Content is not Panel content) return;
        if (idx < 0 || idx >= content.Children.Count) return;
        for (var k = 0; k < content.Children.Count; k++)
            content.Children[k].Visibility = k == idx ? Visibility.Visible : Visibility.Collapsed;
        // 导航期间 OnEnter 正在跑（_suppressSectionFade）：外层切页淡入已覆盖整个面板，内层再淡入一次是重复动画，还会与交错抢 UI 线程、加重顿挫。页内切段（用户点三级页签）时照常播。
        if (!_suppressSectionFade)
            AnimatePageIn(content.Children[idx] as FrameworkElement);

        // 服务器测速页：关掉外层纵向滚动，内容才能拿到视口高度，
        // 表格的 Star 行才会真正向下撑满（否则 ScrollViewer 用无限高度测量，* 等于 Auto）。
        var fill = (panelName == "NetworkPanel" && idx == 0)
                || (panelName == "UpdatePanel" && idx == 1);
        sv.VerticalScrollBarVisibility = fill ? ScrollBarVisibility.Disabled : ScrollBarVisibility.Auto;

        sv.ScrollToTop();
    }

    /// <summary>切页动效时长：280 ms（v1.1.5.7 柔和化：180 → 280，起手不再一下蹦过去）。</summary>
    private static readonly Duration PageFade = new(TimeSpan.FromMilliseconds(280));

    /// <summary>
    /// 最近一次切页淡入起播的时刻（AnimatePageIn 记录）。右栏展开动画用它判断本次展开
    /// 是否与导航进页重叠：NavigateTo 里先改右栏 Visibility、末尾才播切页淡入，而右栏
    /// 展开动画是经 Dispatcher.BeginInvoke(Normal) 推迟执行的——回调跑到时淡入刚起播，
    /// 时间戳一定新鲜；手动点展开条时没有切页淡入，时间戳早已过期，不会误判。
    /// 只记时刻、不置标志位，所以没有“泄漏到后续操作”的问题。
    /// </summary>
    private DateTime _lastPageFadeAt = DateTime.MinValue;

    /// <summary>切页代号：每次 AnimatePageIn 递增，交错淡入的 Completed 里核对——代号已过期直接返回，避免陈旧回调清掉新一轮淡入动画（W2）。</summary>
    private int _pageFadeGen;

    /// <summary>切页上浮距离：8 px（v1.1.5.7 柔和化：4 → 8）。</summary>
    private const double PageSlideDistance = 8;

    /// <summary>切页交错级差：页面内卡片组逐个晚 40 ms 起播。</summary>
    private static readonly TimeSpan StaggerStep = TimeSpan.FromMilliseconds(40);

    /// <summary>
    /// H9：系统“动画效果”开关（Windows 设置 → 辅助功能 → 视觉效果 → “动画效果”，
    /// 底层 SPI_GETCLIENTAREAANIMATION；WPF 映射即 SystemParameters.ClientAreaAnimation）。
    /// MainWindow 类型首次加载（即启动建窗）时由静态构造读一次并缓存到
    /// AppearanceConfig.MotionReduced，之后所有动画入口只读该标志，不重复读系统值。
    /// 读失败（如无桌面环境的测试进程）默认 false（动效开），绝不让类型初始化失败。
    /// 更理想的调用点是 App.StartGui() 建窗前调 AppearanceConfig.RefreshMotionReduced
    ///（App.xaml.cs 不在本任务范围内，见汇报）；此处静态初始化是兜底，保证不调也生效。
    /// 静态构造只跑一次，结果已缓存进 AppearanceConfig.MotionReduced，不另存字段。
    /// </summary>
    static MainWindow()
    {
        _ = ReadSystemMotionReduced();
    }

    private static bool ReadSystemMotionReduced()
    {
        try
        {
            bool clientAreaAnimation = SystemParameters.ClientAreaAnimation;
            AppearanceConfig.RefreshMotionReduced(clientAreaAnimation);
            return !clientAreaAnimation;
        }
        catch
        {
            return false;
        }
    }

    /// <summary>
    /// 切页动效：淡入 + 8 px 上浮，缓动走 MotionGate.EaseOut（= Tokens.xaml 的 EasingStandard，
    /// v1.1.5.8 改为 CubicEase EaseInOut）。页面已有的 RenderTransform 不动它（只做淡入）；
    /// 页面内可枚举的卡片组再逐个晚 40 ms 淡入 + 上浮（见 StaggerChildrenIn）。
    /// 配置关闭或窗口未加载时直接落到稳定态，避免出现半透明页面。
    /// </summary>
    private void AnimatePageIn(FrameworkElement? el)
    {
        if (el is null) return;
        // H9：总门控改为 AnimationsEnabled（MotionMode 三态 × 系统 MotionReduced）：
        // 跟随系统且系统关动画 → 关；强制关闭 → 关；强制开启 → 开。
        // 旧二态 PageTransition 已由配置迁移折进 MotionMode，此处不再单读它。
        if (!_cfg.Appearance.AnimationsEnabled || !IsLoaded)
        {
            el.BeginAnimation(OpacityProperty, null);
            el.Opacity = 1;
            if (el.RenderTransform is TranslateTransform elSlide)
            {
                elSlide.BeginAnimation(TranslateTransform.YProperty, null);
                elSlide.Y = 0;
            }
            if (FindContentPanel(el) is { } panel)
            {
                foreach (UIElement child in panel.Children)
                {
                    if (child is not FrameworkElement card) continue;
                    card.BeginAnimation(OpacityProperty, null);
                    card.Opacity = 1;
                    if (card.RenderTransform is TranslateTransform cardSlide)
                    {
                        cardSlide.BeginAnimation(TranslateTransform.YProperty, null);
                        cardSlide.Y = 0;
                    }
                }
            }
            return;
        }

        _lastPageFadeAt = DateTime.UtcNow;
        int pageGen = ++_pageFadeGen;
        var ease = MotionGate.EaseOut();
        el.BeginAnimation(OpacityProperty, new DoubleAnimation(0.0, 1.0, PageFade) { EasingFunction = ease });

        if (el.RenderTransform is TranslateTransform existingSlide)
        {
            existingSlide.BeginAnimation(TranslateTransform.YProperty,
                new DoubleAnimation(PageSlideDistance, 0, PageFade) { EasingFunction = ease });
        }
        else if (el.RenderTransform is null or MatrixTransform)
        {
            var slide = new TranslateTransform();
            el.RenderTransform = slide;
            slide.BeginAnimation(TranslateTransform.YProperty,
                new DoubleAnimation(PageSlideDistance, 0, PageFade) { EasingFunction = ease });
        }

        StaggerChildrenIn(el, pageGen);
    }

    /// <summary>
    /// 切页交错：页面内容面板的直接可见子元素（卡片组）逐个晚 40 ms 淡入 + 上浮，
    /// 只错开起播时间，不改时长 / 位移 / 缓动。
    /// 只取一层直接子元素：单卡片 / 单容器页面自然只有 0–1 个起播项，不硬凑。
    /// 子元素沿用页面同一规则：已有 RenderTransform 的只淡入、不上浮。
    /// 延迟起播前先把子元素基值 Opacity 置 0（否则延迟期内会以满透明闪现），
    /// 播完按 FadeHelper 的收尾语义清动画并把基值扶回 1。
    /// Completed 里按 AnimatePageIn 的页代号核对，过期直接返回（W2）。
    /// </summary>
    private void StaggerChildrenIn(FrameworkElement el, int pageGen)
    {
        Panel? panel = FindContentPanel(el);
        if (panel is null) return;
        int index = 0;
        foreach (UIElement child in panel.Children)
        {
            if (child is not FrameworkElement card || card.Visibility != Visibility.Visible) continue;
            var delay = TimeSpan.FromMilliseconds(StaggerStep.TotalMilliseconds * index++);
            var ease = MotionGate.EaseOut();
            // FadeHelper.FadeFromTo 的同一写法：先清旧动画并落到起点，避免与上一轮残留动画叠加跳变。
            card.BeginAnimation(OpacityProperty, null);
            card.Opacity = 0;
            var fade = new DoubleAnimation(0.0, 1.0, PageFade) { EasingFunction = ease, BeginTime = delay };
            fade.Completed += (_, _) =>
            {
                // W2：代号已过期（期间又进了一次页、起了新一轮交错）直接返回，
                // 别清掉新一轮的淡入动画。
                if (pageGen != _pageFadeGen) return;
                card.BeginAnimation(OpacityProperty, null);
                card.Opacity = 1;
            };
            card.BeginAnimation(OpacityProperty, fade);
            if (card.RenderTransform is TranslateTransform existingCardSlide)
            {
                existingCardSlide.BeginAnimation(TranslateTransform.YProperty,
                    new DoubleAnimation(PageSlideDistance, 0, PageFade) { EasingFunction = ease, BeginTime = delay });
            }
            else if (card.RenderTransform is null or MatrixTransform)
            {
                var slide = new TranslateTransform();
                card.RenderTransform = slide;
                slide.BeginAnimation(TranslateTransform.YProperty,
                    new DoubleAnimation(PageSlideDistance, 0, PageFade) { EasingFunction = ease, BeginTime = delay });
            }
        }
    }

    /// <summary>
    /// 找页面内可枚举卡片组的容器：el 本身是面板就取它；否则沿 Content / Child 单链解开
    /// （ScrollViewer → 内容面板；UserControl → ScrollViewer → 内容面板 / Border → 内容面板；
    /// Border 卡片 → 内层 StackPanel / Grid）。只解单链、不按名找元素，找不到返回 null。
    /// </summary>
    private static Panel? FindContentPanel(FrameworkElement el)
    {
        DependencyObject current = el;
        for (int depth = 0; depth < 3; depth++)
        {
            switch (current)
            {
                case Panel panel:
                    return panel;
                case ContentControl content when content.Content is DependencyObject inner:
                    current = inner;
                    break;
                case Decorator decorator when decorator.Child is not null:
                    current = decorator.Child;
                    break;
                default:
                    return null;
            }
        }
        return current as Panel;
    }

    private void ShowByTag(string tag)
    {
        void Set(FrameworkElement panel, bool on)
        {
            var target = on ? Visibility.Visible : Visibility.Collapsed;
            if (panel.Visibility == target) return;
            panel.Visibility = target;
            if (on) AnimatePageIn(panel);
        }

        switch (tag)
        {
            case "RbPreMatch": Set(PreMatchContent, true); Set(LeagueContent, false); Set(WeeklyContent, false); Set(AiLadderContent, false); Set(StudContent, false); break;
            case "RbMyLeague": Set(PreMatchContent, false); Set(LeagueContent, true); Set(WeeklyContent, false); Set(AiLadderContent, false); Set(StudContent, false); break;
            case "RbWeekly": Set(PreMatchContent, false); Set(LeagueContent, false); Set(WeeklyContent, true); Set(AiLadderContent, false); Set(StudContent, false); break;
            case "RbAiLadder": Set(PreMatchContent, false); Set(LeagueContent, false); Set(WeeklyContent, false); Set(AiLadderContent, true); Set(StudContent, false); break;
            case "RbStud": Set(PreMatchContent, false); Set(LeagueContent, false); Set(WeeklyContent, false); Set(AiLadderContent, false); Set(StudContent, true); break;
        }
    }

    private void SyncSubTabs()
    {
        void Sync(RadioButton sub, RadioButton src)
        {
            if (src?.IsChecked == true && sub.IsChecked != true)
            {
                _suppressSubTab = true;
                sub.IsChecked = true;
                _suppressSubTab = false;
            }
        }
        Sync(SubRbPreMatch, RbPreMatch);
        Sync(SubRbMyLeague, RbMyLeague);
        Sync(SubRbWeekly, RbWeekly);
        Sync(SubRbAiLadder, RbAiLadder);
        Sync(SubRbStud, RbStud);
        SwitchIntlModule();
        // SubRbSetImportant/Display/Input/Daily 均为 Collapsed 兼容占位项，不再同步，
        // 避免从其他一级页签切回设置时把 RbSetImportant（恒 true）顶掉用户选中的可见设置页签。
        // 开发者选项已独立成左栏入口，不再参与三级菜单同步
    }

    /// <summary>拖动由 TopBar 手动处理；不再二次设置 WindowChrome，
    /// 否则会和 FluentWindow 模板里的 chrome 叠成两套，导致点击命中偏移（控件看着在、点不到）。</summary>
    private void ApplyCaptionChrome()
    {
    }

    private void TopBar_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        // 命中任何 Control（按钮、下拉框、输入框、勾选框…）都不抢鼠标：
        // 早期只排除了 ButtonBase，导致点 ComboBox 时也会进 DragMove 的模态循环，
        // 窗口被拖住，所有下拉/输入都「看着在、点不动」。
        for (DependencyObject? d = e.OriginalSource as DependencyObject; d is not null && d != sender;
             d = VisualTreeHelper.GetParent(d))
        {
            if (d is System.Windows.Controls.Control) return;
        }
        if (e.ClickCount == 2)
        {
            WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;
            return;
        }
        if (e.ButtonState == MouseButtonState.Pressed && WindowState != WindowState.Maximized)
        {
            try { DragMove(); } catch (InvalidOperationException) { }
        }
    }

    private void RbModule_Checked(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded) return; // 初始化期不处理

        NavigateTo(NavMode.Game);

        // 运行中不重新检测环境（避免切换视图时误报另一服务器窗口状态）
        if (_workerHost?.ScenarioRunning != true)
            RunEnvChecks();
    }

    // ---------------- 主题选择 ----------------

    // 主题卡片选中态的 fallback 画笔：只在 Application 资源未建好 / token 缺失时用，
    // 取值 = 默认主题（黑曜极夜 / Glass）的 token 真实值（ThemePalette.cs ObsidianPalette）：
    // Accent #FFF2F2F7（近白）、AccentLight #26FFFFFF（15% 白半透明）、CardBorder #20FFFFFF（12.5% 白半透明）。
    // 正常运行时 ThemeManager.ApplyThemeCore 全量写入 palette，ResourceBrush 直接命中资源，fallback 不触发；
    // 旧 fallback（LightBlue / DodgerBlue / DimGray）与 6 套主题的真实值全都不符，触发时整张卡片会变蓝/变灰。
    // 写法照抄 ConnectionOverlay.xaml.cs 的静态 fallback 画笔先例，不动正常路径的颜色。
    private static readonly Brush FallbackAccent = new SolidColorBrush(Color.FromRgb(0xF2, 0xF2, 0xF7));
    private static readonly Brush FallbackAccentLight = new SolidColorBrush(Color.FromArgb(0x26, 0xFF, 0xFF, 0xFF));
    private static readonly Brush FallbackCardBorder = new SolidColorBrush(Color.FromArgb(0x20, 0xFF, 0xFF, 0xFF));

    /// <summary>显示主题选择覆盖层，current 为当前生效主题（高亮选中），world 为当前外观世界。</summary>
    private void ShowThemeOverlay(string current, string? world = null)
    {
        // v1.1.5.11 起直达：不再播入场动画，Visibility 一置 Visible 就全显。
        if (ThemeOverlay is not null) ThemeOverlay.IsHitTestVisible = true;
        _origTheme = current;
        _origWorld = ThemeManager.NormalizeWorld(world ?? _cfg.Appearance.World);
        _origTint = Math.Clamp(_cfg.Appearance.GlassTint, 0, 100);
        _pendingTheme = _origTheme;
        _pendingWorld = _origWorld;
        _pendingTint = _origTint;
        SldGlassTint.Value = _pendingTint;
        if (TxtGlassTintValue is not null) TxtGlassTintValue.Text = $"{_pendingTint}%";
        HighlightThemeCard(_pendingTheme);
        HighlightWorldCard(_pendingWorld);
        if (ThemeOverlay is not null) ThemeOverlay.Visibility = Visibility.Visible;
        BtnThemeConfirm.Visibility = Visibility.Visible;
    }

    private void HideThemeOverlay()
    {
        ThemeOverlay.Visibility = Visibility.Collapsed;
    }

    private void ApplyThemePreview()
    {
        ThemeManager.ApplyTheme(_pendingTheme, _pendingWorld);
        ApplyWindowAppearance(_pendingWorld);
        HighlightThemeCard(_pendingTheme);
        HighlightWorldCard(_pendingWorld);
    }

    private void CancelThemeOverlay()
    {
        if (ThemeOverlay.Visibility != Visibility.Visible) return;
        ThemeManager.ApplyGlassTint(_origTint);
        ThemeManager.ApplyTheme(_origTheme, _origWorld);
        ApplyWindowAppearance(_origWorld);
        HideThemeOverlay();
    }

    private void HighlightThemeCard(string theme)
    {
        void Reset(Border card)
        {
            card.Background = Brushes.Transparent;
            card.BorderBrush = ResourceBrush("CardBorder", FallbackCardBorder);
        }

        Reset(CardObsidian);
        Reset(CardSilver);
        Reset(CardViolet);
        Reset(CardEmerald);
        Reset(CardCrimson);
        Reset(CardSky);

        var selected = ThemeManager.NormalizeTheme(theme) switch
        {
            ThemeManager.Silver => CardSilver,
            ThemeManager.Violet => CardViolet,
            ThemeManager.Emerald => CardEmerald,
            ThemeManager.Crimson => CardCrimson,
            ThemeManager.Sky => CardSky,
            _ => CardObsidian,
        };
        selected.Background = ResourceBrush("AccentLight", FallbackAccentLight);
        selected.BorderBrush = ResourceBrush("Accent", FallbackAccent);
    }

    /// <summary>外观风格（视觉世界）卡片选中态：Fluent = Win11 云母，Glass = Liquid Glass 黑玻璃。</summary>
    private void HighlightWorldCard(string world)
    {
        void Reset(Border card)
        {
            card.Background = Brushes.Transparent;
            card.BorderBrush = ResourceBrush("CardBorder", FallbackCardBorder);
        }

        Reset(CardWorldFluent);
        Reset(CardWorldGlass);

        var selected = ThemeManager.IsGlassWorld(world) ? CardWorldGlass : CardWorldFluent;
        selected.Background = ResourceBrush("AccentLight", FallbackAccentLight);
        selected.BorderBrush = ResourceBrush("Accent", FallbackAccent);
    }

    private void ThemeCard_Click(object sender, System.Windows.Input.MouseButtonEventArgs e)
    {
        if (sender is Border { Tag: string tag })
        {
            _pendingTheme = tag;
            ApplyThemePreview();
        }
    }

    /// <summary>主题卡片的键盘操作路径：回车/空格与鼠标点击同一入口。</summary>
    private void ThemeCard_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key is not (Key.Enter or Key.Space)) return;
        if (sender is not Border { Tag: string tag }) return;
        e.Handled = true;
        _pendingTheme = tag;
        ApplyThemePreview();
    }

    private void WorldCard_Click(object sender, System.Windows.Input.MouseButtonEventArgs e)
    {
        if (sender is Border { Tag: string tag })
        {
            _pendingWorld = ThemeManager.NormalizeWorld(tag);
            ApplyThemePreview();
        }
    }

    /// <summary>外观风格卡片的键盘操作路径：回车/空格与鼠标点击同一入口。</summary>
    private void WorldCard_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key is not (Key.Enter or Key.Space)) return;
        if (sender is not Border { Tag: string tag }) return;
        e.Handled = true;
        _pendingWorld = ThemeManager.NormalizeWorld(tag);
        ApplyThemePreview();
    }

    private void BtnThemeCancel_Click(object sender, RoutedEventArgs e) => CancelThemeOverlay();

    private void ThemeOverlay_BackdropClick(object sender, MouseButtonEventArgs e)
    {
        for (DependencyObject? d = e.OriginalSource as DependencyObject; d is not null;
             d = VisualTreeHelper.GetParent(d))
        {
            if (ReferenceEquals(d, ThemeDialogCard)) return;
        }
        CancelThemeOverlay();
        e.Handled = true;
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        if (e.Key == Key.Escape && ThemeOverlay.Visibility == Visibility.Visible)
        {
            CancelThemeOverlay();
            e.Handled = true;
            return;
        }
        base.OnPreviewKeyDown(e);
    }

    private void BtnThemeConfirm_Click(object sender, RoutedEventArgs e)
    {
        _cfg.Theme = _pendingTheme;
        _cfg.Appearance.World = ThemeManager.NormalizeWorld(_pendingWorld);
        _cfg.Appearance.GlassTint = _pendingTint;
        // 两个轴一起下发：颜色 Token + 渐变/投影/噪点 + 窗口不透明度都由 ApplyTheme 重建
        ThemeManager.ApplyGlassTint(_pendingTint);
        ThemeManager.ApplyTheme(_cfg.Theme, _cfg.Appearance.World);
        ApplyWindowAppearance();   // ApplyTheme 复原了纯色外壳，材质要重新贴上去
        PersistConfigSafe("保存主题外观设置");
        AppendLog($"[设置] 主题外观已更新：{_cfg.Theme}/{_cfg.Appearance.World}，液态玻璃 {_pendingTint}", LogLevel.Info);
        HideThemeOverlay();
    }

    private void SldGlassTint_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (ThemeOverlay is null || ThemeOverlay.Visibility != Visibility.Visible) return;
        _pendingTint = (int)Math.Round(e.NewValue);
        if (TxtGlassTintValue is not null) TxtGlassTintValue.Text = $"{_pendingTint}%";
        ThemeManager.ApplyGlassTint(_pendingTint);
    }

    private void SldGlassTint_Committed(object sender, MouseButtonEventArgs e) => CommitGlassTintPreview();

    private void SldGlassTint_KeyCommitted(object sender, KeyEventArgs e) => CommitGlassTintPreview();

    /// <summary>拖完/键盘调完后刷新窗口外壳透明度；拖动过程中只重建卡片玻璃，避免每次都调 DWM。</summary>
    private void CommitGlassTintPreview()
    {
        if (ThemeOverlay.Visibility == Visibility.Visible)
            ApplyWindowAppearance(_pendingWorld);
    }

    private void BtnTheme_Click(object sender, RoutedEventArgs e)
    {
        ShowThemeOverlay(_cfg.Theme, _cfg.Appearance.World);
    }

    // ---------------- 环境检测 ----------------

    private void RunEnvChecks()
    {
        // 虚拟手柄驱动：ViGEmBus（唯一后端，内核驱动服务；缺失时开始挂机自动安装）。
        // 绿点 = 驱动已装；虚拟手柄仅挂机连接期间在线
        bool vigem = VigemPad.IsDriverInstalled();
        bool padMissing = !vigem;
        _homeVm.PadOk = vigem;

        // WGC 后台捕获
        bool wgc = WindowCapture.IsSupported();
        _homeVm.CaptureOk = wgc;

        // OCR 引擎：PP-OCRv6 模型随程序自带、不依赖系统语言包
        _homeVm.OcrOk = true;

        // 游戏窗口
        var win = GameWindow.FindFirst(ActiveProcessName);
        _homeVm.GameFound = win is not null;
        RefreshHomeReadiness();

        if (padMissing)
        {
            AppendLog("未检测到 ViGEmBus 驱动：开始挂机时会自动安装（需管理员授权，首次约 10–30 秒）", LogLevel.Warn);
        }
        if (win is null)
            AppendLog("未找到 eFootball 游戏窗口，请先启动游戏（无需置顶）。", LogLevel.Warn);

        // 手柄环境自愈：shim 指向当前 exe + 遗留禁用手柄一次性恢复 + 遗留禁用任务清理
        _ = EnsurePadEnvironmentAsync();
    }

    /// <summary>
    /// 启动自愈（后台，不阻塞 UI）：
    /// ① 重写提权任务 shim 指向当前 exe（程序移动/更新后任务动作恒有效）；
    /// ② 幂等注册提权任务（pad-hide / pad-restore）+ 一次性清理已剔除的 HidHide 遗留；
    /// ③ 挂机中崩溃残留的禁用真实手柄 → 触发 pad-restore 恢复（未提权时 schtasks 静默失败，下次重试）。
    /// </summary>
    private async Task EnsurePadEnvironmentAsync()
    {
        try
        {
            if (EfootballBot.Core.Input.PhysicalPadControl.IsBotSessionActive()
                || _workerHost is { ScenarioRunning: true } || _starting)
                return;

            await Task.Run(() =>
            {
                try
                {
                    // W14：shim 写盘（建目录 + 写文件）也放进后台——之前在 await 之前同步跑，
                    // 仍堵 UI 线程。顺序保持：先写 shim，再清遗留/注册任务
                    //（EnsureTasksRegistered 内部也会写一次 shim）。
                    EfootballBot.Core.Input.PhysicalPadControl.WriteShimScripts();
                    EfootballBot.Core.Input.PhysicalPadControl.LegacyHidHideCleanupOnce();
                    EfootballBot.Core.Input.PhysicalPadControl.EnsureTasksRegistered();

                    if (EfootballBot.Core.Input.PhysicalPadControl.IsBotSessionActive())
                        return;

                    if (EfootballBot.Core.Input.PhysicalPadControl.HasPendingRestore()
                        || EfootballBot.Core.Input.PhysicalPadControl.HasDisabledGamepad())
                    {
                        Dispatcher.BeginInvoke(() =>
                            AppendLog("检测到仍被禁用的真实手柄，正在恢复（启动时）…", LogLevel.Info));
                        if (EfootballBot.Core.System.Elevation.IsCurrentProcessElevated())
                        {
                            if (!EfootballBot.Core.Input.PhysicalPadControl.IsBotSessionActive())
                            {
                                var (_, msg) = EfootballBot.Core.Input.PhysicalPadControl.RestoreAll();
                                Dispatcher.BeginInvoke(() =>
                                    AppendLog($"真实手柄恢复：{msg}", LogLevel.Info));
                            }
                        }
                        else
                        {
                            EfootballBot.Core.Input.PhysicalPadControl.RunTaskSilently(
                                EfootballBot.Core.Input.PhysicalPadControl.PadRestoreTaskName);
                            Dispatcher.BeginInvoke(() =>
                                AppendLog("手柄恢复任务已触发（详见 data\\pad-control.log）", LogLevel.Info));
                        }
                    }
                }
                catch { /* 未提权等：下次启动重试 */ }
            });
        }
        catch (Exception ex)
        {
            AppendLog($"手柄环境自检异常：{ex.Message}", LogLevel.Warn);
        }
    }

    private void BtnRecheck_Click(object sender, RoutedEventArgs e) => RunEnvChecks();

    /// <summary>窗口防卡死：把被留在屏幕外的游戏窗口一键拉回（先按停靠记录还原原位置，否则主屏居中）。
    /// 实现在工具层（Core/Tools/WindowRescueTool → BackgroundParker），界面只派发。</summary>
    private async void BtnWindowRescue_Click(object sender, RoutedEventArgs e)
        => await RunToolAsync(ToolIds.WindowRescue, ToolAction.RescueWindow);

    // ---------------- 左栏导航切换 ----------------

    /// <summary>收起/展开右栏：收起时右栏列宽归零、中栏自动铺满，右侧留一条展开窄条。</summary>
    private void SetRightPanelCollapsed(bool collapsed)
    {
        if (!collapsed) CancelRightPanelCollapseIfRunning();
        RightPanel.Visibility = collapsed ? Visibility.Collapsed : Visibility.Visible;
        RightSplitter.Visibility = collapsed ? Visibility.Collapsed : Visibility.Visible;
        RightRail.Visibility = collapsed ? Visibility.Visible : Visibility.Collapsed;
        RightCol.MinWidth = collapsed ? 0 : 320;
        RightCol.MaxWidth = collapsed ? 0 : 540;
        if (collapsed)
        {
            RightCol.Width = new GridLength(0);
            _dwmLayoutTimer?.Stop();
            UpdateDwmPlacement(fromTimer: false);
        }
        else
        {
            double saved = _cfg?.Appearance.RightPanelWidth ?? 0;
            RightCol.Width = saved is >= 320 and <= 540
                ? new GridLength(saved, GridUnitType.Pixel)
                : new GridLength(0.55, GridUnitType.Star);
            if (_dwmPreview is not null)
            {
                _dwmLayoutTimer?.Start();
                UpdateDwmPlacement(fromTimer: false);
            }
        }
    }

    private void RightSplitter_DragCompleted(object sender, System.Windows.Controls.Primitives.DragCompletedEventArgs e)
    {
        if (_cfg is null || RightPanel.Visibility != Visibility.Visible) return;
        double w = Math.Clamp(RightCol.ActualWidth, 320, 540);
        RightCol.Width = new GridLength(w, GridUnitType.Pixel);
        _cfg.Appearance.RightPanelWidth = Math.Round(w);
        PersistConfigSafe("保存右栏宽度");
    }


    private bool _rightUserCollapsed;

    /// <summary>首页：整块右栏（实时画面/统计/日志）与展开条一起隐藏，中栏占满整行。</summary>
    private void ApplyHomeLayout()
    {
        SetRightPanelCollapsed(true);
        RightRail.Visibility = Visibility.Collapsed;
    }

    private bool _userPinnedRightPanel;
    private bool _autoCollapsedRightPanel;

    private void BtnRightCollapse_Click(object sender, RoutedEventArgs e)
    {
        _rightUserCollapsed = true;
        _userPinnedRightPanel = false;
        _autoCollapsedRightPanel = false;
        SetRightPanelCollapsed(true);
    }

    private void BtnRightExpand_Click(object sender, RoutedEventArgs e)
    {
        _rightUserCollapsed = false;
        _userPinnedRightPanel = ActualWidth < 1120;
        _autoCollapsedRightPanel = false;
        SetRightPanelCollapsed(false);
    }

    private string _rightDrawerTag = "All";

    private void ApplyLogCardVisibility()
    {
        if (LogCard is null) return;
        bool tabAllowsLog = _rightDrawerTag == "All" || _rightDrawerTag == "Log";
        LogCard.Visibility = _currentNav == NavMode.Game && _cfg.ShowRuntimeLog && tabAllowsLog
            ? Visibility.Visible
            : Visibility.Collapsed;
    }

    private void RightDrawerTab_Checked(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || sender is not RadioButton { Tag: string tag }) return;
        if (RightPreviewHeader is null || PreviewFrame is null || RightStatsBox is null || LogCard is null) return;
        _rightDrawerTag = tag;
        bool all = tag == "All";
        RightPreviewHeader.Visibility = (all || tag == "Preview") ? Visibility.Visible : Visibility.Collapsed;
        PreviewFrame.Visibility = (all || tag == "Preview") ? Visibility.Visible : Visibility.Collapsed;
        RightStatsBox.Visibility = (all || tag == "Stats") ? Visibility.Visible : Visibility.Collapsed;
        ApplyLogCardVisibility();
    }

    private void MainWindow_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        // 窄窗（< 1120）下收起 RunBar 的文本，只留状态点与三个圆形按钮，顶栏不再溢出压住导航胶囊。
        // 放在 Home 提前返回之前：顶栏常驻，与当前页无关。
        ApplyRunBarCompact(e.NewSize.Width < 1120);
        if (!IsLoaded || _currentNav == NavMode.Home) return;
        if (e.NewSize.Width < 1120 && !_rightUserCollapsed && !_userPinnedRightPanel && RightRail.Visibility != Visibility.Visible)
        {
            _autoCollapsedRightPanel = true;
            SetRightPanelCollapsed(true);
        }
        else if (e.NewSize.Width >= 1120 && _autoCollapsedRightPanel && _currentNav == NavMode.Game)
        {
            // 自动恢复只在挂机页执行：工具页/关于页的右栏默认收起，不应被拉宽动作展开。
            // 离开挂机页时 NavigateTo 已清掉该标志，这里是第二道 guard。
            _autoCollapsedRightPanel = false;
            if (!_rightUserCollapsed)
            {
                // 与导航进页同一待遇：只淡入、不做列宽动画——拉宽瞬间列宽动画会与窗口
                // 缩放抢布局，同样造成横向挤压抖动。仅当右栏确实处于收起态才置位，
                // 否则 IsVisibleChanged 不触发、标志会泄漏到下一次手动展开。
                if (RightPanel.Visibility != Visibility.Visible) _suppressRightPanelAnim = true;
                SetRightPanelCollapsed(false);
            }
        }
    }

    /// <summary>
    /// RunBar 窄窗紧凑模式：收起状态/模式/场次/时长四段文本与两条 1px 分隔线，只留状态点与三个圆形按钮。
    /// </summary>
    private void ApplyRunBarCompact(bool compact)
    {
        if (RunBar is null) return;
        var visibility = compact ? Visibility.Collapsed : Visibility.Visible;
        RunBar.TxtRunBarState.Visibility = visibility;
        RunBar.TxtRunBarMode.Visibility = visibility;
        RunBar.TxtRunBarMatches.Visibility = visibility;
        RunBar.TxtRunBarElapsed.Visibility = visibility;
        RunBar.RunBarSepState.Visibility = visibility;
        RunBar.RunBarSepButtons.Visibility = visibility;
    }


    /// <summary>
    /// 点击模块胶囊：已选中的那一项再点一次也能回到游戏模块页。
    /// 必须用 Click 而不是 Checked——点已选中的 RadioButton 时 IsChecked 不变，Checked 不触发，
    /// 旧实现下从设置页想回游戏模块得先点别的再点回来（用户 2026-10-28 反馈）。
    /// 已是 Game 分区时 Checked 先跑（面板已就位），这里因 _currentNav 已是 Game 而跳过。
    /// </summary>
    private void RbModule_Click(object sender, RoutedEventArgs e)
    {
        if (_currentNav != NavMode.Game)
            NavigateTo(NavMode.Game);
    }

    private void BtnSettings_Click(object sender, RoutedEventArgs e)
    {
        _devMode = false;
        SaveUiToConfig();
        NavigateTo(NavMode.Settings);
    }

    private bool _devMode;

    /// <summary>
    /// 左栏「开发者」：进开发者页。只负责置位 _devMode 再交给 NavigateTo ——
    /// 页签显隐、页签条显隐、左栏高亮全部由路由表决定，这里不再手写一遍
    /// （旧写法有 8 行 Visibility 镜像逻辑，和 NavigateTo 里那份必须永远保持一致）。
    /// </summary>
    private void BtnDevTools_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        _devMode = true;
        NavigateTo(NavMode.Settings);
    }

    private void BtnUpdate_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        NavigateTo(NavMode.Update);
    }

    private void BtnLogViewer_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        NavigateTo(NavMode.LogViewer);
    }

    private void BtnGitHub_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        NavigateTo(NavMode.GitHub);
    }

    private void BtnNetwork_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        NavigateTo(NavMode.Network);
    }

    private void BtnFeedback_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        NavigateTo(NavMode.Feedback);
    }

    private void BtnAbout_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        NavigateTo(NavMode.About);
    }

    private void BtnLegal_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        NavigateTo(NavMode.Legal);
    }
}


