using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Input;
using EfootballBot.Core.System;
using EfootballBot.Core.Logging;
using EfootballBot.Core.UI;
using EfootballBot.Core.Vision;

namespace EfootballBot;

public partial class MainWindow
{
    // ---------------- 日志 / 统计 ----------------

    // 代码颜色改为运行时从 Application 资源读取（跟随主题）
    private static Brush BrushOk => (Brush)Application.Current.Resources["Success"];
    private static Brush BrushBad => (Brush)Application.Current.Resources["Danger"];
    private static Brush BrushIdle => (Brush)Application.Current.Resources["EnvDotIdle"];
    private static Brush BrushWarn => (Brush)Application.Current.Resources["Warning"];
    private static Brush BrushLogInfo => (Brush)Application.Current.Resources["LogInfo"];
    // 日志分段配色（跟随主题，保证浅色与深色主题下都清晰可读）
    private static Brush BrushLogTime => (Brush)Application.Current.Resources["LogTime"];
    // 模块前缀（[我的联赛] / [启动]）用次级灰：它是每行都一样的常量，不该跟正文抢注意力
    private static Brush BrushLogTag => (Brush)Application.Current.Resources["TextMuted"];
    // 机械流水（「手柄 A：右下角下一步」这类每轮一条）同样压到次级灰
    private static Brush BrushLogRoutine => (Brush)Application.Current.Resources["TextMuted"];

    private ScrollViewer? _logScrollViewer;
    private int _copyLogBadgeSeq;

    internal static readonly System.Text.RegularExpressions.Regex LogPrefixRegex = new(
        @"^\[(?<t>\d{2}:\d{2}:\d{2})\]\s*(?<tag>\[[^\]]+\])?\s*(?<rest>.*)$",
        System.Text.RegularExpressions.RegexOptions.Compiled | System.Text.RegularExpressions.RegexOptions.Singleline);

    private static Brush LevelBrush(LogLevel lv) => lv switch
    {
        LogLevel.Success => BrushOk,
        LogLevel.Warn => BrushWarn,
        LogLevel.Error => BrushBad,
        _ => BrushLogInfo,
    };

    /// <summary>运行日志与日志历史共用的三段分色行：[时间] / [模块前缀] / 正文按级别，自动换行。
    /// 正文配色走 <see cref="BodyBrush"/>：信息级里的机械流水与周期指标弱化，里程碑与告警保持醒目。
    /// </summary>
    private static TextBlock BuildLogLine(string time, string? tag, string rest, LogLevel lv)
    {
        var tb = new TextBlock { TextWrapping = TextWrapping.Wrap, LineHeight = 18 };
        tb.Inlines.Add(new Run($"[{time}] ") { Foreground = BrushLogTime });
        if (!string.IsNullOrEmpty(tag))
            tb.Inlines.Add(new Run($"{tag} ") { Foreground = BrushLogTag });
        tb.Inlines.Add(new Run(rest) { Foreground = BodyBrush(lv, tag, rest) });
        return tb;
    }

    /// <summary>正文配色：Info 级里两类「看着有信息量、实际每轮都一样的行」压到次级灰——
    /// 按键动作流水与周期指标——让界面切换、开赛终场、引擎启停这些里程碑从一屏同色文字里跳出来。
    /// Warn/Error/Success 永远用自己的颜色，不参与弱化。</summary>
    private static Brush BodyBrush(LogLevel lv, string? tag, string body)
    {
        if (lv != LogLevel.Info) return LevelBrush(lv);
        return IsRoutineLog(body) || IsTechnicalTag(tag) ? BrushLogRoutine : BrushLogInfo;
    }

    /// <summary>机械流水判定：所有模块的按键日志都是「手柄 A：<目标>」形状（见 MatchActionExecutor），
    /// 一局下来成百上千条，是日志噪音的主体。</summary>
    internal static bool IsRoutineLog(string body)
        => body.StartsWith("手柄 ", StringComparison.Ordinal);

