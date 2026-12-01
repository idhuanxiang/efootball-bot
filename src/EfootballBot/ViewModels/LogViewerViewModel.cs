using System.Text.RegularExpressions;
using EfootballBot.Core;
using EfootballBot.Core.UI;

namespace EfootballBot.ViewModels;

/// <summary>历史日志页的一行（已解析、已过滤）。</summary>
public sealed record LogLine(string? Time, string? Tag, string Body, LogLevel Level, bool Plain);

/// <summary>一次日志读取的结果：文件总行数、过滤前条数、实际要渲染的行。</summary>
public sealed record LogReadResult(long TotalLines, int Total, List<LogLine> Items);

/// <summary>
/// 历史日志页的 ViewModel：持有过滤档 / 搜索词 / 加载代号，并把文件解析放在这里。
/// 页面（LogViewerPage）只负责把 <see cref="ReadAsync"/> 的结果画成控件，不再自己攒状态。
/// </summary>
public sealed class LogViewerViewModel
{
    /// <summary>Debug 级会话日志可达数十万行；只读末尾一段，内存与渲染都可控。</summary>
    public const int MaxLoadedLines = 5000;

    private static readonly Regex YamlLogLineRegex = new(
        @"^- \{time: ""(?<t>.*?)"", level: ""(?<l>.*?)"", msg: ""(?<m>.*)""\}\s*$",
        RegexOptions.Compiled);

    private int _loadGeneration;

    /// <summary>当前过滤档：All / Key / Warn。</summary>
    public string Filter { get; private set; } = "All";

    /// <summary>当前搜索词（已去首尾空白，不区分大小写匹配正文）。</summary>
    public string Search { get; private set; } = string.Empty;

    public void SetFilter(string? mode) => Filter = mode is "Key" or "Warn" ? mode : "All";

    public void SetSearch(string? text) => Search = (text ?? string.Empty).Trim();

    /// <summary>开始一次加载：返回本次代号，落地前用它判断是否已被新请求取代。</summary>
    public int BeginLoad() => ++_loadGeneration;

    public bool IsCurrent(int generation) => generation == _loadGeneration;

    public static Task<LogReadResult> ReadAsync(string path, string filter, string search)
        => Task.Run(() => Read(path, filter, search));

    private static LogReadResult Read(string path, string filter, string search)
    {
        var tail = LogFormat.ReadTail(path, MaxLoadedLines, out long totalLines);
        var items = new List<LogLine>(tail.Length);
        int total = 0;
        foreach (var raw in tail)
        {
            var m = YamlLogLineRegex.Match(raw);
            string msg;
            LogLevel lv;
            string? yamlTime = null;
            if (m.Success)
            {
                yamlTime = m.Groups["t"].Value;
                lv = LogFormat.ParseFileLevel(m.Groups["l"].Value);
                msg = m.Groups["m"].Value.Replace("\\\"", "\"").Replace("\\\\", "\\");
            }
            else
            {
                msg = raw;
                lv = LogFormat.GuessLegacyLevel(raw);
            }
            total++;
            if (!LogFormat.Passes(msg, lv, filter)) continue;
            if (search.Length > 0 && !msg.Contains(search, StringComparison.OrdinalIgnoreCase)) continue;

            var pm = LogFormat.PrefixRegex.Match(msg);
            if (pm.Success)
            {
                string t = yamlTime is not null && yamlTime.Length >= 19
                    ? yamlTime.Substring(11, 8)
                    : pm.Groups["t"].Value;
                items.Add(new LogLine(t, pm.Groups["tag"].Value, pm.Groups["rest"].Value, lv, false));
            }
            else if (yamlTime is not null)
            {
                string t = yamlTime.Length >= 19 ? yamlTime.Substring(11, 8) : yamlTime;
                items.Add(new LogLine(t, null, msg, lv, false));
            }
            else
            {
                items.Add(new LogLine(null, null, msg, lv, true));
            }
        }
        return new LogReadResult(totalLines, total, items);
    }
}
