using System.Runtime.InteropServices;
using EfootballBot.Core.System;
using Xunit;

namespace EfootballBot.Tests;

public class NativeNetProbeTests
{
    private static byte[] BuildIpv4Udp(byte[] src, byte[] dst, ushort sp, ushort dp, byte[] payload)
    {
        ushort totalLen = (ushort)(20 + 8 + payload.Length);
        var buf = new byte[totalLen];
        buf[0] = 0x45;
        buf[2] = (byte)(totalLen >> 8);
        buf[3] = (byte)totalLen;
        buf[8] = 64;
        buf[9] = 17;
        Buffer.BlockCopy(src, 0, buf, 12, 4);
        Buffer.BlockCopy(dst, 0, buf, 16, 4);
        buf[20] = (byte)(sp >> 8);
        buf[21] = (byte)sp;
        buf[22] = (byte)(dp >> 8);
        buf[23] = (byte)dp;
        ushort udpLen = (ushort)(8 + payload.Length);
        buf[24] = (byte)(udpLen >> 8);
        buf[25] = (byte)udpLen;
        Buffer.BlockCopy(payload, 0, buf, 28, payload.Length);
        return buf;
    }

    [Fact]
    public void ParsedUdpPacket_is_32_bytes_and_parses_ethernet_stun()
    {
        Assert.Equal(32, Marshal.SizeOf<NativeNetProbe.ParsedUdpPacket>());

        var stun = new byte[20];
        stun[0] = 0x00; stun[1] = 0x01;
        stun[4] = 0x21; stun[5] = 0x12; stun[6] = 0xA4; stun[7] = 0x42;
        for (int i = 0; i < 12; i++) stun[8 + i] = (byte)(i + 1);

        var ip = BuildIpv4Udp(new byte[] { 192, 168, 1, 10 }, new byte[] { 1, 2, 3, 4 }, 50000, 3478, stun);
        var eth = new byte[14 + ip.Length];
        eth[12] = 0x08; eth[13] = 0x00;
        Buffer.BlockCopy(ip, 0, eth, 14, ip.Length);

        Assert.True(NativeNetProbe.TryParseUdp(eth, out var pkt));
        Assert.Equal("192.168.1.10", NativeNetProbe.FormatIpv4(pkt.SrcIp));
        Assert.Equal("1.2.3.4", NativeNetProbe.FormatIpv4(pkt.DstIp));
        Assert.Equal((ushort)50000, pkt.SrcPort);
        Assert.Equal((ushort)3478, pkt.DstPort);
        Assert.Equal(48, pkt.WireBytes);
        Assert.Equal((byte)1, pkt.StunKind);
        Assert.NotEqual(0UL, pkt.StunTxIdHi);
    }

    [Fact]
    public void Rejects_non_udp_and_computes_metrics()
    {
        var ip = BuildIpv4Udp(new byte[] { 10, 0, 0, 2 }, new byte[] { 8, 8, 8, 8 }, 1234, 5735, new byte[12]);
        ip[9] = 6; // TCP
        Assert.False(NativeNetProbe.TryParseUdp(ip, out _));

        Assert.Equal(5, NativeNetProbe.ComputeJitter(new[] { 16, 20, 14, 18 }));
        Assert.Equal(50, NativeNetProbe.ComputeP95(new[] { -1, 10, 20, 30, 40, 50 }));
    }
}
