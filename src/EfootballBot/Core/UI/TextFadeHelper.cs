using System.ComponentModel;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;

namespace EfootballBot.Core.UI;

/// <summary>
/// 文本变化淡入（H6 右栏统计格 + H7 TxtScreen 共用）。
///
/// H6（RightStatsBox 的 StMatches / StKey / StMaxed / StDivision / StRating）：
///   · 数值变化时 150–200ms 透明度淡入（默认 180ms，DurationNormal；从 0.35 淡到 1，
///     不是从 0 起——旧值已被 Text 替换，做不了真交叉淡化，0.35→1 是一次轻提示，不闪）；
///   · 只在数值变化幅度超过阈值（IntThreshold，统计格用 1，即任何整数变化）或
///     状态档位变化（“—”↔数字、或文本不可解析为整数时任何变化）时播；
///   · 不做数字滚动（count-up）；StElapsed（每秒更新的时长）不挂本行为，不做动画。
///   · 档位阈值核实（ConnectionOverlay.xaml.cs:342–360，悬浮窗组范围，仅供对照）：
///     TxtDelay 自身前景色黄档是 &lt;110ms（&lt;150 只是状态点的分界），丢包黄档 &lt;5%；
///     右栏统计格本身没有延迟/丢包数字、没有档位阈值，这里不引用这些数。
///   · UpdateStats 每秒都会重设 Text，但 WPF 只在值真正变化时才触发本回调，
///     所以“没变不播”是天然保证的。
///
/// H7（TxtScreen）：文字变化时 120ms 淡入（FadeFrom=0）。
///
/// 门控：AnimationsEnabled 为 false 时不播，文本直接替换（瞬时）。
/// </summary>
public static class TextFade
{
    public static readonly DependencyProperty FadeOnTextChangeProperty =
        DependencyProperty.RegisterAttached(
            "FadeOnTextChange", typeof(bool), typeof(TextFade),
            new PropertyMetadata(false, OnFadeOnTextChangeChanged));

    public static bool GetFadeOnTextChange(DependencyObject d)
        => (bool)d.GetValue(FadeOnTextChangeProperty);

    public static void SetFadeOnTextChange(DependencyObject d, bool value)
        => d.SetValue(FadeOnTextChangeProperty, value);

    /// <summary>淡入时长（毫秒），默认 180（DurationNormal）。TxtScreen 用 120。</summary>
    public static readonly DependencyProperty FadeDurationMsProperty =
        DependencyProperty.RegisterAttached(
            "FadeDurationMs", typeof(double), typeof(TextFade),
            new PropertyMetadata(180.0));

    public static double GetFadeDurationMs(DependencyObject d)
        => (double)d.GetValue(FadeDurationMsProperty);

    public static void SetFadeDurationMs(DependencyObject d, double value)
        => d.SetValue(FadeDurationMsProperty, value);

    /// <summary>淡入起点透明度，默认 0.35（统计格轻提示）；TxtScreen 用 0（完整淡入）。</summary>
    public static readonly DependencyProperty FadeFromProperty =
        DependencyProperty.RegisterAttached(
            "FadeFrom", typeof(double), typeof(TextFade),
            new PropertyMetadata(0.35));

    public static double GetFadeFrom(DependencyObject d)
        => (double)d.GetValue(FadeFromProperty);

    public static void SetFadeFrom(DependencyObject d, double value)
        => d.SetValue(FadeFromProperty, value);

    /// <summary>
    /// 整数变化阈值：新旧值都能解析为整数时，|新-旧| &gt;= 阈值才播。
    /// 0 表示任何整数变化都播；统计格用 1。不可解析为整数时（“—”↔数字等档位变化）
    /// 任何文本变化都播。
    /// </summary>
    public static readonly DependencyProperty IntThresholdProperty =
        DependencyProperty.RegisterAttached(
            "IntThreshold", typeof(double), typeof(TextFade),
            new PropertyMetadata(0.0));

    public static double GetIntThreshold(DependencyObject d)
        => (double)d.GetValue(IntThresholdProperty);

    public static void SetIntThreshold(DependencyObject d, double value)
        => d.SetValue(IntThresholdProperty, value);

    /// <summary>每元素缓存的上一次文本（档位/幅度判定用）。</summary>
    private static readonly DependencyProperty LastTextProperty =
        DependencyProperty.RegisterAttached(
            "LastText", typeof(string), typeof(TextFade),
            new PropertyMetadata(null));

    private static readonly DependencyPropertyDescriptor TextDescriptor =
        DependencyPropertyDescriptor.FromProperty(TextBlock.TextProperty, typeof(TextBlock));

    private static void OnFadeOnTextChangeChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not TextBlock tb) return;
        if (e.NewValue is true)
        {
            tb.SetValue(LastTextProperty, tb.Text);
            TextDescriptor.AddValueChanged(tb, OnTextChanged);
        }
        else
        {
            TextDescriptor.RemoveValueChanged(tb, OnTextChanged);
            tb.ClearValue(LastTextProperty);
        }
    }

    private static void OnTextChanged(object? sender, EventArgs e)
    {
        if (sender is not TextBlock tb) return;
        string oldText = (string?)tb.GetValue(LastTextProperty) ?? tb.Text;
        string newText = tb.Text;
        tb.SetValue(LastTextProperty, newText);
        if (string.Equals(oldText, newText, StringComparison.Ordinal)) return;
        if (!ShouldAnimate(tb, oldText, newText)) return;
        if (!MotionGate.AnimationsEnabled) return;

        double from = Math.Clamp(GetFadeFrom(tb), 0, 1);
        var anim = new DoubleAnimation(from, 1.0,
            new Duration(TimeSpan.FromMilliseconds(Math.Clamp(GetFadeDurationMs(tb), 1, 1000))))
        {
            EasingFunction = MotionGate.EaseOut(),
        };
        anim.Completed += (_, _) =>
        {
            tb.BeginAnimation(UIElement.OpacityProperty, null);
            tb.Opacity = 1;
        };
        // 从起点起播：先取消旧动画并落到起点，避免与上一轮残留动画叠加跳变。
        tb.BeginAnimation(UIElement.OpacityProperty, null);
        tb.Opacity = from;
        tb.BeginAnimation(UIElement.OpacityProperty, anim);
    }

    private static bool ShouldAnimate(TextBlock tb, string oldText, string newText)
    {
        // 都能解析为整数：幅度判定
        if (long.TryParse(oldText, NumberStyles.Integer, CultureInfo.InvariantCulture, out long oldNum)
            && long.TryParse(newText, NumberStyles.Integer, CultureInfo.InvariantCulture, out long newNum))
        {
            double threshold = GetIntThreshold(tb);
            return Math.Abs(newNum - oldNum) >= Math.Max(1, threshold);
        }
        // 至少一边不是整数（“—”↔数字等）：档位变化，任何变化都播
        return true;
    }
}
