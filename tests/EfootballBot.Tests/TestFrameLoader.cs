using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Vision;
using SkiaSharp;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>测试共用 PNG/JPG → BGRA 帧加载（SkiaSharp 路线，替代旧 OpenCvSharp Cv2.ImRead）。
/// 与旧路线像素语义一致：不透明游戏截图 → BGRA8888、Alpha=255、行连续。</summary>
internal static class TestFrameLoader
{
    private static readonly ConcurrentDictionary<(string Path, long Ticks), (byte[] Data, int W, int H)> _cache = new();

    public static byte[] LoadPngBgra(string file, out int w, out int h)
    {
        string full = Path.GetFullPath(file);
        long ticks = File.Exists(full) ? File.GetLastWriteTimeUtc(full).Ticks : 0;
        var entry = _cache.GetOrAdd((full, ticks), static key =>
        {
            using var bmp = SKBitmap.Decode(key.Path);
            Assert.False(bmp is null || bmp.IsEmpty, $"图片加载失败: {key.Path}");
            int width = bmp!.Width;
            int height = bmp.Height;
            using var converted = new SKBitmap(width, height, SKColorType.Bgra8888, SKAlphaType.Unpremul);
            Assert.True(bmp.CopyTo(converted, SKColorType.Bgra8888), $"像素格式转换失败: {key.Path}");
            var data = new byte[width * height * 4];
            Marshal.Copy(converted.GetPixels(), data, 0, data.Length);
            return (data, width, height);
        });
        w = entry.W;
        h = entry.H;
        return entry.Data;
    }
}

/// <summary>
/// 同步跑一次 OCR（测试专用）。
///
/// 为什么集中在这里：此前 22 个测试文件里散落着 34 处
/// <c>ocr.RecognizeAsync(frame).GetAwaiter().GetResult()</c>，xUnit 分析器对此报
/// xUnit1031（阻塞式取 Task 可能死锁）。测试里其实没有 SynchronizationContext、
/// OCR 是纯 CPU 计算，阻塞是安全的——但警告长期淹没真正的问题。
/// 把阻塞收进这一个非测试方法：测试代码保持同步写法，分析器不再逐处报警。
/// </summary>
internal static class TestOcr
{
    private static readonly Lazy<OcrRecognizer> _shared = new(() => new OcrRecognizer());
    private static readonly ConcurrentBag<OcrRecognizer> _pool = new();
    private static int _poolCount;
    private static readonly ConcurrentDictionary<(int W, int H, ulong Hash), OcrResult> _cache = new();

    public static OcrRecognizer Shared => _shared.Value;

    public static OcrResult Run(OcrRecognizer ocr, FrameData frame)
    {
        bool useShared = _shared.IsValueCreated && ReferenceEquals(ocr, _shared.Value);
        (int W, int H, ulong Hash) key = default;
        if (useShared)
        {
            key = (frame.Width, frame.Height, HashBytes(frame.Bgra));
            if (_cache.TryGetValue(key, out var cached))
                return cached;
        }

        OcrRecognizer runner = ocr;
        bool pooled = false;
        if (useShared)
        {
            if (_pool.TryTake(out var taken))
            {
                runner = taken;
                pooled = true;
            }
            else if (Interlocked.Increment(ref _poolCount) <= 4)
            {
                runner = new OcrRecognizer();
                pooled = true;
            }
            else
            {
                Interlocked.Decrement(ref _poolCount);
            }
        }

        OcrResult result;
        try
        {
            // Task.Run 明确切到线程池：即使将来引入同步上下文也不会与 UI 线程互相等待
            result = Task.Run(() => runner.RecognizeAsync(frame)).GetAwaiter().GetResult();
        }
        finally
        {
            if (pooled)
                _pool.Add(runner);
        }

        if (useShared)
            _cache.TryAdd(key, result);
        return result;
    }

    private static ulong HashBytes(byte[] data)
    {
        const ulong offset = 14695981039346656037UL;
        const ulong prime = 1099511628211UL;
        ulong h = offset;
        var ulongs = MemoryMarshal.Cast<byte, ulong>(data.AsSpan());
        for (int i = 0; i < ulongs.Length; i++)
        {
            h ^= ulongs[i];
            h *= prime;
        }
        int rem = ulongs.Length * 8;
        for (int i = rem; i < data.Length; i++)
        {
            h ^= data[i];
            h *= prime;
        }
        return h;
    }
}
