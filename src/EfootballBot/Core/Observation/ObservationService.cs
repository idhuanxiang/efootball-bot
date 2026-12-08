using EfootballBot.Core.Bot;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.System;
using EfootballBot.Core.Vision;
using EfootballBot.Core.Vision.Yolo;

namespace EfootballBot.Core.Observation;

/// <summary>
/// 观察服务：封装画面捕获 + OCR 识别 + 捕获节流，不含画面分类。
/// 持有 ICaptureProvider（DXGI Desktop Duplication 或 WGC），支持运行时切换捕获后端。
/// 分类逻辑（ProbeEngine.Classify）仍由 BotEngine 负责。
/// </summary>
public sealed class ObservationService : IDisposable
{
    private readonly object _gate = new();
    // volatile：OnFrame 在捕获线程回调里读它，AttachProvider/SwitchCapture 在引擎线程换它。
    // 不加的话，换后端的短暂窗口里旧提供者的在途回调可能把旧帧写进 _frame（审查修复）。
    private volatile ICaptureProvider _provider;
    private readonly OcrRecognizer _ocr;
    private readonly AppConfig _cfg;

    private volatile FrameData? _frame;
    private readonly object _evidenceGate = new();
    private long _captureGeneration;
    private FrameData? _lastOcrFrame;
    private volatile OcrResult _lastOcr = OcrResult.Empty;
    private long _lastOcrTick;
    private readonly List<DateTime> _rebuildTimes = new();

    // ---- observe 合并（可选）：侧车捕获在跑时由 BotEngine 注入 ----
    private Func<FrameData, SidecarObserveRequest, CancellationToken, Task<SidecarObserveResult?>>? _sidecarObserver;
    private int _sidecarObserveFailures;
    private IReadOnlyList<YoloDetection>? _roundDets;
    private FrameData? _roundDetsFrame;
    private readonly object _detsGate = new();

    /// <summary>
    /// 侧车 observe 钩子：注入后每轮只发一次请求，在同一帧上执行可选的 YOLO/OCR。
    /// 返回 null 或抛异常时立即回退旧的进程内链路；连续失败会自动摘掉钩子。
    /// </summary>
    public Func<FrameData, SidecarObserveRequest, CancellationToken, Task<SidecarObserveResult?>>? SidecarObserver
    {
        get => _sidecarObserver;
        set { _sidecarObserver = value; _sidecarObserveFailures = 0; }
    }

    /// <summary>帧陈旧阈值：节流 2000ms/帧，10s 无新帧判定捕获中断。</summary>
    private const int StaleFrameMs = 10_000;
    private DateTime _lastCaptureRestart = DateTime.MinValue;
    private DateTime _lastFreshFrameAt = DateTime.MinValue;   // 最近一次拿到新鲜画面（快速失败判据）
    private DateTime _firstFreshAfterRestartAt = DateTime.MinValue; // 本轮重建后首个新鲜画面（会话寿命判据）
    private int _fastStallCount; // 重建后会话寿命 <8s 的连续次数：重建出 1-2 帧即死的系统性不兼容（矿卡案例）
    private int _zeroFrameRestarts; // 从未出帧会话的重建次数（无帧快路径预算，见 RestartCaptureAsync）
    private bool _backendSavedThisRun; // 本次运行已回写过本机捕获后端记忆（状态升级时复位再写）

    /// <summary>当前游戏窗口（捕获自愈重建时使用）。</summary>
    public GameWindowInfo? Window { get; set; }

    /// <summary>日志回调（由 BotEngine 桥接）。</summary>
    public Action<string, LogLevel>? Log { get; set; }

    public event EventHandler? FrameUpdated;

    public FrameData? LatestFrame => _frame;
    public OcrResult LatestOcr => _lastOcr;
    public long LastOcrTick => Interlocked.Read(ref _lastOcrTick);
    public ICaptureProvider Provider => _provider;

