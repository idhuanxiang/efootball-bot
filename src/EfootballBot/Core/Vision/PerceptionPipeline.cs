using EfootballBot.Core.Bot;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Inference;

namespace EfootballBot.Core.Vision;

/// <summary>一帧的完整感知结果：画面 + OCR + YOLO 检测。</summary>
public sealed record Perception(
    FrameData Frame,
    OcrResult Ocr,
    IReadOnlyList<Yolo.YoloDetection> Detections)
{
    public static readonly Perception Empty = new(
        new FrameData(Array.Empty<byte>(), 0, 0, 0), OcrResult.Empty, Array.Empty<Yolo.YoloDetection>());
}

/// <summary>
/// 感知管线：帧 →（可选）YOLO 检测 + OCR → Perception。
/// YOLO 模型缺失（models/yolo/ 无 onnx）时构造返回 null，仅 OCR 观察。
/// </summary>
public sealed class PerceptionPipeline : IDisposable
{
    private IDetector? _detector;
    private readonly AppConfig? _cfg;
    private readonly OnnxSessionFactory? _factory;
    private readonly Action<string, LogLevel>? _log;

    /// <summary>YOLO 是否启用（模型就位且配置开启）。</summary>
    public bool YoloEnabled => _detector is not null;
    public string? YoloLabel => _detector?.Label;

    private PerceptionPipeline(IDetector? detector, AppConfig? cfg = null,
        OnnxSessionFactory? factory = null, Action<string, LogLevel>? log = null)
    {
        _detector = detector;
        _cfg = cfg;
        _factory = factory;
        _log = log;
    }

    /// <summary>按配置构造管线。模型缺失时返回仅 OCR 的管线（不抛异常）。</summary>
    public static PerceptionPipeline Create(AppConfig cfg, Inference.OnnxSessionFactory factory,
        Action<string, LogLevel> log, VisionSidecarConfig? sidecar = null)
    {
        IDetector? yolo = null;
        if (cfg.Yolo.Enabled)
        {
            // 侧车检测（M2）：配置开启时模型活在 vision-svc 里，主进程不再加载 YOLO 权重
            if (sidecar is { Enabled: true, UseForYolo: true })
            {
                try
                {
                    yolo = new SidecarDetector(sidecar);
                    log($"目标检测已启用：{yolo.Label}（vision-svc）", LogLevel.Success);
                    return new PerceptionPipeline(yolo, cfg, factory, log);
                }
                catch (Exception ex)
                {
                    log($"sidecar 检测器初始化失败，回退进程内 YOLO：{ex.Message}", LogLevel.Warn);
                    yolo = null;
                }
            }

            yolo = CreateInProcDetector(cfg, factory, log);
        }
        else
        {
            log("目标检测已在设置中关闭，仅 OCR 观察", LogLevel.Info);
        }
        return new PerceptionPipeline(yolo, cfg, factory, log);
    }

    private static IDetector? CreateInProcDetector(AppConfig cfg, OnnxSessionFactory factory, Action<string, LogLevel> log)
    {
        var modelPath = System.AppPaths.FindBundledFile("models", "yolo", "yolo26n.onnx");
        if (modelPath is null)
        {
            log("未找到 YOLO 模型（models/yolo/yolo26n.onnx），目标检测停用，仅 OCR 观察", LogLevel.Warn);
            return null;
        }
        try
        {
            var classesPath = System.AppPaths.FindBundledFile("models", "yolo", "classes.txt");
            var yolo = new InProcDetector(new Yolo.YoloDetector(modelPath, classesPath, factory,
                (float)cfg.Yolo.ScoreThreshold, (float)cfg.Yolo.NmsIou));
            log($"目标检测已启用：{yolo.Label}（EP={factory.ActiveProvider}）", LogLevel.Success);
            return yolo;
        }
        catch (Exception ex)
        {
            log($"YOLO 检测器初始化失败，目标检测停用：{ex.Message}", LogLevel.Error);
            return null;
        }
    }

    /// <summary>对一帧执行 YOLO 检测（OCR 由 ObservationService 节流完成，此处只补检测）。</summary>
    public async Task<IReadOnlyList<Yolo.YoloDetection>> DetectAsync(FrameData frame, CancellationToken ct)
    {
        if (_detector is null) return Array.Empty<Yolo.YoloDetection>();
        try
        {
            return await _detector.DetectAsync(frame, ct);
        }
        // 侧车检测的失败形态不止 InvalidOperationException：启动管道连接超时是 TimeoutException，
        // 管道写失败可能是 IOException。只捕 InvalidOperationException 会让这些异常冒泡到主循环，
        // 只能靠「连续异常」退避重试，迟迟不回退进程内 YOLO。这里除取消/已释放外一律熔断回退。
        catch (Exception ex) when (ex is not (OperationCanceledException or ObjectDisposedException)
                                   && _detector is SidecarDetector)
        {
            try { _detector.Dispose(); } catch { }
            _detector = _cfg is not null && _factory is not null && _log is not null
                ? CreateInProcDetector(_cfg, _factory, _log)
                : null;
            _log?.Invoke($"vision-svc 检测器运行时熔断（{ex.Message}），已自动切换" +
                (_detector is not null ? $"为进程内 {_detector.Label}" : "为纯 OCR 观察"), LogLevel.Warn);
            if (_detector is null) return Array.Empty<Yolo.YoloDetection>();
            return await _detector.DetectAsync(frame, ct);
        }
    }

    public void Dispose() => (_detector as IDisposable)?.Dispose();
}
