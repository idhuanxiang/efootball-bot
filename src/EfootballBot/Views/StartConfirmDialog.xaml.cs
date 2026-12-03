using System.IO;
using System.Windows;
using System.Windows.Threading;
using EfootballBot.Core.UI;

namespace EfootballBot.Views;

/// <summary>
/// 开始挂机前的两件事确认（软件本体主题风格，替代原生 MessageBox）。
/// 2026-11-25 用户要求：第一次阅读时确定键需 5 秒倒计时才可点（确保读完），
/// 之后不再倒计时、直接确认。是否已阅读用 data/start_confirm_read.flag 记录（本地、无隐私数据）。
/// </summary>
public partial class StartConfirmDialog : Window
{
    private readonly DispatcherTimer _countdown = new() { Interval = TimeSpan.FromSeconds(1) };
    private int _secondsLeft;

    public StartConfirmDialog()
    {
        InitializeComponent();
        ApplyShellBackdrop(); // 跟随本体外观世界：Glass=毛玻璃薄透 / Fluent=云母薄透
        // H1 入场动画：只动 Shell 的 Opacity/RenderTransform，与下面的倒计时计时器
        // 无共享状态，不阻塞、不延迟、不重置倒计时。
        Loaded += (_, _) => DialogTransition.PlayEnter(Shell);
        // 取消或点标题栏 X 关闭时也要停表，避免 timer 持有已关闭 Window 继续 tick 5 秒
        Closed += (_, _) => _countdown.Stop();
        if (AlreadyRead())
        {
            _countdown.Stop();
            return; // 已读过：确定键直接可用，无倒计时、无提示
        }
        // 首次：确定键 5s 倒计时，期间禁用并写明原因
        _secondsLeft = 5;
        OkBtn.IsEnabled = false;
        OkBtn.Content = "确定 (5s)";
        CountdownHint.Visibility = Visibility.Visible;
        CountdownHint.Text = "请阅读上述两点，5 秒后可确认（仅首次）";
        _countdown.Tick += (_, _) =>
        {
            _secondsLeft--;
            if (_secondsLeft > 0)
            {
                OkBtn.Content = $"确定 ({_secondsLeft}s)";
            }
            else
            {
                _countdown.Stop();
                OkBtn.IsEnabled = true;
                OkBtn.Content = "确定";
                CountdownHint.Text = "已可确认";
            }
        };
        _countdown.Start();
    }

    private void OnOk(object sender, RoutedEventArgs e)
    {
        MarkRead();
        CloseWithResult(true);
    }

    private void OnCancel(object sender, RoutedEventArgs e) => CloseWithResult(false);

    /// <summary>
    /// H1：先播 100ms 淡出再真正关闭。DialogResult 一设即关窗，所以结果先存
    /// 字段，淡出播完才设；ShowDialog() 的返回值不变。倒计时计时器不受影响：
    /// 退场动画只动 Shell 的透明度，Closed 触发时原有停表逻辑照常执行。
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

    /// <summary>
    /// 外壳透明度跟随软件本体的外观世界（用户 2026-11-26 要求）：
    /// Glass（黑玻璃）= 0x8C 明显透出壁纸；Fluent（Win11 云母）= 0xF2 薄透。
    /// 优先复用主窗口已应用的 WindowBg 资源（含正确透明度），读不到时读配置判定世界，
    /// 全程不改全局资源、不影响主窗口材质。
    /// </summary>
    private void ApplyShellBackdrop()
    {
        try
        {
            bool glass = EfootballBot.Core.UI.ThemeManager.IsGlassWorld(EfootballBot.Core.UI.ThemeManager.ActiveWorld);
            if (TryFindResource("DialogBg") is System.Windows.Media.SolidColorBrush dlgBrush)
            {
                var c = dlgBrush.Color;
                var fb = new System.Windows.Media.SolidColorBrush(
                    System.Windows.Media.Color.FromArgb(glass ? (byte)0xD8 : (byte)0xF0, c.R, c.G, c.B));
                fb.Freeze();
                Shell.Background = fb;
                return;
            }
            var fallback = new System.Windows.Media.SolidColorBrush(
                System.Windows.Media.Color.FromArgb(glass ? (byte)0xD8 : (byte)0xF0, 0x15, 0x13, 0x1E));
            fallback.Freeze();
            Shell.Background = fallback;
        }
        catch
        {
            // 读取失败保持 XAML 默认（半透明黑），不影响弹窗可用
        }
    }

    /// <summary>无边框窗口靠标题栏区域拖动（WindowStyle=None 没有系统拖拽）。</summary>
    private void OnDrag(object sender, System.Windows.Input.MouseButtonEventArgs e)
    {
        if (e.ButtonState == System.Windows.Input.MouseButtonState.Pressed)
        {
            try { DragMove(); }
            catch (InvalidOperationException) { }
        }
    }

    // ★用 AppPaths.DataDir 而非 AppContext.BaseDirectory：单文件发布下 BaseDirectory 是
    //   %TEMP%\.net\<hash>\ 临时解压目录，每次启动 hash 可能变 → flag 丢失、倒计时每次都弹；
    //   AppPaths.DataDir 基于 exe 真实目录，且多开 profile 各自隔离（与项目其它数据一致）。
    private static string FlagPath => Path.Combine(
        EfootballBot.Core.System.AppPaths.DataDir, "start_confirm_read.flag");

    private static bool AlreadyRead()
    {
        try { return File.Exists(FlagPath); }
        catch { return false; }
    }

    private static void MarkRead()
    {
        try
        {
            var dir = Path.GetDirectoryName(FlagPath);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            File.WriteAllText(FlagPath, DateTime.Now.ToString("o"));
        }
        catch { /* 标记写失败只影响下次是否再倒计时，不阻断挂机 */ }
    }
}
