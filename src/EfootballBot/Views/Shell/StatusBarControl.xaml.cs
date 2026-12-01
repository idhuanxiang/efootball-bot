using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Shapes;

namespace EfootballBot.Views.Shell;

public partial class StatusBarControl : UserControl
{
    public event MouseButtonEventHandler? EnvClicked;
    public event MouseButtonEventHandler? ScheduleClicked;
    public event MouseButtonEventHandler? VersionClicked;

    public StatusBarControl() => InitializeComponent();

    internal void SetScheduleState(bool enabled, string tooltip)
    {
        TxtStatusSchedule.Text = enabled ? "已开启" : "未启用";
        DotStatusSchedule.SetResourceReference(Shape.FillProperty, enabled ? "Success" : "ModuleDot");
        TxtStatusSchedule.SetResourceReference(TextBlock.ForegroundProperty, enabled ? "Success" : "TextMuted");
        SchedulePill.ToolTip = tooltip;
    }

    internal void SetVersion(string versionNumber, bool isBeta)
    {
        TxtVersionChip.Text = versionNumber;
        var betaVis = isBeta ? Visibility.Visible : Visibility.Collapsed;
        VersionBetaSep.Visibility = betaVis;
        TxtVersionBeta.Visibility = betaVis;
    }

    private void OnEnvClick(object sender, MouseButtonEventArgs e) => EnvClicked?.Invoke(sender, e);
    private void OnScheduleClick(object sender, MouseButtonEventArgs e) => ScheduleClicked?.Invoke(sender, e);
    private void OnVersionClick(object sender, MouseButtonEventArgs e) => VersionClicked?.Invoke(sender, e);
}
