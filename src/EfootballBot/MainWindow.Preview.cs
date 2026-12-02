using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Input;
using EfootballBot.Core.Logging;
using EfootballBot.Core.System;
using EfootballBot.Core.UI;
using EfootballBot.Core.Vision;

namespace EfootballBot;

public partial class MainWindow
{
    // ---------------- 预览 ----------------

    private bool _previewBusy;
    /// <summary>窗口最小化时临时让 Worker 停推预览（保持预览开关不变，恢复窗口后自动重开）。</summary>
    private bool _previewSuspended;

    private async void BtnPreview_Click(object sender, RoutedEventArgs e)
    {
        if (_previewBusy) return;
        if (!_previewOn)
        {
            // DWM 零拷贝缩略图（任务栏悬停预览同一机制）：不经过 Worker 抓帧/PNG/管道，
            // 帧率等于显示器刷新率、CPU≈0。但它只是「更省的那一路」，不再独占预览：
            // 缩略图一旦被 DWM 判成无表面（停靠离屏、切显示器、独占全屏），界面上就只剩
            // 一个空框——用户看到的是「一直在取游戏画面」。所以帧流照旧要开，做底图兜底。
            bool dwm = TryStartDwmPreview();
            var host = GetOrCreateWorkerHost();
            if (!host.ScenarioRunning)
            {
                if (dwm) { ApplyPreviewOnUi(); return; }   // 没挂机时只有 DWM 这一路可用
                AppendLog("预览需要先开始挂机（Worker 未运行）。", LogLevel.Warn);
                return;
            }
            _previewBusy = true;
            BtnPreview.IsEnabled = false;
            try
            {
                await host.SendPreviewAsync(true);
                if (!ReferenceEquals(host, _workerHost) || !host.ScenarioRunning) return;
                ApplyPreviewOnUi();
            }
            catch (Exception ex)
            {
                AppendLog($"预览启动失败：{ex.Message}", LogLevel.Error);
                if (dwm && _dwmPreview is not null && ReferenceEquals(host, _workerHost) && host.ScenarioRunning)
                    ApplyPreviewOnUi();   // 帧流没起来，缩略图这一路还能顶一阵
            }
            finally
            {
                _previewBusy = false;
                BtnPreview.IsEnabled = true;
            }
        }
        else
        {
            // 先落 UI 状态再发 OFF（审查修复）：Worker 忙时 SendPreviewAsync 要等十几秒，
            // 这段 await 期间 _previewOn 仍为 true、计时器仍在跑，帧看门狗会判定"4 秒没帧"
            // 并重发 ON，把排在后面的 OFF 撤销 → 预览关不掉、按钮与 Worker 状态脱节。
            ResetPreviewOnStop();
            _previewBusy = true;
            BtnPreview.IsEnabled = false;
            try
            {
                if (_workerHost is { ScenarioRunning: true })
                    await _workerHost.SendPreviewAsync(false);
            }
            catch { }
            finally
            {
                _previewBusy = false;
                BtnPreview.IsEnabled = true;
            }
        }
    }

    private void ResetPreviewOnStop()
    {
        StopDwmPreview();
        _previewTimer.Stop();
        _previewOn = false;
        _previewSuspended = false;
        Preview.Source = null;
        _previewWriteBmp = null;
        TxtPreviewHint.Text = "预览未开启";
        BtnPreview.Content = "开启预览";
    }

    /// <summary>预览开关落到「开」时的界面状态：按钮、占位提示、看门狗定时器。
    /// 占位提示区分「没开」与「开了但还没出帧」——以前两种情况都写「预览未开启」，
    /// 开着却卡在等帧时用户会以为没开，去点按钮反而把预览关掉。</summary>
    private void ApplyPreviewOnUi()
    {
        _previewOn = true;
        // 最小化状态下开始的挂机：先不发 ON，恢复窗口时由 ResumePreviewFromMinimize 补发
        _previewSuspended = WindowState == WindowState.Minimized;
        _previewOnSince = DateTime.Now;
        _previewNoFrameWarnedAt = DateTime.MinValue;
        _previewFramesSeen = false;
        BtnPreview.Content = "关闭预览";
        TxtPreviewHint.Text = "正在取游戏画面…";
        _previewTimer.Start();
    }

