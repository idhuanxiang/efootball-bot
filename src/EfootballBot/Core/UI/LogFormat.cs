using System.IO;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using EfootballBot.Core;

namespace EfootballBot.Core.UI;

/// <summary>
/// 日志行的统一排版与过滤（运行日志、历史日志共用）。
///
/// 这些规则原本长在 MainWindow 里，历史日志页拆成独立 UserControl 后两处都要用：
/// 复制一份必然分叉，所以下沉成无状态的静态helper。颜色跟随主题资源，调用点不写色值。
/// </summary>
public static class LogFormat
{
    /// <summary>日志行头：[时间] [模块前缀] 正文。多行正文用 Singleline 让 `.*` 跨行。</summary>
    public static readonly Regex PrefixRegex = new(
        @"^\[(?<t>\d{2}:\d{2}:\d{2})\]\s*(?<tag>\[[^\]]+\])?\s*(?<rest>.*)$",
        RegexOptions.Compiled | RegexOptions.Singleline);

    /// <summary>里程碑：能说明「流程走到哪一步」的 Info 级日志。引擎启停与界面切换都是 Info，
    /// 只按级别筛会让「仅关键流程」把它们一起藏掉——档位名字就成了假的。</summary>
    private static readonly Regex MilestoneRegex = new(
        @"界面：|比赛结束|球员满级|\[启动\]|\[停止\]|挂机已停止",
        RegexOptions.Compiled);

    /// <summary>主题资源画笔：Application 未建好或 key 缺失时回落到同色系统画笔，
    /// 绝不抛 NullReferenceException / KeyNotFoundException（单测与早期调用无 Application）。</summary>
    private static Brush ResourceBrush(string key, Brush fallback)
        => Application.Current?.TryFindResource(key) as Brush ?? fallback;

    private static Brush Ok => ResourceBrush("Success", Brushes.MediumSeaGreen);
    private static Brush Bad => ResourceBrush("Danger", Brushes.Red);
    private static Brush Warn => ResourceBrush("Warning", Brushes.Orange);
    private static Brush Info => ResourceBrush("LogInfo", Brushes.WhiteSmoke);
    private static Brush TimeFg => ResourceBrush("LogTime", Brushes.SlateGray);
    private static Brush Muted => ResourceBrush("TextMuted", Brushes.Gray);

    public static Brush LevelBrush(LogLevel lv) => lv switch
    {
        LogLevel.Success => Ok,
        LogLevel.Warn => Warn,
        LogLevel.Error => Bad,
        _ => Info,
    };

    /// <summary>正文配色：Info 级里两类「看着有信息量、实际每轮都一样的行」压到次级灰——
    /// 按键动作流水与周期指标——让界面切换、开赛终场、引擎启停这些里程碑从一屏同色文字里跳出来。
    /// Warn/Error/Success 永远用自己的颜色，不参与弱化。</summary>
    public static Brush BodyBrush(LogLevel lv, string? tag, string body)
    {
        if (lv != LogLevel.Info) return LevelBrush(lv);
        return IsRoutine(body) || IsTechnicalTag(tag) ? Muted : Info;
    }

    /// <summary>[时间] / [模块前缀] / 正文三段分色，自动换行。</summary>
    public static TextBlock BuildLine(string time, string? tag, string rest, LogLevel lv)
    {
        var tb = new TextBlock { TextWrapping = TextWrapping.Wrap, LineHeight = 18 };
        tb.Inlines.Add(new Run($"[{time}] ") { Foreground = TimeFg });
        if (!string.IsNullOrEmpty(tag))
            tb.Inlines.Add(new Run($"{tag} ") { Foreground = Muted });
        tb.Inlines.Add(new Run(rest) { Foreground = BodyBrush(lv, tag, rest) });
        return tb;
    }

    /// <summary>机械流水判定：所有模块的按键日志都是「手柄 A：<目标>」形状（见 MatchActionExecutor），
    /// 一局下来成百上千条，是日志噪音的主体。</summary>
    public static bool IsRoutine(string body)
        => body.StartsWith("手柄 ", StringComparison.Ordinal);

    /// <summary>周期指标类标签：性能分段耗时、侧车往返、OCR 原文都是排障时才看的数字，
    /// 常驻面板只需弱化显示，不必和流程节点抢亮度。</summary>
    public static bool IsTechnicalTag(string? tag)
        => tag is "[性能]" or "[sidecar 耗时]" or "[sidecar]" or "[OCR原文]";

    public static bool IsMilestone(string msg) => MilestoneRegex.IsMatch(msg);

    public static bool PassesLevel(LogLevel lv, string mode) => mode switch
    {
        "Key" => lv is LogLevel.Success or LogLevel.Warn or LogLevel.Error,
        "Warn" => lv is LogLevel.Warn or LogLevel.Error,
        _ => true,
    };

    /// <summary>带文案的过滤判定：「仅关键流程」= Success/Warn/Error + 里程碑；其余档位与级别一致。</summary>
    public static bool Passes(string msg, LogLevel lv, string mode)
        => PassesLevel(lv, mode)
           || (mode == "Key" && lv == LogLevel.Info && IsMilestone(msg));

    /// <summary>YAML 级别标签 → 显示级别（与 FileLogger.WriteYamlLine 的写出对应）。</summary>
    public static LogLevel ParseFileLevel(string tag) => tag?.Trim().ToUpperInvariant() switch
    {
        "OK" => LogLevel.Success,
        "WARN" or "WARNING" => LogLevel.Warn,
        "ERROR" or "FATAL" => LogLevel.Error,
        "DEBUG" => LogLevel.Debug,
        _ => LogLevel.Info,
    };

    /// <summary>旧版 .txt/.log 行内级别标记猜测（无 YAML level 字段时兜底）。</summary>
    public static LogLevel GuessLegacyLevel(string line)
    {
        if (line.Contains("[ERROR]")) return LogLevel.Error;
        if (line.Contains("[WARN]")) return LogLevel.Warn;
        if (line.Contains("[OK]")) return LogLevel.Success;
        if (line.Contains("[DEBUG]")) return LogLevel.Debug;
        return LogLevel.Info;
    }

    /// <summary>
    /// 单遍读日志尾部（P2-19）：流式逐行读，定长环形队列只保留最后 maxLines 行。
    /// 相比旧实现（数一遍总行数 + 再读一遍）少扫一整个文件；几十万行的 Debug 日志从
    /// 两次 O(n) 变成一次，且内存只与 maxLines 有关。
    /// </summary>
    public static string[] ReadTail(string path, int maxLines, out long totalLines)
    {
        totalLines = 0;
        int cap = Math.Max(1, maxLines);
        var ring = new Queue<string>(cap + 1);
        using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
        using var sr = new StreamReader(fs, global::System.Text.Encoding.UTF8,
            detectEncodingFromByteOrderMarks: true, bufferSize: 64 * 1024);
        string? line;
        while ((line = sr.ReadLine()) is not null)
        {
            totalLines++;
            if (ring.Count == cap) ring.Dequeue();
            ring.Enqueue(line);
        }
        return ring.ToArray();
    }
}
