using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Text;
using System.Text.Json;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.System;

namespace EfootballBot.Core.Vision.Sidecar;

/// <summary>一次 RPC 的分阶段耗时（毫秒）：RoundTrip 含 IPC，其余由 sidecar 内部计时。</summary>
public sealed record StageTiming(double RoundTrip, double Prep, double Infer, double Post)
{
    public override string ToString() =>
        $"往返 {RoundTrip:F0}ms（预处理 {Prep:F1} / 推理 {Infer:F1} / 后处理 {Post:F1}）";
}

/// <summary>
/// observe 合并结果：一次往返拿到帧指纹 +（可选）OCR 词块与 YOLO 框。
/// <see cref="Words"/>/<see cref="Boxes"/> 为 null 表示本次没请求该项；空集合表示跑过但没有结果。
/// </summary>
public sealed record SidecarObservation(
    ulong Hash,
    IReadOnlyList<OcrWord>? Words,
    IReadOnlyList<(int C, float S, float X, float Y, float W, float H)>? Boxes,
    StageTiming Stages);

/// <summary>
/// Rust <c>vision-svc</c> 的托管客户端：拉起进程、建管道 server、握手 init、收发 JSON Lines、读共享内存帧。
/// 方向约定沿用现有 Worker：**GUI/Worker 建 server，sidecar 作为 client 连进来**（与
/// <c>Ipc.WorkerHost</c> 完全同构），因此 sidecar 也能在调试时用 <c>--selftest</c> 单独跑。
/// </summary>
public sealed class VisionSidecarClient : IAsyncDisposable
{
    public const uint ExpectedProtocolVersion = 1;

    // 观察类命令的超时：侧车单线程按序处理，正常 OCR 200ms 量级、检测 30ms 量级。
    // 60s 会让一次卡死拖住整轮挂机，这里只给足以覆盖模型冷启动/系统卡顿的余量，
    // 超时后由调用方回退进程内链路（init/模型加载仍保留更长超时）。
    private const int ObserveTimeoutMs = 15_000;
    private const int OcrTimeoutMs = 15_000;
    private const int DetectTimeoutMs = 10_000;

    private readonly Process _proc;
    private readonly NamedPipeServerStream _pipe;
    private readonly StreamReader _reader;
    private readonly StreamWriter _writer;
    private readonly CancellationTokenSource _cts = new();
    private readonly SemaphoreSlim _writeLock = new(1, 1);
    private readonly ConcurrentDictionary<uint, TaskCompletionSource<VisionMsg>> _pending = new();
    private readonly StringBuilder _stderr;
    private readonly Task _readLoop;
    private int _nextId;
    private int _disposed;
    private volatile string? _closedReason;

    public bool IsDisconnected => _closedReason is not null;

    public string PipeName { get; }
    /// <summary>帧环（init ack 之后必定非空）。</summary>
    public SharedFrameRing Ring { get; private set; } = null!;
    public string? Version { get; private set; }
    public int Pid => _proc.Id;
    /// <summary>非请求/响应类事件（frame / log / error）。</summary>
    public event Action<VisionMsg>? Notification;
    /// <summary>调试用：收到的每一行原始 JSON（含 ready/ack），排障时挂它。</summary>
    public static event Action<string>? RawTrace;
    private UploadFrameRing? _up;
    private readonly object _upGate = new();
    private readonly SemaphoreSlim _uploadRpcGate = new(1, 1);

    /// <summary>最近一次 detect 的 sidecar 诊断文本（dims/max_score）。</summary>
    public string? LastDetectInfo { get; private set; }

    /// <summary>最近一次 ocr 的文字摘要（det/rec 分段毫秒），供日志/探针展示。</summary>
    public string? LastOcrInfo { get; private set; }
    /// <summary>最近一次 ocr 的分阶段耗时（往返 / 预处理 / 推理 / 后处理，毫秒）。</summary>
    public StageTiming? LastOcrStages { get; private set; }
    /// <summary>最近一次 detect 的分阶段耗时。</summary>
    public StageTiming? LastDetectStages { get; private set; }
    /// <summary>最近一次 observe 失败原因（成功/未调用时为 null）。</summary>
    public string? LastObserveError { get; private set; }