    /// <summary>
    /// 预览帧由 Worker 写入共享帧环、GUI 侧读取显示（ShowPreviewFrame）。
    /// 本定时器兼作看门狗：开关挂机会重建 Worker 进程，新进程的预览推送是停着的——
    /// 若开启状态下超过 4 秒没收到帧，自动重发开启命令，不再需要手动重启预览。
    /// </summary>
    private DateTime _lastPreviewAt = DateTime.MinValue;
    private DateTime _lastPreviewResend = DateTime.MinValue;
    private DateTime _previewOnSince = DateTime.MinValue;
    private DateTime _previewNoFrameWarnedAt = DateTime.MinValue;
    /// <summary>本次预览是否已经显示过一帧（用于「已收到画面」只记一次，而不是每帧一条）。</summary>
    private bool _previewFramesSeen;

    private bool IsDwmPreviewHealthy()
        => _dwmPreview?.TryGetSourceSize(out _, out _) == true
        && _lastDwmRect != default
        && !_cfg.BackgroundParking.Enabled;

    private void UpdatePreviewFrame()
    {
        if (!_previewOn || _previewSuspended) return;
        if (_workerHost is not { ScenarioRunning: true }) return;
        bool dwmHealthy = IsDwmPreviewHealthy();
        if (!dwmHealthy &&
            (DateTime.Now - _lastPreviewAt).TotalSeconds > 4 &&
            (DateTime.Now - _lastPreviewResend).TotalSeconds > 4)
        {
            _lastPreviewResend = DateTime.Now;
            _ = SendPreviewOnQuietlyAsync();
        }

        // 开着却超过 20 秒一帧没到：重发也救不回来，多半是 Worker 侧根本没推（预览帧环
        // 创建失败、引擎没帧）。隔一分钟记一次，反馈日志里能看出是预览链断了，而不是没开。
        // DWM 缩略图自己还能出画面时不算异常（两路并行，有一路通就行）。
        var since = _lastPreviewAt > _previewOnSince ? _lastPreviewAt : _previewOnSince;
        if (!dwmHealthy &&
            (DateTime.Now - since).TotalSeconds > 20 &&
            (DateTime.Now - _previewNoFrameWarnedAt).TotalMinutes >= 1)
        {
            _previewNoFrameWarnedAt = DateTime.Now;
            TxtPreviewHint.Text = "已开启，但没收到画面帧（详见运行日志）";
            AppendLog("[预览] 已开启预览但 20 秒没有收到画面帧：Worker 没在推预览（预览帧环或引擎捕获异常）。持续无画面请生成反馈包。", LogLevel.Warn);
        }
    }

    /// <summary>开始挂机后自动开预览：不阻塞、不报错——此刻 Worker 正忙着引擎启动
    /// （手柄接管/停靠，实测最长 20s+），预览命令暂时发不进去是常态；置位后由帧看门狗
    /// （UpdatePreviewFrame）每 4 秒重发，引擎就绪后第一帧自然到达。旧实现 await 5s 写超时
    /// 后报「Worker 可能已卡死」的假错误（2026-10-24 反馈包实机）。</summary>
    private void AutoOpenPreview()
    {
        if (_previewOn) return;
        // DWM 能挂就挂（省 CPU），但帧流同时开：缩略图不可见时界面上还有底图，
        // 而不是永远停在「正在取游戏画面」。
        TryStartDwmPreview();
        _lastPreviewAt = DateTime.MinValue;
        _lastPreviewResend = DateTime.MinValue;
        _previewFramesSeen = false;
        ApplyPreviewOnUi();
        if (!_previewSuspended && !IsDwmPreviewHealthy()) _ = SendPreviewOnQuietlyAsync();   // DWM 不可用时才拉起 Worker 帧流
    }

    /// <summary>看门狗重发预览开启命令：失败静默，留给下一次 4 秒重试。
    /// 场景没在跑就不发——发给空闲的 Worker 只会让它在没有引擎的情况下空转取帧。</summary>
    private async Task SendPreviewOnQuietlyAsync()
    {
        if (_workerHost is not { ScenarioRunning: true } host) return;
        try { await host.SendPreviewAsync(true); }
        catch { /* 启动期/暂停期发送失败属预期，下一拍重试 */ }
    }

    /// <summary>最小化：让 Worker 停推预览。预览刷新已提到 20fps，窗口最小化后继续抓帧
    /// 会让整夜的无人值守挂机白白多耗一份 CPU/内存带宽。</summary>
    private void SuspendPreviewForMinimize()
    {
        if (!_previewOn || _previewSuspended) return;
        _previewSuspended = true;
        _ = SendPreviewOffQuietlyAsync();
    }

