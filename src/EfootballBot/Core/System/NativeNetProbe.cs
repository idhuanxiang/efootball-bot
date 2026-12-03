using System.IO;
using System.Runtime.InteropServices;

namespace EfootballBot.Core.System;

/// <summary>
/// 原生 Rust 网络抓包解析桥接（efootball_net.dll）。
/// 在高频抓包回调中做零分配链路层 / IPv4 / UDP / STUN 解析；
/// 若未随附 DLL 或加载失败，自动回退到同口径托管解析，不中断网络监控。
/// </summary>
public static unsafe class NativeNetProbe
{
    [StructLayout(LayoutKind.Sequential)]
    public struct ParsedUdpPacket
    {
        public ulong StunTxIdHi;
        public uint SrcIp;
        public uint DstIp;
        public int WireBytes;
        public uint StunTxIdLo;
        public ushort SrcPort;
        public ushort DstPort;
        public byte StunKind; // 0=无, 1=Binding Request, 2=Binding Success Response
        private byte _pad0;
        private byte _pad1;
        private byte _pad2;
    }

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int ParseUdpFn(byte* data, nuint len, ParsedUdpPacket* pkt);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int IntSliceFn(int* ptr, nuint len);

    private static readonly object LoadLock = new();
    private static bool _probed;
    private static ParseUdpFn? _parseUdp;
    private static IntSliceFn? _computeJitter;
    private static IntSliceFn? _computeP95;

    public static bool IsNativeLoaded
    {
        get
        {
            EnsureLoaded();
            return _parseUdp is not null;
        }
    }

    private static void EnsureLoaded()
    {
        if (_probed) return;
        lock (LoadLock)
        {
            if (_probed) return;
            _probed = true;
            foreach (string candidate in CandidatePaths())
            {
                if (!File.Exists(candidate)) continue;
                if (TryLoadLib(candidate)) return;
            }
            if (TryExtractEmbeddedNetProbe() is { } extracted && File.Exists(extracted))
                TryLoadLib(extracted);
        }
    }

    private static bool TryLoadLib(string path)
    {
        if (!NativeLibrary.TryLoad(path, out nint lib)) return false;
        if (NativeLibrary.TryGetExport(lib, "efootball_parse_udp_packet", out nint pParse))
            _parseUdp = Marshal.GetDelegateForFunctionPointer<ParseUdpFn>(pParse);
        if (NativeLibrary.TryGetExport(lib, "efootball_compute_jitter", out nint pJitter))
            _computeJitter = Marshal.GetDelegateForFunctionPointer<IntSliceFn>(pJitter);
        if (NativeLibrary.TryGetExport(lib, "efootball_compute_p95", out nint pP95))
            _computeP95 = Marshal.GetDelegateForFunctionPointer<IntSliceFn>(pP95);
        return _parseUdp is not null;
    }

    private static string? TryExtractEmbeddedNetProbe()
    {
        try
        {
            using var stream = typeof(NativeNetProbe).Assembly
                .GetManifestResourceStream("EfootballBot.Native.efootball_net.dll");
            if (stream is null) return null;
            string dir = Path.Combine(AppPaths.DataDir, "native");
            Directory.CreateDirectory(dir);
            string dest = Path.Combine(dir, "efootball_net.dll");
            if (File.Exists(dest) && new FileInfo(dest).Length == stream.Length)
                return dest;
            string tmp = dest + ".tmp";
            using (var fs = File.Create(tmp))
                stream.CopyTo(fs);
            File.Move(tmp, dest, overwrite: true);
            return dest;
        }
        catch
        {
            return null;
        }
    }

    private static IEnumerable<string> CandidatePaths()
    {
        yield return Path.Combine(AppContext.BaseDirectory, "efootball_net.dll");
        yield return Path.Combine(AppPaths.DataDir, "native", "efootball_net.dll");
        string dir = AppContext.BaseDirectory;
        for (int i = 0; i < 6; i++)
        {
            string rel = Path.Combine(dir, "rust", "target", "release", "efootball_net.dll");
            if (File.Exists(rel)) yield return rel;
            string? parent = Directory.GetParent(dir)?.FullName;
            if (string.IsNullOrEmpty(parent)) break;
            dir = parent;
        }
    }

