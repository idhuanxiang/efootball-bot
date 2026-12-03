using System.Windows;
using System.Windows.Media.Animation;
using EfootballBot.Core.Config;

namespace EfootballBot.Core.UI;

/// <summary>
/// 动效总门控 + 动效令牌读取（H9 接线点）。
///
/// 门控：MainWindow 在 Loaded 时把 <see cref="AnimationsEnabledProvider"/> 接到
/// <c>_cfg.Appearance.AnimationsEnabled</c>（MotionMode 三态 × 系统 MotionReduced）。
/// 未接线时（例如单测 / 早期调用）回落为跟随系统：系统要求减弱动态时关，否则开。
/// 所有代码侧动画入口（H5/H6/H7/H8/O1/O4/O6）都先读 <see cref="AnimationsEnabled"/>，
/// 为 false 时直接瞬时切换，不起任何 Storyboard。
///
/// 时长/缓动：只用 Themes/Tokens.xaml 已有的 DurationFast（120ms）、
/// DurationMedium（160ms）、DurationNormal（180ms）与 EasingStandard（QuinticEase EaseOut）；读不到时
/// （资源尚未就绪）回落同值字面量，不另造令牌。
/// </summary>
public static class MotionGate
{
    /// <summary>由 MainWindow 接线：() =&gt; _cfg.Appearance.AnimationsEnabled。未接线时回落跟随系统。</summary>
    public static Func<bool>? AnimationsEnabledProvider { get; set; }

    public static bool AnimationsEnabled => AnimationsEnabledProvider?.Invoke() ?? !AppearanceConfig.MotionReduced;

    /// <summary>快时长：Tokens.xaml 的 DurationFast（120ms），读不到回落 120ms。</summary>
    public static Duration FastDuration => ReadDuration("DurationFast", 120);

    /// <summary>中时长：Tokens.xaml 的 DurationMedium（160ms），读不到回落 160ms。</summary>
    public static Duration MediumDuration => ReadDuration("DurationMedium", 160);

    /// <summary>标准时长：Tokens.xaml 的 DurationNormal（180ms），读不到回落 180ms。</summary>
    public static Duration NormalDuration => ReadDuration("DurationNormal", 180);

    /// <summary>标准缓动：与 Tokens.xaml 的 EasingStandard 等价（QuinticEase EaseOut）。每次新建实例。
    /// 方法名仍叫 EaseOut（历史名字，调用点未改名），返回类型已改为 QuinticEase。</summary>
    public static QuinticEase EaseOut() => new() { EasingMode = EasingMode.EaseOut };

    private static Duration ReadDuration(string key, double fallbackMs)
    {
        try
        {
            if (Application.Current?.TryFindResource(key) is Duration d && d.HasTimeSpan)
                return d;
        }
        catch { /* 资源未就绪：回落字面值 */ }
        return new Duration(TimeSpan.FromMilliseconds(fallbackMs));
    }
}
