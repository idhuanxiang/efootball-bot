using EfootballBot.Core.Bot;
using EfootballBot.Core.System;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>
/// 2026-11-29 实机：后台停靠把窗口移出屏幕后，侧车/DXGI 这类"拍整屏"的捕获连续全黑，
/// 引擎整夜对着桌面按键。这组用例锁住两件事——
/// ① 只有连续 3 帧全黑才放弃隐藏（单帧黑是加载/切页的正常过渡）；
/// ② 进程内 WGC 不受停靠影响，不能因为停靠就把它判成"看不见窗口"。
/// 顺带锁住"侧车后端未知按整屏对待"的保守取向，以及窗口存活判定。
/// </summary>
public class ParkingCaptureGuardTests
{
    [Fact]
    public void 连续三帧全黑才判定看不见屏外窗口()
    {
        var watch = new ParkedBlindWatch();
        Assert.False(watch.Observe(isParked: true, windowCaptureProvider: false, frameIsBlack: true));
        Assert.False(watch.Observe(isParked: true, windowCaptureProvider: false, frameIsBlack: true));
        Assert.True(watch.Observe(isParked: true, windowCaptureProvider: false, frameIsBlack: true));
    }

    [Fact]
    public void 中间出现一帧画面就重新计数()
    {
        var watch = new ParkedBlindWatch();
        watch.Observe(true, false, true);
        watch.Observe(true, false, true);
        Assert.False(watch.Observe(true, false, false)); // 这帧有画面
        Assert.Equal(0, watch.Streak);
        Assert.False(watch.Observe(true, false, true));
        Assert.False(watch.Observe(true, false, true));
        Assert.True(watch.Observe(true, false, true));
    }

    [Fact]
    public void 进程内WGC在停靠状态下不参与判定()
    {
        // 窗口捕获走 DWM 合成，窗口移出屏幕照样能出图——黑帧是别的原因，不该拉回窗口。
        var watch = new ParkedBlindWatch();
        for (int i = 0; i < 10; i++)
            Assert.False(watch.Observe(isParked: true, windowCaptureProvider: true, frameIsBlack: true));
    }

    [Fact]
    public void 未停靠时黑帧不判定()
    {
        // 没停靠时的全黑交给主循环既有的黑帧暂停分支，与这里无关。
        var watch = new ParkedBlindWatch();
        for (int i = 0; i < 10; i++)
            Assert.False(watch.Observe(isParked: false, windowCaptureProvider: false, frameIsBlack: true));
        Assert.Equal(0, watch.Streak);
    }

    [Fact]
    public void 判定过后重新累计_同一次停靠不会连发()
    {
        var watch = new ParkedBlindWatch();
        for (int i = 0; i < 3; i++) watch.Observe(true, false, true);
        Assert.Equal(0, watch.Streak);
        Assert.False(watch.Observe(true, false, true));
    }

    [Theory]
    [InlineData("dxgi", true)]
    [InlineData("DXGI", true)]
    [InlineData("wgc", false)]
    [InlineData("WGC", false)]
    [InlineData(null, true)]   // 首帧前后端未知：保守按整屏，多判一道遮挡只是短暂停手
    [InlineData("", true)]
    public void 侧车后端决定是否按整屏对待(string? backend, bool desktopWide)
    {
        Assert.Equal(desktopWide, BotEngine.SidecarBackendIsDesktopWide(backend));
    }

    [Fact]
    public void 零句柄不算存活()
    {
        Assert.False(GameWindow.IsGameWindowAlive(nint.Zero));
    }

    [Fact]
    public void 已销毁的窗口不算存活()
    {
        // 0x7FFE0000 一带几乎不可能被真实窗口占用；即便命中也只是 IsWindow 失败，结论一致。
        Assert.False(GameWindow.IsGameWindowAlive(0x7FFE0000));
    }
}
