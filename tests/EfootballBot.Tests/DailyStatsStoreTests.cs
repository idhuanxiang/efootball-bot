using System.Text.Json;
using EfootballBot.Core.System;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>每日汇总：增量折算、新会话基线重置、休眠间隔不计时、落盘读回、损坏文件容错。</summary>
public class DailyStatsStoreTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "efbot-daily-" + Guid.NewGuid().ToString("N"));
    private string PathOf => Path.Combine(_dir, "daily.json");
    public void Dispose() { try { Directory.Delete(_dir, true); } catch { } }

    private static readonly DateTime T0 = new(2026, 12, 1, 10, 0, 0);

    [Fact]
    public void Observe_AccumulatesDeltasNotTotals()
    {
        var s = new DailyStatsStore(PathOf);
        var start = T0;
        s.Observe(T0.AddSeconds(1), start, 1, 0, 0, "intl");
        s.Observe(T0.AddSeconds(2), start, 3, 1, 0, "intl");
        s.Observe(T0.AddSeconds(3), start, 3, 1, 1, "intl");
        var d = s.GetDay(T0);
        Assert.Equal(3, d.Matches);      // 不是 1+3+3
        Assert.Equal(1, d.KeyMatches);
        Assert.Equal(1, d.PlayersMaxed);
    }

    [Fact]
    public void NewSession_ResetsBaseline()
    {
        var s = new DailyStatsStore(PathOf);
        s.Observe(T0.AddSeconds(1), T0, 5, 0, 0, "intl");
        s.EndSession(T0.AddSeconds(2));
        var start2 = T0.AddMinutes(10);
        s.Observe(start2.AddSeconds(1), start2, 2, 0, 0, "intlweekly"); // 新会话计数器从 0 重新累计
        Assert.Equal(7, s.GetDay(T0).Matches);
        Assert.Equal("intlweekly", s.LastMode);
    }

    [Fact]
    public void Seconds_CountsOnlyShortGaps()
    {
        var s = new DailyStatsStore(PathOf);
        s.Observe(T0, T0, 0, 0, 0, "intl");
        s.Observe(T0.AddSeconds(1), T0, 0, 0, 0, "intl");
        s.Observe(T0.AddSeconds(2), T0, 0, 0, 0, "intl");
        s.Observe(T0.AddMinutes(30), T0, 0, 0, 0, "intl");   // 休眠/卡顿后的大间隔不计入
        Assert.InRange(s.GetDay(T0).Seconds, 1.9, 2.1);
    }

    [Fact]
    public void FlushThenReload_RoundTrips()
    {
        var s = new DailyStatsStore(PathOf);
        s.Observe(T0.AddSeconds(1), T0, 4, 2, 1, "intlladder");
        s.EndSession(T0.AddSeconds(2));
        var r = new DailyStatsStore(PathOf);
        Assert.Equal(4, r.GetDay(T0).Matches);
        Assert.Equal("intlladder", r.LastMode);
    }

    [Theory]
    [InlineData("{ not json")]
    [InlineData("{}")]
    [InlineData("{\"Days\":null}")]
    public void UnreadableStats_ArePreservedUntilRepaired(string invalidJson)
    {
        Directory.CreateDirectory(_dir);
        File.WriteAllText(PathOf, invalidJson);
        var s = new DailyStatsStore(PathOf);
        s.Observe(T0.AddSeconds(1), T0, 1, 0, 0, "intl");
        s.EndSession(T0.AddSeconds(2));
        Assert.Equal(invalidJson, File.ReadAllText(PathOf));
        Assert.Equal(1, s.GetDay(T0).Matches);

        // 用户恢复备份后，下次写入把尚未保存的新场次叠加，不再覆盖历史。
        File.WriteAllText(PathOf, "{\"Days\":{\"2026-11-30\":{\"Matches\":9}},\"LastMode\":\"weekly\"}");
        s.Flush(T0.AddSeconds(3));
        s.Flush(T0.AddSeconds(4));
        var restored = new DailyStatsStore(PathOf);
        Assert.Equal(9, restored.GetDay(T0.AddDays(-1)).Matches);
        Assert.Equal(1, restored.GetDay(T0).Matches);
        Assert.Equal("intl", restored.LastMode);
    }

    [Fact]
    public void TemporaryReadLockAtStartup_DoesNotDiscardHistoricalDays()
    {
        var first = new DailyStatsStore(PathOf);
        var yesterday = T0.AddDays(-1);
        first.Observe(yesterday, yesterday, 9, 1, 0, "weekly");
        first.EndSession(yesterday);

        DailyStatsStore second;
        using (new FileStream(PathOf, FileMode.Open, FileAccess.ReadWrite, FileShare.None))
        {
            second = new DailyStatsStore(PathOf);
            second.Observe(T0, T0, 1, 0, 0, "intl");
            Assert.Equal(1, second.GetDay(T0).Matches);
        }

        second.EndSession(T0.AddSeconds(1));
        var restored = new DailyStatsStore(PathOf);
        Assert.Equal(9, restored.GetDay(yesterday).Matches);
        Assert.Equal(1, restored.GetDay(yesterday).KeyMatches);
        Assert.Equal(1, restored.GetDay(T0).Matches);
        Assert.Empty(Directory.GetFiles(_dir, "*.tmp"));
    }

    [Fact]
    public void TwoStores_MergeTheirOwnDeltasWithoutDuplicateMatches()
    {
        var first = new DailyStatsStore(PathOf);
        var second = new DailyStatsStore(PathOf);
        first.Observe(T0, T0, 4, 1, 0, "intl");
        second.Observe(T0, T0, 3, 0, 2, "weekly");
        first.Observe(T0.AddSeconds(1), T0, 5, 1, 0, "intl");
        first.EndSession(T0.AddSeconds(2));
        second.EndSession(T0.AddSeconds(3));
        var restored = new DailyStatsStore(PathOf);
        Assert.Equal(8, restored.GetDay(T0).Matches);
        Assert.Equal(1, restored.GetDay(T0).KeyMatches);
        Assert.Equal(2, restored.GetDay(T0).PlayersMaxed);
    }

    [Fact]
    public void Saving_PreservesUnknownFieldsFromExistingData()
    {
        Directory.CreateDirectory(_dir);
        File.WriteAllText(PathOf, """
            {"Days":{"2026-12-01":{"Matches":9,"ByMode":{"weekly":{"Matches":9}}}},
             "LastMode":"weekly","SchemaMarker":"future"}
            """);
        var s = new DailyStatsStore(PathOf);
        s.Observe(T0, T0, 1, 0, 0, "intl");
        using var updated = JsonDocument.Parse(File.ReadAllText(PathOf));
        var day = updated.RootElement.GetProperty("Days").GetProperty("2026-12-01");
        Assert.Equal(10, day.GetProperty("Matches").GetInt32());
        Assert.Equal(9, day.GetProperty("ByMode").GetProperty("weekly").GetProperty("Matches").GetInt32());
        Assert.Equal("future", updated.RootElement.GetProperty("SchemaMarker").GetString());
    }

    [Fact]
    public void GetRecent_ReturnsOldestFirst_AndPrunesOldDays()
    {
        var s = new DailyStatsStore(PathOf);
        s.Observe(T0.AddDays(-2).AddSeconds(1), T0.AddDays(-2), 2, 0, 0, "intl");
        s.EndSession(T0.AddDays(-2).AddSeconds(2));
        s.Observe(T0.AddSeconds(1), T0, 5, 0, 0, "intl");
        s.EndSession(T0.AddSeconds(2));
        var r = s.GetRecent(T0, 3);
        Assert.Equal(new[] { 2, 0, 5 }, r.Select(x => x.Matches).ToArray());
        // 61 天前的数据在落盘时被清理
        s.Observe(T0.AddDays(61).AddSeconds(1), T0.AddDays(61), 1, 0, 0, "intl");
        s.EndSession(T0.AddDays(61).AddSeconds(2));
        Assert.Equal(0, new DailyStatsStore(PathOf).GetDay(T0).Matches);
    }
}