    /// <summary>
    /// 取走本轮 observe 顺带得到的检测结果（仅当它属于这一帧）。
    /// 返回 null 表示这一轮得自己跑检测（侧车未启用/未请求/失败）。
    /// </summary>
    public IReadOnlyList<YoloDetection>? TakeRoundDetections(FrameData frame)
    {
        lock (_detsGate)
        {
            var dets = _roundDetsFrame is not null && ReferenceEquals(_roundDetsFrame, frame)
                ? _roundDets
                : null;
            _roundDetsFrame = null;
            _roundDets = null;
            return dets;
        }
    }

    public ObservationService(ICaptureProvider provider, OcrRecognizer ocr, AppConfig cfg)
    {
        _provider = provider;
        _ocr = ocr;
        _cfg = cfg;
        _provider.FrameUpdated += OnFrame;
    }

    private readonly SemaphoreSlim _frameSignal = new(0, 1);

    private void OnFrame(object? sender, EventArgs e)
    {
        var p = _provider;
        long generation = Volatile.Read(ref _captureGeneration);
        var f = p.TryGetLatest();
        if (f is null) return;
        // 取到帧的瞬间后端已被换掉（DXGI 切 WGC 等）：这是旧后端的在途回调，丢弃即可，
        // 否则新后端刚启动就会拿到一张过期画面。
        lock (_evidenceGate)
        {
            if (!ReferenceEquals(p, _provider) || generation != _captureGeneration) return;
            _frame = f;
        }
        try
        {
            if (_frameSignal.CurrentCount == 0)
                _frameSignal.Release();
        }
        catch (SemaphoreFullException) { }
        catch (ObjectDisposedException) { }
        FrameUpdated?.Invoke(this, EventArgs.Empty);
    }

    /// <summary>切换捕获提供者（DXGI / WGC）。会停止旧提供者并开始新提供者。</summary>
    public void SwitchCapture(ICaptureProvider newProvider)
    {
        lock (_gate)
        {
            _provider.FrameUpdated -= OnFrame;
            try { _provider.Stop(); } catch { }
            try { _provider.Dispose(); } catch { }
            _provider = newProvider;
            ClearFrameEvidence();
            _provider.FrameUpdated += OnFrame;
        }
    }

    /// <summary>引擎切换捕获后端（如熔断后降级 GDI）后调用：清空熔断/快速失败预算，
    /// 让新后端从零计数，不被旧后端的失败记录连坐。</summary>
    public void ResetCaptureHealth()
    {
        lock (_rebuildTimes) _rebuildTimes.Clear();
        _fastStallCount = 0;
        _zeroFrameRestarts = 0;
        _backendSavedThisRun = false;
        _lastCaptureRestart = DateTime.MinValue;
        _lastFreshFrameAt = DateTime.MinValue;
        _firstFreshAfterRestartAt = DateTime.MinValue;
        ClearFrameEvidence();
    }

    private void ClearFrameEvidence()
    {
        lock (_evidenceGate)
        {
            Interlocked.Increment(ref _captureGeneration);
            _frame = null;
            _lastOcrFrame = null;
            _lastOcr = OcrResult.Empty;
            Interlocked.Exchange(ref _lastOcrTick, 0);
            lock (_detsGate)
            {
                _roundDetsFrame = null;
                _roundDets = null;
            }
        }
    }

    /// <summary>
    /// 仅切换帧事件订阅到另一个已管理的提供者，不停止/释放任何一方。
    /// 用于 DXGI↔常驻 WGC 实例之间的安全切换（生命周期由 BotEngine 管理）。
    /// </summary>
    public void AttachProvider(ICaptureProvider provider)
    {
        lock (_gate)
        {
            _provider.FrameUpdated -= OnFrame;
            _provider = provider;
            ClearFrameEvidence();
            _provider.FrameUpdated += OnFrame;
        }
    }

    // ---------------- 捕获自愈 ----------------

