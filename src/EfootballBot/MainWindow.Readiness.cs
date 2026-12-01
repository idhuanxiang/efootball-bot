using System.Windows;
using System.Windows.Threading;
using EfootballBot.Core.System;

// ===========================================================================
// 就绪检查（Readiness）：首页右栏的环境状态 + 游戏窗口轻量轮询。
//   · 环境检测原来只在启动 / 点「重新检测」时跑一次——游戏后开或中途关闭后，
//     左栏与首页的点会过期。这里每 5 秒只刷新「游戏窗口」一项（后台线程枚举，
//     UI 线程只改颜色），不写日志、不碰手柄自愈。
//   · 不做硬拦截：ViGEmBus 缺失时开始挂机会自动装；游戏窗口也可能稍后才出现。只提示，不阻止。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private DispatcherTimer? _readinessTimer;
    private bool _readinessBusy;

    /// <summary>启动游戏窗口轮询（幂等）。</summary>
    private void StartReadinessWatch()
    {
        if (_readinessTimer is not null) return;
        _readinessTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(5) };
        _readinessTimer.Tick += async (_, _) => await PollGameWindowAsync();
        _readinessTimer.Start();
    }

    private async Task PollGameWindowAsync()
    {
        // 窗口最小化/未加载/关闭中不查；上一次还没返回也不重入
        if (_readinessBusy || !IsLoaded || IsWindowClosing || WindowState == WindowState.Minimized) return;
        _readinessBusy = true;
        try
        {
            string proc = ActiveProcessName;
            bool found = await Task.Run(() => GameWindow.FindFirst(proc) is not null);
            if (IsWindowClosing || !IsLoaded) return;
            if (found != _homeVm.GameFound)
            {
                _homeVm.GameFound = found;
                DotGame.Fill = found ? BrushOk : BrushIdle;
                RefreshHomeReadiness();
            }
        }
        catch { /* 轮询失败不打扰用户：下一轮再试 */ }
        finally { _readinessBusy = false; }
    }

    /// <summary>首页「就绪检查」卡：四个状态点 + 一句结论（全部就绪=绿；有问题按轻重分琥珀/红）。</summary>
    private void RefreshHomeReadiness()
    {
        if (TxtHomeReady is null) return;

        HomeDotPad.Fill = _homeVm.PadOk ? BrushOk : BrushBad;
        HomeDotCapture.Fill = _homeVm.CaptureOk ? BrushOk : BrushBad;
        HomeDotOcr.Fill = _homeVm.OcrOk ? BrushOk : BrushBad;
        HomeDotGame.Fill = _homeVm.GameFound ? BrushOk : BrushIdle;

        var (allOk, hard, message) = _homeVm.Readiness();
        HomeReadyBanner.BorderBrush = allOk ? BrushOk : hard ? BrushBad : BrushWarn;
        TxtHomeReady.Text = message;
        BtnHomeQuickGame.Visibility = _homeVm.GameFound ? Visibility.Collapsed : Visibility.Visible;
        RefreshStatusBar(); // 底部状态栏与首页就绪检查同源刷新
    }
}
