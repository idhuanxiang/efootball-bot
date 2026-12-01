using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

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