    /// <summary>
    /// 等待一帧新鲜画面。捕获中断（全屏切换/最小化/D3D 设备丢失）时
    /// 自动整套重建捕获。只有游戏窗口真正消失才抛异常终止场景。
    /// </summary>
    public async Task<FrameData> WaitForFreshFrameAsync(CancellationToken ct) =>
        (await WaitForFrameWithGenerationAsync(ct)).Frame;

    private (FrameData Frame, long Generation)? TryFreshFrame()
    {
        // Don't take a provider lock while holding the evidence lock; its frame callback
        // may be running under that provider lock.
        var provider = _provider;
        bool fresh = (DateTime.Now - provider.LastFrameAt).TotalMilliseconds < StaleFrameMs;
        lock (_evidenceGate)
        {
            return fresh && ReferenceEquals(provider, _provider) && _frame is { } f
                ? (f, _captureGeneration)
                : null;
        }
    }

    internal bool IsCurrentGeneration(long generation) =>
        generation == Volatile.Read(ref _captureGeneration);

    private async Task<(FrameData Frame, long Generation)> WaitForFrameWithGenerationAsync(CancellationToken ct)
    {
        while (true)
        {
            ct.ThrowIfCancellationRequested();

            if (TryFreshFrame() is { } initial)
            {
                MarkFreshFrame();
                return initial;
            }

            // 宽限 2s：启动首帧 / 切屏过渡 / 重建后第一帧（事件驱动唤醒，避免 100ms 轮询延迟）
            long deadlineMs = Environment.TickCount64 + 2000;
            while (true)
            {
                long remain = deadlineMs - Environment.TickCount64;
                if (remain <= 0) break;
                await _frameSignal.WaitAsync((int)Math.Min(remain, 200), ct);
                if (TryFreshFrame() is { } current)
                {
                    MarkFreshFrame();
                    return current;
                }
            }

            // 窗口仍在（独占全屏/最小化也能查到）→ 同步最新 HWND 并重建捕获；窗口没了才是真终止
            var found = Window is null ? null : GameWindow.FindFirst(Window.ProcessName);
            if (found is null)
                throw new GameWindowClosedException("游戏窗口已关闭，停止挂机。");
            if (found.Handle != Window!.Handle) Window = found;

            await RestartCaptureAsync(ct, DescribeFrameGap());
        }
    }

    /// <summary>纯函数（可单测）：本轮重启后连续健康出帧时长是否达到 2 分钟熔断清空阈值。</summary>
    internal static bool ShouldResetBreakerOnFreshFrame(DateTime firstFreshAfterRestartAt, DateTime now) =>
        firstFreshAfterRestartAt != DateTime.MinValue && (now - firstFreshAfterRestartAt).TotalSeconds >= 120;

    /// <summary>记录"刚拿到新鲜画面"。连续健康 ≥2 分钟自动清空熔断预算。
    /// 首次出帧时把当前后端记入本机记忆（capture-backend.json），下次启动直连。</summary>
    private void MarkFreshFrame()
    {
        var now = DateTime.Now;
        if (ShouldResetBreakerOnFreshFrame(_firstFreshAfterRestartAt, now))
        {
            if (_fastStallCount != 0 || _zeroFrameRestarts != 0 || _rebuildTimes.Count > 0)
            {
                lock (_rebuildTimes) _rebuildTimes.Clear();
                _fastStallCount = 0;
                _zeroFrameRestarts = 0;
            }
        }
        if (_firstFreshAfterRestartAt == DateTime.MinValue)
            _firstFreshAfterRestartAt = now;
        _lastFreshFrameAt = now;
        if (!_backendSavedThisRun)
        {
            _backendSavedThisRun = true;
            RememberWorkingBackend();
        }
    }