    public string StderrSnapshot { get { lock (_stderr) { return _stderr.ToString(); } } }

    /// <summary>
    /// 只在管道**已连接**之后构造：StreamWriter 的 AutoFlush 会在构造时立即写一次，
    /// 未连接的 NamedPipeServerStream 上这样做会抛 "Pipe hasn't been connected yet"。
    /// </summary>
    private VisionSidecarClient(Process proc, string pipeName, NamedPipeServerStream pipe, StringBuilder stderr)
    {
        _proc = proc;
        PipeName = pipeName;
        _pipe = pipe;
        _stderr = stderr;
        _reader = new StreamReader(pipe, new UTF8Encoding(false), false, 16 * 1024, leaveOpen: true);
        _writer = new StreamWriter(pipe, new UTF8Encoding(false), 16 * 1024, leaveOpen: true) { AutoFlush = true };
        _readLoop = Task.Run(ReadLoopAsync);
    }

    /// <summary>启动 sidecar 并完成 init（帧环就绪）。失败会杀掉子进程并抛出原因。</summary>
    public static async Task<VisionSidecarClient> StartAsync(
        VisionSidecarConfig cfg, nint hwnd, int width, int height, CancellationToken ct = default)
    {
        // 官方包自带内嵌侧车：优先解析配置路径，其次是内嵌副本（按哈希保证与本版一致）
        var exe = SidecarInstaller.Resolve(cfg.ExePath);
        if (exe is null)
        {
            throw new FileNotFoundException(
                SidecarInstaller.LastError is { } err
                    ? $"侧车释放失败：{err}"
                    : "找不到 vision-svc.exe（官方完整包会自动释放；本地构建请先 cargo build --release，或在配置 VisionSidecar.ExePath 指定路径）");
        }

        var pipeName = $"EfootballBot-Vision-{Guid.NewGuid():N}";
        var pipe = new NamedPipeServerStream(
            pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte,
            PipeOptions.Asynchronous, 64 * 1024, 64 * 1024);

        var psi = new ProcessStartInfo(exe)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardError = true,
            RedirectStandardOutput = true,
        };
        psi.ArgumentList.Add("--pipe");
        psi.ArgumentList.Add(pipeName);
        psi.ArgumentList.Add("--parent");
        psi.ArgumentList.Add(Environment.ProcessId.ToString());
        // 单文件发布时 ORT 原生库在运行时解压目录（AppContext.BaseDirectory），侧车在自己目录
        // 找不到 onnxruntime.dll；显式通过环境变量指过去，省得随包再放一份 16MB 的 DLL。
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("ORT_DYLIB_PATH")))
        {
            var ort = Path.Combine(AppContext.BaseDirectory, "onnxruntime.dll");
            if (File.Exists(ort)) psi.Environment["ORT_DYLIB_PATH"] = ort;
        }
        // auto/dml 都传 dml：sidecar 内 DML 初始化失败会自行回落 CPU（见 infer::commit_session）
        var ep = string.IsNullOrWhiteSpace(cfg.Ep) ? "cpu" : cfg.Ep.Trim().ToLowerInvariant();
        psi.ArgumentList.Add("--ep");
        psi.ArgumentList.Add(ep == "cpu" ? "cpu" : "dml");
        if (cfg.Verbose) psi.ArgumentList.Add("--console");

        var proc = new Process { StartInfo = psi, EnableRaisingEvents = true };
        var stderr = new StringBuilder();
        proc.ErrorDataReceived += (_, e) =>
        {
            if (e.Data is null) return;
            lock (stderr)
            {
                stderr.AppendLine(e.Data);
                if (stderr.Length > 8000) stderr.Remove(0, stderr.Length - 8000);
            }
        };
        proc.OutputDataReceived += (_, _) => { };

        try
        {
            proc.Start();
            proc.BeginErrorReadLine();
            proc.BeginOutputReadLine();
        }
        catch (Exception ex)
        {
            try { pipe.Dispose(); } catch { }
            try { proc.Dispose(); } catch { }
            throw new InvalidOperationException($"启动 vision-svc 失败：{ex.Message}", ex);
        }

        using var connectCts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        connectCts.CancelAfter(TimeSpan.FromSeconds(20));
        try
        {
            await pipe.WaitForConnectionAsync(connectCts.Token).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            TryKill(proc);
            try { pipe.Dispose(); } catch { }
            try { proc.Dispose(); } catch { }
            string snapshot;
            lock (stderr) { snapshot = stderr.ToString(); }
            throw new TimeoutException($"vision-svc 在 20 秒内没有连上管道 {pipeName}（stderr: {snapshot}）");
        }
        catch
        {
            TryKill(proc);
            try { pipe.Dispose(); } catch { }
            try { proc.Dispose(); } catch { }
            throw;
        }

        var client = new VisionSidecarClient(proc, pipeName, pipe, stderr);
        try
        {
            var shmName = $"Local\\EfootballVision-v1-{pipeName}";
            var init = new VisionMsg
            {
                Cmd = "init",
                Shm = shmName,
                Slots = 2,
                W = (uint)Math.Max(2, width),
                H = (uint)Math.Max(2, height),
                Hwnd = hwnd,
                Backend = cfg.Backend,
                Proto = ExpectedProtocolVersion,
                Models = SidecarModelLocator.Locate(cfg.ModelsDir),
                Up = client.EnsureUploadRing(),
            };

            var ack = await client.SendAsync(init, 15000, ct).ConfigureAwait(false);
            if (ack.Ev == "error")
                throw new InvalidOperationException($"vision-svc init 失败：{ack.Text}（stderr: {client.StderrSnapshot}）");
            if (ack.Proto != ExpectedProtocolVersion)
                throw new InvalidOperationException(
                    $"vision-svc 协议版本不兼容：期望 v{ExpectedProtocolVersion}，实际 {(ack.Proto?.ToString() ?? "旧版/未知")}，请重新构建 vision-svc.exe");

            try
            {
                client.Ring = SharedFrameRing.Open(ack.Shm ?? shmName, 3000);
            }
            catch (Exception ex)
            {
                throw new InvalidOperationException($"帧环打开失败：{ex.Message}", ex);
            }

            client.Version = ack.Version;
            return client;
        }
        catch
        {
            await client.DisposeAsync().ConfigureAwait(false);
            throw;
        }
    }

    /// <summary>上传帧环名（init 时告知 sidecar；首次调用时创建）。</summary>
    public string EnsureUploadRing()
    {
        lock (_upGate)
        {
            _up ??= new UploadFrameRing($"Local\\EfootballVision-up-{PipeName}", 3840, 2160);
            return _up.Name;
        }
    }

    /// <summary>
    /// 对任意一帧跑 sidecar OCR（帧走上传共享内存，不经管道）。
    /// 返回的 <see cref="OcrResult"/> 坐标与传入帧的宽高一致（归一化）。
    /// </summary>
    /// <param name="fromCapture">true = 这一帧就是本侧车刚捕获的帧，直接用，不写上传共享内存。</param>
    public async Task<OcrResult> RecognizeAsync(FrameData frame, bool fromCapture = false, CancellationToken ct = default)
    {
        var sw = Stopwatch.StartNew();
        VisionMsg reply;
        if (fromCapture)
        {
            reply = await SendAsync(new VisionMsg { Cmd = "ocr", Src = "capture" }, OcrTimeoutMs, ct).ConfigureAwait(false);
        }
        else
        {
            await _uploadRpcGate.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                long seq;
                lock (_upGate)
                {
                    ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
                    _up ??= new UploadFrameRing($"Local\\EfootballVision-up-{PipeName}", 3840, 2160);
                    seq = _up.Publish(frame);
                }
                reply = await SendAsync(new VisionMsg { Cmd = "ocr", UpSeq = (ulong)seq }, OcrTimeoutMs, ct).ConfigureAwait(false);
            }
            finally
            {
                _uploadRpcGate.Release();
            }
        }
        if (reply.Ev == "error")
            throw new InvalidOperationException($"sidecar OCR 失败：{reply.Text}");
        LastOcrInfo = reply.Text;
        LastOcrStages = new StageTiming(sw.Elapsed.TotalMilliseconds,
            reply.PrepMs ?? 0, reply.InferMs ?? 0, reply.PostMs ?? 0);
        var words = (reply.Words ?? new List<SidecarWord>())
            .Select(w => new OcrWord(w.T, w.X, w.Y, w.W, w.H, w.S))
            .ToList();
        return new OcrResult(words, frame.Width, frame.Height);
    }

    /// <summary>
    /// 对任意一帧跑 sidecar YOLO 检测（帧同样走上传共享内存）。
    /// </summary>
    public async Task<IReadOnlyList<(int C, float S, float X, float Y, float W, float H)>> DetectAsync(
        FrameData frame, bool fromCapture = false, CancellationToken ct = default)
    {
        var sw = Stopwatch.StartNew();
        VisionMsg reply;
        if (fromCapture)
        {
            reply = await SendAsync(new VisionMsg { Cmd = "detect", Src = "capture" }, DetectTimeoutMs, ct).ConfigureAwait(false);
        }
        else
        {
            await _uploadRpcGate.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                long seq;
                lock (_upGate)
                {
                    ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
                    _up ??= new UploadFrameRing($"Local\\EfootballVision-up-{PipeName}", 3840, 2160);
                    seq = _up.Publish(frame);
                }
                reply = await SendAsync(new VisionMsg { Cmd = "detect", UpSeq = (ulong)seq }, DetectTimeoutMs, ct).ConfigureAwait(false);
            }
            finally
            {
                _uploadRpcGate.Release();
            }
        }
        if (reply.Ev == "error")
            throw new InvalidOperationException($"sidecar detect 失败：{reply.Text}");
        LastDetectInfo = reply.Text;
        LastDetectStages = new StageTiming(sw.Elapsed.TotalMilliseconds,
            reply.PrepMs ?? 0, reply.InferMs ?? 0, reply.PostMs ?? 0);
        return (reply.Boxes ?? new List<SidecarBox>())
            .Select(b => (b.C, b.S, b.X, b.Y, b.W, b.H))
            .ToList();
    }

    /// <summary>
    /// 合并观察：一次往返返回帧指纹 +（可选）OCR 与 YOLO。
    /// 帧来源与原 ocr/detect 一致（<paramref name="fromCapture"/> = 直接用侧车刚捕获的帧）。
    /// <paramref name="wantHash"/> 为 false 时侧车不扫指纹（OCR 未到期时省一次全帧扫描）。
    /// 失败返回 null（调用方回退旧链路），不在这里抛异常。
    /// </summary>
    public async Task<SidecarObservation?> ObserveAsync(
        FrameData frame, bool fromCapture, bool wantOcr, bool wantDetect,
        IReadOnlyList<OcrMaskRect>? masks, bool wantHash = true, CancellationToken ct = default)
    {
        var sw = Stopwatch.StartNew();
        var maskArr = masks is { Count: > 0 }
            ? masks.Take(16)
                   .Select(r => new[] { (float)r.X0, (float)r.Y0, (float)r.X1, (float)r.Y1 })
                   .ToArray()
            : null;
        VisionMsg reply;
        if (fromCapture)
        {
            reply = await SendAsync(new VisionMsg
            {
                Cmd = "observe_frame",
                Src = "capture",
                Ocr = wantOcr,
                Detect = wantDetect,
                Mask = maskArr,
                WantHash = wantHash,
            }, ObserveTimeoutMs, ct).ConfigureAwait(false);
        }
        else
        {
            await _uploadRpcGate.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                long seq;
                lock (_upGate)
                {
                    ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
                    _up ??= new UploadFrameRing($"Local\\EfootballVision-up-{PipeName}", 3840, 2160);
                    seq = _up.Publish(frame);
                }
                reply = await SendAsync(new VisionMsg
                {
                    Cmd = "observe_frame",
                    UpSeq = (ulong)seq,
                    Ocr = wantOcr,
                    Detect = wantDetect,
                    Mask = maskArr,
                    WantHash = wantHash,
                }, ObserveTimeoutMs, ct).ConfigureAwait(false);
            }
            finally
            {
                _uploadRpcGate.Release();
            }
        }
        if (reply.Ev == "error")
        {
            LastObserveError = reply.Text ?? "observe 失败";
            return null;
        }
        if (reply.Hash is null && wantHash)
        {
            LastObserveError = "observe 无指纹返回";
            return null;
        }
        LastObserveError = null;
        var words = reply.Words?
            .Select(w => new OcrWord(w.T, w.X, w.Y, w.W, w.H, w.S))
            .ToList();
        var boxes = reply.Boxes?
            .Select(b => (b.C, b.S, b.X, b.Y, b.W, b.H))
            .ToList();
        return new SidecarObservation(
            reply.Hash ?? 0,
            words,
            boxes,
            new StageTiming(sw.Elapsed.TotalMilliseconds,
                reply.PrepMs ?? 0, reply.InferMs ?? 0, reply.PostMs ?? 0));
    }

    /// <summary>发一条命令并等待同 id 的响应（ack / frame / error 都算响应）。</summary>
    public async Task<VisionMsg> SendAsync(VisionMsg cmd, int timeoutMs = 5000, CancellationToken ct = default)
    {
        var id = (uint)Interlocked.Increment(ref _nextId);
        cmd.Id = id;
        var json = JsonSerializer.Serialize(cmd, VisionMsg.Json);
        var tcs = new TaskCompletionSource<VisionMsg>(TaskCreationOptions.RunContinuationsAsynchronously);
        _pending[id] = tcs;
        if (_closedReason is { } closed)
        {
            _pending.TryRemove(id, out _);
            return new VisionMsg { Ev = "error", Id = id, Text = closed };
        }
        using var sendCts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        sendCts.CancelAfter(TimeSpan.FromMilliseconds(Math.Max(1, timeoutMs)));
        var sendCt = sendCts.Token;
        try
        {
            await _writeLock.WaitAsync(sendCt).ConfigureAwait(false);
            try
            {
                await _writer.WriteLineAsync(json.AsMemory()).ConfigureAwait(false);
            }
            finally
            {
                _writeLock.Release();
            }
            return await tcs.Task.WaitAsync(sendCt).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (sendCts.IsCancellationRequested && !ct.IsCancellationRequested)
        {
            return new VisionMsg { Ev = "error", Id = id, Text = $"等到 {timeoutMs}ms 无响应" };
        }
        catch (TimeoutException)
        {
            return new VisionMsg { Ev = "error", Id = id, Text = $"等到 {timeoutMs}ms 无响应" };
        }
        finally
        {
            _pending.TryRemove(id, out _);
        }
    }

    private async Task ReadLoopAsync()
    {
        string? disconnectReason = null;
        try
        {
            while (!_cts.IsCancellationRequested)
            {
                var line = await _reader.ReadLineAsync(_cts.Token).ConfigureAwait(false);
                try { RawTrace?.Invoke(line is null ? "<EOF>" : line); } catch { }
                if (line is null)
                {
                    disconnectReason = "管道已关闭 (EOF)";
                    break;
                }
                if (line.Length == 0) continue;

                VisionMsg? msg;
                try { msg = JsonSerializer.Deserialize<VisionMsg>(line, VisionMsg.Json); }
                catch (JsonException ex)
                {
                    try { RawTrace?.Invoke("<parse-error> " + ex.Message); } catch { }
                    continue;
                }
                if (msg is null) continue;

                if (msg.Id is { } id)
                {
                    var matched = _pending.TryRemove(id, out var tcs);
                    try { RawTrace?.Invoke($"<id {id} pending={matched}>"); } catch { }
                    if (matched)
                    {
                        tcs!.TrySetResult(msg);
                        continue;
                    }
                }

                if (msg.Ev == "ready" && msg.Version is not null) Version = msg.Version;
                try { Notification?.Invoke(msg); } catch { /* 订阅方异常不影响管道 */ }
            }
        }
        catch (OperationCanceledException)
        {
            disconnectReason = "客户端已关闭";
        }
        catch (Exception ex)
        {
            disconnectReason = $"管道断开: {ex.Message}";
        }
        finally
        {
            var reason = disconnectReason ?? "管道已断开";
            _closedReason = reason;
            foreach (var kv in _pending)
            {
                if (_pending.TryRemove(kv.Key, out var tcs))
                    tcs.TrySetResult(new VisionMsg
                    {
                        Ev = "error",
                        Id = kv.Key,
                        Text = reason,
                    });
            }
        }
    }

    private static void TryKill(Process p)
    {
        try { if (!p.HasExited) p.Kill(entireProcessTree: true); } catch { }
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        try
        {
            if (_pipe.IsConnected && _closedReason is null)
                await SendAsync(VisionMsg.CmdOf("shutdown"), 800).ConfigureAwait(false);
        }
        catch { }
        _closedReason ??= "客户端已关闭";

        _cts.Cancel();
        try { await _readLoop.ConfigureAwait(false); } catch { }
        try { _writer.Dispose(); } catch { }
        try { _reader.Dispose(); } catch { }
        try { _pipe.Dispose(); } catch { }
        try { _cts.Dispose(); } catch { }
        try { _writeLock.Dispose(); } catch { }
        try { _uploadRpcGate.Dispose(); } catch { }
        TryKill(_proc);
        try { _proc.Dispose(); } catch { }
        Ring?.Dispose();
        lock (_upGate) { _up?.Dispose(); _up = null; }
    }
}

