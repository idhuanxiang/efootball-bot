using System.IO;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace EfootballBot.Core.System;

/// <summary>某一天的累计挂机数据。</summary>
public sealed class DayStat
{
    public int Matches { get; set; }
    public int KeyMatches { get; set; }
    public int PlayersMaxed { get; set; }
    public double Seconds { get; set; }
    [JsonExtensionData]
    public Dictionary<string, JsonElement>? Extra { get; set; }
}

/// <summary>落盘结构：按 yyyy-MM-dd 分天 + 最近一次运行的模块 id。</summary>
public sealed class DailyStatsData
{
    public Dictionary<string, DayStat> Days { get; set; } = new();
    public string LastMode { get; set; } = "";
    [JsonExtensionData]
    public Dictionary<string, JsonElement>? Extra { get; set; }
}

/// <summary>
/// 每日汇总（本地 JSON，不上传）：首页「今日」看板与「回到上次模块」的数据源。
///   · 每秒的统计快照经 <see cref="Observe"/> 折算成增量累加（会话计数器重置时自动归零基线），
///     正常可写时，崩溃/强杀最多丢最近 <see cref="FlushInterval"/> 的数据；
///   · 会话结束调用 <see cref="EndSession"/> 立即落盘；
///   · 只保留最近 <see cref="KeepDays"/> 天，文件无法读取时保留原文件，离线增量留在内存等待重试，不影响挂机。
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
    private DailyStatsData _pending = new();
    private bool _dirty;
    private bool _hasRead;
    private DateTime _nextReadRetryUtc;
    private DateTime _lastFlushAttempt = DateTime.MinValue;

    // 会话基线
    private DateTime? _sessionStart;
    private int _baseMatches, _baseKey, _baseMaxed;
    private DateTime? _lastObserve;

    public DailyStatsStore(string path)
    {
        _path = Path.GetFullPath(path);
        TryRefreshForDisplay();
    }

    public string LastMode
    {
        get { TryRefreshForDisplay(); return _data.LastMode; }
    }

    private static string Key(DateTime d) => d.ToString("yyyy-MM-dd");

    private bool TryRead(out DailyStatsData snapshot)
    {
        snapshot = new();
        try
        {
            using var doc = JsonDocument.Parse(File.ReadAllText(_path));
            if (doc.RootElement.ValueKind != JsonValueKind.Object
                || !doc.RootElement.TryGetProperty("Days", out var days)
                || days.ValueKind != JsonValueKind.Object)
                return false;
            var loaded = doc.RootElement.Deserialize<DailyStatsData>();
            if (loaded?.Days == null || loaded.Days.Values.Any(day => day is null || !double.IsFinite(day.Seconds)))
                return false;
            loaded.LastMode ??= "";
            snapshot = loaded;
            return true;
        }
        catch (FileNotFoundException) { return true; }
        catch (DirectoryNotFoundException) { return true; }
        catch (IOException) { return false; }
        catch (UnauthorizedAccessException) { return false; }
        catch (JsonException) { return false; }
    }

    private void TryRefreshForDisplay()
    {
        if (_hasRead || DateTime.UtcNow < _nextReadRetryUtc) return;
        _nextReadRetryUtc = DateTime.UtcNow.AddSeconds(1);
        if (!TryRead(out var snapshot)) return;
        MergePendingInto(snapshot);
        _data = snapshot;
        _hasRead = true;
    }

    private static void Accumulate(DailyStatsData data, string key, int matches, int keyMatches, int playersMaxed, double seconds)
    {
        if (!data.Days.TryGetValue(key, out var day))
            data.Days[key] = day = new DayStat();
        day.Matches += matches;
        day.KeyMatches += keyMatches;
        day.PlayersMaxed += playersMaxed;
        day.Seconds += seconds;
    }

    private void MergePendingInto(DailyStatsData snapshot)
    {
        foreach (var (key, day) in _pending.Days)
            Accumulate(snapshot, key, day.Matches, day.KeyMatches, day.PlayersMaxed, day.Seconds);
        if (!string.IsNullOrEmpty(_pending.LastMode)) snapshot.LastMode = _pending.LastMode;
    }

    public DayStat GetDay(DateTime day)
    {
        TryRefreshForDisplay();
        return _data.Days.TryGetValue(Key(day), out var s) ? s : new DayStat();
    }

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

        if (dm > 0 || dk > 0 || dx > 0 || sec > 0 || (!string.IsNullOrEmpty(mode) && mode != _data.LastMode))
        {
            var key = Key(now);
            Accumulate(_data, key, dm, dk, dx, sec);
            Accumulate(_pending, key, dm, dk, dx, sec);
            if (!string.IsNullOrEmpty(mode))
                _pending.LastMode = _data.LastMode = mode;
            _dirty = true;
        }

        // 即使本次没有新增量，仍在正常周期重试之前未写出的增量。
        if (_dirty && now - _lastFlushAttempt >= FlushInterval) Flush(now);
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
        _lastFlushAttempt = now;
        string? tmp = null;
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(_path)!);

            // 同一份统计的已升级实例串行提交。每次重读并合并增量，
            // 不把打开时的旧快照盖回去；锁文件不能删除，否则 Unix 上并行进程
            // 可能锁住不同 inode。
            using var writerLock = new FileStream(_path + ".lock", FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
            if (!TryRead(out var snapshot)) return;
            MergePendingInto(snapshot);

            var cutoff = Key(now.Date.AddDays(-KeepDays));
            foreach (var k in snapshot.Days.Keys.Where(k => string.CompareOrdinal(k, cutoff) < 0).ToList())
                snapshot.Days.Remove(k);

            tmp = _path + "." + Guid.NewGuid().ToString("N") + ".tmp";
            using (var stream = new FileStream(tmp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                JsonSerializer.Serialize(stream, snapshot);
                stream.Flush(flushToDisk: true);
            }

            File.Move(tmp, _path, overwrite: true);
            _data = snapshot;
            _pending = new DailyStatsData();
            _dirty = false;
            _hasRead = true;
        }
        catch (IOException) { /* 保留原文件和内存增量，下次重试 */ }
        catch (UnauthorizedAccessException) { /* 保留原文件和内存增量，下次重试 */ }
        finally
        {
            if (tmp is not null)
            {
                try { File.Delete(tmp); }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
        }
    }
}
