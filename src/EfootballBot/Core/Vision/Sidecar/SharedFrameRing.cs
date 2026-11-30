using System.IO;
using System.IO.MemoryMappedFiles;

namespace EfootballBot.Core.Vision.Sidecar;

/// <summary>
/// Rust vision-svc 发布的帧环读者（命名共享内存，双缓冲无锁）。
/// 布局见 <c>rust/vision-svc/src/shm.rs</c>：64 字节头 + N 个等长槽位。
/// 读侧规则：只读偶数 seq；按 <c>(seq/2) % slots</c> 定位槽位；读完复核 seq 未变，否则重读。
/// </summary>
public sealed class SharedFrameRing : IDisposable
{
    public const int HeaderBytes = 64;
    private const int OffWidth = 8, OffHeight = 12, OffStride = 16;
    private const int OffSlots = 20, OffSlotBytes = 24, OffSeq = 32, OffTs = 40;

    private readonly MemoryMappedFile _mmf;
    private readonly MemoryMappedViewAccessor _view;
    private ulong _lastSeq;
    private byte[]? _reuseBuf;

    public string Name { get; }
    public int SlotCount { get; }
    public int SlotBytes { get; }
    public long Reads { get; private set; }
    public long Misses { get; private set; }

    private SharedFrameRing(string name, MemoryMappedFile mmf, MemoryMappedViewAccessor view)
    {
        Name = name;
        _mmf = mmf;
        _view = view;
        SlotCount = (int)view.ReadUInt32(OffSlots);
        SlotBytes = (int)view.ReadUInt32(OffSlotBytes);
    }

    /// <summary>打开 sidecar 已创建的帧环；等待最多 <paramref name="timeoutMs"/>（CreateFileMapping 与 init ack 之间存在竞态）。</summary>
    public static SharedFrameRing Open(string name, int timeoutMs = 2000)
    {
        var deadline = Environment.TickCount64 + timeoutMs;
        Exception? last = null;
        while (Environment.TickCount64 < deadline)
        {
            MemoryMappedFile? mmf = null;
            try
            {
                mmf = MemoryMappedFile.OpenExisting(name, MemoryMappedFileRights.Read);
                var view = mmf.CreateViewAccessor(0, 0, MemoryMappedFileAccess.Read);
                var ring = new SharedFrameRing(name, mmf, view);
                mmf = null;
                if (ring.SlotCount < 1 || ring.SlotBytes < 16)
                {
                    ring.Dispose();
                    throw new InvalidDataException($"帧环头部非法：slots={ring.SlotCount} slotBytes={ring.SlotBytes}");
                }
                return ring;
            }
            catch (Exception ex)
            {
                mmf?.Dispose();
                last = ex;
                Thread.Sleep(20);
            }
        }
        throw new InvalidOperationException($"打开帧环 {name} 超时", last);
    }

    /// <summary>取最新一帧；无新帧返回 false（调用方应继续用上一帧）。
    /// <paramref name="reuseBuffer"/> = true 时复用内部缓冲（预览这种「读完立即画掉」的消费者），
    /// 避免每个预览帧分配一个 900KB 的 LOH 数组；调用方不得跨次读取持有该帧。</summary>
    public bool TryReadLatest(out Capture.FrameData frame, bool reuseBuffer = false)
    {
        frame = null!;
        for (var attempt = 0; attempt < 3; attempt++)
        {
            var seq = _view.ReadUInt64(OffSeq);
            Thread.MemoryBarrier();
            if (seq == 0 || (seq & 1) != 0) { Misses++; return false; }
            if (seq == _lastSeq) return false;

            var w = (int)_view.ReadUInt32(OffWidth);
            var h = (int)_view.ReadUInt32(OffHeight);
            var stride = (int)_view.ReadUInt32(OffStride);
            if (w <= 0 || h <= 0 || stride < (long)w * 4) { Misses++; return false; }

            long needLong = (long)stride * h;
            if (needLong <= 0 || needLong > SlotBytes || needLong > int.MaxValue) { Misses++; return false; }

            var ts = (long)_view.ReadUInt64(OffTs);
            var slot = (long)((seq / 2) % (ulong)SlotCount);
            var rowBytes = w * 4;
            var packedLen = rowBytes * h;
            var basePos = HeaderBytes + slot * SlotBytes;

            // 直接读进最终缓冲：旧实现先读 _buf 再整块拷一份，同一帧白拷两遍，
            // 且每帧多押一个 3.7MB 的临时数组。行对齐不一致时按行读，同样只有一次拷贝。
            byte[] copy;
            if (!reuseBuffer) copy = new byte[packedLen];
            else if (_reuseBuf is { Length: var len } && len == packedLen) copy = _reuseBuf;
            else copy = _reuseBuf = new byte[packedLen];
            if (stride == rowBytes)
            {
                _view.ReadArray(basePos, copy, 0, packedLen);
            }
            else
            {
                for (var y = 0; y < h; y++)
                    _view.ReadArray(basePos + (long)y * stride, copy, y * rowBytes, rowBytes);
            }

            Thread.MemoryBarrier();
            if (_view.ReadUInt64(OffSeq) != seq) continue; // 写者翻页了，丢弃本次重读

            _lastSeq = seq;
            frame = new Capture.FrameData(copy, w, h, ts);
            Reads++;
            return true;
        }
        return false;
    }

    public void Dispose()
    {
        _view.Dispose();
        _mmf.Dispose();
    }
}
