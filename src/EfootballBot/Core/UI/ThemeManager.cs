using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Media.Imaging;
using Wpf.Ui.Appearance;
using Wpf.Ui.Controls;

namespace EfootballBot.Core.UI;

/// <summary>
/// 主题切换管理：6 套暗黑毛玻璃配色 × 2 种外观世界（默认 Liquid Glass 黑玻璃 / Windows 11 云母）。
/// 1. Obsidian（黑曜极夜 · 默认）
/// 2. Silver（霜银流光）
/// 3. Violet（玄夜幻紫）
/// 4. Emerald（翡翠绿茵）
/// 5. Crimson（绯焰流火）
/// 6. Sky（天蓝晴空 · 浅蓝主题，曲线与示意图同色）
/// </summary>
public static class ThemeManager
{
    public const string Obsidian = "Obsidian";
    public const string Silver = "Silver";
    public const string Violet = "Violet";
    public const string Emerald = "Emerald";
    public const string Crimson = "Crimson";
    public const string Sky = "Sky";

    public static readonly string[] All = [Obsidian, Silver, Violet, Emerald, Crimson, Sky];

    /// <summary>视觉世界：Liquid Glass（默认，近纯黑毛玻璃 + 玻璃渐变卡片 + 抖色噪点）。</summary>
    public const string WorldGlass = "Glass";
    /// <summary>视觉世界：Windows 11 云母（系统云母/亚克力 + 现代扁平卡片）。</summary>
    public const string WorldFluent = "Fluent";
    public static readonly string[] Worlds = [WorldGlass, WorldFluent];

    private static bool _validated;
    private static bool _wpfUiDarkApplied;
    private static string _activeTheme = Obsidian;
    public static string ActiveTheme => _activeTheme;
    private static readonly Lazy<Brush> _cachedNoiseBrush = new(CreateNoiseBrush);

    /// <summary>规范化主题名称；旧配置（Dark / Light / DeepBlue / Amber）及未知值回落到黑曜极夜。</summary>
    public static string NormalizeTheme(string? name)
    {
        var trimmed = name?.Trim();
        foreach (var item in All)
        {
            if (string.Equals(trimmed, item, StringComparison.OrdinalIgnoreCase))
                return item;
        }
        return Obsidian;
    }

    public static string DisplayName(string? key) => NormalizeTheme(key) switch
    {
        Silver => "霜银流光",
        Violet => "玄夜幻紫",
        Emerald => "翡翠绿茵",
        Crimson => "绯焰流火",
        Sky => "天蓝晴空",
        _ => "黑曜极夜",
    };

    public static string WorldDisplayName(string? world) => IsGlassWorld(world)
        ? "Liquid Glass"
        : "Windows 11（云母）";

    /// <summary>是否是 Liquid Glass 世界（空值或未知值一律视为默认的 Glass）。</summary>
    public static bool IsGlassWorld(string? world)
        => !string.Equals(world?.Trim(), WorldFluent, StringComparison.OrdinalIgnoreCase);

    private static string _activeWorld = WorldGlass;
    private static IReadOnlyDictionary<string, string>? _activeColors;
    private static int _glassTint = 50;

    /// <summary>当前液态玻璃浓度（0=最通透，100=色调最重，50=默认观感）。</summary>
    public static int GlassTint => _glassTint;

    /// <summary>当前生效的外观世界（供无边框弹窗零 I/O 读取）。</summary>
    public static string ActiveWorld => _activeWorld;

    public static string NormalizeWorld(string? world) => IsGlassWorld(world) ? WorldGlass : WorldFluent;

    /// <summary>由 MainWindow 接线：O1 淡入的目标（中栏内容 Grid）。未接线时按名查找，找不到则同步重写。</summary>
    internal static Func<FrameworkElement?>? ThemeFadeTargetProvider { get; set; }

    /// <summary>
    /// O1 延迟重写完成后的回调（主题, 世界）：MainWindow 接线后用它重跑
    /// HighlightThemeCard/HighlightWorldCard——那两个方法在 ApplyTheme 返回后
    /// 同步读资源，延迟重写时读到的是旧 Token，卡片高亮会落后一次点击，
    /// 必须在重写落定后再跑一次。用实际落定的值回调，不读 Navigation 的待定字段。
    /// </summary>
    internal static Action<string, string>? DeferredApplyCompleted { get; set; }

