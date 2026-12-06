using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;

namespace EfootballBot.Core.Vision.Sidecar;

/// <summary>
/// 用 Rust sidecar 取代进程内捕获的 <see cref="ICaptureProvider"/> 实现。
/// 数据流：vision-svc（DXGI 复制 → 客户区裁剪 → 共享内存）→ 本类轮询帧环 → <see cref="FrameData"/>。
/// 与 <c>WindowCapture</c>/<c>DxgiDesktopCaptureVortice</c> 接口等价，可直接替换。
/// </summary>
public sealed class SidecarCaptureProvider : ICaptureProvider
{
    private readonly VisionSidecarConfig _cfg;
    private CancellationTokenSource? _cts;
    private Task? _loop;
    private FrameData? _latest;
    private volatile int _minIntervalMs;
    private long _lastPublishTick;
    private nint _hwnd;
    private DateTime _lastFrameAt = DateTime.MinValue;

    public SidecarCaptureProvider(VisionSidecarConfig cfg) => _cfg = cfg;

    public event EventHandler? FrameUpdated;
    /// <summary>sidecar 日志（Warn/Error 会转成运行日志）。</summary>
    public event Action<string, string>? SidecarLog;

    public VisionSidecarClient? Client { get; private set; }
    /// <summary>sidecar 实际使用的捕获后端（"wgc" / "dxgi"；首帧到达后才有值）。</summary>
    public string? Backend => _backend;
    public bool IsRunning => _loop is { IsCompleted: false };
    public nint Hwnd => _hwnd;
    public DateTime LastFrameAt => _lastFrameAt;
    public bool HasFrame => _latest is not null;

    /// <summary>sidecar 是否可用（exe 存在）。GUI 可据此灰掉开关。</summary>
    public static bool IsAvailable(VisionSidecarConfig? cfg) =>
        VisionSidecarLocator.Locate(cfg?.ExePath) is not null;

    /// <summary>
    /// 当「后台停靠」开启时，强制侧车捕获使用 wgc 窗口捕获，避免 dxgi 整屏复制在窗口移出屏幕后连续黑帧。
    /// 返回有效配置副本（不改写用户原配置对象）。
    /// </summary>
    public static VisionSidecarConfig ResolveEffectiveConfig(VisionSidecarConfig cfg, bool backgroundParkingEnabled)
    {
        if (!backgroundParkingEnabled || string.Equals(cfg.Backend, "wgc", StringComparison.OrdinalIgnoreCase))
            return cfg;
        return new VisionSidecarConfig
        {
            Enabled = cfg.Enabled,
            ExePath = cfg.ExePath,
            ModelsDir = cfg.ModelsDir,
            Backend = "wgc",
            Fps = cfg.Fps,
            UseForCapture = cfg.UseForCapture,
            UseForYolo = cfg.UseForYolo,
            Verbose = cfg.Verbose,
            Ep = cfg.Ep,
        };
    }

    private int _sessionGen;

    public void Start(nint hwnd, int clientW, int clientH)
    {
        if (IsRunning) return;
        _hwnd = hwnd;
        _cts?.Dispose();
        _cts = new CancellationTokenSource();
        var ct = _cts.Token;
        int sessionId = Interlocked.Increment(ref _sessionGen);
        _loop = Task.Run(() => RunAsync(hwnd, clientW, clientH, sessionId, ct), ct);
    }

    private const int MaxConsecutiveFailures = 3;
    private const long HealthyResetMs = 30_000;

