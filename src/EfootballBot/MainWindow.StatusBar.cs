using System.Windows;
using System.Windows.Input;
using EfootballBot.Shell;

// ===========================================================================
// 底部状态栏：环境四项（手柄驱动 / 后台捕获 / OCR / 游戏窗口）常驻显示，
// 不必切回首页或左栏就能看到；右侧提供反馈Q群和更新入口。
// 环境数据来自 HomeViewModel。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private void RefreshStatusBar()
    {
        if (StatusBar is null) return;
        StatusBar.SbDotPad.Fill = _homeVm.PadOk ? BrushOk : BrushWarn;   // 缺驱动：开始挂机时自动安装，黄灯而非红灯
        StatusBar.SbDotCapture.Fill = _homeVm.CaptureOk ? BrushOk : BrushBad;
        StatusBar.SbDotOcr.Fill = _homeVm.OcrOk ? BrushOk : BrushBad;
        StatusBar.SbDotGame.Fill = _homeVm.GameFound ? BrushOk : BrushIdle;
        StatusBar.TxtStatusGame.Text = _homeVm.GameFound ? "游戏窗口" : "游戏窗口（未找到）";
    }

    /// <summary>点击状态栏环境区：等同左栏「重新检测」。</summary>
    private void StatusBarEnv_Click(object sender, MouseButtonEventArgs e) => RunEnvChecks();

    private const string FeedbackGroupUrl = "https://qm.qq.com/q/6Z1HwrZMk2";

    private void OpenFeedbackGroup_Click(object sender, RoutedEventArgs e)
        => _ = OpenUrlAsync(FeedbackGroupUrl);

    /// <summary>点击状态栏版本号：进入「更新」页。</summary>
    private void StatusBarVersion_Click(object sender, MouseButtonEventArgs e) => NavigateTo(NavMode.Update);
}