    /// <summary>把"当前后端出帧正常"写入本机记忆。GDI/WARP 写入是启动提速的关键
    /// （下次不再撞探测链）；WGC 写入用于机器修复后自愈覆盖旧判定。
    /// DXGI 为用户显式选择的模式，不参与记忆（记忆只在 Wgc 模式下消费）。</summary>
    internal static bool TryGetWgcWarpControl(ICaptureProvider provider, out bool forceWarp, out Action<bool> setForceWarp)
    {
        switch (provider)
        {
            case WindowCapture wc:
                forceWarp = wc.ForceWarpDevice;
                setForceWarp = v => wc.ForceWarpDevice = v;
                return true;
            case CaptureHost ch when !ch.SidecarActive:
                forceWarp = ch.ForceWarpDevice;
                setForceWarp = v => ch.ForceWarpDevice = v;
                return true;
            default:
                forceWarp = false;
                setForceWarp = static _ => { };
                return false;
        }
    }

    private void RememberWorkingBackend()
    {
        try
        {
            if (_provider is GdiWindowCapture)
            {
                CaptureBackendMemory.Save(CaptureBackendKind.Gdi, "GDI 捕获出帧正常");
            }
            else if (TryGetWgcWarpControl(_provider, out bool forceWarp, out _))
            {
                CaptureBackendMemory.Save(
                    forceWarp ? CaptureBackendKind.Warp : CaptureBackendKind.Wgc,
                    forceWarp ? "WARP 兼容模式出帧正常" : "硬件 WGC 出帧正常");
            }
        }
        catch { /* 记忆失败不影响挂机 */ }
    }

    /// <summary>清空全部熔断预算（熔断抛出前调用，GDI 降级后从零计数）。</summary>
    private void ResetBreakerCounters()
    {
        lock (_rebuildTimes) _rebuildTimes.Clear();
        _fastStallCount = 0;
        _zeroFrameRestarts = 0;
    }

    /// <summary>断帧归因：从未出过一帧 vs 最后一帧距今多久（重建日志可读性，矿机排障用）。</summary>
    private string DescribeFrameGap() =>
        _lastFreshFrameAt == DateTime.MinValue
            ? "捕获已建立但迟迟没有产出画面"
            : $"最后画面距今 {(DateTime.Now - _lastFreshFrameAt).TotalSeconds:F0}s";

    /// <summary>
    /// 熔断终停时的成因说明。先探窗口是否响应——「窗口还在」与「窗口还活着」是两件事：
    /// 游戏卡死（渲染线程挂起）时进程与句柄都还在，但捕获永远拿不到帧。
    /// 旧实现一律甩给「无显示输出的显卡/虚拟显示器/远程会话」，
    /// 2026-10-29 实机就是把一次游戏卡死误报成显卡问题（当时那台机器是正常独显直连）。
    /// </summary>
    private string DescribeZeroFrameCause()
        => BuildZeroFrameCause(Window?.Handle ?? nint.Zero, _provider.GetType().Name);

    /// <summary>纯函数版本（可单测）：按窗口句柄的响应状态给出归因。</summary>
    internal static string BuildZeroFrameCause(nint hwnd, string backendName)
    {
        string extra;
        try
        {
            if (hwnd == nint.Zero)
                extra = "（未绑定游戏窗口句柄）";
            else if (GameWindow.IsResponding(hwnd))
                extra = "（游戏窗口有响应：更可能是捕获环境问题——无显示输出的显卡、虚拟显示器、远程会话，或 DWM/驱动异常）";
            else
                extra = "★（游戏窗口无响应：游戏已卡死/未响应，请重启游戏；此时捕获任何后端都拿不到画面）";
        }
        catch
        {
            extra = "（窗口响应探测失败，无法进一步归因）";
        }

        return $"当前后端 {backendName}{extra}。";
    }