    private async Task RunAsync(nint hwnd, int w, int h, int sessionId, CancellationToken ct)
    {
        int failStreak = 0;

        while (!ct.IsCancellationRequested)
        {
            VisionSidecarClient? client = null;
            long sessionStartTick = Environment.TickCount64;
            bool gotFrameInSession = false;
            bool sessionFailed = false;

            try
            {
                client = await VisionSidecarClient.StartAsync(_cfg, hwnd, w, h, ct).ConfigureAwait(false);
                Client = client;
                VisionSidecarRuntime.RegisterCapture(this);
                client.Notification += OnNotification;

                var start = await client.SendAsync(
                    new VisionMsg
                    {
                        Cmd = "start",
                        Hwnd = hwnd,
                        Fps = (uint)Math.Clamp(_cfg.Fps, 1, 120),
                        Backend = _cfg.Backend,
                    },
                    5000, ct).ConfigureAwait(false);
                if (start.Ev == "error")
                {
                    SidecarLog?.Invoke("Error", $"sidecar start 失败：{start.Text}");
                    sessionFailed = true;
                }
                else
                {
                    SidecarLog?.Invoke("Debug", $"sidecar 已接管捕获（PID {client.Pid} v{client.Version}，帧环 {client.Ring.Name}）");

                    while (!ct.IsCancellationRequested && !client.IsDisconnected)
                    {
                        int minMs = _minIntervalMs;
                        if (minMs > 0)
                        {
                            long elapsed = Environment.TickCount64 - _lastPublishTick;
                            if (elapsed < minMs)
                            {
                                // 睡满剩余节流间隔（Task.Delay 可被 ct 取消）：旧实现封顶 50ms，
                                // 300ms 节流下每秒醒 20 次做无意义轮询。
                                await Task.Delay(Math.Max(8, minMs - (int)elapsed), ct).ConfigureAwait(false);
                                continue;
                            }
                        }
                        bool got = client.Ring.TryReadLatest(out var frame);
                        if (got)
                        {
                            gotFrameInSession = true;
                            Publish(frame);
                        }
                        int waitMs = minMs > 0 && got
                            ? Math.Max(8, minMs - (int)(Environment.TickCount64 - _lastPublishTick))
                            : 16;
                        await Task.Delay(waitMs, ct).ConfigureAwait(false);
                    }

                    if (!ct.IsCancellationRequested && client.IsDisconnected)
                    {
                        sessionFailed = true;
                    }
                }
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested)
            {
                break;
            }
            catch (Exception ex)
            {
                sessionFailed = true;
                SidecarLog?.Invoke("Error", $"sidecar 捕获失败：{ex.Message}");
            }
            finally
            {
                if (Volatile.Read(ref _sessionGen) == sessionId)
                    VisionSidecarRuntime.UnregisterCapture(this);
                if (client is not null)
                {
                    client.Notification -= OnNotification;
                    try { await client.SendAsync(VisionMsg.CmdOf("stop"), 1000).ConfigureAwait(false); } catch { }
                    await client.DisposeAsync().ConfigureAwait(false);
                }
                if (Volatile.Read(ref _sessionGen) == sessionId)
                    Client = null;
            }

            if (ct.IsCancellationRequested || !sessionFailed)
                break;

            if (gotFrameInSession && Environment.TickCount64 - sessionStartTick >= HealthyResetMs)
                failStreak = 0;

            failStreak++;
            if (failStreak >= MaxConsecutiveFailures)
            {
                SidecarLog?.Invoke("Error", $"sidecar 连续 {failStreak} 次异常中断，停止重建并交由主引擎回退进程内捕获");
                break;
            }

            int backoffMs = 1000 * (1 << (failStreak - 1));
            SidecarLog?.Invoke("Warn", $"sidecar 异常断开（第 {failStreak}/{MaxConsecutiveFailures} 次），{backoffMs}ms 后自动重建");
            try
            {
                await Task.Delay(backoffMs, ct).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                break;
            }
        }
    }

    private void OnNotification(VisionMsg msg)
    {
        switch (msg.Ev)
        {
            case "log":
                SidecarLog?.Invoke(msg.Level ?? "Info", msg.Text ?? "");
                break;
            case "error":
                SidecarLog?.Invoke("Error", msg.Text ?? "sidecar 报错");
                break;
            case "frame":
                // 帧通知只用于统计；实际像素从帧环读（事件里不带图像）。
                // backend 只在第一次出现时记一笔，方便确认 auto 是否切到了 WGC。
                if (!_backendLogged && msg.Backend is { Length: > 0 } b)
                {
                    _backendLogged = true;
                    _backend = b;
                    SidecarLog?.Invoke("Info", $"sidecar 捕获后端 = {b}");
                }
                break;
        }
    }

    private bool _blackWarned;
    /// <summary>连续全黑的起始时刻（TickCount64；0 = 当前帧不是黑帧）。</summary>
    private long _blackSinceTick;
    private bool _backendLogged;
    /// <summary>sidecar 实际使用的捕获后端（auto 模式可能已从 DXGI 切到 WGC）。</summary>
    private string? _backend;

