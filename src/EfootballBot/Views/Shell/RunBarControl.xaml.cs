using System.Windows;
using System.Windows.Controls;

namespace EfootballBot.Views.Shell;

public partial class RunBarControl : UserControl
{
    public event RoutedEventHandler? SwitchClicked;
    public event RoutedEventHandler? PauseClicked;
    public event RoutedEventHandler? StopClicked;

    public RunBarControl() => InitializeComponent();

    internal void SetPaused(bool paused)
    {
        IconRunBarPause.Visibility = paused ? Visibility.Collapsed : Visibility.Visible;
        IconRunBarPlay.Visibility = paused ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnSwitch(object sender, RoutedEventArgs e) => SwitchClicked?.Invoke(sender, e);
    private void OnPause(object sender, RoutedEventArgs e) => PauseClicked?.Invoke(sender, e);
    private void OnStop(object sender, RoutedEventArgs e) => StopClicked?.Invoke(sender, e);
}