    /// <summary>
    /// 主题 token 落定后触发（同步与延迟淡入两条路径都汇到 ApplyThemeCore，落点唯一）：
    /// 代码侧捕获了旧画笔实例的行（网络延迟圆点、运行日志行、历史日志已渲染行）用它重算/重渲，
    /// 否则已物化行保持旧主题色、新行用新色，同屏混色。订阅方只做轻量重算/重渲，不做全量重建。
    /// </summary>
    public static event Action? ThemeApplied;

    // O1 主题切换过渡的状态机：0 空闲，1 淡出中（重写待定），2 淡入中。
    private static int _themeTransitionState;
    private static string? _pendingTransitionTheme;
    private static string? _pendingTransitionWorld;

    /// <summary>O1：重写前淡出（FastDuration，120ms）。</summary>
    private static Duration ThemeFadeOutDuration => MotionGate.FastDuration;

    /// <summary>O1：重写后淡入（NormalDuration，180ms）。</summary>
    private static Duration ThemeFadeInDuration => MotionGate.NormalDuration;

    /// <summary>
    /// 主题切换过渡（O1）：点主题卡/世界卡时是“重写前淡出 120ms → 重写 → 淡入 180ms”，
    /// 只对中栏内容 Grid 做透明度动画，绝不动窗口本身的透明度。
    /// 切换是低频操作；同值重申（确认按钮）与启动时（窗口未加载）直接同步重写，不播动画。
    /// 门控关时一律同步重写。淡出/淡入进行中又有新请求：只记最新目标，当前段播完再走一轮。
    /// </summary>
    public static void ApplyTheme(string? themeName, string? world = null)
    {
        var normalized = NormalizeTheme(themeName);
        var worldNorm = NormalizeWorld(world);
        bool sameAsActive = string.Equals(normalized, _activeTheme, StringComparison.Ordinal)
            && string.Equals(worldNorm, _activeWorld, StringComparison.Ordinal);
        if (!MotionGate.AnimationsEnabled || (sameAsActive && _themeTransitionState == 0))
        {
            ResetThemeTransition();
            ApplyThemeCore(normalized, worldNorm);
            return;
        }
        var target = ResolveThemeFadeTarget();
        if (target is null)
        {
            ResetThemeTransition();
            ApplyThemeCore(normalized, worldNorm);
            return;
        }
        if (_themeTransitionState is 1 or 2)
        {
            // 正在淡出/淡入：只记最新目标，当前段播完再走一轮（最新请求胜出）
            _pendingTransitionTheme = normalized;
            _pendingTransitionWorld = worldNorm;
            return;
        }
        _pendingTransitionTheme = normalized;
        _pendingTransitionWorld = worldNorm;
        _themeTransitionState = 1;
        var fadeOut = new DoubleAnimation(0.0, ThemeFadeOutDuration) { EasingFunction = MotionGate.EaseOut() };
        fadeOut.Completed += (_, _) =>
        {
            if (_themeTransitionState != 1) return;
            var t = _pendingTransitionTheme ?? normalized;
            var w = _pendingTransitionWorld ?? worldNorm;
            _pendingTransitionTheme = null;
            _pendingTransitionWorld = null;
            ApplyThemeCore(t, w);
            RefreshWindowBackground();
            _themeTransitionState = 2;
            var fadeIn = new DoubleAnimation(1.0, ThemeFadeInDuration) { EasingFunction = MotionGate.EaseOut() };
            fadeIn.Completed += (_, _) =>
            {
                if (_themeTransitionState != 2) return;
                _themeTransitionState = 0;
                target.BeginAnimation(UIElement.OpacityProperty, null);
                target.Opacity = 1;
                if (_pendingTransitionTheme is not null)
                {
                    var pt = _pendingTransitionTheme;
                    var pw = _pendingTransitionWorld;
                    _pendingTransitionTheme = null;
                    _pendingTransitionWorld = null;
                    ApplyTheme(pt, pw);
                }
            };
            target.BeginAnimation(UIElement.OpacityProperty, fadeIn);
            try { DeferredApplyCompleted?.Invoke(t, w); } catch { /* 高亮重跑失败不影响淡入 */ }
        };
        target.BeginAnimation(UIElement.OpacityProperty, fadeOut);
    }

