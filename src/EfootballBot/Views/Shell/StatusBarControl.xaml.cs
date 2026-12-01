using System.Windows.Controls;
using System.Windows.Input;

namespace EfootballBot.Views.Shell;

public partial class StatusBarControl : UserControl
{
    public event MouseButtonEventHandler? EnvClicked;

    public StatusBarControl() => InitializeComponent();

    private void OnEnvClick(object sender, MouseButtonEventArgs e) => EnvClicked?.Invoke(sender, e);
}
