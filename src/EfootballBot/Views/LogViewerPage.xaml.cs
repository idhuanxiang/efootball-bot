using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Media;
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
        // 行控件由虚拟化按需生成：ItemsSource 只给数据（LogLine），TextBlock 在容器实现时才由模板建出，
        // 不再一次性 new 出 5000 个 TextBlock。
        LogFileContent.ItemTemplate = BuildLogRowTemplate();
        // W7：主题切换后已物化行的颜色不跟随（RenderLogRow 取的是当时的画笔实例）；
        // Loaded/Unloaded 成对订阅，页面常驻可视树、只挂一次，不会重复订阅。
        Loaded += OnLogViewerPageLoaded;
        Unloaded += OnLogViewerPageUnloaded;
    }

    /// <summary>日志行模板：一个自动换行的 TextBlock，Inlines 在 DataContext 落定时按行数据重建。</summary>
    private static DataTemplate BuildLogRowTemplate()
    {
        var tbFactory = new FrameworkElementFactory(typeof(TextBlock));
        tbFactory.SetValue(TextBlock.TextWrappingProperty, TextWrapping.Wrap);
        tbFactory.SetValue(TextBlock.LineHeightProperty, 18.0);
        // Recycling 复用时容器不重建，只换 DataContext：初次实现走 Loaded，在 Loaded 里再挂实例 DataContextChanged
        //（FrameworkElement 没有 DataContextChangedEvent 这个静态路由事件字段，不能 AddHandler，只能实例订阅）。
        tbFactory.AddHandler(FrameworkElement.LoadedEvent, new RoutedEventHandler(OnLogRowLoaded));
        return new DataTemplate(typeof(LogLine)) { VisualTree = tbFactory };
    }

    private static void OnLogRowLoaded(object sender, RoutedEventArgs e)
    {
        if (sender is not TextBlock tb) return;
        // 先 -= 再 +=：Loaded 在容器重实现时可能再触发，避免同一处理挂两次。
        tb.DataContextChanged -= OnLogRowDataContextChanged;
        tb.DataContextChanged += OnLogRowDataContextChanged;
        RenderLogRow(tb);
    }

    private static void OnLogRowDataContextChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (sender is TextBlock tb) RenderLogRow(tb);
    }

    /// <summary>
    /// 按当前行数据重建 Inlines。分段与配色与 <see cref="LogFormat.BuildLine"/> 逐字一致
    /// （[时间] / [模块前缀] / 正文三段分色；Plain 行整行按级别着色），只是创建时机从
    /// “加载时全量”改成“虚拟化实现该行时”。
    /// </summary>
    private static void RenderLogRow(TextBlock tb)
    {
        tb.Inlines.Clear();
        if (tb.DataContext is not LogLine line) return;
        if (line.Plain)
        {
            tb.Inlines.Add(new Run(line.Body) { Foreground = LogFormat.LevelBrush(line.Level) });
            return;
        }
        tb.Inlines.Add(new Run($"[{line.Time}] ")
        {
            Foreground = Application.Current?.TryFindResource("LogTime") as Brush ?? LogFormat.LevelBrush(line.Level)
        });
        if (!string.IsNullOrEmpty(line.Tag))
            tb.Inlines.Add(new Run($"{line.Tag} ")
            {
                Foreground = Application.Current?.TryFindResource("TextMuted") as Brush ?? LogFormat.LevelBrush(line.Level)
            });
        tb.Inlines.Add(new Run(line.Body) { Foreground = LogFormat.BodyBrush(line.Level, line.Tag, line.Body) });
    }

    private void OnLogViewerPageLoaded(object sender, RoutedEventArgs e)
    {
        ThemeManager.ThemeApplied -= RefreshVisibleLogRows;
        ThemeManager.ThemeApplied += RefreshVisibleLogRows;
    }

    private void OnLogViewerPageUnloaded(object sender, RoutedEventArgs e)
    {
        ThemeManager.ThemeApplied -= RefreshVisibleLogRows;
    }

    /// <summary>
    /// W7：主题切换后重渲已物化的可见行（RenderLogRow 按当前资源取画笔，旧行不会跟主题走；
    /// 未物化的行在虚拟化实现时按新主题渲染，不用全量重建）。
    /// </summary>
    private void RefreshVisibleLogRows()
    {
        if (LogFileContent is null || !IsLoaded) return;
        foreach (var tb in FindVisualChildren<TextBlock>(LogFileContent))
            if (tb.DataContext is LogLine)
                RenderLogRow(tb);
    }

    private static IEnumerable<T> FindVisualChildren<T>(DependencyObject root) where T : DependencyObject
    {
        int count = VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T typed) yield return typed;
            foreach (var sub in FindVisualChildren<T>(child)) yield return sub;
        }
    }

    /// <summary>把配置里的过滤档灌进下拉，不触发回写。</summary>
    public void LoadFilterFromConfig(string mode)
    {
        _vm.SetFilter(mode);
        _applyingConfig = true;
        CmbHistoryLogFilter.SelectedIndex = _vm.Filter switch { "Key" => 1, "Warn" => 2, _ => 0 };
        _applyingConfig = false;
    }

    /// <summary>上次建好的文件列表快照（文件名|长度|最后写时间）：目录没变时不重建。</summary>
    private string? _lastLogFileListKey;

    public void RefreshLogFileList()
    {
        try
        {
            if (!Directory.Exists(FileLogger.LogDir))
            {
                _lastLogFileListKey = null;
                CmbLogFiles.Items.Clear();
                LogFileStatus.Text = "日志目录不存在（尚未产生日志）";
                LogFileContent.ItemsSource = null;
                return;
            }
            var files = new[] { "*.yml", "*.log", "*.txt" }
                .SelectMany(p => Directory.GetFiles(FileLogger.LogDir, p))
                .Distinct(StringComparer.OrdinalIgnoreCase)
                .Select(f => new FileInfo(f))
                .OrderByDescending(f => f.CreationTime)
                .ToList();

            // 未变不重建：每次进日志页 OnEnter 都会调一次（切页淡入窗口内）。
            // 旧实现先 Items.Clear 再重建，必触发 SelectionChanged → LoadLogFile
            // 全量重读当前日志尾部并重置 ItemsSource，白耗一次淡入窗口；
            // 目录快照没变时列表与选中项都还有效，直接返回，内容原样保留。
            string key = string.Join("\n", files.Select(f => $"{f.Name}|{f.Length}|{f.LastWriteTimeUtc.Ticks}"));
            if (key == _lastLogFileListKey && CmbLogFiles.Items.Count > 0) return;

            // W6：重建前记下选中项——重进时快照常因当前日志变长而失效，无条件选回当前日志
            // 会把正在看的旧文件换掉。
            string? selectedPath = CmbLogFiles.SelectedItem is ComboBoxItem prevSel
                && prevSel.Tag is string prevPath ? prevPath : null;

            CmbLogFiles.Items.Clear();
            if (files.Count == 0)
            {
                _lastLogFileListKey = key;
                LogFileStatus.Text = "暂无日志文件";
                LogFileContent.ItemsSource = null;
                return;
            }

            foreach (var f in files)
            {
                string sizeText = f.Length >= 1024 * 1024
                    ? $"{f.Length / (1024.0 * 1024.0):F1} MB"
                    : $"{Math.Max(1, f.Length / 1024)} KB";
                CmbLogFiles.Items.Add(new ComboBoxItem { Content = $"{f.Name}（{sizeText}）", Tag = f.FullName });
            }
            _lastLogFileListKey = key;

            // W6：仍在列表里就恢复重建前的选中；被删/轮转则回落到下面的当前日志。
            if (!string.IsNullOrEmpty(selectedPath))
            {
                var prev = CmbLogFiles.Items.Cast<ComboBoxItem>()
                    .FirstOrDefault(ci => string.Equals((string)ci.Tag, selectedPath, StringComparison.OrdinalIgnoreCase));
                if (prev is not null)
                {
                    CmbLogFiles.SelectedItem = prev;
                    return;
                }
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
        // 旧内容留到新数据就绪才撤：await 之前先置空，切过滤档/搜索时会闪空。
        // 只让最后一次加载落地：期间用户切走时 IsCurrent(gen) 为假，旧内容原样保留。
        int gen = _vm.BeginLoad();   // 连续切换文件/筛选档时，只让最后一次加载落地
        try
        {
            if (!File.Exists(path))
            {
                LogFileStatus.Text = "文件不存在";
                LogFileContent.ItemsSource = null;
                return;
            }

            // Debug 级 8 小时会话的日志文件可达数十万行，ReadToEnd 全量渲染会内存暴涨 +
            // UI 冻结——恰是远程排障最需要打开的时刻。只取末尾一段（VM 单遍流式读取）。
            LogFileStatus.Text = $"{path} | 正在读取…";
            var parsed = await LogViewerViewModel.ReadAsync(path, _vm.Filter, _vm.Search);
            if (!_vm.IsCurrent(gen)) return;   // 期间用户已切到别的文件
            LogFileContent.ItemsSource = null;
            long skip = Math.Max(0, parsed.TotalLines - LogViewerViewModel.MaxLoadedLines);

            // 只交数据：行控件由 ItemTemplate 在虚拟化实现可见行时按需生成。
            LogFileContent.ItemsSource = parsed.Items;

            int totalCount = parsed.Total;
            int shown = parsed.Items.Count;
            LogFileStatus.Text = skip > 0
                ? $"{path} | 末尾 {shown}/{totalCount} 条日志（过滤后），文件共 {parsed.TotalLines} 行"
                : $"{path} | {shown}/{totalCount} 条日志";
        }
        catch (Exception ex)
        {
            // W9：期间用户已切到别的文件时，别清空新文件的内容（与成功路径同一 IsCurrent 守卫）。
            if (!_vm.IsCurrent(gen)) return;
            LogFileStatus.Text = $"读取失败：{ex.Message}";
            LogFileContent.ItemsSource = null;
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
