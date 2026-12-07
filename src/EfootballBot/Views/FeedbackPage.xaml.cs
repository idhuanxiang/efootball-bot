using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace EfootballBot.Views;

public partial class FeedbackPage : UserControl
{
    public event RoutedEventHandler? Ev_BtnDiagReport_Click;
    public event RoutedEventHandler? Ev_BtnOpenDiagFolder_Click;
    public event RoutedEventHandler? Ev_BtnOpenIssue_Click;

    public event RoutedEventHandler? OpenFeedbackGroupClicked;

    public FeedbackPage() => InitializeComponent();

    private void On_BtnDiagReport_Click(object sender, RoutedEventArgs e) => Ev_BtnDiagReport_Click?.Invoke(sender, e);
    private void On_BtnOpenDiagFolder_Click(object sender, RoutedEventArgs e) => Ev_BtnOpenDiagFolder_Click?.Invoke(sender, e);
    private void On_OpenFeedbackGroup_Click(object sender, RoutedEventArgs e) => OpenFeedbackGroupClicked?.Invoke(sender, e);
    private void On_BtnOpenIssue_Click(object sender, RoutedEventArgs e) => Ev_BtnOpenIssue_Click?.Invoke(sender, e);
}
