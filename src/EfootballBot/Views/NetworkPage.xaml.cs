using System;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using EfootballBot.Core.UI;

namespace EfootballBot.Views;

public partial class NetworkPage : UserControl
{
    public event KeyEventHandler? Ev_TxtAddTarget_KeyDown;
    public event RoutedEventHandler? Ev_BtnAddTarget_Click;
    public event RoutedEventHandler? Ev_BtnFixFullscreen_Click;
    public event RoutedEventHandler? Ev_BtnInGameMonitor_Click;
    public event RoutedEventHandler? Ev_BtnInGameOverlay_Click;
    public event RoutedEventHandler? Ev_BtnMeasureAll_Click;
    public event RoutedEventHandler? Ev_BtnMeasureCancel_Click;
    public event RoutedEventHandler? Ev_BtnNetOvGoGh_Click;
    public event RoutedEventHandler? Ev_BtnNetOvRefresh_Click;
    public event RoutedEventHandler? Ev_BtnP2PToggle_Click;
    public event RoutedEventHandler? Ev_BtnRemoveTarget_Click;
    public event RoutedEventHandler? Ev_BtnUpdateHosts_Click;
    public event RoutedEventHandler? Ev_BtnUpdateHostsRestore_Click;
    public event TextChangedEventHandler? Ev_TxtFilterMs_TextChanged;
    public event TextChangedEventHandler? Ev_TxtServerFilter_TextChanged;

    public NetworkPage() => InitializeComponent();

    // ---------------- O3：延迟档位变化交叉淡化 ----------------
    // 档位与 MainWindow.Network.cs 的 ServerRowVm.Ms setter 完全一致（<60 / <150 分界，
    // 未测“—”与失败“×”共用无响应档）：只在档位变化时播一次 120ms 交叉淡化，
    // 同档内数值抖动（如 32ms → 45ms）不播，避免高频闪烁。
    // 行容器会被虚拟化复用：上一次的档位 / 旧值存在新值 TextBlock.Tag 里，DataContext 一换
    // （复用到另一行）就丢弃旧状态并把两层透明度复位，不把动画状态带到新行。
    // 新值 TextBlock 的 DelayText 绑定先于 DotBrush 更新（Ms setter 里 DelayText 在前），
    // 因此新档位的圆点画笔不读绑定值，而是按档位从主题资源里取，与 Ms setter 的取色一致。

    /// <summary>延迟档位：0 未测，1 无响应，2 正常（&lt;60ms），3 偏高（&lt;150ms），4 超时。</summary>
    private static int DelayTier(string text)
    {
        if (text == "—") return 0;
        if (text == "×") return 1;
        string num = text.EndsWith(" ms", StringComparison.Ordinal) ? text[..^3] : text;
        if (!int.TryParse(num, NumberStyles.Integer, CultureInfo.InvariantCulture, out int ms)) return 1;
        return ms < 60 ? 2 : ms < 150 ? 3 : 4;
    }

    // 与 MainWindow.Logs.cs / Core/UI/LogFormat.cs 同款写法：Application 未建好或 key 缺失时
    // 回落到同色系统画笔，绝不抛 NullReferenceException / KeyNotFoundException。
    private static Brush ResourceBrush(string key, Brush fallback)
        => Application.Current?.TryFindResource(key) as Brush ?? fallback;

    private static Brush DelayTierBrush(int tier) => tier switch
    {
        2 => ResourceBrush("AccentGlow", Brushes.MediumSeaGreen),
        3 => ResourceBrush("Warning", Brushes.Orange),
        4 => ResourceBrush("Danger", Brushes.Red),
        _ => ResourceBrush("EnvDotIdle", Brushes.Gray),
    };

    /// <summary>挂在新值 TextBlock.Tag 上的上一次状态（旧值 + 档位 + 所属行）。</summary>
    private sealed class DelayFadeState
    {
        public object? Item;
        public string Text = "—";
        public int Tier;
    }

    private static readonly Duration DelayFadeDuration = new(TimeSpan.FromMilliseconds(120));

