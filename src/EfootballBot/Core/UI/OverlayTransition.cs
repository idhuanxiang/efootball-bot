using System.Windows;
using System.Windows.Controls;

namespace EfootballBot.Core.UI;

/// <summary>
/// O6 右栏宽度动画代理——ColumnDefinition.Width 是 GridLength，不能直接做
/// DoubleAnimation；动画本文件的 AnimatedRightWidth 附加属性，回调里按像素
/// 写回 RightCol.Width。只在用户点击收起/展开时跑一次（180ms），拖拽调宽
/// （RightSplitter_DragCompleted）不走这里，保持即时跟手。
/// 主题浮层的入场/退场与玻璃浓度滑杆松手收尾（旧 H1/H8）已在 v1.1.5.11 删掉，
/// 主题切换全部直达，不再播任何动画。
/// </summary>
public static class OverlayTransition
{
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
