using EfootballBot.Core.UI;
using Xunit;

namespace EfootballBot.Tests;

public class MonitorWorkAreaFitTests
{
    [Fact]
    public void SmallHighDpiScreenCapsBothMinimaWithoutCuttingOffTheTaskbar()
    {
        // 1366 × 768 physical pixels, 40px bottom taskbar, 150% Windows scaling.
        var x = MonitorWorkAreaFit.FitAxis(0, 1366, 50, 1890, 1020, 1.5);
        var y = MonitorWorkAreaFit.FitAxis(0, 728, 30, 1170, 640, 1.5);
        Assert.Equal(new(1366 / 1.5, 0, 1366), x);
        Assert.Equal(new(728 / 1.5, 0, 728), y);
    }

    [Fact]
    public void FitsARightEdgeOnAMonitorLeftOfPrimary()
    {
        var fit = MonitorWorkAreaFit.FitAxis(-1880, 1880, -500, 1200, 1020, 1);
        Assert.Equal(new(1020, -1200, 1200), fit);
    }

    [Fact]
    public void RespectsATopOrLeftTaskbarOnAMonitorWithANegativeOrigin()
    {
        var fit = MonitorWorkAreaFit.FitAxis(-1160, 1160, -1198, 1000, 640, 1.5);
        Assert.Equal(new(640, -1160, 1000), fit);
    }

    [Fact]
    public void LargerMonitorRestoresTheConfiguredMinimumAndLeavesUsableSpace()
    {
        var fit = MonitorWorkAreaFit.FitAxis(0, 2560, 325, 1366, 1020, 1.5);
        Assert.Equal(new(1020, 325, 1530), fit);
    }

    [Fact]
    public void OrdinaryWindowGeometryIsNotModified()
    {
        var fit = MonitorWorkAreaFit.FitAxis(0, 1920, 200, 1260, 1020, 1);
        Assert.Equal(new(1020, 200, 1260), fit);
    }

    [Fact]
    public void FractionsRoundMinimumPixelsUpWhenTheDesignedMinimumFits()
    {
        var fit = MonitorWorkAreaFit.FitAxis(40, 1600, 50, 1000, 1021, 1.25);
        Assert.Equal(new(1021, 50, 1277), fit);
    }
}
