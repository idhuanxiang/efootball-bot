using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.ViewModels;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>运行状态 ViewModel：生命周期态、统计快照格式化与复位。</summary>
public class RunStateViewModelTests
{
    [Fact]
    public void LifecycleAndStats_ComputeDisplayFields()
    {
        var vm = new RunStateViewModel();
        Assert.False(vm.IsVisible);
        Assert.Equal("就绪", vm.StateText);

        vm.UpdateLifecycle(running: true, paused: false, starting: false, stopping: false, ModuleIds.IntlMyLeague);
        Assert.True(vm.IsVisible);
        Assert.Equal("运行中", vm.StateText);
        Assert.Equal("Success", vm.DotKey);
        Assert.NotEqual("—", vm.ModeDisplayName);

        var t0 = new DateTime(2026, 12, 1, 10, 0, 0);
        var stats = new BotStats
        {
            ActiveMode = ModuleIds.IntlAiLadder,
            MatchesDone = 7,
            KeyMatches = 2,
            PlayersMaxed = 1,
            StartedAt = t0,
            AiLadderDivision = 3,
            AiLadderRating = 1842,
        };
        vm.UpdateStats(stats, t0.AddMinutes(42).AddSeconds(10));
        Assert.Equal("00:42:10", vm.ElapsedText);
        Assert.Equal("3", vm.DivisionText);
        Assert.Equal("1842", vm.RatingText);
        Assert.Equal(7, vm.MatchesDone);

        vm.UpdateLifecycle(running: true, paused: true, starting: false, stopping: false, ModuleIds.IntlAiLadder);
        Assert.Equal("已暂停", vm.StateText);
        Assert.Equal("Warning", vm.DotKey);

        vm.Reset();
        Assert.False(vm.IsVisible);
        Assert.Equal("—", vm.DivisionText);
        Assert.Equal(0, vm.MatchesDone);
    }
}
