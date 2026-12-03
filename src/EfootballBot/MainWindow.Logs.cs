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
    // #1 同款写法（见 Core/UI/LogFormat.cs）：Application 未建好或 key 缺失时回落到同色系统画笔，
    // 绝不抛 NullReferenceException / KeyNotFoundException（单测与早期调用无 Application）。
    private static Brush ResourceBrush(string key, Brush fallback)
        => Application.Current?.TryFindResource(key) as Brush ?? fallback;
    private static Brush BrushOk => ResourceBrush("Success", Brushes.MediumSeaGreen);
    private static Brush BrushBad => ResourceBrush("Danger", Brushes.Red);
    private static Brush BrushIdle => ResourceBrush("EnvDotIdle", Brushes.Gray);
    private static Brush BrushWarn => ResourceBrush("Warning", Brushes.Orange);
    private static Brush BrushLogInfo => ResourceBrush("LogInfo", Brushes.WhiteSmoke);
    // 日志分段配色（跟随主题，保证浅色与深色主题下都清晰可读）
    private static Brush BrushLogTime => ResourceBrush("LogTime", Brushes.SlateGray);
    // 模块前缀（[我的联赛] / [启动]）用次级灰：它是每行都一样的常量，不该跟正文抢注意力
    private static Brush BrushLogTag => ResourceBrush("TextMuted", Brushes.Gray);

    private ScrollViewer? _logScrollViewer;

    // 模板重建会换掉 LogList 里面的 ScrollViewer，??= 永不刷新会让旧实例残值一直用下去
    // （IsScrollAtBottom 读旧偏移、ScrollToEnd 滚旧实例），每次用之前复核 IsLoaded，失效就重新查找。
    private ScrollViewer? GetLogScrollViewer()
    {
        if (_logScrollViewer is not { IsLoaded: true })
            _logScrollViewer = FindVisualChild<ScrollViewer>(LogList);
        return _logScrollViewer;
    }
    private int _copyLogBadgeSeq;

    // 日志行排版与过滤的实现在 Core/UI/LogFormat（历史日志页拆出去后两处共用）。
    // 这里保留同名门面，运行日志与既有单测都不用改。
    internal static readonly System.Text.RegularExpressions.Regex LogPrefixRegex = LogFormat.PrefixRegex;

    private static Brush BodyBrush(LogLevel lv, string? tag, string body)
        => LogFormat.BodyBrush(lv, tag, body);

    internal static bool IsRoutineLog(string body) => LogFormat.IsRoutine(body);

    internal static bool IsTechnicalTag(string? tag) => LogFormat.IsTechnicalTag(tag);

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

    private bool _logFollowTail = true;

    private bool IsScrollAtBottom()
    {
        _logScrollViewer = GetLogScrollViewer();
        if (_logScrollViewer is null) return true;
        // 跟随判定阈值与 ScrollViewerHelper.NearBottomThreshold 同源（40px）：
        // 原 24px 与 helper 的 40px 打架，上翻 24–40px 区间新行会把人拽回底部。
        return _logScrollViewer.ScrollableHeight <= 1
            || _logScrollViewer.VerticalOffset >= _logScrollViewer.ScrollableHeight - ScrollViewerHelper.NearBottomThreshold;
    }

    private void ScrollLogsToBottom()
    {
        _logScrollViewer = GetLogScrollViewer();
        _logScrollViewer?.ScrollToEnd();
        Dispatcher.BeginInvoke(global::System.Windows.Threading.DispatcherPriority.Background, new Action(() =>
        {
            if (!_logFollowTail || LogList is null || !LogList.IsVisible) return;
            _logScrollViewer = GetLogScrollViewer();
            _logScrollViewer?.ScrollToEnd();
        }));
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
        if (PassesLiveLogFilter(concise, LogLevel.Error))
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
        if (!PassesLiveLogFilter(displayMsg, lv)) return;
        AppendLogItem(displayMsg, lv);
    }

    /// <summary>应用内显示过滤档：All=全部 / Key=仅关键流程（Success+Warn+Error）/ Warn=仅报错与提醒（Warn+Error）。仅影响 UI，文件日志全量。</summary>
    private string _runtimeLogFilter = "All";

    private readonly Queue<(string Msg, LogLevel Lv)> _logBuffer = new();

    internal static bool PassesLogFilter(LogLevel lv, string mode) => LogFormat.PassesLevel(lv, mode);

    internal static bool IsMilestoneLog(string msg) => LogFormat.IsMilestone(msg);

    private string _liveLogSearch = "";
    private bool _liveLogErrorsOnly;

    /// <summary>带文案的过滤判定：「仅关键流程」= Success/Warn/Error + 里程碑；其余档位与级别一致。</summary>
    internal static bool PassesLogFilter(string msg, LogLevel lv, string mode)
        => LogFormat.Passes(msg, lv, mode);

    private bool PassesLiveLogFilter(string msg, LogLevel lv)
    {
        if (_liveLogErrorsOnly && lv is not (LogLevel.Warn or LogLevel.Error)) return false;
        if (!PassesLogFilter(msg, lv, _runtimeLogFilter)) return false;
        if (_liveLogSearch.Length > 0 && !msg.Contains(_liveLogSearch, StringComparison.OrdinalIgnoreCase)) return false;
        return true;
    }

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
    // 上一合并行自带的时间戳（从行前缀 [HH:mm:ss] 解析，当日日期；无前缀/解析失败为 null）。
    // 合并窗口按它算，不按 DateTime.Now：切过滤档/搜索重放缓存时，旧行若按 Now 算会把
    // 跨时间相同行误并成一行。
    private DateTime? _logMergeTime;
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
        _logMergeTime = null;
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

    /// <summary>同步「回到最新」浮层：跟随时隐藏并清零未读；上翻时显示未读条数。</summary>
    private void UpdateLogJumpBadge()
    {
        if (BtnLogJump is null || LogList is null) return;
        if (_logFollowTail) _logUnread = 0;
        BtnLogJump.Content = _logUnread > 0 ? $"↓ {_logUnread} 条新日志" : "↓ 回到最新";
        BtnLogJump.Visibility = _logFollowTail ? Visibility.Collapsed : Visibility.Visible;
    }

    private void LogList_ScrollChanged(object sender, ScrollChangedEventArgs e)
    {
        if (e.ExtentHeightChange == 0 && e.VerticalChange == 0 && e.ViewportHeightChange == 0) return;

        if (e.ExtentHeightChange > 0 && _logFollowTail)
        {
            // H5：动效开时不动，等 ScrollViewerHelper 的平滑滚动；减弱动态时才瞬时到底。
            // 否则平滑滚动起播时起点已等于终点、直接 return，等于没生效。
            if (!MotionGate.AnimationsEnabled)
            {
                _logScrollViewer = GetLogScrollViewer();
                _logScrollViewer?.ScrollToEnd();
            }
        }
        else if (e.ExtentHeightChange == 0 && e.VerticalChange < 0 && !IsScrollAtBottom())
        {
            // W5：只在真的离开近底区（40px）时才断开跟随——视口变大导致偏移被钳制回落、
            // 或只上滚 1px（仍在近底区内）都不该静默断开跟随。
            _logFollowTail = false;
        }
        else if (e.VerticalChange > 0 && IsScrollAtBottom())
        {
            _logFollowTail = true;
        }

        UpdateLogJumpBadge();
    }

    private void LogList_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (e.NewValue is true && _logFollowTail)
            ScrollLogsToBottom();
    }

    private void BtnLogJump_Click(object sender, RoutedEventArgs e)
    {
        _logFollowTail = true;
        // 回来时顺手把上翻期间多留的行收回到常规上限，再回到最后一条
        TrimLogItems(LogPanelMaxItems);
        _logUnread = 0;
        ScrollLogsToBottom();
        UpdateLogJumpBadge();
    }

    // W7：主题切换后运行日志行的颜色不跟随（AppendLogItem 建行时捕获了当时的画笔实例）。
    // 首次写日志时一次性挂上 ThemeManager.ThemeApplied，用既有的 RebuildLiveLogList 从回放缓存
    // 重渲（≤300 行，只在用户切主题时跑一次）；未读数原样保留，阅读位置不被打断。
    private bool _logThemeRefreshHooked;

    private void EnsureLogThemeRefreshHooked()
    {
        if (_logThemeRefreshHooked) return;
        _logThemeRefreshHooked = true;
        ThemeManager.ThemeApplied += OnThemeAppliedRefreshLiveLogs;
    }

    private void OnThemeAppliedRefreshLiveLogs()
    {
        if (LogList is null || !IsLoaded) return;
        int unread = _logUnread;
        RebuildLiveLogList();
        _logUnread = unread;
        UpdateLogJumpBadge();
    }

    private void AppendLogItem(string msg, LogLevel lv)
    {
        EnsureLogThemeRefreshHooked();
        bool autoScroll = _logFollowTail;
        var m = LogPrefixRegex.Match(msg);
        string time = m.Success ? m.Groups["t"].Value : DateTime.Now.ToString("HH:mm:ss");
        string tag = m.Success ? m.Groups["tag"].Value : "";
        string body = m.Success ? m.Groups["rest"].Value : msg;
        // 行自带的时间戳（前缀 [HH:mm:ss]，当日日期）；无前缀或解析失败时为 null，不参与合并。
        DateTime? rowTime = m.Success && TimeSpan.TryParse(m.Groups["t"].Value, out var ts)
            ? DateTime.Today.Add(ts)
            : null;

        // 与上一条同级别、同文案、且在合并窗口内 → 只累加计数，不新增行
        if (_logMergeBlock is not null
            && _logMergeKey == $"{lv}|{tag}|{body}"
            && rowTime.HasValue && _logMergeTime.HasValue
            && (rowTime.Value - _logMergeTime.Value).TotalSeconds is >= 0 and <= LogMergeWindowSeconds
            && LogList.Items.Contains(_logMergeBlock))
        {
            _logMergeTime = rowTime.Value;
            _logMergeCount++;
            if (_logMergeTimeRun is not null) _logMergeTimeRun.Text = $"{time} ";
            if (_logMergeCountRun is not null) _logMergeCountRun.Text = $"  ×{_logMergeCount}";
            _logMergeBlock.ToolTip =
                $"同一提示在 {LogMergeWindowSeconds} 秒内出现了 {_logMergeCount} 次，已折叠成一行；完整时间序列见日志文件。";
            if (autoScroll)
            {
                // 合并行只改文案、不新增项：CollectionChanged 不触发，平滑跟进收不到通知；
                // 文案换行撑高 extent 后视图会差一行，直到下一条新行才追上。这里补一次跟进
                // （extent 没变时内部直接返回，不起动画）。
                ScrollViewerHelper.RequestLogFollow(LogList);
            }
            else
            {
                _logUnread++;
                UpdateLogJumpBadge();
            }
            return;
        }

        var tb = new TextBlock { TextWrapping = TextWrapping.Wrap, LineHeight = 19 };
        if (lv is LogLevel.Warn or LogLevel.Error or LogLevel.Success)
        {
            var barBrush = lv == LogLevel.Error ? BrushBad : lv == LogLevel.Warn ? BrushWarn : BrushOk;
            tb.Inlines.Add(new Run("▎ ") { Foreground = barBrush, FontWeight = FontWeights.Bold });
        }
        var timeRun = new Run($"{time} ") { Foreground = BrushLogTime };
        tb.Inlines.Add(timeRun);
        if (!string.IsNullOrEmpty(tag))
            tb.Inlines.Add(new Run($"{tag} ") { Foreground = BrushLogTag, FontWeight = FontWeights.SemiBold });
        tb.Inlines.Add(new Run(body) { Foreground = BodyBrush(lv, tag, body) });
        // 合并计数单独一段：颜色比正文更弱，折叠后整行仍像一条「流水」而不是正文被改写
        var countRun = new Run(string.Empty) { Foreground = BrushLogTime };
        tb.Inlines.Add(countRun);

        LogList.Items.Add(tb);
        // W4：上翻阅读时暂停顶部裁剪——每来一条新日志就从顶删一行，VerticalOffset 数值不变、
        // 可视内容随之上移约一行高，正在读的那行会被一行行顶走。回到跟随时 BtnLogJump_Click
        // 已一次性 TrimLogItems(LogPanelMaxItems)，这里不再裁剪。
        if (autoScroll) TrimLogItems(LogPanelMaxItems);
        UpdateLogEmptyHint();
        if (autoScroll)
        {
            // H5：动效开时不瞬时 ScrollToEnd，由 ScrollViewerHelper 平滑跟到底
            // （新行到达时它已在 Background 优先级排好队）；减弱动态时保持原样瞬时到底。
            if (!MotionGate.AnimationsEnabled) ScrollLogsToBottom();
        }
        else
        {
            _logUnread++;
            UpdateLogJumpBadge();
        }

        _logMergeKey = $"{lv}|{tag}|{body}";
        _logMergeCount = 1;
        _logMergeTime = rowTime;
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
        RebuildLiveLogList();
    }

    private void RebuildLiveLogList()
    {
        (string Msg, LogLevel Lv)[] snapshot;
        lock (_logBuffer) snapshot = _logBuffer.ToArray();
        LogList.Items.Clear();
        ResetLogMerge();
        foreach (var (msg, lv) in snapshot)
            if (PassesLiveLogFilter(msg, lv))
                AppendLogItem(msg, lv);
        if (LogList.Items.Count > 0 && _logFollowTail)
            ScrollLogsToBottom();
        _logUnread = 0;
        UpdateLogEmptyHint();
        UpdateLogJumpBadge();
    }

    private void TxtLiveLogSearch_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (!IsLoaded) return;
        _liveLogSearch = TxtLiveLogSearch.Text.Trim();
        TxtLiveLogSearchHint.Visibility = TxtLiveLogSearch.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        StartLiveLogSearchDebounce();
    }

    // 实时日志搜索防抖：每键只重启 150ms 计时器，停稳后才全量 RebuildLiveLogList；
    // 与 SettingsSearch 的搜索防抖同款写法。
    private System.Windows.Threading.DispatcherTimer? _liveLogSearchDebounce;

    private void StartLiveLogSearchDebounce()
    {
        _liveLogSearchDebounce ??= new System.Windows.Threading.DispatcherTimer
        {
            Interval = TimeSpan.FromMilliseconds(150),
        };
        _liveLogSearchDebounce.Stop();
        _liveLogSearchDebounce.Tick -= OnLiveLogSearchDebounceTick;
        _liveLogSearchDebounce.Tick += OnLiveLogSearchDebounceTick;
        _liveLogSearchDebounce.Start();
    }

    private void OnLiveLogSearchDebounceTick(object? sender, EventArgs e)
    {
        _liveLogSearchDebounce?.Stop();
        if (!IsLoaded) return;
        RebuildLiveLogList();
    }

    private void ChkLiveLogErrorsOnly_Changed(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded) return;
        _liveLogErrorsOnly = ChkLiveLogErrorsOnly.IsChecked == true;
        RebuildLiveLogList();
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
}


