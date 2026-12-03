using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace EfootballBot.Core.UI;

/// <summary>
/// H1 主题浮层（ThemeOverlay）入场/退场 + H8 玻璃浓度滑杆松手收尾 + O6 右栏宽度动画代理。
///
/// H1：打开 140ms 淡入（审计要求 120–150ms，取中间值）+ 0.97→1 缩放
/// （RenderTransform，CubicEase EaseOut，与切页同款缓动）；遮罩 Scrim 与浮层
/// 是同一层（ThemeOverlay 的 Background 就是 Scrim），浮层整体透明度动画
/// 即遮罩同步 150ms 过渡；关闭 100ms 淡出再隐藏（隐藏由调用方在回调里做）。
/// 只动 Opacity 与 RenderTransform，不碰 Width/Height/Margin，不新增 BlurEffect。
/// 不对窗口本身的 Opacity 做动画（会影响 DWM 阴影），只动浮层 Border 与卡片。
///
/// H8：拖动中保持即时跟手不加动画；只在松手（DragCompleted/鼠标抬起/键盘调完）
/// 后对预览区（GlassPreviewBox）做一次 150ms 透明度淡入收尾（0.7→1）。
/// 绝不对每次 ApplyGlassTint 调用加动画。
///
/// O6：列宽动画代理——ColumnDefinition.Width 是 GridLength，不能直接做
/// DoubleAnimation；动画本文件的 AnimatedRightWidth 附加属性，回调里按像素
/// 写回 RightCol.Width。只在用户点击收起/展开时跑一次（180ms），拖拽调宽
/// （RightSplitter_DragCompleted）不走这里，保持即时跟手。
/// 门控：各方法内部先读 MotionGate.AnimationsEnabled，为 false 时直接落到
/// 稳定态（不播动画、不回调延迟——调用方仍需执行自己的瞬时切换）。
/// </summary>
public static class OverlayTransition
{
    /// <summary>入场 140ms（审计 H1：120–150ms）。</summary>
    private static readonly Duration EnterDuration = new(TimeSpan.FromMilliseconds(140));

    /// <summary>退场 100ms 淡出。</summary>
    private static readonly Duration ExitDuration = new(TimeSpan.FromMilliseconds(100));

    /// <summary>玻璃收尾 150ms（审计 H8）。</summary>
    private static readonly Duration SettleDuration = new(TimeSpan.FromMilliseconds(150));

    /// <summary>入场缩放起点（审计 H1：0.97→1）。</summary>
    private const double EnterScaleFrom = 0.97;

    /// <summary>
    /// H1 入场：浮层淡入（0→1，含 Scrim）+ 卡片从中心轻微放大（0.97→1）。
    /// 门控关时直接落到稳定态（Opacity=1、缩放=1）。
    /// </summary>
    public static void PlayEnter(FrameworkElement overlay, FrameworkElement card)
    {
        if (overlay is null || card is null) return;
        if (!MotionGate.AnimationsEnabled)
        {
            overlay.BeginAnimation(UIElement.OpacityProperty, null);
            overlay.Opacity = 1;
            card.RenderTransform = new ScaleTransform(1, 1);
            card.RenderTransformOrigin = new Point(0.5, 0.5);
            return;
        }
        var ease = MotionGate.EaseOut();
        overlay.BeginAnimation(UIElement.OpacityProperty, null);
        overlay.Opacity = 0;
        card.RenderTransformOrigin = new Point(0.5, 0.5);
        var scale = new ScaleTransform(EnterScaleFrom, EnterScaleFrom);
        card.RenderTransform = scale;

        overlay.BeginAnimation(UIElement.OpacityProperty,
            new DoubleAnimation(1.0, EnterDuration) { EasingFunction = ease });
        scale.BeginAnimation(ScaleTransform.ScaleXProperty,
            new DoubleAnimation(1.0, EnterDuration) { EasingFunction = ease });
        scale.BeginAnimation(ScaleTransform.ScaleYProperty,
            new DoubleAnimation(1.0, EnterDuration) { EasingFunction = ease });
    }

    /// <summary>
    /// H1 退场：浮层 100ms 淡出（当前透明度→0），播完回调 <paramref name="onCompleted"/>，
    /// 调用方在回调里把 Visibility 置为 Collapsed。门控关时立即回调（不播动画）。
    /// </summary>
    public static void PlayExit(FrameworkElement overlay, Action onCompleted)
    {
        if (overlay is null || onCompleted is null) return;
        if (!MotionGate.AnimationsEnabled)
        {
            onCompleted();
            return;
        }
        var fadeOut = new DoubleAnimation(0.0, ExitDuration) { EasingFunction = MotionGate.EaseOut() };
        fadeOut.Completed += (_, _) => onCompleted();
        overlay.BeginAnimation(UIElement.OpacityProperty, fadeOut);
    }

    /// <summary>H8 松手收尾：预览区 150ms 透明度淡入（0.7→1）。门控关时不动。</summary>
    public static void PlayGlassSettle(FrameworkElement previewBox)
    {
        if (previewBox is null || !MotionGate.AnimationsEnabled) return;
        previewBox.BeginAnimation(UIElement.OpacityProperty, null);
        previewBox.Opacity = 0.7;
        var fade = new DoubleAnimation(1.0, SettleDuration) { EasingFunction = MotionGate.EaseOut() };
        fade.Completed += (_, _) =>
        {
            previewBox.BeginAnimation(UIElement.OpacityProperty, null);
            previewBox.Opacity = 1;
        };
        previewBox.BeginAnimation(UIElement.OpacityProperty, fade);
    }

    // ---------------- O6 右栏列宽动画代理 ----------------

    /// <summary>右栏宽度代理（像素）：动画它，回调里写回 RightCol.Width。</summary>
    public static readonly DependencyProperty AnimatedRightWidthProperty =
        DependencyProperty.RegisterAttached(
            "AnimatedRightWidth", typeof(double), typeof(OverlayTransition),
            new PropertyMetadata(0.0, OnAnimatedRightWidthChanged));

    public static double GetAnimatedRightWidth(DependencyObject d)
        => (double)d.GetValue(AnimatedRightWidthProperty);

    public static void SetAnimatedRightWidth(DependencyObject d, double value)
        => d.SetValue(AnimatedRightWidthProperty, value);

    private static void OnAnimatedRightWidthChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not FrameworkElement el || e.NewValue is not double v) return;
        if (el.FindName("RightCol") is ColumnDefinition col)
            col.Width = new GridLength(Math.Max(0, v), GridUnitType.Pixel);
    }
}
