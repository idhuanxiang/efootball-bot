using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace EfootballBot.Views;

/// <summary>命令面板一条可执行项。</summary>
public sealed record CommandEntry(string Title, string Category, string Keywords, Action Execute);

/// <summary>
/// 全局命令面板（Ctrl+K）：支持页面跳转、模块直达、设置搜索与常用动作。
/// </summary>
public partial class CommandPaletteOverlay : UserControl
{
    private IReadOnlyList<CommandEntry> _all = Array.Empty<CommandEntry>();

    public CommandPaletteOverlay()
    {
        InitializeComponent();
    }

    public bool IsOpen => Visibility == Visibility.Visible;

    public void Open(IReadOnlyList<CommandEntry> entries)
    {
        _all = entries;
        TxtQuery.Text = "";
        ApplyFilter("");
        Visibility = Visibility.Visible;
        Dispatcher.BeginInvoke(() => TxtQuery.Focus(), System.Windows.Threading.DispatcherPriority.Input);
    }

    public void Close()
    {
        Visibility = Visibility.Collapsed;
    }

    private void ApplyFilter(string raw)
    {
        TxtHint.Visibility = raw.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        var terms = raw.Trim().Split(' ', StringSplitOptions.RemoveEmptyEntries);
        var list = terms.Length == 0
            ? _all.Take(16).ToList()
            : _all.Where(e => terms.All(t =>
                    e.Title.Contains(t, StringComparison.OrdinalIgnoreCase)
                    || e.Category.Contains(t, StringComparison.OrdinalIgnoreCase)
                    || e.Keywords.Contains(t, StringComparison.OrdinalIgnoreCase)))
                .Take(16)
                .ToList();
        LstItems.ItemsSource = list;
        if (list.Count > 0) LstItems.SelectedIndex = 0;
    }

    private void RunSelected()
    {
        if (LstItems.SelectedItem is not CommandEntry entry) return;
        Close();
        entry.Execute();
    }

    private void TxtQuery_TextChanged(object sender, TextChangedEventArgs e)
        => ApplyFilter(TxtQuery.Text);

    private void TxtQuery_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape) { Close(); e.Handled = true; return; }
        if (e.Key == Key.Enter) { RunSelected(); e.Handled = true; return; }
        if (e.Key == Key.Down && LstItems.Items.Count > 0)
        {
            LstItems.SelectedIndex = Math.Min(LstItems.Items.Count - 1, LstItems.SelectedIndex + 1);
            LstItems.ScrollIntoView(LstItems.SelectedItem);
            e.Handled = true;
        }
        else if (e.Key == Key.Up && LstItems.Items.Count > 0)
        {
            LstItems.SelectedIndex = Math.Max(0, LstItems.SelectedIndex - 1);
            LstItems.ScrollIntoView(LstItems.SelectedItem);
            e.Handled = true;
        }
    }

    private void LstItems_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter) { RunSelected(); e.Handled = true; }
        else if (e.Key == Key.Escape) { Close(); e.Handled = true; }
    }

    private void LstItems_MouseDoubleClick(object sender, MouseButtonEventArgs e) => RunSelected();

    private void Backdrop_MouseDown(object sender, MouseButtonEventArgs e) => Close();

    private void Box_MouseDown(object sender, MouseButtonEventArgs e) => e.Handled = true;
}
