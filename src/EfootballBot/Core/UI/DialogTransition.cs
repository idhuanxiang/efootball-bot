using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace EfootballBot.Core.UI;

/// <summary>
/// H1 弹窗入场 / 退场过渡（AppDialog、StartConfirmDialog 共用）。
/// 与切页过渡（MainWindow.Navigation.AnimatePageIn）同一种缓动：CubicEase EaseOut。
///
/// 只对内容 Border（Shell）做 Opacity + RenderTransform 动画，绝不对窗口本身的
/// Opacity 做动画（会影响 DWM 阴影）。不碰 Width/Height/Margin，不新增 BlurEffect，
/// 不用弹性 / 弹跳缓动。
///
/// 与各弹窗的业务计时器（如 StartConfirmDialog 的 5 秒倒计时）无任何共享状态：
/// 入场 / 退场动画只动 Shell 的 Opacity/RenderTransform，倒计时只动 OkBtn 与
/// CountdownHint，两者互不干扰；动画也不阻塞、不延迟、不重置计时器。
/// </summary>
public static class DialogTransition
{
    /// <summary>入场：140ms（审计 H1 要求 120–150ms）。</summary>
    private static readonly Duration EnterDuration = new(TimeSpan.FromMilliseconds(140));

    /// <summary>退场：100ms 淡出。</summary>
    private static readonly Duration ExitDuration = new(TimeSpan.FromMilliseconds(100));

    /// <summary>入场缩放起点（审计 H1：从 0.97 到 1）。</summary>
    private const double EnterScaleFrom = 0.97;

    // 正在播退场动画的窗口：100ms 内重复点确定 / 取消 / Esc 只播一次，
    // 避免 Completed 回调重复触发 DialogResult。
    private static readonly HashSet<Window> _exiting = new();

    /// <summary>
    /// 入场：Shell 淡入（0→1）+ 从中心轻微放大（0.97→1）。
    /// 在窗口 Loaded 时调用——Loaded 在首次渲染前触发，不会先闪一下原态。
    /// </summary>
    public static void PlayEnter(FrameworkElement shell)
    {
        if (shell is null) return;
        if (!MotionGate.AnimationsEnabled)
        {
            // H9：减弱动态时直接落到终态，不起动画。
            shell.RenderTransformOrigin = new Point(0.5, 0.5);
            shell.RenderTransform = new ScaleTransform(1.0, 1.0);
            shell.BeginAnimation(UIElement.OpacityProperty, null);
            shell.Opacity = 1.0;
            return;
        }
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };

        shell.RenderTransformOrigin = new Point(0.5, 0.5);
        var scale = new ScaleTransform(EnterScaleFrom, EnterScaleFrom);
        shell.RenderTransform = scale;

        shell.BeginAnimation(UIElement.OpacityProperty,
            new DoubleAnimation(0.0, 1.0, EnterDuration) { EasingFunction = ease });
        scale.BeginAnimation(ScaleTransform.ScaleXProperty,
            new DoubleAnimation(EnterScaleFrom, 1.0, EnterDuration) { EasingFunction = ease });
        scale.BeginAnimation(ScaleTransform.ScaleYProperty,
            new DoubleAnimation(EnterScaleFrom, 1.0, EnterDuration) { EasingFunction = ease });
    }

    /// <summary>
    /// 退场：Shell 100ms 淡出（当前透明度→0），播完回调 <paramref name="onCompleted"/>，
    /// 调用方在回调里设 DialogResult（设即关闭）或 Close()。
    /// 已在退场时返回 false 且不重复起动画；窗口中途被关掉（如 Alt+F4）时
    /// Completed 不触发，Closed 清理 _exiting，避免残留。
    /// </summary>
    public static bool PlayExit(Window window, FrameworkElement shell, Action onCompleted)
    {
        if (window is null || shell is null || onCompleted is null) return false;
        if (!MotionGate.AnimationsEnabled)
        {
            // H9：减弱动态时不播淡出，直接回调（调用方随即设 DialogResult 关闭）。
            onCompleted();
            return true;
        }
        if (!_exiting.Add(window)) return false;

        void OnClosed(object? sender, EventArgs e) => _exiting.Remove(window);
        window.Closed += OnClosed;

        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        // 不写 From：从当前实际透明度起淡（入场动画未播完就点关闭时不跳变）。
        var fadeOut = new DoubleAnimation(0.0, ExitDuration) { EasingFunction = ease };
        fadeOut.Completed += (_, _) =>
        {
            window.Closed -= OnClosed;
            _exiting.Remove(window);
            onCompleted();
        };
        shell.BeginAnimation(UIElement.OpacityProperty, fadeOut);
        return true;
    }
}
