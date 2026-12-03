using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media.Animation;

namespace EfootballBot.Core.UI;

/// <summary>
/// PageScroll 悬浮滚动条淡入 / 淡出改走代码侧（减弱动态门控，v1.1.5.5 第三路）。
///
/// 为什么不能留在模板里：ScrollViewer 没有 VSM 状态，ReducedMotionVSM 盖不到它；
/// 模板 Trigger 的 Storyboard 又读不到 <see cref="MotionGate"/>，减弱动态开时照常播
/// 120ms 淡入 / 180ms 淡出。做法与 v1.1.5.4 的 NetworkPage 行悬停 / 选中同款
/// （NetworkPage.xaml.cs #9）：MouseEnter / Leave 事件驱动 + Template.FindName
/// 找 PART_VerticalScrollBar + 门控关时先清动画再直接置终值 Opacity。
///
/// 与 NetworkPage 不同的是接线位置：PageScroll 被 8 个页面共用（About / Feedback /
/// GameModules / GitHub / Legal / Network / Settings / Update），其中
/// GameModulesPage.xaml 与 NetworkPage.xaml 不在本路文件范围，不能逐页挂事件，
/// 所以做成附加行为，由 PageScroll 样式本身以 Setter 挂上（Controls.xaml）。
/// 不新建 Storyboard、不碰模板冻结：动画是代码侧 new 出来的 DoubleAnimation，
/// 不进模板密封的 Storyboard 树。
///
/// 行为（与原模板 Trigger 一致，只加门控分流）：
///   · 鼠标移入：淡入到 1（120ms，DurationFast）；移出：淡出到 0（180ms，DurationNormal）；
///   · 门控关（<see cref="MotionGate.AnimationsEnabled"/> 为 false）时不起任何动画，
///     先 BeginAnimation(null) 清掉正在跑的淡入 / 淡出（否则动画会钉住属性，本地值
///     写了也看不见——NetworkPage SetRowOverlay 同款注释），再直接置终值 Opacity；
///   · 门控在事件发生时现读：运行时改动效设置后下一次移入 / 移出即按新门控走，不用重启。
///
/// 两个与原 Trigger 不等价的点，用 Loaded / IsVisibleChanged 同步补齐：
///   · 切页回来、窗口刚加载时鼠标可能已经在滚动区上，收不到 MouseEnter，而模板
///     Trigger 的 IsMouseOver 在模板应用时就会求值——所以 Loaded 与 IsVisibleChanged
///     时按当前 IsMouseOver / IsVisible 一次同步到终态（NetworkPage LoadingRow
///     与 Loaded 同步覆盖层的同款做法）；
///   · 隐藏时直接落 0（不播淡出，反正看不见）。
///
/// 动画收尾：淡入 / 淡出用 NetworkPage 同款不带 Completed 清理的 DoubleAnimation
/// （HoldEnd 留在 0 / 1 的稳态值）。不用 FadeHelper.FadeTo：快速移入又移出时，
/// 前一个 FadeTo 的 Completed 可能在后一个动画起播后才触发，把 Opacity 清回前一
/// 个目标值、钉住滚动条；这里 Opacity 的唯一写者就是本行为，HoldEnd 无害，门控关
/// 的瞬时分支每次都先清动画再置值。
/// </summary>
public static class PageScrollFade
{
    public static readonly DependencyProperty EnableFadeProperty =
        DependencyProperty.RegisterAttached(
            "EnableFade", typeof(bool), typeof(PageScrollFade),
            new PropertyMetadata(false, OnEnableFadeChanged));

    public static bool GetEnableFade(DependencyObject d)
        => (bool)d.GetValue(EnableFadeProperty);

    public static void SetEnableFade(DependencyObject d, bool value)
        => d.SetValue(EnableFadeProperty, value);

    private sealed class PageScrollState
    {
        public bool Attached;
    }

    private static readonly ConditionalWeakTable<ScrollViewer, PageScrollState> _states = new();

    private static void OnEnableFadeChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not ScrollViewer sv) return;
        if (e.NewValue is true)
        {
            var state = _states.GetOrCreateValue(sv);
            if (state.Attached) return; // 已挂过，不重复挂
            state.Attached = true;
            sv.MouseEnter += OnScrollViewerMouseEnter;
            sv.MouseLeave += OnScrollViewerMouseLeave;
            sv.Loaded += OnScrollViewerLoaded;
            sv.IsVisibleChanged += OnScrollViewerIsVisibleChanged;
            if (sv.IsLoaded) SyncToCurrentState(sv);
        }
        else if (_states.TryGetValue(sv, out var old))
        {
            sv.MouseEnter -= OnScrollViewerMouseEnter;
            sv.MouseLeave -= OnScrollViewerMouseLeave;
            sv.Loaded -= OnScrollViewerLoaded;
            sv.IsVisibleChanged -= OnScrollViewerIsVisibleChanged;
            _states.Remove(sv);
        }
    }

    private static void OnScrollViewerMouseEnter(object sender, MouseEventArgs e)
    {
        if (sender is ScrollViewer sv) FadeBar(sv, 1.0);
    }

    private static void OnScrollViewerMouseLeave(object sender, MouseEventArgs e)
    {
        if (sender is ScrollViewer sv) FadeBar(sv, 0.0);
    }

    private static void OnScrollViewerLoaded(object sender, RoutedEventArgs e)
    {
        if (sender is ScrollViewer sv) SyncToCurrentState(sv);
    }

    private static void OnScrollViewerIsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (sender is ScrollViewer sv) SyncToCurrentState(sv);
    }

    /// <summary>按当前悬停 / 可见状态一次同步到终态（加载与显隐切换时鼠标可能已在上面，收不到 MouseEnter）。</summary>
    private static void SyncToCurrentState(ScrollViewer sv)
    {
        if (!sv.IsVisible)
        {
            SetBarOpacity(sv, 0.0);
            return;
        }
        if (sv.IsMouseOver) FadeBar(sv, 1.0);
        else SetBarOpacity(sv, 0.0);
    }

    /// <summary>悬浮条淡到目标值；门控关时直接置终值。时长与原模板 Trigger 一致：淡入 120ms / 淡出 180ms。</summary>
    private static void FadeBar(ScrollViewer sv, double to)
    {
        if (!MotionGate.AnimationsEnabled)
        {
            SetBarOpacity(sv, to);
            return;
        }
        if (FindBar(sv) is not ScrollBar bar) return;
        Duration duration = to >= 1.0 ? MotionGate.FastDuration : MotionGate.NormalDuration;
        bar.BeginAnimation(UIElement.OpacityProperty, new DoubleAnimation(to, duration)
        {
            EasingFunction = MotionGate.EaseOut(),
        });
    }

    /// <summary>清掉悬浮条上正在跑的动画并一次放到终值 Opacity（NetworkPage SetRowOverlay 同款）。</summary>
    private static void SetBarOpacity(ScrollViewer sv, double opacity)
    {
        if (FindBar(sv) is not ScrollBar bar) return;
        bar.BeginAnimation(UIElement.OpacityProperty, null);
        bar.Opacity = opacity;
    }

    /// <summary>每次现找 PART_VerticalScrollBar，不缓存：模板重应用后旧引用会过期。找不到（模板未应用）就跳过。</summary>
    private static ScrollBar? FindBar(ScrollViewer sv)
    {
        sv.ApplyTemplate();
        return sv.Template?.FindName("PART_VerticalScrollBar", sv) as ScrollBar;
    }
}