    /// <summary>
    /// 同步重写前复位 O1 状态机：门控中途关闭会让本次走同步分支，若不复位，
    /// 在途淡出/淡入的 Completed 会把旧待定主题盖到新主题上。复位时一并清掉
    /// 目标上在途的透明度动画并落到 Opacity=1（动画 HoldEnd 否则会把中栏
    /// 钉在淡出终值 0）；清不掉目标时至少保证 Completed 因状态不符而直接返回。
    /// </summary>
    private static void ResetThemeTransition()
    {
        _themeTransitionState = 0;
        _pendingTransitionTheme = null;
        _pendingTransitionWorld = null;
        var target = ResolveThemeFadeTarget();
        if (target is null) return;
        target.BeginAnimation(UIElement.OpacityProperty, null);
        target.Opacity = 1;
    }

    private static FrameworkElement? ResolveThemeFadeTarget()
    {
        try
        {
            if (ThemeFadeTargetProvider?.Invoke() is { } provided) return provided;
            if (Application.Current?.MainWindow is FrameworkElement window && window.IsLoaded)
                return window.FindName("CenterContentGrid") as FrameworkElement;
        }
        catch { /* 找不到目标：同步重写 */ }
        return null;
    }

    /// <summary>
    /// 延迟重写后补刷窗口底色：ApplyTheme 会把 Resources["WindowBg"] 复原成纯色，
    /// 调用方的 ApplyWindowAppearance 已在旧 Token 下跑过（只贴了旧底色）；
    /// 这里按新主题重新算玻璃不透明度并写回资源与窗口 Background。
    /// 只在 O1 的延迟重写路径调用；同步路径不需要（调用方随后即调 ApplyWindowAppearance）。
    /// </summary>
    private static void RefreshWindowBackground()
    {
        var window = Application.Current?.MainWindow;
        var app = Application.Current?.Resources;
        if (window is null || app is null) return;
        if (app["WindowBg"] is not SolidColorBrush cur) return;
        byte alpha = ShellAlpha(_activeWorld);
        var glass = new SolidColorBrush(Color.FromArgb(alpha, cur.Color.R, cur.Color.G, cur.Color.B));
        glass.Freeze();
        app["WindowBg"] = glass;
        window.Background = glass;
    }

    /// <summary>窗口底色玻璃不透明度（与 ApplyWindowBackdrop 同一套算式，抽出来共用）。</summary>
    private static byte ShellAlpha(string? world)
    {
        int a = IsGlassWorld(world) ? (_activeTheme == Obsidian ? 0x84 : 0x92) : 0xF2;
        if (IsGlassWorld(world)) a = Math.Clamp(a + (_glassTint - 50) * 2 / 5, 0x60, 0xE6);
        return (byte)a;
    }