    /// <summary>周期指标类标签：性能分段耗时、侧车往返、OCR 原文都是排障时才看的数字，
    /// 常驻面板只需弱化显示，不必和流程节点抢亮度。</summary>
    internal static bool IsTechnicalTag(string? tag)
        => tag is "[性能]" or "[sidecar 耗时]" or "[sidecar]" or "[OCR原文]";

    private static string ExtractLogBlockText(TextBlock tb)
        => tb.Inlines.Count > 0
            ? string.Concat(tb.Inlines.OfType<Run>().Select(r => r.Text))
            : tb.Text;

    private static T? FindVisualChild<T>(DependencyObject root) where T : DependencyObject
    {
        int count = VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T typed) return typed;
            var sub = FindVisualChild<T>(child);
            if (sub is not null) return sub;
        }
        return null;
    }

    private bool ShouldAutoScrollLogs()
    {
        _logScrollViewer ??= FindVisualChild<ScrollViewer>(LogList);
        if (_logScrollViewer is null) return true;
        return _logScrollViewer.ScrollableHeight <= 1
            || _logScrollViewer.VerticalOffset >= _logScrollViewer.ScrollableHeight - 24;
    }

    private bool PersistConfigSafe(string context = "保存配置")
    {
        if (_cfg is null) return false;
        try
        {
            // 跨进程字段保护：在互斥锁内回读 DisabledPadDevs 与 GamePaths 并写盘，消除 TOCTOU 竞态。
            _cfg.SavePreservingCrossProcessFields();
            return true;
        }
        catch (Exception ex)
        {
            AppendLog($"[配置] {context}失败：{ex.Message}", LogLevel.Warn);
            return false;
        }
    }

    private void AppendLogError(string uiMessage, Exception ex)
    {
        try
        {
            string detail = ex.ToString();
            if (ex.InnerException is not null)
                detail += $"\n → 内部异常：{ex.InnerException.GetType().Name}: {ex.InnerException.Message}\n{ex.InnerException.StackTrace}";
            FileLogger.Instance.Write($"{uiMessage}\n{detail}", LogLevel.Error);
        }
        catch { }

        string concise = $"{uiMessage}（详情见日志文件）";
        if (!LogPrefixRegex.IsMatch(concise))
            concise = $"[{DateTime.Now:HH:mm:ss}] {concise}";
        lock (_logBuffer)
        {
            _logBuffer.Enqueue((concise, LogLevel.Error));
            while (_logBuffer.Count > 300) _logBuffer.Dequeue();
        }
        TrackMonitorEvent(concise);
        TrackRecentEvent(concise, LogLevel.Error);
        if (PassesLogFilter(concise, LogLevel.Error, _runtimeLogFilter))
            AppendLogItem(concise, LogLevel.Error);
    }

    private void AppendLog(string msg, LogLevel lv)
    {
        // GUI 侧日志全部落盘（v1.1.19 修复）：此前 AppendLog 只写 UI 控件，"正在启动 Worker"、
        // "启动失败：Worker 进程已退出"等关键行从未进入日志文件——用户回传 logs 后 GUI 侧故障
        // 完全不可见（2026-10-13 用户 logs.rar：7 个空白会话无法定位）。Worker 转发事件的直写
        // 已移除，统一由这里落盘，避免双写。
        try { FileLogger.Instance.Write(msg, lv); } catch { }
        if (lv == LogLevel.Debug) return; // 默认不显示调试级（文件日志仍全量）
        string displayMsg = LogPrefixRegex.IsMatch(msg) ? msg : $"[{DateTime.Now:HH:mm:ss}] {msg}";
        // 回放缓存（与显示上限同步 300 条）：切换过滤档时按当前档重渲，被隐藏的条目不丢失
        lock (_logBuffer)
        {
            _logBuffer.Enqueue((displayMsg, lv));
            while (_logBuffer.Count > 300) _logBuffer.Dequeue();
        }
        TrackMonitorEvent(displayMsg);
        TrackRecentEvent(displayMsg, lv);
        if (!PassesLogFilter(displayMsg, lv, _runtimeLogFilter)) return;
        AppendLogItem(displayMsg, lv);
    }

    /// <summary>应用内显示过滤档：All=全部 / Key=仅关键流程（Success+Warn+Error）/ Warn=仅报错与提醒（Warn+Error）。仅影响 UI，文件日志全量。</summary>
    private string _runtimeLogFilter = "All";

    /// <summary>日志历史查看器的显示过滤档（与运行日志同款三档，选择持久化到配置）。</summary>
    private string _historyLogFilter = "All";

    private readonly Queue<(string Msg, LogLevel Lv)> _logBuffer = new();

    internal static bool PassesLogFilter(LogLevel lv, string mode) => mode switch
    {
        "Key" => lv is LogLevel.Success or LogLevel.Warn or LogLevel.Error,
        "Warn" => lv is LogLevel.Warn or LogLevel.Error,
        _ => true,
    };

    /// <summary>里程碑：能说明「流程走到哪一步」的 Info 级日志。引擎启停与界面切换都是 Info，
    /// 只按级别筛会让「仅关键流程」把它们一起藏掉——档位名字就成了假的。</summary>
    private static readonly System.Text.RegularExpressions.Regex MilestoneLogRegex = new(
        @"界面：|比赛结束|球员满级|\[启动\]|\[停止\]|挂机已停止",
        System.Text.RegularExpressions.RegexOptions.Compiled);

    internal static bool IsMilestoneLog(string msg) => MilestoneLogRegex.IsMatch(msg);

    /// <summary>带文案的过滤判定：「仅关键流程」= Success/Warn/Error + 里程碑；其余档位与级别一致。</summary>
    internal static bool PassesLogFilter(string msg, LogLevel lv, string mode)
        => PassesLogFilter(lv, mode)
           || (mode == "Key" && lv == LogLevel.Info && IsMilestoneLog(msg));

    // ---------------- 监控页动态（比赛完成 / 球员满级，从日志流提取） ----------------

    /// <summary>稳定业务日志串：所有模块的完赛/满级日志必含其一（Worker 侧微信推送另有独立事件线）。</summary>
    private static readonly System.Text.RegularExpressions.Regex MonitorEventRegex = new(
        @"一场关键比赛结束|一场比赛结束|球员满级",
        System.Text.RegularExpressions.RegexOptions.Compiled);

    private readonly Queue<MonitorEventRow> _monitorEvents = new();
    private readonly object _monitorEventsLock = new();

    private void TrackMonitorEvent(string msg)
    {
        var m = MonitorEventRegex.Match(msg);
        if (!m.Success) return;
        string kind = m.Value switch
        {
            "一场关键比赛结束" => "关键比赛",
            "一场比赛结束" => "比赛完成",
            _ => "球员满级",
        };
        string text = msg;
        var p = LogPrefixRegex.Match(msg);
        if (p.Success)
            text = $"{p.Groups["tag"].Value} {p.Groups["rest"].Value}".Trim();
        lock (_monitorEventsLock)
        {
            _monitorEvents.Enqueue(new MonitorEventRow(DateTime.Now, kind, text));
            while (_monitorEvents.Count > 50) _monitorEvents.Dequeue();
        }
    }

    /// <summary>监控页：最近 n 条运行日志（GUI 回放缓存，Debug 级不在其中）。HTTP 线程调用。</summary>
    internal IReadOnlyList<MonitorLogRow> GetRecentLogs(int n)
    {
        lock (_logBuffer)
        {
            var list = new List<MonitorLogRow>();
            foreach (var (msg, lv) in _logBuffer.Skip(Math.Max(0, _logBuffer.Count - n)))
            {
                string time = "", text = msg;
                var m = LogPrefixRegex.Match(msg);
                if (m.Success)
                {
                    time = m.Groups["t"].Value;
                    text = $"{m.Groups["tag"].Value} {m.Groups["rest"].Value}".Trim();
                }
                list.Add(new MonitorLogRow(time, lv.ToString(), text));
            }
            return list;
        }
    }

    /// <summary>监控页：比赛/满级动态列表（最近 50 条）。HTTP 线程调用。</summary>
    internal IReadOnlyList<MonitorEventRow> GetMonitorEvents()
    {
        lock (_monitorEventsLock) return _monitorEvents.ToList();
    }

    // 连续重复行合并：挂机时「手柄 A：右下角下一步：立刻点」这类行每秒一条，几分钟就把
    // 面板刷满，真正有用的「进场 / 终场 / 卡住」被顶上去看不见。显示层把连续相同的行并成
    // 「… ×12」并把时间戳更新为最后一次；文件日志不合并（排障要看完整时间序列）。
    private const int LogMergeWindowSeconds = 4;

    /// <summary>面板行数上限：贴底跟随时保持 300 行；用户上翻阅读时放宽到一倍，
    /// 免得正在看的那几行被新日志从顶上抽走。</summary>
    private const int LogPanelMaxItems = 300;

    private string _logMergeKey = "";
    private int _logMergeCount;
    private DateTime _logMergeAt = DateTime.MinValue;
    private TextBlock? _logMergeBlock;
    private Run? _logMergeTimeRun;
    private Run? _logMergeCountRun;

    // 上翻阅读期间新到的条数（只算真正新增的行，合并计数不算）
    private int _logUnread;

    private void ResetLogMerge()
    {
        _logMergeBlock = null;
        _logMergeKey = "";
        _logMergeCount = 0;
    }

    private void TrimLogItems(int limit)
    {
        while (LogList.Items.Count > limit) LogList.Items.RemoveAt(0);
    }

    private void UpdateLogEmptyHint()
    {
        if (LogEmptyHint is null || LogList is null) return;
        LogEmptyHint.Visibility = LogList.Items.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>同步「回到最新」浮层：贴底时隐藏并清零未读；上翻时显示未读条数。</summary>
    private void UpdateLogJumpBadge()
    {
        if (BtnLogJump is null || LogList is null) return;
        bool atBottom = ShouldAutoScrollLogs();
        if (atBottom) _logUnread = 0;
        BtnLogJump.Content = _logUnread > 0 ? $"↓ {_logUnread} 条新日志" : "↓ 回到最新";
        BtnLogJump.Visibility = atBottom ? Visibility.Collapsed : Visibility.Visible;
    }

    private void LogList_ScrollChanged(object sender, ScrollChangedEventArgs e)
    {
        // 内容增长、视口变化、用户滚动才需要重新判断；纯布局微调不重复算
        if (e.ExtentHeightChange == 0 && e.VerticalChange == 0 && e.ViewportHeightChange == 0) return;
        UpdateLogJumpBadge();
    }

    private void BtnLogJump_Click(object sender, RoutedEventArgs e)
    {
        // 回来时顺手把上翻期间多留的行收回到常规上限，再回到最后一条
        TrimLogItems(LogPanelMaxItems);
        _logUnread = 0;
        if (LogList.Items.Count > 0) LogList.ScrollIntoView(LogList.Items[LogList.Items.Count - 1]);
        UpdateLogJumpBadge();
    }

    private void AppendLogItem(string msg, LogLevel lv)
    {
        bool autoScroll = ShouldAutoScrollLogs();
        var m = LogPrefixRegex.Match(msg);
        string time = m.Success ? m.Groups["t"].Value : DateTime.Now.ToString("HH:mm:ss");
        string tag = m.Success ? m.Groups["tag"].Value : "";
        string body = m.Success ? m.Groups["rest"].Value : msg;

        // 与上一条同级别、同文案、且在合并窗口内 → 只累加计数，不新增行
        if (_logMergeBlock is not null
            && _logMergeKey == $"{lv}|{tag}|{body}"
            && (DateTime.Now - _logMergeAt).TotalSeconds <= LogMergeWindowSeconds
            && LogList.Items.Contains(_logMergeBlock))
        {
            _logMergeAt = DateTime.Now;
            _logMergeCount++;
            if (_logMergeTimeRun is not null) _logMergeTimeRun.Text = $"[{time}] ";
            if (_logMergeCountRun is not null) _logMergeCountRun.Text = $"  ×{_logMergeCount}";
            _logMergeBlock.ToolTip =
                $"同一提示在 {LogMergeWindowSeconds} 秒内出现了 {_logMergeCount} 次，已折叠成一行；完整时间序列见日志文件。";
            if (!autoScroll)
            {
                _logUnread++;
                UpdateLogJumpBadge();
            }
            return;
        }

        var tb = new TextBlock { TextWrapping = TextWrapping.Wrap, LineHeight = 18 };
        var timeRun = new Run($"[{time}] ") { Foreground = BrushLogTime };
        tb.Inlines.Add(timeRun);
        if (!string.IsNullOrEmpty(tag))
            tb.Inlines.Add(new Run($"{tag} ") { Foreground = BrushLogTag });
        tb.Inlines.Add(new Run(body) { Foreground = BodyBrush(lv, tag, body) });
        // 合并计数单独一段：颜色比正文更弱，折叠后整行仍像一条「流水」而不是正文被改写
        var countRun = new Run(string.Empty) { Foreground = BrushLogTime };
        tb.Inlines.Add(countRun);

        LogList.Items.Add(tb);
        TrimLogItems(autoScroll ? LogPanelMaxItems : LogPanelMaxItems * 2);
        UpdateLogEmptyHint();
        if (autoScroll)
        {
            LogList.ScrollIntoView(tb);
        }
        else
        {
            _logUnread++;
            UpdateLogJumpBadge();
        }

        _logMergeKey = $"{lv}|{tag}|{body}";
        _logMergeCount = 1;
        _logMergeAt = DateTime.Now;
        _logMergeBlock = tb;
        _logMergeTimeRun = timeRun;
        _logMergeCountRun = countRun;
    }

    private void CmbRuntimeLogFilter_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        // XAML 的 SelectedIndex=0 在 InitializeComponent 期间即触发，此时 _cfg/LogList 尚未就绪
        if (_cfg is null || LogList is null || _loadingConfig) return;
        _runtimeLogFilter = CmbRuntimeLogFilter.SelectedIndex switch
        {
            1 => "Key",
            2 => "Warn",
            _ => "All",
        };
        _cfg.RuntimeLogFilter = _runtimeLogFilter;
        PersistConfigSafe("保存运行日志过滤设置");
        // 切档即时生效：从回放缓存重渲（切回「全部」可看到此前被隐藏的日志）
        (string Msg, LogLevel Lv)[] snapshot;
        lock (_logBuffer) snapshot = _logBuffer.ToArray();
        LogList.Items.Clear();
        ResetLogMerge();
        foreach (var (msg, lv) in snapshot)
            if (PassesLogFilter(msg, lv, _runtimeLogFilter))
                AppendLogItem(msg, lv);
        // 重渲后回到最新一条：切档时用户要的是「从现在起只看这几档」，不是停留在旧位置
        if (LogList.Items.Count > 0)
            LogList.ScrollIntoView(LogList.Items[LogList.Items.Count - 1]);
        _logUnread = 0;
        UpdateLogEmptyHint();
        UpdateLogJumpBadge();
    }

    /// <summary>
    /// 「最近错误」点击（P2-20）：把右侧运行日志的过滤档切到「报错与提醒」。
    /// 旧实现这行字只是死的文本，用户要自己找下拉、再翻——排障第一步就卡住。
    /// 不跳页：运行日志就在右栏，切档后现场日志立刻只剩 Warn/Error。
    /// </summary>
    private void StError_Click(object sender, MouseButtonEventArgs e)
    {
        if (string.IsNullOrWhiteSpace(StError.Text)) return;
        // 2 = Warn（只显示 Warn+Error），与 CmbRuntimeLogFilter 的档位顺序一致
        if (CmbRuntimeLogFilter.Items.Count > 2) CmbRuntimeLogFilter.SelectedIndex = 2;
    }

    private void BtnClearLog_Click(object sender, RoutedEventArgs e)
    {
        lock (_logBuffer) _logBuffer.Clear();
        LogList.Items.Clear();
        ResetLogMerge();
        _logUnread = 0;
        UpdateLogEmptyHint();
        UpdateLogJumpBadge();
    }

    private async void BtnCopyLog_Click(object sender, RoutedEventArgs e)
    {
        var lines = LogList.Items.OfType<TextBlock>().Select(ExtractLogBlockText).ToArray();
        if (lines.Length == 0) return;
        await CopyTextWithFeedbackAsync(string.Join(Environment.NewLine, lines));
    }

    private async void LogList_MouseDoubleClick(object sender, MouseButtonEventArgs e)
    {
        if (LogList.SelectedItem is not TextBlock tb) return;
        string text = ExtractLogBlockText(tb);
        if (string.IsNullOrEmpty(text)) return;
        await CopyTextWithFeedbackAsync(text);
    }

    private async Task CopyTextWithFeedbackAsync(string text)
    {
        try { Clipboard.SetText(text); } catch { return; }
        int seq = ++_copyLogBadgeSeq;
        BtnCopyLog.Content = "已复制";
        await Task.Delay(1500);
        if (_copyLogBadgeSeq == seq)
            BtnCopyLog.Content = "复制";
    }

    private void BtnOpenLogFolder_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            Directory.CreateDirectory(FileLogger.LogDir);
            _ = OpenPathAsync(FileLogger.LogDir);
        }
        catch (Exception ex)
        {
            AppendLog($"打开日志文件夹失败：{ex.Message}", LogLevel.Error);
        }
    }

    // ---------------- 历史日志查看器 ----------------

    private static readonly System.Text.RegularExpressions.Regex YamlLogLineRegex = new(
        @"^- \{time: ""(?<t>.*?)"", level: ""(?<l>.*?)"", msg: ""(?<m>.*)""\}\s*$",
        System.Text.RegularExpressions.RegexOptions.Compiled);

    private void RefreshLogFileList()
    {
        try
        {
            CmbLogFiles.Items.Clear();
            if (!Directory.Exists(FileLogger.LogDir))
            {
                LogFileStatus.Text = "日志目录不存在（尚未产生日志）";
                LogFileContent.Items.Clear();
                return;
            }
            var files = new[] { "*.yml", "*.log", "*.txt" }
                .SelectMany(p => Directory.GetFiles(FileLogger.LogDir, p))
                .Distinct(StringComparer.OrdinalIgnoreCase)
                .Select(f => new FileInfo(f))
                .OrderByDescending(f => f.CreationTime)
                .ToList();

            if (files.Count == 0)
            {
                LogFileStatus.Text = "暂无日志文件";
                LogFileContent.Items.Clear();
                return;
            }

            foreach (var f in files)
            {
                string sizeText = f.Length >= 1024 * 1024
                    ? $"{f.Length / (1024.0 * 1024.0):F1} MB"
                    : $"{Math.Max(1, f.Length / 1024)} KB";
                CmbLogFiles.Items.Add(new ComboBoxItem { Content = $"{f.Name}（{sizeText}）", Tag = f.FullName });
            }

            // 默认选中当前活跃日志
            string current = FileLogger.Instance.CurrentLogPath;
            if (!string.IsNullOrEmpty(current))
            {
                var match = CmbLogFiles.Items.Cast<ComboBoxItem>()
                    .FirstOrDefault(ci => (string)ci.Tag == current);
                if (match is not null) CmbLogFiles.SelectedItem = match;
                else CmbLogFiles.SelectedIndex = 0;
            }
            else
            {
                CmbLogFiles.SelectedIndex = 0;
            }
        }
        catch (Exception ex)
        {
            AppendLog($"刷新日志列表失败：{ex.Message}", LogLevel.Error);
        }
    }

    private void CmbLogFiles_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (CmbLogFiles.SelectedItem is not ComboBoxItem ci) return;
        string path = (string)ci.Tag;
        LoadLogFile(path);
    }

    private string _historyLogSearch = "";

    private void TxtHistoryLogSearch_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (LogFileContent is null || CmbLogFiles is null || _loadingConfig) return;
        _historyLogSearch = TxtHistoryLogSearch.Text.Trim();
        if (CmbLogFiles.SelectedItem is ComboBoxItem ci && ci.Tag is string path)
            LoadLogFile(path);
    }

    private void CmbHistoryLogFilter_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        // XAML 的 SelectedIndex=0 在 InitializeComponent 期间即触发，此时控件尚未就绪
        if (LogFileContent is null || CmbLogFiles is null || _loadingConfig) return;
        _historyLogFilter = CmbHistoryLogFilter.SelectedIndex switch
        {
            1 => "Key",
            2 => "Warn",
            _ => "All",
        };
        _cfg.HistoryLogFilter = _historyLogFilter;
        PersistConfigSafe("保存历史日志过滤设置");
        // 当前已加载的文件按新档重渲
        if (CmbLogFiles.SelectedItem is ComboBoxItem ci && ci.Tag is string path)
            LoadLogFile(path);
    }

    /// <summary>YAML 级别标签 → 显示级别（与 FileLogger.WriteYamlLine 的写出对应）。</summary>
    private static LogLevel ParseFileLevel(string tag) => tag?.Trim().ToUpperInvariant() switch
    {
        "OK" => LogLevel.Success,
        "WARN" or "WARNING" => LogLevel.Warn,
        "ERROR" or "FATAL" => LogLevel.Error,
        "DEBUG" => LogLevel.Debug,
        _ => LogLevel.Info,
    };

    /// <summary>旧版 .txt/.log 行内级别标记猜测（无 YAML level 字段时兜底）。</summary>
    private static LogLevel GuessLegacyLevel(string line)
    {
        if (line.Contains("[ERROR]")) return LogLevel.Error;
        if (line.Contains("[WARN]")) return LogLevel.Warn;
        if (line.Contains("[OK]")) return LogLevel.Success;
        if (line.Contains("[DEBUG]")) return LogLevel.Debug;
        return LogLevel.Info;
    }

    private int _logLoadGen;

    private async void LoadLogFile(string path)
    {
        LogFileContent.Items.Clear();
        int gen = ++_logLoadGen;   // 连续切换文件/筛选档时，只让最后一次加载落地
        try
        {
            if (!File.Exists(path))
            {
                LogFileStatus.Text = "文件不存在";
                return;
            }

            // Debug 级 8 小时会话的日志文件可达数十万行，ReadToEnd 全量渲染会内存暴涨 +
            // UI 冻结——恰是远程排障最需要打开的时刻。只取末尾一段。
            // P2-19：旧实现"先数总行数 → 再回读尾部"= 两遍全文件扫描；这里改成单遍流式读取，
            // 用一个定长环形队列只保留最后 N 行（内存恒定，大文件也只扫一次）。
            const int MaxLoadedLines = 5000;
            string filterVal = _historyLogFilter;
            string searchVal = _historyLogSearch;
            LogFileStatus.Text = $"{path} | 正在读取…";
            // 文件扫描 + 正则解析放后台：避免 5000 行 ~10000 次正则匹配阻塞 UI 线程
            var parsed = await Task.Run(() =>
            {
                var tail = ReadLogTail(path, MaxLoadedLines, out long totalLines);
                var items = new List<(string? Time, string? Tag, string Body, LogLevel Level, bool Plain)>(tail.Length);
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
                        lv = ParseFileLevel(m.Groups["l"].Value);
                        msg = m.Groups["m"].Value.Replace("\\\"", "\"").Replace("\\\\", "\\");
                    }
                    else
                    {
                        msg = raw;
                        lv = GuessLegacyLevel(raw);
                    }
                    total++;
                    if (!PassesLogFilter(msg, lv, filterVal)) continue;
                    if (searchVal.Length > 0 && !msg.Contains(searchVal, StringComparison.OrdinalIgnoreCase)) continue;

                    var pm = LogPrefixRegex.Match(msg);
                    if (pm.Success)
                    {
                        string t = yamlTime is not null && yamlTime.Length >= 19
                            ? yamlTime.Substring(11, 8)
                            : pm.Groups["t"].Value;
                        items.Add((t, pm.Groups["tag"].Value, pm.Groups["rest"].Value, lv, false));
                    }
                    else if (yamlTime is not null)
                    {
                        string t = yamlTime.Length >= 19 ? yamlTime.Substring(11, 8) : yamlTime;
                        items.Add((t, null, msg, lv, false));
                    }
                    else
                    {
                        items.Add((null, null, msg, lv, true));
                    }
                }
                return (totalLines, total, items);
            });
            if (gen != _logLoadGen) return;   // 期间用户已切到别的文件
            long skip = Math.Max(0, parsed.totalLines - MaxLoadedLines);

            foreach (var it in parsed.items)
            {
                TextBlock tb;
                if (!it.Plain)
                {
                    tb = BuildLogLine(it.Time!, it.Tag, it.Body, it.Level);
                }
                else
                {
                    tb = new TextBlock { TextWrapping = TextWrapping.Wrap, LineHeight = 18 };
                    tb.Inlines.Add(new Run(it.Body) { Foreground = LevelBrush(it.Level) });
                }
                LogFileContent.Items.Add(tb);
            }

            int totalCount = parsed.total;
            int shown = parsed.items.Count;
            LogFileStatus.Text = skip > 0
                ? $"{path} | 末尾 {totalCount}/{parsed.totalLines} 条日志（大文件仅载入末尾 {MaxLoadedLines} 行）"
                : $"{path} | {shown}/{totalCount} 条日志";
        }
        catch (Exception ex)
        {
            LogFileStatus.Text = $"读取失败：{ex.Message}";
        }
    }

    /// <summary>
    /// 单遍读日志尾部（P2-19）：流式逐行读，定长环形队列只保留最后 maxLines 行。
    /// 相比旧实现（数一遍总行数 + 再读一遍）少扫一整个文件；几十万行的 Debug 日志从
    /// 两次 O(n) 变成一次，且内存只与 maxLines 有关。
    /// </summary>
    internal static string[] ReadLogTail(string path, int maxLines, out long totalLines)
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

    private void BtnRefreshLogs_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig();
        RefreshLogFileList();
    }

    private void BtnDeleteLog_Click(object sender, RoutedEventArgs e)
    {
        if (CmbLogFiles.SelectedItem is not ComboBoxItem ci) return;
        string path = (string)ci.Tag;

        if (path == FileLogger.Instance.CurrentLogPath)
        {
            EfootballBot.Views.AppDialog.Info(this, "无法删除", "当前正在写入的日志文件不能删除。");
            return;
        }

        if (!EfootballBot.Views.AppDialog.Confirm(this, "确认删除", $"确定要删除 {ci.Content} 吗？", "删除", "取消", danger: true))
            return;

        try
        {
            File.Delete(path);
            RefreshLogFileList();
        }
        catch (Exception ex)
        {
            AppendLog($"删除日志失败：{ex.Message}", LogLevel.Error);
        }
    }
}


