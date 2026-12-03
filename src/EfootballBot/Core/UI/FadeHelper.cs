using System.Windows;
using System.Windows.Media.Animation;

namespace EfootballBot.Core.UI;

/// <summary>
/// 共用的“淡入 / 淡出 + 播完清动画落到终值”收尾（#34）。
/// Dialog / Overlay / Preview / TextFade / ScrollViewer 各自的触发条件、
/// 节流与门控仍留在各辅助类；这里只收口重复的 DoubleAnimation + Completed。
///
/// 不读 MotionGate.AnimationsEnabled：调用方已按各自门控分流（关时瞬时落到
/// 终态），这里只负责“要播时怎么播”。时长与缓动一律由调用方传 MotionGate
/// 的 FastDuration / NormalDuration 与 EaseOut()，不另造令牌。
///
/// 收尾语义：播完清掉动画并把 Opacity 置为目标值（HoldEnd 动画不清会一直
/// 钉住属性），再调 onCompleted。FadeFromTo 先清旧动画并落到起点，避免与
/// 上一轮残留动画叠加跳变。
/// </summary>
public static class FadeHelper
{
    /// <summary>从当前透明度淡到 <paramref name="to"/>；播完清动画、Opacity 置为目标值，再调回调。</summary>
    public static void FadeTo(UIElement element, double to, Duration duration, Action? onCompleted = null)
    {
        if (element is null) return;
        var fade = new DoubleAnimation(to, duration) { EasingFunction = MotionGate.EaseOut() };
        fade.Completed += (_, _) =>
        {
            element.BeginAnimation(UIElement.OpacityProperty, null);
            element.Opacity = to;
            onCompleted?.Invoke();
        };
        element.BeginAnimation(UIElement.OpacityProperty, fade);
    }

    /// <summary>淡入到 1（从当前透明度起）。</summary>
    public static void FadeIn(UIElement element, Duration duration, Action? onCompleted = null)
        => FadeTo(element, 1.0, duration, onCompleted);

    /// <summary>淡出到 0（从当前透明度起）。</summary>
    public static void FadeOut(UIElement element, Duration duration, Action? onCompleted = null)
        => FadeTo(element, 0.0, duration, onCompleted);

    /// <summary>先落到 <paramref name="from"/> 再淡到 <paramref name="to"/>（原各处“清动画 + 置起点 + 起播”的同一写法）。</summary>
    public static void FadeFromTo(UIElement element, double from, double to, Duration duration, Action? onCompleted = null)
    {
        if (element is null) return;
        element.BeginAnimation(UIElement.OpacityProperty, null);
        element.Opacity = from;
        FadeTo(element, to, duration, onCompleted);
    }
}
