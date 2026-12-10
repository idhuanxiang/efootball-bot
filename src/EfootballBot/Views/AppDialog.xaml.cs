using System.Windows;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Media;
using EfootballBot.Core.Config;
using EfootballBot.Core.UI;

namespace EfootballBot.Views;

/// <summary>
/// 统一无边框深色毛玻璃弹窗，替代系统原生 MessageBox，与软件本体视觉世界保持一致。
/// </summary>
public partial class AppDialog : Window
{
    public AppDialog()
    {
        InitializeComponent();
        ApplyShellBackdrop();
        Loaded += (_, _) => DialogTransition.PlayEnter(Shell);
        PreviewKeyDown += (_, e) =>
        {
            if (e.Key == Key.Escape)
            {
                e.Handled = true;
                CloseWithResult(false);
            }
        };
    }

    public static void Info(Window? owner, string title, string message, string okText = "确定")
        => ShowCore(owner, title, message, okText, cancelText: null, isWarn: false, danger: false);

    public static void InfoWithLinks(Window owner, string title, string message,
        params (string Label, Action Open)[] links)
        => ShowCore(owner, title, message, "确定", cancelText: null, isWarn: false, danger: false, links: links);

    public static void Warn(Window? owner, string title, string message, string okText = "确定")
        => ShowCore(owner, title, message, okText, cancelText: null, isWarn: true, danger: false);

    public static bool WarnConfirm(
        Window? owner,
        string title,
        string message,
        string actionText,
        string closeText = "确定")
        => ShowCore(owner, title, message, okText: actionText, cancelText: closeText, isWarn: true, danger: false);

    public static bool Confirm(
        Window? owner,
        string title,
        string message,
        string okText = "确定",
        string cancelText = "取消",
        bool danger = false)
        => ShowCore(owner, title, message, okText, cancelText, isWarn: danger, danger: danger);

    private static bool ShowCore(
        Window? owner,
        string title,
        string message,
        string okText,
        string? cancelText,
        bool isWarn,
        bool danger,
        (string Label, Action Open)[]? links = null)
    {
        var dlg = new AppDialog
        {
            Title = title,
        };
        if (owner is not null && owner.IsLoaded)
            dlg.Owner = owner;
        else
            dlg.WindowStartupLocation = WindowStartupLocation.CenterScreen;

        dlg.TxtTitle.Text = title;
        dlg.TxtMessage.Text = message;
        if (links is { Length: > 0 })
        {
            dlg.TxtMessage.Inlines.Add(new LineBreak());
            foreach (var (label, open) in links)
            {
                dlg.TxtMessage.Inlines.Add(new LineBreak());
                var hyperlink = new Hyperlink(new Run(label));
                hyperlink.SetResourceReference(TextElement.ForegroundProperty, "AccentGlow");
                hyperlink.Click += (_, _) => open();
                dlg.TxtMessage.Inlines.Add(hyperlink);
            }
        }
        dlg.OkBtn.Content = okText;
        // Enter = 确认（含危险确认框）：以前这里是 IsDefault = !danger，危险框按 Enter
        // 毫无反应。查过注释与提交历史，!danger 没有任何防误触的设计说明（随初始
        // 导入进来，无注释无提交说明）；同类弹窗 NotePromptWindow / StartConfirmDialog
        // 一律默认 Enter 确认，危险操作本身已有红色按钮与二次确认。Esc 仍由构造器
        // 里的 PreviewKeyDown 接管（= 取消），这里不动。
        dlg.OkBtn.IsDefault = true;

        if (!string.IsNullOrEmpty(cancelText))
        {
            dlg.CancelBtn.Content = cancelText;
            dlg.CancelBtn.Visibility = Visibility.Visible;
        }

        if (isWarn)
        {
            var resKey = danger ? "Danger" : "Warning";
            if (dlg.TryFindResource(resKey) is Brush dotBrush)
                dlg.TitleDot.Fill = dotBrush;
        }

        if (danger && dlg.TryFindResource("Danger") is Brush dangerBrush)
        {
            dlg.OkBtn.Background = dangerBrush;
            dlg.OkBtn.BorderBrush = dangerBrush;
        }

        return dlg.ShowDialog() == true;
    }

    private void ApplyShellBackdrop()
    {
        try
        {
            bool glass = ThemeManager.IsGlassWorld(ThemeManager.ActiveWorld);
            if (TryFindResource("DialogBg") is SolidColorBrush dlgBrush)
            {
                var c = dlgBrush.Color;
                var fb = new SolidColorBrush(Color.FromArgb(glass ? (byte)0xDC : (byte)0xF2, c.R, c.G, c.B));
                fb.Freeze();
                Shell.Background = fb;
                return;
            }
            var fallback = new SolidColorBrush(Color.FromArgb(glass ? (byte)0xDC : (byte)0xF2, 0x15, 0x13, 0x1E));
            fallback.Freeze();
            Shell.Background = fallback;
        }
        catch
        {
            // 读取配置失败时保留 XAML 默认 DialogBg
        }
    }

    private void OnDrag(object sender, MouseButtonEventArgs e)
    {
        if (e.ButtonState == MouseButtonState.Pressed)
        {
            try { DragMove(); }
            catch (InvalidOperationException) { }
        }
    }

    private void OnOk(object sender, RoutedEventArgs e) => CloseWithResult(true);

    private void OnCancel(object sender, RoutedEventArgs e) => CloseWithResult(false);

    /// <summary>
    /// H1：先播 100ms 淡出再真正关闭。DialogResult 一设即关窗，所以结果先存
    /// 字段，淡出播完才设；ShowDialog() 的返回值不变。
    /// </summary>
    private bool _pendingResult;

    private void CloseWithResult(bool result)
    {
        _pendingResult = result;
        DialogTransition.PlayExit(this, Shell, FinishClose);
    }

    private void FinishClose()
    {
        try { DialogResult = _pendingResult; }
        catch (InvalidOperationException) { Close(); } // 退场 100ms 内窗口已被关掉（如 Alt+F4）：直接关即可
    }
}