    /// <summary>整套停止并重建捕获（同窗口、按当前客户区尺寸）。两条熔断路径：
    /// ① 从未出帧（无帧快路径）：重建要么立刻出帧、要么永远不出，不等 10s 间隔、
    ///    第 1 次重建直接切 WARP，第 3 次仍无帧即熔断（全程约 8s，正常机器首帧 <1s 不受影响）；
    /// ② 出过帧又断（DWM 崩溃类，重建本身会冲击 DWM）：保持保守节奏——两次重建至少间隔 10s，
    ///    熔断条件（满足其一）：3 分钟内重建 ≥3 次；或连续 3 次"快速失败"——重建出的会话
    ///    寿命不足 8s 又断（2026-10-13 矿卡用户：重建后出 1-2 帧即死，等满 3 分钟毫无意义，
    ///    快速熔断让引擎尽早降级 GDI）。
    /// 熔断抛出 CaptureUnrecoverableException：捕获链路系统性异常（典型：WGC 会话反复
    /// 触发 DWM 崩溃黑屏），继续重建只会拖垮整个系统。</summary>
    private async Task RestartCaptureAsync(CancellationToken ct, string reason)
    {
        bool neverHadFrame = _lastFreshFrameAt == DateTime.MinValue;

        if (!neverHadFrame && (DateTime.Now - _lastCaptureRestart).TotalSeconds < 10)
        {
            await Task.Delay(1000, ct);
            return;
        }
        _lastCaptureRestart = DateTime.Now;

        if (neverHadFrame)
        {
            // 无帧快路径：会话建立后始终无帧（虚拟显示器/远程会话/无输出显卡机器上硬件 WGC
            // 的系统性失效形态，跨适配器帧表面拷贝不出图）。旧节奏（10s 间隔 ×3 次重建才切
            // WARP、再 ×3 次才熔断）让这类机器每次启动干等约 1 分钟才轮到可用的后端。
            _zeroFrameRestarts++;
            if (_zeroFrameRestarts >= 3)
            {
                ResetBreakerCounters();
                throw new CaptureUnrecoverableException(
                    "画面捕获会话多次建立但始终无帧，已停止重建。" + DescribeZeroFrameCause());
            }
            if (TryGetWgcWarpControl(_provider, out bool forceWarp, out var setWarp) && !forceWarp)
            {
                // 熔断前唯一的机会：强制切 WARP 软渲染设备重建——表面为系统内存，
                // CPU 拷贝必达（v1.x 在这类机器上的实际工作形态）。
                setWarp(true);
                _backendSavedThisRun = false; // 兼容模式验证通过后回写 WARP 记忆
                LogInternal("捕获会话建立后始终无帧：直接改用 WARP 软渲染设备重建捕获" +
                    "（虚拟显示器/远程环境兼容模式；再无帧将降级 GDI 捕获）", LogLevel.Warn);
            }
            await Task.Delay(300, ct); // 让旧会话完全释放，立即重建
        }
        else
        {
            // 先归因上一轮会话（寿命是否不足 8s），再为新会话重置首帧时间戳
            bool fastStall = _lastFreshFrameAt != DateTime.MinValue && (
                _firstFreshAfterRestartAt == DateTime.MinValue ||   // 上一轮重建后至今一帧未见
                (_lastFreshFrameAt - _firstFreshAfterRestartAt).TotalSeconds < 8);
            if (fastStall) _fastStallCount++;
            _firstFreshAfterRestartAt = DateTime.MinValue;

            lock (_rebuildTimes)
            {
                _rebuildTimes.RemoveAll(t => (DateTime.Now - t).TotalMinutes >= 3);
                _rebuildTimes.Add(DateTime.Now);
                if (_rebuildTimes.Count >= 3 || _fastStallCount >= 3)
                {
                    // 熔断前最后一次机会：硬件设备 WGC 在虚拟显示器/远程会话机器上跨适配器表面
                    // 失效（GPU 缩放 E_INVALIDARG、CPU 拷贝无产出），重建多少次都无帧；
                    // 强制切 WARP 软渲染设备重建（v1.x 在这些机器上的实际工作形态），仍无帧才熔断降级 GDI。
                    if (TryGetWgcWarpControl(_provider, out bool forceWarp, out var setWarp) && !forceWarp)
                    {
                        setWarp(true);
                        _backendSavedThisRun = false;
                        _rebuildTimes.Clear();
                        _fastStallCount = 0;
                        _firstFreshAfterRestartAt = DateTime.MinValue;
                        LogInternal("捕获反复无帧：自动改用 WARP 软渲染设备重建捕获" +
                            "（虚拟显示器/远程环境兼容模式；仍无帧将降级 GDI 捕获）", LogLevel.Warn);
                    }
                    else
                    {
                        _rebuildTimes.Clear();
                        _fastStallCount = 0;
                        throw new CaptureUnrecoverableException(
                            "画面捕获短时间内反复中断，已停止重建，避免持续崩溃拖垮系统（黑屏/卡死）。" +
                            "常见原因：DWM 或显卡驱动异常（事件查看器可查 dwm.exe 崩溃记录）、" +
                            "捕获绑定了无显示输出的显卡或虚拟显示环境。");
                    }
                }
            }
        }

        LogInternal($"画面捕获中断（{reason}），重建捕获会话…", LogLevel.Warn);

        ClearFrameEvidence();
        try { _provider.Stop(); } catch { } // 会话已失效时 Stop 可能抛异常，兜住走重建
        await Task.Delay(500, ct);

        var (w, h) = GameWindow.GetClientSize(Window!.Handle);
        if (w <= 0 || h <= 0) (w, h) = (1280, 720);
        try
        {
            await Task.Run(() => _provider.Start(Window.Handle, w, h), ct);
            LogInternal($"捕获会话已重建（{w}×{h}），等待画面恢复…", LogLevel.Info);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested)
        {
            throw;
        }
        catch (Exception ex)
        {
            LogInternal($"捕获重建失败：{ex.Message}；稍后自动重试", LogLevel.Warn);
        }
    }

