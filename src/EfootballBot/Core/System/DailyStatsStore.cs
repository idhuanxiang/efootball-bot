using System.IO;
using System.Text.Json;

namespace EfootballBot.Core.System;

/// <summary>某一天的累计挂机数据。</summary>
public sealed class DayStat
{
    public int Matches { get; set; }
    public int KeyMatches { get; set; }
    public int PlayersMaxed { get; set; }
    public double Seconds { get; set; }
}

/// <summary>落盘结构：按 yyyy-MM-dd 分天 + 最近一次运行的模块 id。</summary>
public sealed class DailyStatsData
{
    public Dictionary<string, DayStat> Days { get; set; } = new();
    public string LastMode { get; set; } = "";
}

/// <summary>
/// 每日汇总（本地 JSON，不上传）：首页「今日」看板与「回到上次模块」的数据源。
///   · 每秒的统计快照经 <see cref="Observe"/> 折算成增量累加（会话计数器重置时自动归零基线），
///     崩溃/强杀最多丢最近 <see cref="FlushInterval"/> 的数据；
///   · 会话结束调用 <see cref="EndSession"/> 立即落盘；
///   · 只保留最近 <see cref="KeepDays"/> 天，文件损坏时忽略并重建，绝不影响挂机。
/// 纯逻辑、可单测：时间由调用方传入。
/// </summary>
public sealed class DailyStatsStore
{
    public const int KeepDays = 60;
    public static readonly TimeSpan FlushInterval = TimeSpan.FromSeconds(30);
    /// <summary>两次观测间隔超过它视为休眠/卡顿，不计入运行时长。</summary>
    private static readonly TimeSpan MaxGap = TimeSpan.FromSeconds(5);

    private readonly string _path;
    private DailyStatsData _data = new();
    private bool _dirty;
    private DateTime _lastFlush = DateTime.MinValue;

    // 会话基线
    private DateTime? _sessionStart;
    private int _baseMatches, _baseKey, _baseMaxed;
    private DateTime? _lastObserve;

    public DailyStatsStore(string path)
    {
        _path = path;
        Load();
    }

    public string LastMode => _data.LastMode;

    private static string Key(DateTime d) => d.ToString("yyyy-MM-dd");

    private void Load()
    {
        try
        {
            if (!File.Exists(_path)) return;
            var d = JsonSerializer.Deserialize<DailyStatsData>(File.ReadAllText(_path));
            if (d is not null) _data = d;
            _data.Days ??= new();
        }
        catch { _data = new(); /* 损坏：从零开始，不抛 */ }
    }

    public DayStat GetDay(DateTime day)
        => _data.Days.TryGetValue(Key(day), out var s) ? s : new DayStat();

    /// <summary>最近 n 天（含今天），按时间从旧到新。</summary>
    public DayStat[] GetRecent(DateTime today, int n)
    {
        var r = new DayStat[n];
        for (int i = 0; i < n; i++) r[i] = GetDay(today.Date.AddDays(i - (n - 1)));
        return r;
    }

    /// <summary>
    /// 喂入当前会话的统计快照（Worker 回报的累计值）。返回是否有变化写入内存。
    /// sessionStart 变化 = 新会话：基线清零，避免把整段累计再算一遍。
    /// </summary>
    public void Observe(DateTime now, DateTime? sessionStart, int matches, int keyMatches, int playersMaxed, string mode)
    {
        if (sessionStart != _sessionStart)
        {
            _sessionStart = sessionStart;
            _baseMatches = _baseKey = _baseMaxed = 0;
            _lastObserve = null;
        }

        int dm = Math.Max(0, matches - _baseMatches);
        int dk = Math.Max(0, keyMatches - _baseKey);
        int dx = Math.Max(0, playersMaxed - _baseMaxed);
        _baseMatches = Math.Max(_baseMatches, matches);
        _baseKey = Math.Max(_baseKey, keyMatches);
        _baseMaxed = Math.Max(_baseMaxed, playersMaxed);

        double sec = 0;
        if (_lastObserve is { } last)
        {
            var gap = now - last;
            if (gap > TimeSpan.Zero && gap <= MaxGap) sec = gap.TotalSeconds;
        }
        _lastObserve = now;

        if (dm == 0 && dk == 0 && dx == 0 && sec <= 0 && (string.IsNullOrEmpty(mode) || mode == _data.LastMode))
            return;

        var day = _data.Days.TryGetValue(Key(now), out var s) ? s : (_data.Days[Key(now)] = new DayStat());
        day.Matches += dm;
        day.KeyMatches += dk;
        day.PlayersMaxed += dx;
        day.Seconds += sec;
        if (!string.IsNullOrEmpty(mode)) _data.LastMode = mode;
        _dirty = true;

        if (now - _lastFlush >= FlushInterval) Flush(now);
    }

    /// <summary>会话结束：落盘并清空基线（下次运行从新基线开始）。</summary>
    public void EndSession(DateTime now)
    {
        _sessionStart = null;
        _baseMatches = _baseKey = _baseMaxed = 0;
        _lastObserve = null;
        Flush(now);
    }

    public void Flush(DateTime now)
    {
        if (!_dirty) return;
        try
        {
            var cutoff = Key(now.Date.AddDays(-KeepDays));
            foreach (var k in _data.Days.Keys.Where(k => string.CompareOrdinal(k, cutoff) < 0).ToList())
                _data.Days.Remove(k);
            Directory.CreateDirectory(Path.GetDirectoryName(_path)!);
            string tmp = _path + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(_data));
            File.Move(tmp, _path, overwrite: true);
            _dirty = false;
            _lastFlush = now;
        }
        catch { /* 写盘失败只丢汇总，不影响挂机；下次继续尝试 */ }
    }
}