    /// <summary>从最小化恢复：重新开启预览并重置看门狗，避免立刻误判「没收到画面」。</summary>
    private void ResumePreviewFromMinimize()
    {
        if (!_previewSuspended) return;
        _previewSuspended = false;
        if (!_previewOn) return;
        _previewOnSince = DateTime.Now;
        _lastPreviewAt = DateTime.MinValue;
        _lastPreviewResend = DateTime.MinValue;
        _ = SendPreviewOnQuietlyAsync();
    }

    private async Task SendPreviewOffQuietlyAsync()
    {
        if (_workerHost is not { ScenarioRunning: true } host) return;
        try { await host.SendPreviewAsync(false); }
        catch { /* 停止期发送失败：Worker 退出时本就会停推 */ }
    }

    // ---------------- DWM 零拷贝预览（与任务栏悬停预览同一机制） ----------------

    private DwmLivePreview? _dwmPreview;
    private DispatcherTimer? _dwmLayoutTimer;
    private int _dwmUnhealthyTicks;

    /// <summary>游戏进程名（与 GameFrameGrabber / BackgroundParker 保持一致）。</summary>
    private static readonly string[] DwmGameProcesses =
        { "eFootball", "eFootball2024", "efootballsteam" };

    /// <summary>
    /// 用 DWM 缩略图接管右侧实时画面：DwmRegisterThumbnail(主窗口 ← 游戏窗口)，
    /// 之后每一帧由 DWM 在合成阶段直接搬运，不抓帧、不编码、不走命名管道，CPU≈0。
    /// 找不到游戏窗口或 DWM 拒绝注册时返回 false，调用方回退到原有的 Worker 帧流预览。
    /// </summary>
    private bool TryStartDwmPreview()
    {
        StopDwmPreview();

        nint src = nint.Zero;
        string srcName = "";
        foreach (var name in DwmGameProcesses)
        {
            try
            {
                var win = GameWindow.FindFirst(name);
                if (win is not null) { src = win.Handle; srcName = name; break; }
            }
            catch { /* 进程枚举权限异常：换下一个候选 */ }
        }
        if (src == nint.Zero) return false;

        var dest = new WindowInteropHelper(this).Handle;
        if (!DwmLivePreview.TryAttach(dest, src, out var pv, out var err) || pv is null)
        {
            AppendLog($"实时画面使用帧流预览（DWM 缩略图不可用：{err}）", LogLevel.Info);
            return false;
        }

        _dwmPreview = pv;
        _dwmUnhealthyTicks = 0;
        _dwmHidden = false;
        _lastDwmRect = default;
        // 不清 Preview.Source：帧流在下层做底图，缩略图有画面就盖住它，没画面时界面不至于空着
        PreviewFrame.SizeChanged += OnDwmPreviewLayoutEvent;
        LocationChanged += OnDwmPreviewLayoutEvent;
        UpdateDwmPlacement();

        _dwmLayoutTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(250) };
        _dwmLayoutTimer.Tick += (_, _) => UpdateDwmPlacement(fromTimer: true);
        _dwmLayoutTimer.Start();

