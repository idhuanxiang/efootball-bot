using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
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

    /// <summary>W3：右栏淡入期间暂藏 DWM 缩略图（FadeIn 起播时置位、Completed 时清掉；
    /// 推迟回调分发新一轮右栏动画时也清掉，避免上一轮淡入被取代后标志滞留）。
    /// UpdateDwmPlacement 见到它时只藏不摆——否则 250ms 巡检定时器会在淡入中途
    /// 把缩略图以全亮度重新摆出来。</summary>
    private bool _suppressDwmForFade;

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

        // W3：右栏淡入期间缩略图暂藏（淡入结束的 Completed 会清标志并重新摆一次）。
        // 这里必须挡住 250ms 巡检定时器——只在起播时 SetVisible(false) 不够，
        // 定时器下一拍见 _dwmHidden/矩形变化就会调 UpdatePlacement 把它以全亮度摆回来。
        if (_suppressDwmForFade)
        {
            if (!_dwmHidden)
            {
                _dwmPreview.SetVisible(false);
                _dwmHidden = true;
            }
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

    // ---------------- 主题浮层 / 右栏动效（H1/H8/O6 + H9 门控接线） ----------------
    // 注意：ShowThemeOverlay / HideThemeOverlay / SetRightPanelCollapsed 在
    // MainWindow.Navigation.cs（另一代理范围），这里只挂 XAML 事件钩子
    // （ThemeOverlay / RightPanel 的 IsVisibleChanged），不动导航逻辑。

    /// <summary>H9 门控接线：Loaded 时把静态 helper 的门控接到 _cfg（MotionMode 三态 × 系统值），
    /// 并把 O1 的淡入目标接到中栏内容 Grid。未接线前 helper 回落为跟随系统。</summary>
    private void MainWindow_MotionGateLoaded(object sender, RoutedEventArgs e)
    {
        MotionGate.AnimationsEnabledProvider = () => _cfg.Appearance.AnimationsEnabled;
        ThemeManager.ThemeFadeTargetProvider = () => CenterContentGrid;
        // O1：延迟重写落定后，用实际落定的值重跑卡片高亮（HighlightThemeCard /
        // HighlightWorldCard 在 ApplyTheme 返回后同步读资源，延迟重写时读到旧 Token）
        ThemeManager.DeferredApplyCompleted = (theme, world) =>
        {
            HighlightThemeCard(theme);
            HighlightWorldCard(world);
        };
    }

    // ----- H1 主题浮层 -----
    private bool _themeOverlayExiting;
    private bool _themeOverlaySuppressEnter;

    private void ThemeOverlay_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (ThemeOverlay is null || ThemeDialogCard is null) return;
        if (e.NewValue is true)
        {
            if (_themeOverlaySuppressEnter)
            {
                // 退场重显（见下方 false 分支）：只为播淡出而短暂 Visible，不播入场
                _themeOverlaySuppressEnter = false;
                return;
            }
            // 浮层可点（退场期间曾禁点，见 false 分支）
            ThemeOverlay.IsHitTestVisible = true;
            if (_themeOverlayExiting)
            {
                // 退场动画进行中用户又打开了浮层：取消待定的隐藏，重新播入场
                _themeOverlayExiting = false;
            }
            if (SldGlassTint is not null && !_glassTintSettleHooked)
                HookGlassTintSettle();
            OverlayTransition.PlayEnter(ThemeOverlay, ThemeDialogCard);
        }
        else
        {
            if (_themeOverlayExiting)
            {
                // 退场动画播完后的最终隐藏（或退场中又被关一次）：只清标志，不再播
                _themeOverlayExiting = false;
                return;
            }
            if (!IsLoaded || !MotionGate.AnimationsEnabled) return; // 门控关：瞬时隐藏，不动
            // HideThemeOverlay 已把 Visibility 置为 Collapsed；为播 100ms 淡出，
            // 先短暂重显（不播入场、禁点 100ms），淡出播完再真正隐藏。
            ThemeOverlay.IsHitTestVisible = false;
            _themeOverlaySuppressEnter = true;
            _themeOverlayExiting = true;
            ThemeOverlay.Visibility = Visibility.Visible;
            OverlayTransition.PlayExit(ThemeOverlay, () =>
            {
                if (!_themeOverlayExiting) return; // 期间又打开了：不隐藏
                ThemeOverlay.Visibility = Visibility.Collapsed; // 触发 false 分支清标志
            });
        }
    }

    // ----- H8 玻璃浓度滑杆：松手收尾 -----
    private bool _glassTintSettleHooked;

    /// <summary>
    /// H8：只挂抬起/按键。拖动中 ValueChanged 只重建画笔（即时跟手，不加动画）；
    /// 松手（鼠标抬起）或键盘调完（方向键/翻页/Home/End）后，对预览区做一次
    /// 150ms 透明度淡入收尾。绝不对每次 ApplyGlassTint 调用加动画。
    /// </summary>
    private void HookGlassTintSettle()
    {
        if (SldGlassTint is null || _glassTintSettleHooked) return;
        _glassTintSettleHooked = true;
        SldGlassTint.PreviewMouseLeftButtonUp += (_, _) => OverlayTransition.PlayGlassSettle(GlassPreviewBox);
        SldGlassTint.PreviewKeyUp += (_, e) =>
        {
            if (e.Key is Key.Left or Key.Right or Key.Up or Key.Down
                or Key.PageUp or Key.PageDown or Key.Home or Key.End)
                OverlayTransition.PlayGlassSettle(GlassPreviewBox);
        };
    }

    // ----- O6 右栏收起/展开 -----
    private int _rightPanelAnimGen;
    private bool _rightPanelSuppressNext;

    /// <summary>
    /// 下一次右栏展开只做淡入、不做列宽动画（一次性，推迟回调在代号校验通过后消费，
    /// 展开/收起分支都清，不滞留到下一次手动展开）。
    /// 由窄窗自动恢复（MainWindow_SizeChanged）置位；导航进页走 _lastPageFadeAt 时间戳，
    /// 不走本标志（NavigateTo 在 MainWindow.Shell.cs，不在本任务可改文件内）。
    /// 不复用 _rightPanelSuppressNext：它是收起动画临时重显/隐藏的协议标志，语义是
    /// “整段跳过不处理”，复用会把淡入也吞掉，还会干扰收起流程。
    /// </summary>
    private bool _suppressRightPanelAnim;

    private void RightPanel_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (_rightPanelSuppressNext)
        {
            // 本动画为收尾而做的短暂重显/隐藏，不是用户切换：不重复起播
            _rightPanelSuppressNext = false;
            return;
        }
        if (!IsLoaded || RightPanel is null || RightCol is null) return;
        if (!MotionGate.AnimationsEnabled) return; // 门控关：瞬时切换，不动列宽
        int gen = ++_rightPanelAnimGen;
        // SetRightPanelCollapsed 正在同步执行中（Visibility 先改、列宽后改），布局还没跑：
        // 用 Normal 优先级排到它后面、布局前面，再读最终列宽并起播。
        Dispatcher.BeginInvoke(DispatcherPriority.Normal, new Action(() =>
        {
            if (gen != _rightPanelAnimGen) return;
            // W11 附带：一次性标志在这里消费——无论展开/收起分支，代号校验通过后先清掉，
            // 避免收起分支绕过 TakeRightPanelFadeOnly、标志滞留到下一次手动展开。
            bool suppressAnim = _suppressRightPanelAnim;
            _suppressRightPanelAnim = false;
            // W3：新一轮右栏动画接管，上一轮淡入的 DWM 暂藏随之失效（FadeIn 会重新置位）。
            _suppressDwmForFade = false;
            if (e.NewValue is true)
            {
                // 导航进挂机页 / 窄窗自动恢复：只淡入，不做列宽动画。列宽已由
                // SetRightPanelCollapsed 同步落到最终值；180ms 列宽动画与 280ms 切页
                // 淡入时长不同、起播错开一拍，中栏会被持续横向挤压——就是进挂机页
                // 抽搐的直接原因。手动点展开条时照常走列宽动画。
                if (TakeRightPanelFadeOnly(suppressAnim)) PlayRightPanelFadeIn(gen);
                else PlayRightPanelExpand(gen);
            }
            else PlayRightPanelCollapse(gen);
        }));
    }

    /// <summary>
    /// 本次展开是否只做淡入、不做列宽动画（一次性判定）：
    /// ① suppressAnim：窄窗自动恢复（MainWindow_SizeChanged）置位，推迟回调在代号校验
    /// 通过后统一消费（展开/收起分支都清），不由本方法再碰；
    /// ② 切页淡入刚起播：AnimatePageIn 在 NavigateTo 末尾同步记录 _lastPageFadeAt，
    /// 本回调排在 NavigateTo 之后执行，导航进页时一定新鲜（350ms 窗口：280ms 淡入 + 余量，
    /// W11：500ms 会把切段/切页后 500ms 内的手动展开也误判成只淡入）；手动展开
    /// 时没有切页淡入，时间戳早已过期。时间戳无状态，不会泄漏。
    /// </summary>
    private bool TakeRightPanelFadeOnly(bool suppressAnim)
    {
        return suppressAnim
            || (DateTime.UtcNow - _lastPageFadeAt).TotalMilliseconds <= 350;
    }

    /// <summary>
    /// 导航进页 / 窄窗自动恢复时的右栏出现：只淡入（Opacity 0→1）+ 平移
    /// （TranslateTransform.X 24→0），时长与切页淡入同为 PageFade（280ms），
    /// 缓动同款 CubicEase EaseInOut。绝不动列宽：RightCol.Width / MinWidth /
    /// MaxWidth 已由 SetRightPanelCollapsed 同步落到最终值。
    /// R2：起播前先把残留的列宽代理动画安全停掉（见方法内注释的顺序）——收起动画
    /// 未播完就导航回挂机页时，旧动画逐帧把列宽写回 0，Completed 又因代号失配直接
    /// 返回，无人恢复列宽（最终被钉在 MinWidth 320）。
    /// W3：淡入期间 DWM 缩略图暂藏，Completed 后再显示并摆一次位置。
    /// </summary>
    private void PlayRightPanelFadeIn(int gen)
    {
        // R2：先停残留的列宽代理动画，顺序不能乱——直接清动画会让代理属性回到旧 base 值
        //（收起起点的 fromWidth）并回调写回列宽。所以：① 按 SetRightPanelCollapsed 的同一
        // 规则算出最终列宽（保存像素或 0.55*，不直接读 RightCol.Width——残留动画若已在
        // SetRightPanelCollapsed 之后抢跑一拍，读到的就是被往 0 写过的中间值），把代理属性
        // 基值写成最终像素；② 再清动画——回调写回的即最终像素；③ 最后把 RightCol.Width
        // 恢复为原 finalWidth（星号保持缩放跟随，像素保持保存值）。无残留动画时这三步
        // 是空操作（同值写回）。
        double saved = _cfg?.Appearance.RightPanelWidth ?? 0;
        var finalWidth = saved is >= 320 and <= 540
            ? new GridLength(saved, GridUnitType.Pixel)
            : new GridLength(0.55, GridUnitType.Star);
        double finalPx = finalWidth.IsStar ? ComputeRightStarWidth() : Math.Clamp(finalWidth.Value, 320, 540);
        OverlayTransition.SetAnimatedRightWidth(RightPanel, finalPx);
        RightPanel.BeginAnimation(OverlayTransition.AnimatedRightWidthProperty, null);
        RightCol.Width = finalWidth;

        // W3：淡入期间先藏起 DWM 缩略图（面板还近乎透明时它会以全亮度弹出、再跳一次归位）；
        // 只藏不够——UpdateDwmPlacement 的 250ms 巡检会把它摆回来，所以同步置位
        // _suppressDwmForFade，由 UpdateDwmPlacement 在淡入期间只藏不摆。
        _suppressDwmForFade = true;
        if (_dwmPreview is not null)
        {
            _dwmPreview.SetVisible(false);
            _dwmHidden = true;
        }

        var ease = MotionGate.EaseOut();
        var slide = RightPanel.RenderTransform as TranslateTransform;
        if (slide is null)
        {
            slide = new TranslateTransform();
            RightPanel.RenderTransform = slide;
        }
        RightPanel.BeginAnimation(UIElement.OpacityProperty, null);
        RightPanel.Opacity = 0;
        slide.BeginAnimation(TranslateTransform.XProperty, null);
        slide.X = 24;
        var fade = new DoubleAnimation(1.0, PageFade) { EasingFunction = ease };
        fade.Completed += (_, _) =>
        {
            if (gen != _rightPanelAnimGen) return;
            RightPanel.BeginAnimation(UIElement.OpacityProperty, null);
            RightPanel.Opacity = 1;
            slide.BeginAnimation(TranslateTransform.XProperty, null);
            slide.X = 0;
            // W3：淡入结束，恢复缩略图并按最终位置摆一次（UpdatePlacement 自带 Visible=1）。
            // 代号失配时直接返回、不清标志：新一轮动画已接管（推迟回调清过一次，FadeIn 会重新置位）。
            _suppressDwmForFade = false;
            UpdateDwmPlacement(fromTimer: false);
        };
        RightPanel.BeginAnimation(UIElement.OpacityProperty, fade);
        slide.BeginAnimation(TranslateTransform.XProperty,
            new DoubleAnimation(0, PageFade) { EasingFunction = ease });
    }

    private void PlayRightPanelExpand(int gen)
    {
        // SetRightPanelCollapsed 已定好最终列宽（像素保存值或 0.55*）与 Min/MaxWidth 320/540；
        // 先记下来，动画结束时原样恢复，避免像素目标与星号布局的微小偏差造成跳变。
        var finalWidth = RightCol.Width;
        double targetPx = finalWidth.IsStar ? ComputeRightStarWidth() : Math.Clamp(finalWidth.Value, 320, 540);
        if (targetPx <= 0) return;
        RightCol.MinWidth = 0;
        RightCol.MaxWidth = 540;
        RightCol.Width = new GridLength(0, GridUnitType.Pixel);
        StartRightPanelSlide(gen, fromX: 24, toX: 0, fromOpacity: 0, toOpacity: 1,
            fromWidth: 0, toWidth: targetPx,
            onDone: () =>
            {
                RightCol.MinWidth = 320;
                RightCol.MaxWidth = 540;
                if (!finalWidth.IsStar)
                {
                    RightCol.Width = finalWidth;
                    return;
                }
                // 星号恢复：先落回星号再强制同步布局，读实际落定像素，与起播时
                // ComputeRightStarWidth 算的目标校验。窄窗（或启动时布局未跑完）下
                // 两者可能不符——460 保护分支会把目标压到 MinWidth 320 以下，
                // ActualWidth 为 0 时又走 320 兜底；直接恢复星号会在尾部跳变。
                // 不一致时以落定像素为准钉住，一致时保持星号（窗口缩放仍跟随）。
                RightCol.Width = finalWidth;
                if (VisualTreeHelper.GetParent(RightPanel) is UIElement host)
                {
                    try { host.UpdateLayout(); } catch { /* 强制同步失败：保持星号恢复，不钉像素 */ }
                }
                double settled = RightCol.ActualWidth;
                double target = ComputeRightStarWidth();
                if (settled > 0 && Math.Abs(settled - target) > 1.0)
                    RightCol.Width = new GridLength(Math.Clamp(settled, 320, 540), GridUnitType.Pixel);
            });
    }

    private void PlayRightPanelCollapse(int gen)
    {
        // SetRightPanelCollapsed 已把列宽/Min/MaxWidth 置 0；布局还没跑，
        // ActualWidth 仍是收起前的宽度——用它做动画起点。
        double startWidth = RightCol.ActualWidth;
        if (startWidth <= 0) return;
        _rightPanelSuppressNext = true;
        RightPanel.Visibility = Visibility.Visible;
        RightCol.MinWidth = 0;
        RightCol.MaxWidth = 540;
        RightCol.Width = new GridLength(startWidth, GridUnitType.Pixel);
        StartRightPanelSlide(gen, fromX: 0, toX: 24, fromOpacity: 1, toOpacity: 0,
            fromWidth: startWidth, toWidth: 0,
            onDone: () =>
            {
                _rightPanelSuppressNext = true;
                RightPanel.Visibility = Visibility.Collapsed;
                RightCol.Width = new GridLength(0);
                RightCol.MinWidth = 0;
                RightCol.MaxWidth = 0;
            });
    }

    /// <summary>0.55* 列的目标像素：按中栏 Grid 的星号分配算（中 1.45* / 右 0.55*，左栏 196 固定），再按 320–540 夹紧；中栏 MinWidth 460 不足时右栏让位。</summary>
    private double ComputeRightStarWidth()
    {
        if (VisualTreeHelper.GetParent(RightPanel) is not Grid host || host.ActualWidth <= 0)
            return 320;
        double available = Math.Max(0, host.ActualWidth - LeftCol.ActualWidth);
        double target = Math.Clamp(available * 0.55 / 2.0, 320, 540);
        if (available - target < 460) target = Math.Max(0, available - 460);
        return target;
    }

    /// <summary>O6：180ms 平移（RenderTransform）+ 透明度 + 列宽代理动画，三者并行；只在收起/展开切换时跑一次。</summary>
    private void StartRightPanelSlide(int gen, double fromX, double toX, double fromOpacity, double toOpacity,
        double fromWidth, double toWidth, Action onDone)
    {
        var ease = MotionGate.EaseOut();
        var duration = MotionGate.NormalDuration;
        var slide = RightPanel.RenderTransform as TranslateTransform;
        if (slide is null)
        {
            slide = new TranslateTransform();
            RightPanel.RenderTransform = slide;
        }
        RightPanel.BeginAnimation(UIElement.OpacityProperty, null);
        RightPanel.Opacity = fromOpacity;
        slide.BeginAnimation(TranslateTransform.XProperty, null);
        slide.X = fromX;

        var widthAnim = new DoubleAnimation(fromWidth, toWidth, duration) { EasingFunction = ease };
        widthAnim.Completed += (_, _) =>
        {
            if (gen != _rightPanelAnimGen) return;
            // 宽度代理动画不清掉：清掉会让代理属性回到初值并回调写回旧宽度；
            // HoldEnd 留着即最终值，下次切换起播新动画时会替换。
            RightPanel.BeginAnimation(UIElement.OpacityProperty, null);
            RightPanel.Opacity = 1;
            slide.BeginAnimation(TranslateTransform.XProperty, null);
            slide.X = 0;
            onDone();
        };
        RightPanel.BeginAnimation(UIElement.OpacityProperty,
            new DoubleAnimation(toOpacity, duration) { EasingFunction = ease });
        slide.BeginAnimation(TranslateTransform.XProperty,
            new DoubleAnimation(toX, duration) { EasingFunction = ease });
        OverlayTransition.SetAnimatedRightWidth(RightPanel, fromWidth);
        RightPanel.BeginAnimation(OverlayTransition.AnimatedRightWidthProperty, widthAnim);
    }
}

