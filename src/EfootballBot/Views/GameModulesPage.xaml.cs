using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace EfootballBot.Views;

public partial class GameModulesPage : UserControl
{
    public event RoutedEventHandler? Ev_RbPreMatch_Checked;
    public event RoutedEventHandler? Ev_RbMyLeague_Checked;
    public event RoutedEventHandler? Ev_RbWeekly_Checked;
    public event RoutedEventHandler? Ev_RbAiLadder_Checked;
    public event RoutedEventHandler? Ev_RbStud_Checked;
    public event RoutedEventHandler? Ev_BtnLaunchGame_Click;
    public event RoutedEventHandler? Ev_BtnOpenGameSettings_Click;
    public event RoutedEventHandler? Ev_BtnOpenGameDir_Click;
    public event RoutedEventHandler? Ev_BtnStartMyLeague_Click;
    public event RoutedEventHandler? Ev_BtnPause_Click;
    public event RoutedEventHandler? Ev_BtnManualStop_Click;
    public event RoutedEventHandler? Ev_ChkMuteGame_Toggled;
    public event RoutedEventHandler? Ev_ChkAutoSwapMaxLevel_Checked;
    public event RoutedEventHandler? Ev_BtnTestSwap_Click;
    public event RoutedEventHandler? Ev_BtnStartWeekly_Click;
    public event RoutedEventHandler? Ev_BtnStartAiLadder_Click;
    public event RoutedEventHandler? Ev_BtnStartStud_Click;
    public event RoutedEventHandler? Ev_RbStudBuy_Checked;
    public event RoutedEventHandler? Ev_RbStudTrain_Checked;
    public event SelectionChangedEventHandler? Ev_CmbStudCount_SelectionChanged;

    public GameModulesPage() => InitializeComponent();

    // #20：四组开始行已抽成 ModuleStartRow；以下属性保持旧字段名，
    // 供 MainWindow.PageForwarders 等沿用（旧字段随 XAML 里的具名控件一起消失）。
    internal Button BtnStartMyLeague => RowMyLeague.StartButton;
    internal Button BtnPauseMyLeague => RowMyLeague.PauseButton;
    internal Button BtnManualMyLeague => RowMyLeague.ManualButton;
    internal CheckBox ChkMuteMyLeague => RowMyLeague.MuteCheckBox;
    internal TextBlock TxtHkIntlLeague => RowMyLeague.HotkeyTextBlock;
    internal Button BtnStartWeekly => RowWeekly.StartButton;
    internal Button BtnPauseWeekly => RowWeekly.PauseButton;
    internal Button BtnManualWeekly => RowWeekly.ManualButton;
    internal CheckBox ChkMuteWeekly => RowWeekly.MuteCheckBox;
    internal TextBlock TxtHkIntlWeekly => RowWeekly.HotkeyTextBlock;
    internal Button BtnStartAiLadder => RowAiLadder.StartButton;
    internal Button BtnPauseAiLadder => RowAiLadder.PauseButton;
    internal Button BtnManualAiLadder => RowAiLadder.ManualButton;
    internal CheckBox ChkMuteAiLadder => RowAiLadder.MuteCheckBox;
    internal TextBlock TxtHkIntlLadder => RowAiLadder.HotkeyTextBlock;
    internal Button BtnStartStud => RowStud.StartButton;
    internal Button BtnPauseStud => RowStud.PauseButton;
    internal Button BtnManualStud => RowStud.ManualButton;
    internal CheckBox ChkMuteStud => RowStud.MuteCheckBox;
    internal TextBlock TxtHkStud => RowStud.HotkeyTextBlock;

    private void On_RbPreMatch_Checked(object sender, RoutedEventArgs e) => Ev_RbPreMatch_Checked?.Invoke(sender, e);
    private void On_RbMyLeague_Checked(object sender, RoutedEventArgs e) => Ev_RbMyLeague_Checked?.Invoke(sender, e);
    private void On_RbWeekly_Checked(object sender, RoutedEventArgs e) => Ev_RbWeekly_Checked?.Invoke(sender, e);
    private void On_RbAiLadder_Checked(object sender, RoutedEventArgs e) => Ev_RbAiLadder_Checked?.Invoke(sender, e);
    private void On_RbStud_Checked(object sender, RoutedEventArgs e) => Ev_RbStud_Checked?.Invoke(sender, e);
    private void On_BtnLaunchGame_Click(object sender, RoutedEventArgs e) => Ev_BtnLaunchGame_Click?.Invoke(sender, e);
    private void On_BtnOpenGameSettings_Click(object sender, RoutedEventArgs e) => Ev_BtnOpenGameSettings_Click?.Invoke(sender, e);
    private void On_BtnOpenGameDir_Click(object sender, RoutedEventArgs e) => Ev_BtnOpenGameDir_Click?.Invoke(sender, e);
    private void On_BtnStartMyLeague_Click(object sender, RoutedEventArgs e) => Ev_BtnStartMyLeague_Click?.Invoke(sender, e);
    private void On_BtnPause_Click(object sender, RoutedEventArgs e) => Ev_BtnPause_Click?.Invoke(sender, e);
    private void On_BtnManualStop_Click(object sender, RoutedEventArgs e) => Ev_BtnManualStop_Click?.Invoke(sender, e);
    private void On_ChkMuteGame_Toggled(object sender, RoutedEventArgs e) => Ev_ChkMuteGame_Toggled?.Invoke(sender, e);
    private void On_ChkAutoSwapMaxLevel_Checked(object sender, RoutedEventArgs e) => Ev_ChkAutoSwapMaxLevel_Checked?.Invoke(sender, e);
    private void On_BtnTestSwap_Click(object sender, RoutedEventArgs e) => Ev_BtnTestSwap_Click?.Invoke(sender, e);
    private void On_BtnStartWeekly_Click(object sender, RoutedEventArgs e) => Ev_BtnStartWeekly_Click?.Invoke(sender, e);
    private void On_BtnStartAiLadder_Click(object sender, RoutedEventArgs e) => Ev_BtnStartAiLadder_Click?.Invoke(sender, e);
    private void On_BtnStartStud_Click(object sender, RoutedEventArgs e) => Ev_BtnStartStud_Click?.Invoke(sender, e);
    private void On_RbStudBuy_Checked(object sender, RoutedEventArgs e) => Ev_RbStudBuy_Checked?.Invoke(sender, e);
    private void On_RbStudTrain_Checked(object sender, RoutedEventArgs e) => Ev_RbStudTrain_Checked?.Invoke(sender, e);
    private void On_CmbStudCount_SelectionChanged(object sender, SelectionChangedEventArgs e) => Ev_CmbStudCount_SelectionChanged?.Invoke(sender, e);
}
