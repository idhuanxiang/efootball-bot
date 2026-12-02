using System.Diagnostics;
using System.Windows.Controls;
using System.Windows.Navigation;

namespace EfootballBot.Views;

/// <summary>
/// 关于页（声明）：独立 UserControl。
/// </summary>
public partial class AboutPage : UserControl
{
    public AboutPage()
    {
        InitializeComponent();
    }

    private void OnLinkNavigate(object sender, RequestNavigateEventArgs e)
    {
        try
        {
            if (e.Uri is { Scheme: "https" or "http" })
                Process.Start(new ProcessStartInfo(e.Uri.AbsoluteUri) { UseShellExecute = true });
        }
        catch { /* 系统未关联浏览器时静默忽略 */ }
        e.Handled = true;
    }
}