/// <summary>models 目录定位：配置路径 → 程序目录 → 仓库源码目录（开发期）。</summary>
public static class SidecarModelLocator
{
    public static string? Locate(string? configured)
    {
        if (!string.IsNullOrWhiteSpace(configured) && Directory.Exists(configured)) return configured;

        var candidates = new List<string>
        {
            Path.Combine(AppPaths.ExeDir, "models"),
            Path.Combine(AppContext.BaseDirectory, "models"),
            // 瘦身包（ExternalModels）按需下载的模型落在 data\models，侧车也要能找到
            Path.Combine(AppPaths.DataDir, "models"),
        };
        var dir = new DirectoryInfo(AppPaths.ExeDir);
        for (var i = 0; i < 8 && dir is not null; i++, dir = dir.Parent)
        {
            if (dir is null) break;
            candidates.Add(Path.Combine(dir.FullName, "src", "EfootballBot", "models"));
        }
        return candidates.FirstOrDefault(d => Directory.Exists(Path.Combine(d, "v6")));
    }
}

/// <summary>vision-svc.exe 定位：配置路径 → 程序目录 → 开发期 cargo 产物。</summary>
public static class VisionSidecarLocator
{
    public static string? Locate(string? configured)
    {
        if (!string.IsNullOrWhiteSpace(configured) && File.Exists(configured)) return configured;

        var exeDir = AppPaths.ExeDir;
        var candidates = new List<string>
        {
            Path.Combine(exeDir, "vision-svc.exe"),
            Path.Combine(exeDir, "vision", "vision-svc.exe"),
            Path.Combine(AppContext.BaseDirectory, "vision-svc.exe"),
            // 官方包内嵌侧车释放位置（SidecarInstaller）：自动更新只换 exe 的用户也能用
            Path.Combine(AppPaths.DataDir, "vision", "vision-svc.exe"),
        };

        var dir = new DirectoryInfo(exeDir);
        for (var i = 0; i < 8 && dir is not null; i++, dir = dir.Parent)
        {
            if (dir is null) break;
            candidates.Add(Path.Combine(dir.FullName, "rust", "bin", "vision-svc.exe"));
            candidates.Add(Path.Combine(dir.FullName, "rust", "target", "release", "vision-svc.exe"));
            candidates.Add(Path.Combine(dir.FullName, "rust", "target", "debug", "vision-svc.exe"));
        }

        return candidates.FirstOrDefault(File.Exists);
    }
}
