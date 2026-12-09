using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace EfootballBot.Views;

public partial class UpdatePage : UserControl
{
    public event RoutedEventHandler? Ev_BtnApplyUpdate_Click;
    public event RoutedEventHandler? Ev_BtnGetV2_Click;
    public event RoutedEventHandler? Ev_BtnCheckUpdate_Click;
    public event MouseButtonEventHandler? Ev_TxtUpdateRepo_MouseLeftButtonUp;
    public event SelectionChangedEventHandler? Ev_CmbChangelogVersion_SelectionChanged;

    public UpdatePage() => InitializeComponent();

    private void On_BtnGetV2_Click(object sender, RoutedEventArgs e) => Ev_BtnGetV2_Click?.Invoke(sender, e);
    private void On_BtnApplyUpdate_Click(object sender, RoutedEventArgs e) => Ev_BtnApplyUpdate_Click?.Invoke(sender, e);
    private void On_BtnCheckUpdate_Click(object sender, RoutedEventArgs e) => Ev_BtnCheckUpdate_Click?.Invoke(sender, e);
    private void On_TxtUpdateRepo_MouseLeftButtonUp(object sender, MouseButtonEventArgs e) => Ev_TxtUpdateRepo_MouseLeftButtonUp?.Invoke(sender, e);
    private void On_CmbChangelogVersion_SelectionChanged(object sender, SelectionChangedEventArgs e) => Ev_CmbChangelogVersion_SelectionChanged?.Invoke(sender, e);
}
