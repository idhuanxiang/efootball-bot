using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace EfootballBot.Views;

public partial class GitHubPage : UserControl
{
    public event RoutedEventHandler? Ev_BtnFastGithubAction_Click;
    public event RoutedEventHandler? Ev_BtnFastGithubMirrorApply_Click;
    public event RoutedEventHandler? Ev_BtnFastGithubMirrorProbe_Click;
    public event RoutedEventHandler? Ev_BtnFastGithubPanel_Click;
    public event RoutedEventHandler? Ev_BtnFastGithubProbe_Click;
    public event RoutedEventHandler? Ev_BtnGithubMeasure_Click;
    public event RoutedEventHandler? Ev_BtnMeasureCancel_Click;

    public GitHubPage() => InitializeComponent();

    private void On_BtnFastGithubAction_Click(object sender, RoutedEventArgs e) => Ev_BtnFastGithubAction_Click?.Invoke(sender, e);
    private void On_BtnFastGithubMirrorApply_Click(object sender, RoutedEventArgs e) => Ev_BtnFastGithubMirrorApply_Click?.Invoke(sender, e);
    private void On_BtnFastGithubMirrorProbe_Click(object sender, RoutedEventArgs e) => Ev_BtnFastGithubMirrorProbe_Click?.Invoke(sender, e);
    private void On_BtnFastGithubPanel_Click(object sender, RoutedEventArgs e) => Ev_BtnFastGithubPanel_Click?.Invoke(sender, e);
    private void On_BtnFastGithubProbe_Click(object sender, RoutedEventArgs e) => Ev_BtnFastGithubProbe_Click?.Invoke(sender, e);
    private void On_BtnGithubMeasure_Click(object sender, RoutedEventArgs e) => Ev_BtnGithubMeasure_Click?.Invoke(sender, e);
    private void On_BtnMeasureCancel_Click(object sender, RoutedEventArgs e) => Ev_BtnMeasureCancel_Click?.Invoke(sender, e);
}