    // Keep enrichment only for the exact OCR/frame pair that produced it.
    internal bool TryRefineOcr(FrameData frame, OcrResult original, OcrResult refined, long generation)
    {
        lock (_evidenceGate)
        {
            if (generation != _captureGeneration || !ReferenceEquals(_lastOcrFrame, frame) ||
                !ReferenceEquals(_lastOcr, original)) return false;
            _lastOcr = refined;
            return true;
        }
    }

    // ---------------- OCR ----------------

    /// <summary>
    /// 获取一帧新鲜画面并执行 OCR。若距上次 OCR 不足 ocrIntervalMs 且有缓存，则返回缓存结果。
    /// 不含画面分类——由 BotEngine 调用 ProbeEngine 完成。
    /// 返回值带分段耗时（取帧 / 指纹 / OCR），供引擎做性能埋点（P1-14）。
    /// </summary>
    public async Task<ObserveResult> ObserveAsync(CancellationToken ct, int ocrIntervalMs, bool afterInput = false)
    {
        long frameStarted = Environment.TickCount64;
        var (frame, generation) = await WaitForFrameWithGenerationAsync(ct);
        long frameWaitMs = Environment.TickCount64 - frameStarted;
        FrameData? cachedFrame;
        OcrResult cachedOcr;
        long cachedTick;
        lock (_evidenceGate)
        {
            if (generation != _captureGeneration)
                return new ObserveResult(frame, OcrResult.Empty, frameWaitMs, 0, 0,
                    OcrMatchesFrame: false, CaptureGeneration: generation);
            cachedFrame = _lastOcrFrame;
            cachedOcr = _lastOcr;
            cachedTick = _lastOcrTick;
        }

        long compareStarted = Environment.TickCount64;
        bool same = SameFrameEvidence(cachedFrame, frame);
        long compareMs = Environment.TickCount64 - compareStarted;
        bool due = IsOcrDue(Environment.TickCount64 - cachedTick, ocrIntervalMs,
            cachedFrame is not null, same, afterInput);
        bool recognize = due && !same;

        ObserveResult Complete(OcrResult ocr, SidecarObserveResult? sidecar, long ocrMs)
        {
            lock (_evidenceGate)
            {
                // Reset or provider switch invalidates any work in flight from the old source.
                if (generation != _captureGeneration)
                    return new ObserveResult(frame, OcrResult.Empty, frameWaitMs,
                        compareMs, ocrMs, OcrMatchesFrame: false, CaptureGeneration: generation);
                if (sidecar is { DetectDone: true })
                {
                    lock (_detsGate)
                    {
                        _roundDetsFrame = frame;
                        _roundDets = sidecar.Detections;
                    }
                }
                if (due)
                {
                    _lastOcrFrame = frame;
                    _lastOcr = ocr;
                    Interlocked.Exchange(ref _lastOcrTick, Environment.TickCount64);
                }
                // Matching the old sampled/masked hash alone never authorizes action.
                return new ObserveResult(frame, ocr, frameWaitMs, compareMs, ocrMs,
                    OcrMatchesFrame: same || recognize, Recognized: recognize, CaptureGeneration: generation);
            }
        }

        if (SidecarObserver is { } sidecar)
        {
            long sideStarted = Environment.TickCount64;
            SidecarObserveResult? result = null;
            try
            {
                result = await sidecar(frame, new SidecarObserveRequest(recognize, true, null), ct);
            }
            catch (OperationCanceledException)
            {
                throw;
            }
            catch (Exception ex)
            {
                LogInternal($"[sidecar] observe 失败：{ex.Message}", LogLevel.Warn);
            }
            if (result is not null)
            {
                _sidecarObserveFailures = 0;
                var words = recognize ? result.Ocr ?? await _ocr.RecognizeAsync(frame, ct) : cachedOcr;
                return Complete(words, result, recognize ? Environment.TickCount64 - sideStarted : 0);
            }
            if (++_sidecarObserveFailures >= 2)
            {
                SidecarObserver = null;
                LogInternal("[sidecar] observe 连续失败，已回退进程内观察链", LogLevel.Warn);
            }
        }

        if (!recognize)
            return Complete(cachedOcr, null, 0);

        await Task.Yield();
        long ocrStarted = Environment.TickCount64;
        var localOcr = await _ocr.RecognizeAsync(frame, ct);
        return Complete(localOcr, null, Environment.TickCount64 - ocrStarted);
    }