    private void Publish(FrameData frame)
    {
        // Desktop Duplication 在虚拟显示器/远程会话机器上会稳定返回全黑帧（本仓库
        // BackgroundParker/虚拟显示器那几份 spec 里早有记录）。这里只提醒一次，
        // 上层 BotEngine 的黑帧校验会据此暂停决策等画面恢复。
        // 注意：后端已经是 WGC 时不存在"回退 WGC"这回事（旧文案就错在这里——日志里
        // 7 次全是「后端 = wgc」之后的同一条「将回退 WGC」，看日志的人会以为切换没生效）。
        //
        // 单帧黑不算故障：比赛回放/切场景会闪一帧纯黑，而这里是每帧都过的推送口，
        // 一帧就提示等于把正常过场报成捕获坏了。改成"黑帧持续 ≥1.5 秒"才提示一次。
        if (!_blackWarned)
        {
            if (IsMostlyBlack(frame))
            {
                long blackNow = Environment.TickCount64;
                if (_blackSinceTick == 0) _blackSinceTick = blackNow;
                else if (blackNow - _blackSinceTick >= 1500)
                {
                    _blackWarned = true;
                    bool alreadyWgc = string.Equals(_backend, "wgc", StringComparison.OrdinalIgnoreCase);
                    SidecarLog?.Invoke("Warn", alreadyWgc
                        ? "sidecar 捕获到的画面持续全黑（已持续 1.5 秒以上；当前已是 WGC 窗口捕获，无需切换）。请检查游戏窗口是否被遮挡、最小化，或游戏是否还在输出画面"
                        : "sidecar 捕获到的画面持续全黑（已持续 1.5 秒以上；桌面复制在黑屏/虚拟显示器/远程会话下会这样），建议改用 WGC 窗口捕获");
                }
            }
            else
            {
                _blackSinceTick = 0;
            }
        }

        _latest = frame;
        var now = Environment.TickCount64;
        var min = _minIntervalMs;
        if (min > 0 && now - _lastPublishTick < min) return;
        _lastPublishTick = now;
        _lastFrameAt = DateTime.Now;
        FrameUpdated?.Invoke(this, EventArgs.Empty);
    }

    private static bool IsMostlyBlack(FrameData frame)
    {
        // 采样 1/64 像素的亮度，和 BotEngine 的黑帧阈值同口径（<8 视为黑）
        var bgra = frame.Bgra;
        var step = 4 * 64;
        long sum = 0;
        var n = 0;
        for (var i = 0; i + 3 < bgra.Length; i += step)
        {
            sum += bgra[i] + bgra[i + 1] + bgra[i + 2];
            n++;
        }
        return n == 0 || sum / (n * 3) < 8;
    }

    public FrameData? TryGetLatest() => _latest;

    /// <summary>这一帧是否就是本侧车刚产出的那一帧（供 OCR 决定要不要走上传拷贝）。</summary>
    public bool IsCurrentFrame(FrameData frame)
    {
        var latest = _latest;
        return latest is not null
            && frame.TimestampMs == latest.TimestampMs
            && frame.Width == latest.Width
            && frame.Height == latest.Height;
    }

    public void SetMinFrameInterval(int ms) => _minIntervalMs = Math.Max(0, ms);

    public void Stop()
    {
        Interlocked.Increment(ref _sessionGen);
        var cts = _cts;
        var loop = _loop;
        _cts = null;
        _loop = null;
        try { cts?.Cancel(); } catch { }
        // 取消是协作式的：循环会在 finally 里发 stop 并释放 client。这里最多等 1s
        // （原实现等 3s，异常回退时会卡住调用线程）；没退出就把 CTS 的释放挂到续体，
        // 避免提前 Dispose 让循环里的 Task.Delay 抛 ObjectDisposedException。
        if (loop is not null)
        {
            try { loop.Wait(1000); } catch { }
        }
        if (cts is not null)
        {
            if (loop is null || loop.IsCompleted) cts.Dispose();
            else _ = loop.ContinueWith(_ => cts.Dispose(), TaskScheduler.Default);
        }
        _latest = null;
        _backend = null;
        _blackWarned = false;
        _backendLogged = false;
    }

    public void Dispose() => Stop();
}