    /// <summary>把指定暗黑主题 + 外观世界的所有 Token 颜色写入 Application.Current.Resources。</summary>
    private static void ApplyThemeCore(string? themeName, string? world = null)
    {
        bool glass = IsGlassWorld(world);
        _activeWorld = NormalizeWorld(world);
        var normalized = NormalizeTheme(themeName);
        _activeTheme = normalized;
        var source = ThemePalette.For(normalized, world);

        // 对齐同层轨道 token，避免滚动条/页签轨道与栏底出现色差接缝。
        // NavSectionBg 不再强制写成 TrackBg：palette（#33FFFFFF）与 Tokens.xaml 的值
        // 原来被这行静默覆盖、永远不生效；删掉覆盖后以 palette 为准（全文搜过，
        // 目前没有任何 XAML 引用 NavSectionBg，Tokens.xaml 侧无需改动）。
        var colors = new Dictionary<string, string>(source, StringComparer.Ordinal);
        foreach (var key in new[] { "TrackBg", "TabTrackBg" })
            colors[key] = colors["TrackBg"];

        if (!_validated)
        {
            _validated = true;
            if (ThemePalette.Validate() is { Length: > 0 } problems)
            {
                var msg = "主题 Token 不完整：" + string.Join("；", problems);
                global::System.Diagnostics.Debug.WriteLine(msg);
                try
                {
                    global::EfootballBot.Core.Logging.FileLogger.Instance
                        .Write(msg, global::EfootballBot.Core.LogLevel.Warn);
                }
                catch { /* 日志未初始化：忽略 */ }
            }
        }

        var app = Application.Current.Resources;
        foreach (var (key, hex) in colors)
        {
            var color = ParseColor(hex, key);
            var brush = new SolidColorBrush(color);
            brush.Freeze();
            app[key] = brush;
            app[key + "Color"] = color;
        }

        // ---- 世界级复合资源（渐变色块 / 投影 / 主题辉光 / 噪点）----
        _activeColors = colors;

        // 液态玻璃：斜向多停点渐变（左上镜面高光 → 中部薄雾 → 底部微反光），
        // 描边用 135° 渐变做「迎光边亮、背光边弱」的玻璃边缘反光。WPF 无法真实折射，以此近似。
        // 浓度滑块（透明度↔色调）通过 ApplyGlassTint 即时重建这些画刷。
        BuildLiquidGlassResources(colors);

        app["PrimaryBtnFill"] = BuildGradient(colors, "PrimaryBtnFrom", "PrimaryBtnMid", "PrimaryBtnTo", 0.0, 0.55, 1.0);
        if (glass)
        {
            var cardShadow = new DropShadowEffect { Color = Colors.Black, BlurRadius = 16, ShadowDepth = 4, Opacity = 0.36 };
            cardShadow.Freeze();
            app["CardShadowEffect"] = cardShadow;
        }
        else
        {
            app["CardShadowEffect"] = null;
        }

        var accentColor = ParseColor(colors.GetValueOrDefault("Accent"), "Accent");
        var accentShadow = new DropShadowEffect
        {
            Color = Color.FromArgb(0x55, accentColor.R, accentColor.G, accentColor.B),
            BlurRadius = 18,
            ShadowDepth = 0,
            Opacity = 0.32,
        };
        accentShadow.Freeze();
        app["AccentShadow"] = accentShadow;
        app["DitherNoiseBrush"] = glass ? _cachedNoiseBrush.Value : Brushes.Transparent;

        // 5 套全部为暗黑主题：首次应用即可，避免每次切主题重复触发全库资源重刷
        if (!_wpfUiDarkApplied)
        {
            try
            {
                ApplicationThemeManager.Apply(ApplicationTheme.Dark);
                _wpfUiDarkApplied = true;
            }
            catch
            {
                // 主题服务尚未初始化时忽略：自定义 Token 仍然生效
            }
        }

        // W7：token 已全部落定，通知代码侧捕获了旧画笔实例的行重算/重渲。
        // 订阅方失败不影响主题落定。
        try { ThemeApplied?.Invoke(); } catch { /* 行重刷失败不影响主题落定 */ }
    }

    /// <summary>
    /// 即时调整液态玻璃浓度（0~100）并重建玻璃渐变。
    /// 未应用主题时只记录数值，等下一次 <see cref="ApplyTheme"/> 生效。
    /// </summary>
    public static void ApplyGlassTint(int tint)
    {
        _glassTint = Math.Clamp(tint, 0, 100);
        if (Application.Current is not null && _activeColors is not null)
            BuildLiquidGlassResources(_activeColors);
    }

