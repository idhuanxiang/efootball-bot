using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using EfootballBot.Core;
using EfootballBot.Core.Logging;
using EfootballBot.Core.UI;

namespace EfootballBot.Views;

/// <summary>
/// 历史日志查看器（从 MainWindow 拆出的独立页面）。
///
/// 页面自己持有「过滤档 / 搜索词 / 加载代号」这些只属于本页的状态；
/// 跨页能力（写运行日志、打开路径、保存配置）通过四个委托注入，页面不引用 MainWindow，
/// 宽度、主题与宿主保持同一套资源。
/// </summary>
public partial class LogViewerPage : UserControl
{
    private static readonly Regex YamlLogLineRegex = new(
        @"^- \{time: ""(?<t>.*?)"", level: ""(?<l>.*?)"", msg: ""(?<m>.*)""\}\s*$",
        RegexOptions.Compiled);

    private string _filter = "All";
    private string _search = "";
    private int _loadGen;
    private bool _applyingConfig;

    /// <summary>写一条 GUI 日志（文件 + 运行日志 / 首页事件）。</summary>
    public Action<string, LogLevel>? LogMessage { get; set; }

    /// <summary>用系统默认方式打开路径（日志目录）。</summary>
    public Func<string, Task>? OpenPath { get; set; }

    /// <summary>把界面当前设置回写到配置（刷新按钮先落盘再重读文件列表）。</summary>
    public Action? SaveUiToConfig { get; set; }

    /// <summary>持久化历史日志过滤档（由宿主写 _cfg.HistoryLogFilter 并安全落盘）。</summary>
    public Action<string>? PersistFilter { get; set; }

    public LogViewerPage()
    {
        InitializeComponent();
    }

    /// <summary>把配置里的过滤档灌进下拉，不触发回写。</summary>
    public void LoadFilterFromConfig(string mode)
    {
        _filter = mode is "Key" or "Warn" ? mode : "All";
        _applyingConfig = true;
        CmbHistoryLogFilter.SelectedIndex = _filter switch { "Key" => 1, "Warn" => 2, _ => 0 };
        _applyingConfig = false;
    }

    public void RefreshLogFileList()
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
            LogMessage?.Invoke($"刷新日志列表失败：{ex.Message}", LogLevel.Error);
        }
    }

    private void CmbLogFiles_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (CmbLogFiles.SelectedItem is not ComboBoxItem ci) return;
        string path = (string)ci.Tag;
        LoadLogFile(path);
    }

    private void TxtHistoryLogSearch_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_applyingConfig || LogFileContent is null || CmbLogFiles is null) return;
        _search = TxtHistoryLogSearch.Text.Trim();
        if (CmbLogFiles.SelectedItem is ComboBoxItem ci && ci.Tag is string path)
            LoadLogFile(path);
    }

    private void CmbHistoryLogFilter_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        // XAML 的 SelectedIndex=0 在 InitializeComponent 期间即触发，此时委托尚未注入
        if (_applyingConfig || LogFileContent is null || CmbLogFiles is null) return;
        _filter = CmbHistoryLogFilter.SelectedIndex switch
        {
            1 => "Key",
            2 => "Warn",
            _ => "All",
        };
        PersistFilter?.Invoke(_filter);
        // 当前已加载的文件按新档重渲
        if (CmbLogFiles.SelectedItem is ComboBoxItem ci && ci.Tag is string path)
            LoadLogFile(path);
    }

    private async void LoadLogFile(string path)
    {
        LogFileContent.Items.Clear();
        int gen = ++_loadGen;   // 连续切换文件/筛选档时，只让最后一次加载落地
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
            string filterVal = _filter;
            string searchVal = _search;
            LogFileStatus.Text = $"{path} | 正在读取…";
            // 文件扫描 + 正则解析放后台：避免 5000 行 ~10000 次正则匹配阻塞 UI 线程
            var parsed = await Task.Run(() =>
            {
                var tail = LogFormat.ReadTail(path, MaxLoadedLines, out long totalLines);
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
                        lv = LogFormat.ParseFileLevel(m.Groups["l"].Value);
                        msg = m.Groups["m"].Value.Replace("\\\"", "\"").Replace("\\\\", "\\");
                    }
                    else
                    {
                        msg = raw;
                        lv = LogFormat.GuessLegacyLevel(raw);
                    }
                    total++;
                    if (!LogFormat.Passes(msg, lv, filterVal)) continue;
                    if (searchVal.Length > 0 && !msg.Contains(searchVal, StringComparison.OrdinalIgnoreCase)) continue;

                    var pm = LogFormat.PrefixRegex.Match(msg);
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
            if (gen != _loadGen) return;   // 期间用户已切到别的文件
            long skip = Math.Max(0, parsed.totalLines - MaxLoadedLines);

            foreach (var it in parsed.items)
            {
                TextBlock tb;
                if (!it.Plain)
                {
                    tb = LogFormat.BuildLine(it.Time!, it.Tag, it.Body, it.Level);
                }
                else
                {
                    tb = new TextBlock { TextWrapping = TextWrapping.Wrap, LineHeight = 18 };
                    tb.Inlines.Add(new Run(it.Body) { Foreground = LogFormat.LevelBrush(it.Level) });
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

    private void BtnRefreshLogs_Click(object sender, RoutedEventArgs e)
    {
        SaveUiToConfig?.Invoke();
        RefreshLogFileList();
    }

    private void BtnOpenLogFolder_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            Directory.CreateDirectory(FileLogger.LogDir);
            _ = OpenPath?.Invoke(FileLogger.LogDir);
        }
        catch (Exception ex)
        {
            LogMessage?.Invoke($"打开日志文件夹失败：{ex.Message}", LogLevel.Error);
        }
    }

    private void BtnDeleteLog_Click(object sender, RoutedEventArgs e)
    {
        if (CmbLogFiles.SelectedItem is not ComboBoxItem ci) return;
        string path = (string)ci.Tag;

        if (path == FileLogger.Instance.CurrentLogPath)
        {
            AppDialog.Info(Window.GetWindow(this), "无法删除", "当前正在写入的日志文件不能删除。");
            return;
        }

        if (!AppDialog.Confirm(Window.GetWindow(this), "确认删除", $"确定要删除 {ci.Content} 吗？", "删除", "取消", danger: true))
            return;

        try
        {
            File.Delete(path);
            RefreshLogFileList();
        }
        catch (Exception ex)
        {
            LogMessage?.Invoke($"删除日志失败：{ex.Message}", LogLevel.Error);
        }
    }
}