    public static bool TryParseUdp(ReadOnlySpan<byte> frame, out ParsedUdpPacket pkt)
    {
        pkt = default;
        EnsureLoaded();
        if (_parseUdp is { } fn && !frame.IsEmpty)
        {
            fixed (byte* p = frame)
            fixed (ParsedUdpPacket* outPtr = &pkt)
            {
                return fn(p, (nuint)frame.Length, outPtr) != 0;
            }
        }
        return TryParseUdpManaged(frame, out pkt);
    }

    public static int ComputeJitter(ReadOnlySpan<int> gaps)
    {
        EnsureLoaded();
        if (_computeJitter is { } fn && gaps.Length >= 2)
        {
            fixed (int* p = gaps)
                return fn(p, (nuint)gaps.Length);
        }
        if (gaps.Length < 2) return -1;
        long sum = 0;
        for (int i = 1; i < gaps.Length; i++)
            sum += Math.Abs(gaps[i] - gaps[i - 1]);
        return (int)Math.Round((double)sum / (gaps.Length - 1));
    }

    public static int ComputeP95(ReadOnlySpan<int> samples)
    {
        EnsureLoaded();
        if (_computeP95 is { } fn && !samples.IsEmpty)
        {
            fixed (int* p = samples)
                return fn(p, (nuint)samples.Length);
        }
        var valid = new List<int>(samples.Length);
        foreach (int v in samples)
            if (v >= 0) valid.Add(v);
        if (valid.Count == 0) return -1;
        valid.Sort();
        int idx = Math.Clamp((int)Math.Ceiling(valid.Count * 0.95) - 1, 0, valid.Count - 1);
        return valid[idx];
    }

    public static string FormatIpv4(uint ipBe)
        => $"{(ipBe >> 24) & 0xFF}.{(ipBe >> 16) & 0xFF}.{(ipBe >> 8) & 0xFF}.{ipBe & 0xFF}";

    private static bool TryParseUdpManaged(ReadOnlySpan<byte> s, out ParsedUdpPacket pkt)
    {
        pkt = default;
        int off = LinkHeaderOffset(s);
        if (off < 0 || s.Length < off + 28) return false;
        if ((s[off] >> 4) != 4) return false;
        int ihl = (s[off] & 0x0F) * 4;
        if (ihl < 20 || s.Length < off + ihl + 8) return false;
        if (s[off + 9] != 17) return false;

        int payload = ((s[off + 2] << 8) | s[off + 3]) - ihl - 8;
        if (payload <= 0) payload = 8;
        int u = off + ihl;

        pkt.SrcIp = ReadBe32(s, off + 12);
        pkt.DstIp = ReadBe32(s, off + 16);
        pkt.SrcPort = (ushort)((s[u] << 8) | s[u + 1]);
        pkt.DstPort = (ushort)((s[u + 2] << 8) | s[u + 3]);
        pkt.WireBytes = payload + 28;

        var udp = s.Slice(u + 8);
        if (udp.Length >= 20 && payload >= 20
            && udp[4] == 0x21 && udp[5] == 0x12 && udp[6] == 0xA4 && udp[7] == 0x42)
        {
            ushort msgType = (ushort)((udp[0] << 8) | udp[1]);
            if (msgType is 0x0001 or 0x0003) pkt.StunKind = 1;
            else if (msgType == 0x0101) pkt.StunKind = 2;
            if (pkt.StunKind != 0)
            {
                pkt.StunTxIdHi = ((ulong)ReadBe32(udp, 8) << 32) | ReadBe32(udp, 12);
                pkt.StunTxIdLo = ReadBe32(udp, 16);
            }
        }
        return true;
    }

    private static uint ReadBe32(ReadOnlySpan<byte> s, int o)
        => ((uint)s[o] << 24) | ((uint)s[o + 1] << 16) | ((uint)s[o + 2] << 8) | s[o + 3];

    private static int LinkHeaderOffset(ReadOnlySpan<byte> s)
    {
        if (s.Length >= 18 && (s[12] << 8 | s[13]) is 0x8100)
            return (s.Length >= 18 && (s[16] << 8 | s[17]) is 0x0800) ? 18 : -1;
        if (s.Length >= 14 && (s[12] << 8 | s[13]) is 0x0800) return 14;
        if (s.Length >= 4 && s[0] == 2) return 4;
        if (s.Length >= 24 && (s[21] << 8 | s[22]) == 0x0800) return 24;
        if (s.Length >= 1 && (s[0] >> 4) == 4) return 0;
        return -1;
    }
}