    /// <summary>按当前浓度缩放玻璃 Token 的透明度与色深：0 最通透，100 色调最重且对比度最高。</summary>
    private static void BuildLiquidGlassResources(IReadOnlyDictionary<string, string> colors)
    {
        var app = Application.Current?.Resources;
        if (app is null) return;

        double t = _glassTint / 100.0;
        double factor = 0.3 + t * 1.4;
        double edgeFactor = 0.72 + t * 0.48;
        Color Pick(string key) => ScaleAlpha(ParseColor(colors.GetValueOrDefault(key), key), factor);
        Color PickEdge(string key) => ScaleAlpha(ParseColor(colors.GetValueOrDefault(key), key), edgeFactor);

        static byte BlendByte(byte a, byte b, double ratio)
            => (byte)Math.Clamp((int)Math.Round(a + (b - a) * ratio), 0, 255);

        static Color BlendColor(Color a, Color b, double ratio) => Color.FromArgb(
            BlendByte(a.A, b.A, ratio),
            BlendByte(a.R, b.R, ratio),
            BlendByte(a.G, b.G, ratio),
            BlendByte(a.B, b.B, ratio));

        var glassBase = ParseColor(colors.GetValueOrDefault("GlassBg"), "GlassBg");
        if (glassBase == Colors.Transparent)
            glassBase = Color.FromRgb(0x1A, 0x1A, 0x22);

        var clearTop = Color.FromArgb(0x2E, 0xFF, 0xFF, 0xFF);
        var clearMid = Color.FromArgb(0x14, 0xFF, 0xFF, 0xFF);
        var clearLow = Color.FromArgb(0x08, 0xFF, 0xFF, 0xFF);

        var tintTop = Color.FromArgb(0xC8, BlendByte(glassBase.R, 255, 0.20), BlendByte(glassBase.G, 255, 0.20), BlendByte(glassBase.B, 255, 0.20));
        var tintMid = Color.FromArgb(0xBA, glassBase.R, glassBase.G, glassBase.B);
        var tintLow = Color.FromArgb(0xCC, (byte)(glassBase.R * 0.85), (byte)(glassBase.G * 0.85), (byte)(glassBase.B * 0.85));

        app["GlassFill"] = MakeGradient(
            Pick("GlassFillTop"), Pick("GlassFillMid"), Pick("GlassFillBottom"),
            0.0, 0.16, 1.0, new Point(0, 0), new Point(0, 1));
        app["LiquidGlassFill"] = MakeGradient(
            BlendColor(clearTop, tintTop, t),
            BlendColor(clearMid, tintMid, t),
            BlendColor(clearLow, tintLow, t),
            0.0, 0.48, 1.0, new Point(0, 0), new Point(0.55, 1));
        app["LiquidGlassStroke"] = MakeGradient(
            PickEdge("LiquidGlassEdge"), PickEdge("LiquidGlassEdgeFade"), PickEdge("LiquidGlassEdgeLow"),
            0.0, 0.55, 1.0, new Point(0, 0), new Point(1, 1));
        app["LiquidGlassStrokeHover"] = MakeGradient(
            PickEdge("LiquidGlassEdgeHover"), PickEdge("LiquidGlassEdgeFade"), PickEdge("LiquidGlassEdgeLow"),
            0.0, 0.55, 1.0, new Point(0, 0), new Point(1, 1));
        double sheenFactor = 1.0 - t * 0.35;
        app["LiquidGlassSheen"] = MakeGradient(
            ScaleAlpha(Color.FromArgb(0x4C, 0xFF, 0xFF, 0xFF), sheenFactor),
            ScaleAlpha(Color.FromArgb(0x14, 0xFF, 0xFF, 0xFF), sheenFactor),
            Colors.Transparent,
            0.0, 0.38, 0.65, new Point(0, 0), new Point(0, 1));
        // 顶部一级导航的选中胶囊：上亮下暗的玻璃渐变 + 镜面描边（随浓度滑块一起变化）
        app["NavPillFill"] = MakeGradient(
            Pick("SelectFillStrong"), Pick("SelectFill"), Pick("SelectFill"),
            0.0, 0.55, 1.0, new Point(0, 0), new Point(0.4, 1));
    }

    private static LinearGradientBrush MakeGradient(
        Color from, Color mid, Color to, double at0, double at1, double at2, Point start, Point end)
    {
        var brush = new LinearGradientBrush { StartPoint = start, EndPoint = end };
        brush.GradientStops.Add(new GradientStop(from, at0));
        brush.GradientStops.Add(new GradientStop(mid, at1));
        brush.GradientStops.Add(new GradientStop(to, at2));
        brush.Freeze();
        return brush;
    }

    private static Color ScaleAlpha(Color color, double factor)
    {
        int alpha = (int)Math.Round(color.A * factor);
        return Color.FromArgb((byte)Math.Clamp(alpha, 0, 255), color.R, color.G, color.B);
    }

    /// <summary>解析 #RRGGBB / #AARRGGBB；非法值返回透明并写调试输出，绝不让主题切换抛异常。</summary>
    private static Color ParseColor(string? hex, string key)
    {
        if (!string.IsNullOrWhiteSpace(hex))
        {
            try
            {
                if (ColorConverter.ConvertFromString(hex) is Color c) return c;
            }
            catch { /* 非法颜色串：走下面的降级 */ }
        }
        global::System.Diagnostics.Debug.WriteLine($"[theme] 颜色 Token 非法：{key}={hex}");
        return Colors.Transparent;
    }

