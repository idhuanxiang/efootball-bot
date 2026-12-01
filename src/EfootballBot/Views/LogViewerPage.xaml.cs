using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Input;
using EfootballBot.Core;
using EfootballBot.Core.Logging;
using EfootballBot.Core.UI;
using EfootballBot.ViewModels;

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
    private readonly LogViewerViewModel _vm = new();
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
        _vm.SetFilter(mode);
        _applyingConfig = true;
        CmbHistoryLogFilter.SelectedIndex = _vm.Filter switch { "Key" => 1, "Warn" => 2, _ => 0 };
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

    private System.Windows.Threading.DispatcherTimer? _searchDebounce;

    private void TxtHistoryLogSearch_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_applyingConfig || LogFileContent is null || CmbLogFiles is null) return;
        _searchDebounce ??= new System.Windows.Threading.DispatcherTimer
        {
            Interval = TimeSpan.FromMilliseconds(150),
        };
        _searchDebounce.Stop();
        _searchDebounce.Tick -= OnSearchDebounceTick;
        _searchDebounce.Tick += OnSearchDebounceTick;
        _searchDebounce.Start();
    }

    private void OnSearchDebounceTick(object? sender, EventArgs e)
    {
        _searchDebounce?.Stop();
        if (_applyingConfig || LogFileContent is null || CmbLogFiles is null) return;
        _vm.SetSearch(TxtHistoryLogSearch.Text);
        if (CmbLogFiles.SelectedItem is ComboBoxItem ci && ci.Tag is string path)
            LoadLogFile(path);
    }

    private void CmbHistoryLogFilter_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        // XAML 的 SelectedIndex=0 在 InitializeComponent 期间即触发，此时委托尚未注入
        if (_applyingConfig || LogFileContent is null || CmbLogFiles is null) return;
        _vm.SetFilter(CmbHistoryLogFilter.SelectedIndex switch
        {
            1 => "Key",
            2 => "Warn",
            _ => "All",
        });
        PersistFilter?.Invoke(_vm.Filter);
        // 当前已加载的文件按新档重渲
        if (CmbLogFiles.SelectedItem is ComboBoxItem ci && ci.Tag is string path)
            LoadLogFile(path);
    }

    private async void LoadLogFile(string path)
    {
        LogFileContent.Items.Clear();
        int gen = _vm.BeginLoad();   // 连续切换文件/筛选档时，只让最后一次加载落地
        try
        {
            if (!File.Exists(path))
            {
                LogFileStatus.Text = "文件不存在";
                return;
            }

            // Debug 级 8 小时会话的日志文件可达数十万行，ReadToEnd 全量渲染会内存暴涨 +
            // UI 冻结——恰是远程排障最需要打开的时刻。只取末尾一段（VM 单遍流式读取）。
            LogFileStatus.Text = $"{path} | 正在读取…";
            var parsed = await LogViewerViewModel.ReadAsync(path, _vm.Filter, _vm.Search);
            if (!_vm.IsCurrent(gen)) return;   // 期间用户已切到别的文件
            long skip = Math.Max(0, parsed.TotalLines - LogViewerViewModel.MaxLoadedLines);

            foreach (var it in parsed.Items)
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

            int totalCount = parsed.Total;
            int shown = parsed.Items.Count;
            LogFileStatus.Text = skip > 0
                ? $"{path} | 末尾 {totalCount}/{parsed.TotalLines} 条日志（大文件仅载入末尾 {LogViewerViewModel.MaxLoadedLines} 行）"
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

    /// <summary>页面级快捷键：Ctrl+F 聚焦搜索框，F5 刷新文件列表。</summary>
    private void Page_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.F && Keyboard.Modifiers == ModifierKeys.Control)
        {
            TxtHistoryLogSearch.Focus();
            TxtHistoryLogSearch.SelectAll();
            e.Handled = true;
        }
        else if (e.Key == Key.F5)
        {
            BtnRefreshLogs_Click(sender, e);
            e.Handled = true;
        }
    }

    private void TxtHistoryLogSearch_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape) return;
        TxtHistoryLogSearch.Clear();
        e.Handled = true;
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