    private static DoubleAnimation FadeTo(double to) => new(to, DelayFadeDuration)
    {
        EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut },
    };

    private static T? FindDelayLayer<T>(DependencyObject root, string name) where T : DependencyObject
    {
        int count = VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T t && (child as FrameworkElement)?.Name == name) return t;
            var found = FindDelayLayer<T>(child, name);
            if (found is not null) return found;
        }
        return null;
    }

    private static void ResetDelayLayers(Grid grid)
    {
        if (FindDelayLayer<StackPanel>(grid, "DelayOld") is { } old)
        {
            old.BeginAnimation(UIElement.OpacityProperty, null);
            old.Opacity = 0;
        }
        if (FindDelayLayer<StackPanel>(grid, "DelayNew") is { } cur)
        {
            cur.BeginAnimation(UIElement.OpacityProperty, null);
            cur.Opacity = 1;
        }
    }

    private void On_DelayText_TargetUpdated(object sender, DataTransferEventArgs e)
    {
        if (sender is not TextBlock tb) return;
        if (VisualTreeHelper.GetParent(tb) is not StackPanel newLayer) return;
        if (VisualTreeHelper.GetParent(newLayer) is not Grid grid) return;
        var oldLayer = FindDelayLayer<StackPanel>(grid, "DelayOld");
        var oldDot = FindDelayLayer<Ellipse>(grid, "DotOld");
        var oldText = FindDelayLayer<TextBlock>(grid, "TxtDelayOld");
        if (oldLayer is null || oldDot is null || oldText is null) return;

        string text = tb.Text;
        int tier = DelayTier(text);

        // 首次绑定，或行容器复用到另一行：只记录状态、不播动画，并复位两层透明度。
        if (tb.Tag is not DelayFadeState state || !ReferenceEquals(state.Item, tb.DataContext))
        {
            tb.Tag = new DelayFadeState { Item = tb.DataContext, Text = text, Tier = tier };
            ResetDelayLayers(grid);
            return;
        }

        // 同档内数值变化不播动画（节流）。
        if (tier == state.Tier)
        {
            state.Text = text;
            return;
        }

        // 档位变化：旧层填入旧值后淡出，新层从 0 淡入，120ms 交叉淡化。
        // BeginAnimation 会替换同属性上正在跑的动画，不排队。
        oldText.Text = state.Text;
        oldDot.Fill = DelayTierBrush(state.Tier);
        if (!MotionGate.AnimationsEnabled)
        {
            // H9：减弱动态开时直接换文本、不播淡化，两层一次放到终态。
            ResetDelayLayers(grid);
            state.Text = text;
            state.Tier = tier;
            return;
        }
        oldLayer.BeginAnimation(UIElement.OpacityProperty, null);
        oldLayer.Opacity = 1;
        oldLayer.BeginAnimation(UIElement.OpacityProperty, FadeTo(0));

        newLayer.BeginAnimation(UIElement.OpacityProperty, null);
        newLayer.Opacity = 0;
        newLayer.BeginAnimation(UIElement.OpacityProperty, FadeTo(1));

        state.Text = text;
        state.Tier = tier;
    }

    private void On_DelayCell_DataContextChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (sender is not TextBlock tb) return;
        // 丢弃旧行状态：下一次 TargetUpdated 按新行重新初始化，不播动画。
        tb.Tag = null;
        if (VisualTreeHelper.GetParent(tb) is StackPanel newLayer
            && VisualTreeHelper.GetParent(newLayer) is Grid grid)
        {
            ResetDelayLayers(grid);
        }
    }

    private void On_BtnAddTarget_Click(object sender, RoutedEventArgs e) => Ev_BtnAddTarget_Click?.Invoke(sender, e);
    private void On_BtnFixFullscreen_Click(object sender, RoutedEventArgs e) => Ev_BtnFixFullscreen_Click?.Invoke(sender, e);
    private void On_BtnInGameMonitor_Click(object sender, RoutedEventArgs e) => Ev_BtnInGameMonitor_Click?.Invoke(sender, e);
    private void On_BtnInGameOverlay_Click(object sender, RoutedEventArgs e) => Ev_BtnInGameOverlay_Click?.Invoke(sender, e);
    private void On_BtnMeasureAll_Click(object sender, RoutedEventArgs e) => Ev_BtnMeasureAll_Click?.Invoke(sender, e);
    private void On_BtnMeasureCancel_Click(object sender, RoutedEventArgs e) => Ev_BtnMeasureCancel_Click?.Invoke(sender, e);
    private void On_BtnNetOvGoGh_Click(object sender, RoutedEventArgs e) => Ev_BtnNetOvGoGh_Click?.Invoke(sender, e);
    private void On_BtnNetOvRefresh_Click(object sender, RoutedEventArgs e) => Ev_BtnNetOvRefresh_Click?.Invoke(sender, e);
    private void On_BtnP2PToggle_Click(object sender, RoutedEventArgs e) => Ev_BtnP2PToggle_Click?.Invoke(sender, e);
    private void On_BtnRemoveTarget_Click(object sender, RoutedEventArgs e) => Ev_BtnRemoveTarget_Click?.Invoke(sender, e);
    private void On_BtnUpdateHosts_Click(object sender, RoutedEventArgs e) => Ev_BtnUpdateHosts_Click?.Invoke(sender, e);
    private void On_BtnUpdateHostsRestore_Click(object sender, RoutedEventArgs e) => Ev_BtnUpdateHostsRestore_Click?.Invoke(sender, e);
    private void On_TxtFilterMs_TextChanged(object sender, TextChangedEventArgs e) => Ev_TxtFilterMs_TextChanged?.Invoke(sender, e);
    private void On_TxtServerFilter_TextChanged(object sender, TextChangedEventArgs e) => Ev_TxtServerFilter_TextChanged?.Invoke(sender, e);
    private void On_TxtAddTarget_KeyDown(object sender, KeyEventArgs e) => Ev_TxtAddTarget_KeyDown?.Invoke(sender, e);
}