        AppendLog($"实时画面已开启（DWM 零拷贝缩略图，源窗口 {srcName} #0x{src:X}）", LogLevel.Success);
        return true;
    }

    private bool _dwmHidden;
    private Int32Rect _lastDwmRect;
    private void OnDwmPreviewLayoutEvent(object? sender, EventArgs e) => UpdateDwmPlacement(fromTimer: false);

    /// <summary>摆放缩略图矩形 + 可用性自检（源窗口销毁 / DWM 无表面即回退帧流）。</summary>
    private void UpdateDwmPlacement(bool fromTimer = false)
    {
        if (_dwmPreview is null) return;

        // 游戏窗口不可用（已退出 / 重建，或停靠后被缩到极小、客户区清零）：放弃 DWM 路径。
        // 这里只回退帧流、不动预览开关——早先的实现在这里顺手把 _previewOn 置 false，
        // 而触发点常出现在停靠瞬态、Worker 的 ScenarioRunning 恰好还没转 true，于是开关被
        // 永久关掉，场景跑起来也没人再打开它，表现就是「比赛开始了，实时画面一直是关闭的」。
        if (!IsDwmSourceAlive(_dwmPreview.SourceHandle))
        {
            AppendLog("[预览] 游戏窗口当前不适用于 DWM 缩略图，实时画面回退为帧流预览", LogLevel.Info);
            StopDwmPreview();
            _ = SendPreviewOnQuietlyAsync(); // 帧流由看门狗周期重发，这里先推一次
            return;
        }

        // 预览区当前不可见（右栏折叠、切到别的页、窗口最小化、主题遮罩盖住）→ 缩略图必须一起藏。
        // DWM 缩略图是直接合成在窗口表面之上的，不跟随 WPF 的 Visibility，不显式隐藏就会一直
        // 浮在原位置挡住界面——这就是"折叠右栏后画面还在、关不掉"的原因。
        if (!ShouldShowDwmPreview(out var rectPx))
        {
            if (!_dwmHidden)
            {
                _dwmPreview.SetVisible(false);
                _dwmHidden = true;
            }
            return;
        }

        // Border 有 10px 圆角，DWM 缩略图是硬边矩形：内缩 2px 让四角落在背景色上，观感不露角
        const int inset = 2;
        if (rectPx.Width > inset * 2 && rectPx.Height > inset * 2)
            rectPx = new Int32Rect(rectPx.X + inset, rectPx.Y + inset,
                rectPx.Width - inset * 2, rectPx.Height - inset * 2);
        if (_dwmHidden || rectPx != _lastDwmRect)
        {
            _dwmPreview.UpdatePlacement(rectPx); // 该调用自带 Visible=1，折叠恢复后自动显示
            _lastDwmRect = rectPx;
            _dwmHidden = false;
        }

        // 自检：DWM 没为源窗口维持合成表面时 DwmQueryThumbnailSourceSize 返回 0 分量。
        // 仅定时器巡检累加异常计数，避免窗口拖动触发高频 LocationChanged 误判。
        if (_dwmPreview.TryGetSourceSize(out _, out _))
        {
            _dwmUnhealthyTicks = 0;
            return;
        }
        if (!fromTimer || ++_dwmUnhealthyTicks < 3) return;

        AppendLog("DWM 缩略图不可用（游戏窗口可能已停靠到屏幕外），实时画面回退为帧流预览", LogLevel.Warn);
        StopDwmPreview();
        _ = SendPreviewOnQuietlyAsync(); // 帧流预览由看门狗周期重发，这里先推一次
    }

    /// <summary>
    /// 预览区此刻是否应当显示缩略图，并给出它在主窗口客户区的像素矩形。
    /// 折叠、切页、最小化、被主题遮罩盖住时返回 false（调用方随即 SetVisible(false)）。
    /// </summary>
    private bool ShouldShowDwmPreview(out Int32Rect rectPx)
    {
        rectPx = default;
        if (WindowState == WindowState.Minimized) return false;
        if (!IsVisible) return false;
        if (PreviewFrame is null || !PreviewFrame.IsVisible) return false;
        if (PreviewFrame.ActualWidth < 8 || PreviewFrame.ActualHeight < 8) return false;
        // 主题选择弹窗盖住整窗：缩略图会浮在遮罩之上，必须让位
        if (ThemeOverlay is { IsVisible: true }) return false;
        if (!DwmLivePreview.TryGetElementRectPx(PreviewFrame, this, out rectPx)) return false;
        return rectPx.Width >= 8 && rectPx.Height >= 8;
    }

    /// <summary>源窗口句柄仍有效且客户区还有实际尺寸（停靠缩窗到 70×39 时由 BackgroundParker 负责恢复）。</summary>
    private static bool IsDwmSourceAlive(nint hwnd)
    {
        if (hwnd == nint.Zero || !DwmNative.IsWindow(hwnd)) return false;
        return DwmNative.GetClientRect(hwnd, out var rc) && rc.Right > 8 && rc.Bottom > 8;
    }

    /// <summary>注销缩略图并停掉布局定时器（幂等）。</summary>
    private void StopDwmPreview()
    {
        PreviewFrame.SizeChanged -= OnDwmPreviewLayoutEvent;
        LocationChanged -= OnDwmPreviewLayoutEvent;
        _dwmHidden = false;
        _lastDwmRect = default;
        if (_dwmLayoutTimer is not null)
        {
            _dwmLayoutTimer.Stop();
            _dwmLayoutTimer = null;
        }
        if (_dwmPreview is not null)
        {
            _dwmPreview.Dispose();
            _dwmPreview = null;
        }
        _dwmUnhealthyTicks = 0;
    }
}