    private static LinearGradientBrush BuildGradient(
        IReadOnlyDictionary<string, string> colors, string from, string mid, string to,
        double at0, double at1, double at2,
        Point? startPoint = null, Point? endPoint = null)
    {
        Color Pick(string key) => colors.TryGetValue(key, out var hex)
            ? ParseColor(hex, key)
            : Colors.Transparent;

        var brush = new LinearGradientBrush
        {
            StartPoint = startPoint ?? new Point(0, 0),
            EndPoint = endPoint ?? new Point(0, 1),
        };
        brush.GradientStops.Add(new GradientStop(Pick(from), at0));
        brush.GradientStops.Add(new GradientStop(Pick(mid), at1));
        brush.GradientStops.Add(new GradientStop(Pick(to), at2));
        brush.Freeze();
        return brush;
    }

    /// <summary>抖色噪点：打散 Acrylic 深色背景的色带（banding），只贴在窗口最底层、不参与命中测试。</summary>
    private static Brush CreateNoiseBrush()
    {
        try
        {
            var image = new BitmapImage();
            image.BeginInit();
            image.CacheOption = BitmapCacheOption.OnLoad;
            image.UriSource = new Uri("pack://application:,,,/Assets/dither-noise.png", UriKind.Absolute);
            image.EndInit();
            image.Freeze();

            var brush = new ImageBrush(image)
            {
                TileMode = TileMode.Tile,
                Viewport = new Rect(0, 0, 128, 128),
                ViewportUnits = BrushMappingMode.Absolute,
                Stretch = Stretch.None,
                AlignmentX = AlignmentX.Left,
                AlignmentY = AlignmentY.Top,
            };
            brush.Freeze();
            return brush;
        }
        catch
        {
            return Brushes.Transparent;
        }
    }

    /// <summary>
    /// 窗口材质（Acrylic / Mica / Tabbed）。必须在 <see cref="ApplyTheme"/> 之后调用。
    /// Glass 世界默认强制 Acrylic + 0x8C（近纯黑毛玻璃透出壁纸）；
    /// Fluent 世界使用 Mica + 0xF2（柔和云母）。
    /// </summary>
    public static bool ApplyWindowBackdrop(Window? window, string? preference, string? world = null)
    {
        if (window is null || Application.Current is null) return false;

        var want = (preference ?? "Auto").Trim().ToLowerInvariant() switch
        {
            "none" => WindowBackdropType.None,
            "acrylic" => WindowBackdropType.Acrylic,
            "tabbed" => WindowBackdropType.Tabbed,
            "mica" => WindowBackdropType.Mica,
            _ => WindowBackdropType.Mica,
        };

        if (IsGlassWorld(world) && want is WindowBackdropType.Mica or WindowBackdropType.Auto)
            want = WindowBackdropType.Acrylic;
        else if (!IsGlassWorld(world) && want == WindowBackdropType.Acrylic)
            want = WindowBackdropType.Mica;

        byte shellAlpha = ShellAlpha(world);

        try
        {
            if (want != WindowBackdropType.None && !WindowBackdrop.IsSupported(want))
                want = WindowBackdropType.None;

            if (want == WindowBackdropType.None)
            {
                WindowBackdrop.RemoveBackdrop(window);
                if (Application.Current.Resources["WindowBg"] is Brush solid) window.Background = solid;
                return false;
            }

            WindowBackdrop.ApplyBackdrop(window, want);

            if (Application.Current.Resources["WindowBg"] is SolidColorBrush cur)
            {
                var glass = new SolidColorBrush(Color.FromArgb(shellAlpha, cur.Color.R, cur.Color.G, cur.Color.B));
                glass.Freeze();
                Application.Current.Resources["WindowBg"] = glass;
                window.Background = glass;
            }
            return true;
        }
        catch
        {
            return false;
        }
    }

    /// <summary>获取某主题（可指定世界）下某个 Token 的颜色。</summary>
    public static Brush GetBrush(string themeName, string token, string? world = null)
    {
        var colors = ThemePalette.For(themeName, world);
        if (!colors.TryGetValue(token, out var hex)) return Brushes.Transparent;
        var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(hex));
        brush.Freeze();
        return brush;
    }
}