    // A vectorized byte comparison stops at the first difference and avoids running OCR on stable menus.
    internal static bool SameFrameEvidence(FrameData? cached, FrameData current) =>
        cached is not null && cached.Width == current.Width && cached.Height == current.Height &&
        (ReferenceEquals(cached, current) || cached.Bgra.AsSpan().SequenceEqual(current.Bgra));

    internal static bool IsOcrDue(long elapsedMs, int intervalMs, bool hasOcrFrame,
        bool samePixels, bool afterInput)
    {
        // One early refresh after input changed the frame, never more often than 220 ms.
        return !hasOcrFrame || elapsedMs >= intervalMs ||
            (afterInput && !samePixels && elapsedMs >= Math.Min(intervalMs, 220));
    }

    internal static ulong HashBgra(FrameData f) => HashBgra(f, null);

    /// <summary>
    /// 帧内容指纹（FNV-1a 64，按像素 32 位读取）；传入 <paramref name="ignoreRects"/> 时
    /// 动态跳过已识别出的顶部外置性能监控 OSD 区域，防止跳变的 FPS/温度像素打穿静帧去重。
    /// 未检测到外置浮窗时 <paramref name="ignoreRects"/> 为空，走零分支全帧扫描。
    /// </summary>
    internal static ulong HashBgra(FrameData f, IReadOnlyList<OcrMaskRect>? ignoreRects)
    {
        const ulong offset = 14695981039346656037;
        const ulong prime = 1099511628211;
        var bgra = f.Bgra;
        // 帧长必须能被 4 整除才是像素数组（防御：异常帧回落到长度指纹）
        if (bgra.Length < 8 || (bgra.Length & 3) != 0)
            return offset ^ (ulong)bgra.Length;

        var px = global::System.Runtime.InteropServices.MemoryMarshal.Cast<byte, uint>(bgra.AsSpan());
        int w = Math.Max(1, f.Width);
        int rows = Math.Min(Math.Max(1, f.Height), px.Length / w);
        ulong hash = offset ^ (ulong)bgra.Length;
        const int RowStep = 2;

        if (ignoreRects is null || ignoreRects.Count == 0)
        {
            for (int y = 0; y < rows; y += RowStep)
            {
                int rowBase = y * w;
                for (int x = 0; x < w; x++)
                {
                    hash ^= px[rowBase + x];
                    hash *= prime;
                }
            }
            return hash;
        }

        int maskCount = Math.Min(ignoreRects.Count, 16);
        Span<int> mx0 = stackalloc int[maskCount];
        Span<int> my0 = stackalloc int[maskCount];
        Span<int> mx1 = stackalloc int[maskCount];
        Span<int> my1 = stackalloc int[maskCount];
        for (int m = 0; m < maskCount; m++)
        {
            var r = ignoreRects[m];
            mx0[m] = (int)Math.Clamp(Math.Floor(r.X0 * w), 0, w);
            mx1[m] = (int)Math.Clamp(Math.Ceiling(r.X1 * w), 0, w);
            my0[m] = (int)Math.Clamp(Math.Floor(r.Y0 * rows), 0, rows);
            my1[m] = (int)Math.Clamp(Math.Ceiling(r.Y1 * rows), 0, rows);
        }

        for (int y = 0; y < rows; y += RowStep)
        {
            int rowBase = y * w;
            for (int x = 0; x < w; x++)
            {
                bool skip = false;
                for (int m = 0; m < maskCount; m++)
                {
                    if (y >= my0[m] && y < my1[m] && x >= mx0[m] && x < mx1[m])
                    {
                        skip = true;
                        break;
                    }
                }
                if (skip) continue;
                hash ^= px[rowBase + x];
                hash *= prime;
            }
        }
        return hash;
    }

