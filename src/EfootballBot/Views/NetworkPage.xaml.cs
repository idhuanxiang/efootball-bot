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

    // AccentGlow 的 fallback：只在 Application 资源未建好 / token 缺失时用，
    // 取值 = 默认主题（黑曜极夜 / Glass）的 token 真实值 #FFD4D4DC（浅灰），
    // 与 MainWindow.Network.cs 的 AccentGlowFallback 同值；旧 fallback MediumSeaGreen
    // 是饱和绿，与 6 套主题的 AccentGlow（浅灰/淡紫/薄荷/浅红/浅蓝）全都不符。
    private static readonly Brush AccentGlowFallback = new SolidColorBrush(Color.FromRgb(0xD4, 0xD4, 0xDC));

    private static Brush DelayTierBrush(int tier) => tier switch
    {
        2 => ResourceBrush("AccentGlow", AccentGlowFallback),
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

    // 时长 / 缓动不另造：MotionGate.FastDuration 读 Tokens.xaml 的 DurationFast
    // （120ms，读不到回落 120ms），MotionGate.EaseOut() 与 EasingStandard 同款
    // （CubicEase EaseInOut）。延迟交叉淡化与行悬停 / 选中（#9）共用这一支。
    private static DoubleAnimation FadeTo(double to) => new(to, MotionGate.FastDuration)
    {
        EasingFunction = MotionGate.EaseOut(),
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

    // ---------------- #9：行悬停 / 选中改走代码侧（减弱动态门控） ----------------
    // DataGridRow 没有框架驱动的悬停 / 选中状态，ReducedMotionVSM 盖不到它（见
    // ReducedMotionVisualStateManager 的覆盖范围注释）；XAML Trigger 里的 Storyboard
    // 又读不到 MotionGate，减弱动态开时照常播 120ms，所以悬停 / 选中改由行事件驱动。
    // 门控关时直接把覆盖层置为终值 Opacity（先清掉正在跑的动画，否则动画会钉住属性，
    // 本地值写了也看不见）；门控开时才起 MotionGate.FastDuration 淡入。
    // 行容器会被虚拟化复用：Loaded 与 LoadingRow 把两层覆盖层瞬时同步到当前行的
    // 悬停 / 选中状态（不播动画），接替原来 Trigger ExitActions 的复位作用。

    /// <summary>行模板里的覆盖层（HoverOverlay / SelectedOverlay）。</summary>
    private static Border? RowOverlay(DataGridRow row, string name)
    {
        row.ApplyTemplate();
        return row.Template.FindName(name, row) as Border;
    }

    /// <summary>清掉覆盖层上正在跑的动画并一次放到终值 Opacity。</summary>
    private static void SetRowOverlay(DataGridRow row, string name, double opacity)
    {
        if (RowOverlay(row, name) is not Border overlay) return;
        overlay.BeginAnimation(UIElement.OpacityProperty, null);
        overlay.Opacity = opacity;
    }

    /// <summary>把两层覆盖层一次同步到行当前状态的终态（复用复位与初始态用，不播动画）。</summary>
    private static void SyncRowOverlays(DataGridRow row)
    {
        SetRowOverlay(row, "HoverOverlay", row.IsMouseOver ? 1 : 0);
        SetRowOverlay(row, "SelectedOverlay", row.IsSelected ? 1 : 0);
    }

    /// <summary>单层覆盖层淡到目标值；门控关时直接置终值。</summary>
    private static void AnimateRowOverlay(DataGridRow row, string name, double to)
    {
        if (!MotionGate.AnimationsEnabled)
        {
            SetRowOverlay(row, name, to);
            return;
        }
        if (RowOverlay(row, name) is not Border overlay) return;
        overlay.BeginAnimation(UIElement.OpacityProperty, FadeTo(to));
    }

    private void On_NetRow_MouseEnter(object sender, MouseEventArgs e)
    {
        if (sender is DataGridRow row) AnimateRowOverlay(row, "HoverOverlay", 1);
    }

    private void On_NetRow_MouseLeave(object sender, MouseEventArgs e)
    {
        if (sender is DataGridRow row) AnimateRowOverlay(row, "HoverOverlay", 0);
    }

    private void On_NetRow_Selected(object sender, RoutedEventArgs e)
    {
        if (sender is DataGridRow row) AnimateRowOverlay(row, "SelectedOverlay", 1);
    }

    private void On_NetRow_Unselected(object sender, RoutedEventArgs e)
    {
        if (sender is DataGridRow row) AnimateRowOverlay(row, "SelectedOverlay", 0);
    }

    private void On_NetRow_Loaded(object sender, RoutedEventArgs e)
    {
        if (sender is DataGridRow row) SyncRowOverlays(row);
    }

    private void On_RowOverlay_Loaded(object sender, RoutedEventArgs e)
    {
        // W13：模板重实例化只重建 Border、不触发行 Loaded / LoadingRow，新 Border 从
        // Opacity="0" 起步会丢掉当前悬停 / 选中态；每个新 Border 的 Loaded 都按所属行同步一次。
        // TemplatedParent 即所属 DataGridRow；取不到时直接返回，不碰任何行状态。
        if ((sender as FrameworkElement)?.TemplatedParent is not DataGridRow row) return;
        SyncRowOverlays(row);
    }

    private void On_LvServers_LoadingRow(object sender, DataGridRowEventArgs e)
        => SyncRowOverlays(e.Row);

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
