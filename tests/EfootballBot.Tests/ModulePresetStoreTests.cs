using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.Config;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>模块预设存储：保存、读取、同名覆盖、删除与损坏文件容错。</summary>
public class ModulePresetStoreTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "efbot-preset-" + Guid.NewGuid().ToString("N"));
    private string PathOf => Path.Combine(_dir, "presets.json");
    public void Dispose() { try { Directory.Delete(_dir, true); } catch { } }

    [Fact]
    public void SaveLoadOverwriteAndDelete_RoundTrips()
    {
        var store = new ModulePresetStore(PathOf);
        var cfg1 = new MyLeagueConfig { StopAfterMatches = 20, OnlyKeyMatches = true };
        store.Save(ModuleIds.IntlMyLeague, "夜间长挂", cfg1);

        var reloaded = new ModulePresetStore(PathOf);
        Assert.Equal(new[] { "夜间长挂" }, reloaded.ListNames(ModuleIds.IntlMyLeague));
        var got = reloaded.Load<MyLeagueConfig>(ModuleIds.IntlMyLeague, "夜间长挂");
        Assert.NotNull(got);
        Assert.Equal(20, got!.StopAfterMatches);
        Assert.True(got.OnlyKeyMatches);

        // 同名覆盖
        reloaded.Save(ModuleIds.IntlMyLeague, "夜间长挂", new MyLeagueConfig { StopAfterMatches = 5 });
        Assert.Equal(5, new ModulePresetStore(PathOf).Load<MyLeagueConfig>(ModuleIds.IntlMyLeague, "夜间长挂")!.StopAfterMatches);

        // 删除
        Assert.True(reloaded.Delete(ModuleIds.IntlMyLeague, "夜间长挂"));
        Assert.Empty(new ModulePresetStore(PathOf).ListNames(ModuleIds.IntlMyLeague));
    }

    [Fact]
    public void CorruptFile_IsIgnored()
    {
        Directory.CreateDirectory(_dir);
        File.WriteAllText(PathOf, "{ broken json");
        var store = new ModulePresetStore(PathOf);
        Assert.Empty(store.ListNames(ModuleIds.IntlMyLeague));
        store.Save(ModuleIds.IntlWeekly, "周常速刷", new WeeklyConfig { StopAfterMatches = 3 });
        Assert.Equal(3, new ModulePresetStore(PathOf).Load<WeeklyConfig>(ModuleIds.IntlWeekly, "周常速刷")!.StopAfterMatches);
    }
}
