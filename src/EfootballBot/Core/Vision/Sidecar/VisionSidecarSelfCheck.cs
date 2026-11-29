using EfootballBot.Core.Config;

namespace EfootballBot.Core.Vision.Sidecar;

/// <summary>vision-svc 自检结论。<see cref="Usable"/> 为 false 时上层直接回退进程内实现。</summary>
public sealed record SidecarHealth(bool Usable, string Reason, string? ExePath = null, string? ModelsDir = null);

/// <summary>
/// 启动自检（每进程只测一次，可由 <see cref="Reset"/> 清缓存重测）：
/// exe 是否存在 → 模型是否齐全。**不再单独启动 vision-svc 做握手**——正式捕获启动
/// 本身就有 6s 首帧超时 + 黑帧校验，失败会静默回退；这里再起一个进程只会让每次
/// 开始挂机多一次进程启动/握手开销。任一环节失败只返回结论，不抛异常。
/// </summary>
public static class VisionSidecarSelfCheck
{
    private static readonly SemaphoreSlim Gate = new(1, 1);
    private static SidecarHealth? _health;

    /// <summary>最近一次自检结论（null = 还没测过）。</summary>
    public static SidecarHealth? Health => Volatile.Read(ref _health);

    /// <summary>清掉缓存结论（改配置/重新开始时调用）。</summary>
    public static void Reset() => Volatile.Write(ref _health, null);

    /// <summary>跑一次自检并写日志（已测过则直接复用结论，不重复探测）。</summary>
    public static async Task<SidecarHealth> EnsureAsync(
        VisionSidecarConfig cfg, Action<string, LogLevel>? log, CancellationToken ct = default)
    {
        if (Health is { } cached) return cached;
        await Gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            if (Health is { } again) return again;
            var health = Probe(cfg, ct);
            Volatile.Write(ref _health, health);
            if (log is not null)
            {
                if (health.Usable)
                    log($"vision-svc 自检通过：{health.Reason}", LogLevel.Success);
                else
                    log($"vision-svc 自检未通过（{health.Reason}），本次挂机回退进程内捕获/OCR", LogLevel.Warn);
            }
            return health;
        }
        finally
        {
            Gate.Release();
        }
    }

    private static SidecarHealth Probe(VisionSidecarConfig cfg, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        // 官方包内嵌侧车：每次自检都按哈希核对并必要时刷新，升级后不会一直跑旧二进制
        var exe = SidecarInstaller.Resolve(cfg.ExePath);
        if (exe is null)
            return new SidecarHealth(false, SidecarInstaller.LastError is { } err
                ? $"侧车释放失败：{err}"
                : "未找到 vision-svc.exe（官方完整包会自动释放；本地构建需先 cargo build）");

        var models = SidecarModelLocator.Locate(cfg.ModelsDir);
        if (models is null)
            return new SidecarHealth(false, "未找到 models 目录（需含 v6 与 yolo 子目录）", exe);

        // Rust 侧 ModelPaths::from_dir 的三个硬依赖：缺一个 OCR 必失败
        foreach (var rel in new[] { "v6/PP-OCRv6_det_small.onnx", "v6/PP-OCRv6_rec_small.onnx", "v6/ppocrv6_small_dict.txt" })
        {
            var path = global::System.IO.Path.Combine(models, rel.Replace('/', global::System.IO.Path.DirectorySeparatorChar));
            if (!global::System.IO.File.Exists(path))
                return new SidecarHealth(false, $"模型缺失：{rel}", exe, models);
        }

        // 握手与出帧交给正式启动链路验证；这里只确认「文件齐全、值得一试」
        return new SidecarHealth(true, "exe 与模型齐全（启动时再验证握手/出帧）", exe, models);
    }
}
