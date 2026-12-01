using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace EfootballBot.Views;

public partial class SettingsPage : UserControl
{
    public event RoutedEventHandler? Ev_ChkSettingsModifiedOnly_Changed;
    public event TextChangedEventHandler? Ev_TxtSettingsSearch_TextChanged;
    public event RoutedEventHandler? Ev_SettingsTab_Checked;
    public event RoutedEventHandler? Ev_ChkBackgroundParking_Changed;
    public event TextChangedEventHandler? Ev_ScheduleField_TextChanged;
    public event TextChangedEventHandler? Ev_IdleTap_TextChanged;
    public event RoutedEventHandler? Ev_ChkHotkeyEnabled_Changed;
    public event RoutedEventHandler? Ev_BtnRecordHotkeyMain_Click;
    public event RoutedEventHandler? Ev_ChkVisionSidecar_Changed;
    public event SelectionChangedEventHandler? Ev_CmbOcrEngine_SelectionChanged;
    public event SelectionChangedEventHandler? Ev_CmbPadBackend_Changed;
    public event RoutedEventHandler? Ev_BtnProxyInstall_Click;
    public event RoutedEventHandler? Ev_BtnProxyRemove_Click;
    public event RoutedEventHandler? Ev_BtnProxyRefresh_Click;
    public event RoutedEventHandler? Ev_BtnProxyPick_Click;
    public event RoutedEventHandler? Ev_ChkPadTakeover_Changed;
    public event RoutedEventHandler? Ev_BtnNotifyTest_Click;
    public event RoutedEventHandler? Ev_BtnOpenLogFolder_Click;
    public event RoutedEventHandler? Ev_BtnStep_Click;
    public event RoutedEventHandler? Ev_ChkCollectSuspicious_Changed;
    public event SelectionChangedEventHandler? Ev_CmbSuspiciousThrottle_SelectionChanged;
    public event RoutedEventHandler? Ev_BtnOpenSamples_Click;
    public event RoutedEventHandler? Ev_BtnManualSample_Click;

    public SettingsPage() => InitializeComponent();

    private void On_ChkSettingsModifiedOnly_Changed(object sender, RoutedEventArgs e) => Ev_ChkSettingsModifiedOnly_Changed?.Invoke(sender, e);
    private void On_TxtSettingsSearch_TextChanged(object sender, TextChangedEventArgs e) => Ev_TxtSettingsSearch_TextChanged?.Invoke(sender, e);
    private void On_SettingsTab_Checked(object sender, RoutedEventArgs e) => Ev_SettingsTab_Checked?.Invoke(sender, e);
    private void On_ChkBackgroundParking_Changed(object sender, RoutedEventArgs e) => Ev_ChkBackgroundParking_Changed?.Invoke(sender, e);
    private void On_ScheduleField_TextChanged(object sender, TextChangedEventArgs e) => Ev_ScheduleField_TextChanged?.Invoke(sender, e);
    private void On_IdleTap_TextChanged(object sender, TextChangedEventArgs e) => Ev_IdleTap_TextChanged?.Invoke(sender, e);
    private void On_ChkHotkeyEnabled_Changed(object sender, RoutedEventArgs e) => Ev_ChkHotkeyEnabled_Changed?.Invoke(sender, e);
    private void On_BtnRecordHotkeyMain_Click(object sender, RoutedEventArgs e) => Ev_BtnRecordHotkeyMain_Click?.Invoke(sender, e);
    private void On_ChkVisionSidecar_Changed(object sender, RoutedEventArgs e) => Ev_ChkVisionSidecar_Changed?.Invoke(sender, e);
    private void On_CmbOcrEngine_SelectionChanged(object sender, SelectionChangedEventArgs e) => Ev_CmbOcrEngine_SelectionChanged?.Invoke(sender, e);
    private void On_CmbPadBackend_Changed(object sender, SelectionChangedEventArgs e) => Ev_CmbPadBackend_Changed?.Invoke(sender, e);
    private void On_BtnProxyInstall_Click(object sender, RoutedEventArgs e) => Ev_BtnProxyInstall_Click?.Invoke(sender, e);
    private void On_BtnProxyRemove_Click(object sender, RoutedEventArgs e) => Ev_BtnProxyRemove_Click?.Invoke(sender, e);
    private void On_BtnProxyRefresh_Click(object sender, RoutedEventArgs e) => Ev_BtnProxyRefresh_Click?.Invoke(sender, e);
    private void On_BtnProxyPick_Click(object sender, RoutedEventArgs e) => Ev_BtnProxyPick_Click?.Invoke(sender, e);
    private void On_ChkPadTakeover_Changed(object sender, RoutedEventArgs e) => Ev_ChkPadTakeover_Changed?.Invoke(sender, e);
    private void On_BtnNotifyTest_Click(object sender, RoutedEventArgs e) => Ev_BtnNotifyTest_Click?.Invoke(sender, e);
    private void On_BtnOpenLogFolder_Click(object sender, RoutedEventArgs e) => Ev_BtnOpenLogFolder_Click?.Invoke(sender, e);
    private void On_BtnStep_Click(object sender, RoutedEventArgs e) => Ev_BtnStep_Click?.Invoke(sender, e);
    private void On_ChkCollectSuspicious_Changed(object sender, RoutedEventArgs e) => Ev_ChkCollectSuspicious_Changed?.Invoke(sender, e);
    private void On_CmbSuspiciousThrottle_SelectionChanged(object sender, SelectionChangedEventArgs e) => Ev_CmbSuspiciousThrottle_SelectionChanged?.Invoke(sender, e);
    private void On_BtnOpenSamples_Click(object sender, RoutedEventArgs e) => Ev_BtnOpenSamples_Click?.Invoke(sender, e);
    private void On_BtnManualSample_Click(object sender, RoutedEventArgs e) => Ev_BtnManualSample_Click?.Invoke(sender, e);
}