    // ---------------- 捕获节流 ----------------

    /// <summary>
    /// 按场景状态调整捕获帧间隔（背压节流，降低全屏 DWM 负载）。
    /// 传 0 恢复全速（33ms 跳帧）。
    /// </summary>
    public void ApplyCaptureThrottle(int minFrameIntervalMs)
        => _provider.SetMinFrameInterval(minFrameIntervalMs <= 0 ? 33 : minFrameIntervalMs);

    private void LogInternal(string msg, LogLevel lv) => Log?.Invoke(msg, lv);

    public void Dispose()
    {
        _provider.FrameUpdated -= OnFrame;
        try { _provider.Dispose(); } catch { }
        try { _frameSignal.Dispose(); } catch { }
        GC.SuppressFinalize(this);
    }
}

/// <summary>游戏窗口已关闭/进程退出，外层引擎应直接停机而非指数退避重试。</summary>
public sealed class GameWindowClosedException(string message) : InvalidOperationException(message);


/// <summary>
/// 一次观察的产物 + 分段耗时（毫秒）：<see cref="FrameWaitMs"/> 等新鲜帧、
/// <see cref="HashMs"/> 静态帧比较、<see cref="OcrMs"/> OCR 推理（0 = 命中缓存未跑）。
/// 供引擎做性能埋点，不参与任何判定。
/// </summary>
public readonly record struct ObserveResult(
    FrameData Frame, OcrResult Ocr, long FrameWaitMs, long HashMs, long OcrMs,
    bool OcrMatchesFrame = true, bool Recognized = false, long CaptureGeneration = 0);

/// <summary>observe 请求：WantOcr 由 OCR 节流决定；WantDetect 表示希望顺带跑检测。</summary>
public readonly record struct SidecarObserveRequest(
    bool WantOcr, bool WantDetect, IReadOnlyList<OcrMaskRect>? Masks);

/// <summary>
/// observe 结果：<see cref="Hash"/> 只在请求指纹时有意义（OCR 未到期的轮次为 0，调用方不应使用）；
/// <see cref="DetectDone"/> = false 表示这一轮检测没走侧车（缓存无效，调用方仍应自行检测）。
/// </summary>
public sealed record SidecarObserveResult(
    ulong Hash,
    OcrResult? Ocr,
    IReadOnlyList<YoloDetection>? Detections,
    bool DetectDone);
