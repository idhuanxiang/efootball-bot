using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using EfootballBot.Core.Tools;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Input;
using EfootballBot.Core.Logging;
using EfootballBot.Core.System;
using EfootballBot.Core.UI;
using EfootballBot.Core.Vision;
using EfootballBot.Ipc;
using EfootballBot.Shell;

namespace EfootballBot;

public partial class MainWindow
{
    private int _previewDispatchQueued;
    /// <summary>预览复用的绘制位图：帧尺寸不变时不重新分配（每帧新建会让 900KB 缓冲反复进 LOH）。</summary>
    private WriteableBitmap? _previewWriteBmp;

    private readonly AppConfig _cfg;
    private WorkerHost? _workerHost;
    private readonly Core.Input.SmartHotkey _hotkey = new();
    private readonly DispatcherTimer _previewTimer;
    private readonly DispatcherTimer _statsTimer;
    private bool _previewOn;
    private bool _starting;
    private bool _stopping;
    private bool _autoCloseScheduled;
    private string _pendingTheme = ThemeManager.Obsidian;
    private string _pendingWorld = ThemeManager.WorldGlass;
    private string _origTheme = ThemeManager.Obsidian;
    private string _origWorld = ThemeManager.WorldGlass;
    private int _pendingTint = 50;
    private int _origTint = 50;

    // 代码颜色统一在 MainWindow.Logs.cs 定义（运行时从 Application 资源读取，跟随主题）

    /// <summary>第二个实例尝试启动时，由单实例管道回调：恢复最小化并前置本窗口。</summary>
    public void BringToFront()
    {
        Show();
        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        Activate();
        Topmost = true;
        Topmost = false;
        Focus();
    }

    /// <summary>
    /// 应用窗口材质。切换主题/外观世界后必须重新调用：<see cref="ThemeManager.ApplyTheme"/> 会把
    /// WindowBg 复原成纯色，材质就不透了。
    /// </summary>
    private void ApplyWindowAppearance(string? worldOverride = null)
    {
        if (!IsInitialized) return;
        ThemeManager.ApplyWindowBackdrop(this, _cfg.Appearance.Backdrop, worldOverride ?? _cfg.Appearance.World);
    }

    public MainWindow()
    {
        InitializeComponent();

        // 日志历史页：页面只管自己的文件列表与过滤，跨页能力由宿主注入
        PageLogViewer.LogMessage = AppendLog;
        PageLogViewer.OpenPath = path => OpenPathAsync(path);
        PageLogViewer.SaveUiToConfig = SaveUiToConfig;
        PageLogViewer.PersistFilter = mode =>
        {
            if (_cfg is null) return;
            _cfg.HistoryLogFilter = mode;
            PersistConfigSafe("保存历史日志过滤设置");
        };

        InitModuleRuns();
        _cfg = AppConfig.Load();

        // 主更新源：环境变量 > config.json 的 Update.PrimaryBaseUrl > 内置常量。
        // 必须早于任何 Updater.CheckAsync（构造尾部就会自动检查一次），否则首轮检查
        // 会按「未配置主源」跑，白白退回 GitHub。
        Updater.Configure(_cfg.Update.PrimaryBaseUrl);

        // 规范化主题与外观世界（老配置 Dark/Light/DeepBlue 回落为 Obsidian；默认 Liquid Glass）
        _cfg.Theme = ThemeManager.NormalizeTheme(_cfg.Theme);
        _cfg.Appearance.World = ThemeManager.NormalizeWorld(_cfg.Appearance.World);
        ThemeManager.ApplyGlassTint(_cfg.Appearance.GlassTint);
        ThemeManager.ApplyTheme(_cfg.Theme, _cfg.Appearance.World);

        // 窗口材质（Mica/Acrylic）：句柄就绪后才应用到 DWM；不支持的系统自动回退纯色
        SourceInitialized += (_, _) =>
        {
            try { ApplyWindowAppearance(); } catch { /* 材质失败不影响功能 */ }
        };

        LoadConfigToUi();
        InitGameMute(); // 各模块页的「挂机时静音游戏」开关回填 + 巡检计时器
        // 启动默认页固定为「更新」：在窗口显示前完成切换，避免先闪一下游戏模块。
        NavigateTo(NavMode.Home);

        // 初始化文件日志（早于 BotEngine 创建，否则第一条日志会丢失）
        FileLogger.Instance.Initialize(_cfg.FileLogEnabled, _cfg.FileLogLevel, _cfg.MaxLogFiles, _cfg.LogRetentionDays);
        // 首页版本芯片：版本号只有一个来源（程序集版本），不再在 XAML 里写死（曾长期停在 v6.2）
        // 页脚版本：Win11 世界的界面不再挂旧品牌名，只留版本号本身
        var appVer = typeof(MainWindow).Assembly.GetName().Version;
        bool isBeta = appVer is { Revision: > 0 };
        var verNumber = $"V{Updater.FormatVersion(appVer)}";
        var versionText = isBeta ? $"{verNumber} Beta" : verNumber;
        StatusBar.SetVersion(verNumber, isBeta);

        AppendLog($"[启动] 应用已就绪：{versionText}" +
            $"（{Environment.OSVersion.VersionString}）· 日志目录：{FileLogger.LogDir}", LogLevel.Info);

        // 启动后自动检查更新（不阻塞 UI）
        _ = AutoCheckUpdateOnStartupAsync();

        // 清理历史更新残留（临时下载目录/旧版 .old 备份，见 UpdateApplier.CleanupStaleArtifacts）
        _ = System.Threading.Tasks.Task.Run(UpdateApplier.CleanupStaleArtifacts);

        _previewTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(300) };
        _previewTimer.Tick += (_, _) => UpdatePreviewFrame();
        _statsTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
        _statsTimer.Tick += (_, _) => UpdateStats();
        // 首次启动尚未挂机：四格默认全隐藏（XAML 默认可见会摆着一组无意义的 0）
        ApplyStatsLayoutForMode();

        // 挂机最小化时暂停预览：帧流会让 Worker 继续按预览节奏抓帧，整夜空转太浪费
        StateChanged += (_, _) =>
        {
            if (WindowState == WindowState.Minimized)
            {
                _previewTimer.Stop();
                _dwmLayoutTimer?.Stop();
                SuspendPreviewForMinimize();
            }
            else
            {
                if (_previewOn) _previewTimer.Start();
                ResumePreviewFromMinimize();
                if (_dwmPreview is not null)
                {
                    _dwmLayoutTimer?.Start();
                    UpdateDwmPlacement(fromTimer: false);
                }
            }
        };

        Loaded += (_, _) =>
        {
            // 从未保存过主题选择 → 显示选择界面
            if (!System.IO.File.Exists(AppConfig.ConfigPath))
                ShowThemeOverlay(_cfg.Theme);
            // 左栏初始选中态：模块胶囊高亮由 Tag=Active 门控（见 App.xaml ModuleRadio），
            // 构造期走不到 NavigateTo，必须在这里补一次，否则启动后国际服胶囊不高亮
            ApplyCaptionChrome();
            // --page 深链：启动即停在指定页面（截图回归 / QA 复现）；未指定则回默认页
            if (App.StartupPage is { Length: > 0 } startupPage) ShowPage(startupPage);
            else NavigateTo(_currentNav);
            // W14：启动黑窗——上代孤儿清理与环境检测不在 Loaded 里同步跑，推迟到首帧呈现后
            // （ApplicationIdle 低于 Render，首帧先上屏）；回调内先守卫，关窗极快时直接丢弃。
            // 注意：推迟只能缩短 Loaded 阻塞，不承诺根治 2s 黑窗——2s 更可能来自冷启动 JIT +
            // 主题应用 + 首帧整窗布局，需 Loaded 前后打点真机计时定位。
            Dispatcher.BeginInvoke(DispatcherPriority.ApplicationIdle, new Action(() =>
            {
                if (IsWindowClosing || !IsLoaded) return;
                RunStartupEnvChecks();
            }));
            // 小屏 / 高 DPI 缩放兜底：确保初始窗口不超出工作区被任务栏遮挡
            var wa = SystemParameters.WorkArea;
            if (Width > wa.Width - 24) Width = Math.Max(MinWidth, wa.Width - 24);
            if (Height > wa.Height - 24) Height = Math.Max(MinHeight, wa.Height - 24);
            // 切页离开首页时停掉曲线开场动画：不让 Storyboard 在隐藏面板上残留。
            HomePanel.IsVisibleChanged += (_, e) =>
            {
                if (e.NewValue is false) StopWeekLineIntro();
            };
            // 启动只走 NavigateTo 的推迟路径一次重建：_currentNav 是 Home 时，
            // 上面 NavigateTo 已在 280ms 后经 EnterHomeStats 刷一次；这里再同步
            // 刷一次会先起播开场 #1，再被 EnterHomeStats 的 StopWeekLineIntro
            // 停掉重播 #2，两次开场都在呈现滞后里跑完。
            // 深链到别的页时 NavigateTo 不经过首页，仍需这里先填一次首页数据
            //（此时首页不可见，DrawWeekLine 的画布守卫会拦住开场，不会误播）。
            if (_currentNav != NavMode.Home) RefreshHomeStats();
            StartReadinessWatch(); // 每 5 秒刷新「游戏窗口」状态（游戏后开/中途关闭时提示不再过期）

            // 绑定全局热键（低级钩子：键盘任意键/鼠标键；单热键：第一次暂停，第二次终止）
            _hotkey.Attach(this);
            _hotkey.PauseStopTriggered += () => Dispatcher.BeginInvoke(Hotkey_PauseStop_Triggered);
            // 恢复热键此前从未订阅、功能完全失效（审查修复⑪）
            _hotkey.ResumeTriggered += () => Dispatcher.BeginInvoke(Hotkey_Resume_Triggered);
            RefreshHotkeyUi();

            StartMonitorIfEnabled();
        };

        // 环境检测在 Loaded 事件里跑：构造到此结束即界面可用（v1.1.19 远程排障心跳，
        // 区分"应用打开后卡死"与"正常打开"——后者日志必有此行）
        AppendLog("主界面就绪。", LogLevel.Info);

        // 上次运行如有崩溃转储，启动时提醒用户生成反馈包（dump 本体在 data\crash\，只留最近 3 份）
        var crashNotice = CrashReporter.RecentDumpNotice(TimeSpan.FromDays(2));
        if (crashNotice is not null)
            AppendLog(crashNotice, LogLevel.Warn);
    }

    /// <summary>游戏进程名。</summary>
    private static string ActiveProcessName => GameWindow.GlobalProcessName;

    // ---------------- WorkerHost ----------------

    private WorkerHost GetOrCreateWorkerHost()
    {
        if (_workerHost is not null) return _workerHost;
        // 事件处理器一律用局部 host 引用（审查修复）：守卫若读 _workerHost 字段，
        // 判断的是"当前"宿主而不是"触发事件"的那个宿主。启动超时弃用旧实例后
        // （_workerHost=null → 3 秒后 Dispose），旧 Worker 的迟到回调会绕过全部守卫，
        // 误 ResetButtons/解热键，甚至按旧退出原因触发自动关窗。
        var host = new WorkerHost();
        _workerHost = host;
        host.Log += (lv, msg) =>
        {
            // 落盘统一走 AppendLog（v1.1.19：GUI 侧日志全部进文件），此处只进 UI
            Dispatcher.BeginInvoke(() =>
                AppendLog(msg, Enum.TryParse<LogLevel>(lv, out var l) ? l : LogLevel.Info));
        };
        host.StatsChanged += s => Dispatcher.BeginInvoke(UpdateStats);
        // Worker 发感知摘要文本（"OCR N 词 / 检测 N 框"）+ 证据列表
        host.ScreenObserved += (screen, score, evidence) => Dispatcher.BeginInvoke(() =>
        {
            TxtScreen.Text = $"感知：{screen}（{score:F0}）";
            if (!string.IsNullOrEmpty(evidence))
                TxtScreen.Text += $"  {evidence}";
        });
        host.PreviewFrameReceived += _ =>
        {
            // 管道只带序号，帧在共享环里；UI 繁忙时合并通知，恢复后只读最新一帧。
            if (global::System.Threading.Interlocked.Exchange(ref _previewDispatchQueued, 1) != 0) return;
            Dispatcher.BeginInvoke(() =>
            {
                global::System.Threading.Interlocked.Exchange(ref _previewDispatchQueued, 0);
                if (!_previewOn || _previewSuspended || !ReferenceEquals(host, _workerHost)) return;
                if (host.TryReadPreviewFrame(out var frame)) ShowPreviewFrame(frame);
            });
        };
        host.Exited += reason => Dispatcher.BeginInvoke(() =>
        {
            // 正在启动/切换/手动停止、宿主已被替换/弃用、或新会话已在运行 → 忽略迟到回调
            if (!ReferenceEquals(host, _workerHost)
                || _starting || _stopping || host.ScenarioRunning) return;
            bool isError = reason.StartsWith("启动失败", StringComparison.Ordinal)
                        || reason.StartsWith("异常停止", StringComparison.Ordinal);
            AppendLog($"[结束] 场景已结束：{reason}", isError ? LogLevel.Error : LogLevel.Success);
            ResetButtons();
            ResetPreviewOnStop();
            _statsTimer.Stop();
            _hotkey.Unregister();
            MuteGameOnScenarioStopped();
            if (!isError && _cfg.AutoCloseWhenDone)
                ScheduleAutoClose();
        });
        host.Disconnected += () => Dispatcher.BeginInvoke(() =>
        {
            // 同上：只处理"当前宿主"的断开，旧实例的迟到回调一律忽略
            if (!ReferenceEquals(host, _workerHost)
                || _starting || _stopping || host.ScenarioRunning) return;
            AppendLog("[断开] Worker 进程已断开，场景已停止。", LogLevel.Warn);
            ResetButtons();
            ResetPreviewOnStop();
            _statsTimer.Stop();
            _hotkey.Unregister();
            MuteGameOnScenarioStopped();
            // Worker 非正常退出（更新重启/崩溃/强杀）可能没机会还原停靠的窗口：兜底还原
            EfootballBot.Core.System.BackgroundParker.TryRestoreFromRecord();
            // Worker 非正常退出（崩溃/强杀）没走停止流程：兜底恢复被禁用的真实手柄
            RestoreDisabledPadsIfNeeded("Worker 断开时");
        });
        // 需要用户动手的阻断（真实手柄占着玩家 1）：日志之外必须弹窗，
        // 否则用户只会看到"点开始就停"，根本不知道要去关手柄
        host.ActionRequired += reason => Dispatcher.BeginInvoke(() =>
        {
            if (IsWindowClosing || !IsLoaded || !ReferenceEquals(host, _workerHost)) return;
            string display = reason.StartsWith("启动失败：", StringComparison.Ordinal)
                ? reason["启动失败：".Length..].TrimStart()
                : reason;
            bool isProxyIssue = display.Contains("手柄代理", StringComparison.Ordinal)
                || display.Contains("进程内代理", StringComparison.Ordinal)
                || display.Contains("xinput1_3.dll", StringComparison.OrdinalIgnoreCase);
            string logDetail = isProxyIssue ? display.Split('\n')[0] : display.Replace("\n", " ");
            AppendLog($"需要处理：{logDetail}", LogLevel.Error);
            if (isProxyIssue)
            {
                if (EfootballBot.Views.AppDialog.WarnConfirm(
                    this, "手柄代理未就绪", display, actionText: "投放代理", closeText: "关闭"))
                {
                    DeployProxyWithFeedback();
                }
            }
            else
            {
                EfootballBot.Views.AppDialog.Warn(this,
                    "无法接管手柄",
                    display + "\n\n处理后点击「开始挂机」重试。");
            }
        });
        return host;
    }

    // ---------------- 开始 / 停止 ----------------

    // ---------------- 模块入口切换（中栏上层列表） ----------------

    /// <summary>国际服模块入口切换：★赛前快捷设置 / 我的联赛 / 周活动 / AI天梯联赛 / 种马培训（内容区随之切换）。</summary>
    private void RbPreMatch_Checked(object sender, RoutedEventArgs e) => SwitchIntlModule();

    private void RbMyLeague_Checked(object sender, RoutedEventArgs e) => SwitchIntlModule();

    private void RbWeekly_Checked(object sender, RoutedEventArgs e) => SwitchIntlModule();

    private void RbAiLadder_Checked(object sender, RoutedEventArgs e) => SwitchIntlModule();

    private void RbStud_Checked(object sender, RoutedEventArgs e) => SwitchIntlModule();

    private void SwitchIntlModule()
    {
        // InitializeComponent 按 XAML 顺序建控件：Checked 触发时其余内容区可能尚未创建
        if (PreMatchContent is null || LeagueContent is null || WeeklyContent is null
            || AiLadderContent is null || StudContent is null) return;
        PreMatchContent.Visibility = RbPreMatch.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        LeagueContent.Visibility = RbMyLeague.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        WeeklyContent.Visibility = RbWeekly.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        AiLadderContent.Visibility = RbAiLadder.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        StudContent.Visibility = RbStud.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
    }

    private void RbStudBuy_Checked(object sender, RoutedEventArgs e) => SwitchStudModule();

    private void RbStudTrain_Checked(object sender, RoutedEventArgs e) => SwitchStudModule();

    private void SwitchStudModule()
    {
        if (StudBuyContent is null || StudTrainContent is null) return;
        bool isTrain = RbStudTrain.IsChecked == true;
        StudBuyContent.Visibility = isTrain ? Visibility.Collapsed : Visibility.Visible;
        StudTrainContent.Visibility = isTrain ? Visibility.Visible : Visibility.Collapsed;
        if (TxtStudTitle is not null)
            TxtStudTitle.Text = isTrain ? "种马球员培训（培训）" : "种马球员培训（购买）";
        if (TxtStudSub is not null)
            TxtStudSub.Text = isTrain
                ? "筛选待培训球员并自动消耗随机技巧训练道具"
                : "批量签下 0GP 种马（按价格升序取前两张，第 1 张留给门将）";
    }

    // ---------------- 赛前快捷设置（工具层：Core/Tools/PreMatchTool） ----------------
    // 界面只派发（工具 id + 动作 + 状态行），定位路径/起进程全在工具层。

    private async void BtnOpenGameSettings_Click(object sender, RoutedEventArgs e)
        => await RunToolAsync(ToolIds.PreMatch, ToolAction.OpenSettingsTool, TxtPreMatchPath);

    private async void BtnOpenGameDir_Click(object sender, RoutedEventArgs e)
        => await RunToolAsync(ToolIds.PreMatch, ToolAction.OpenGameDirectory, TxtPreMatchPath);

    private async void BtnLaunchGame_Click(object sender, RoutedEventArgs e)
        => await RunToolAsync(ToolIds.PreMatch, ToolAction.LaunchGame, TxtPreMatchPath);

    private async void BtnStartMyLeague_Click(object sender, RoutedEventArgs e)
        => await ToggleScenarioAsync(BtnStartMyLeague, ModuleIds.IntlMyLeague);

    private async void BtnStartWeekly_Click(object sender, RoutedEventArgs e)
        => await ToggleScenarioAsync(BtnStartWeekly, ModuleIds.IntlWeekly);

    private async void BtnStartAiLadder_Click(object sender, RoutedEventArgs e)
        => await ToggleScenarioAsync(BtnStartAiLadder, ModuleIds.IntlAiLadder);

    /// <summary>
    /// 种马模块的「开始」按当前子页签决定模式：购买 = intlstudbuy，培训 = intlstudtrain。
    /// 运行中再点仍是「一键结束」，不做参数校验。
    /// </summary>
    private async void BtnStartStud_Click(object sender, RoutedEventArgs e)
    {
        bool training = RbStudTrain.IsChecked == true;
        bool alreadyRunningStud = _workerHost?.ScenarioRunning == true && _activeStartBtn == BtnStartStud;
        if (!alreadyRunningStud)
        {
            try { SaveUiToConfig(); }
            catch (Exception ex) { AppendLogError($"[配置] 保存种马配置失败：{ex.Message}", ex); }
            if (!training && _cfg.StudTraining.BuyGoalkeeperCount == 0
                && _cfg.StudTraining.BuyOutfieldCount == 0)
            {
                EfootballBot.Views.AppDialog.Info(this,
                    "没有要买的球员",
                    "购买数量为 0：请至少给「门将数量」或「非门将数量」设置一个大于 0 的值。");
                return;
            }
        }
        await ToggleScenarioAsync(BtnStartStud, training ? ModuleIds.IntlStudTrain : ModuleIds.IntlStudBuy);
    }

    // W14：启动时推迟的环境检查（孤儿清理 + RunEnvChecks），幂等，只跑一次。
    // 推迟回调与开始入口共用：推迟窗口内用户点开始，入口就地同步补跑，保证
    // KillOrphanedWorkers 一定在第一次 StartAsync 之前跑完。
    private bool _startupEnvChecksDone;

    private void RunStartupEnvChecks()
    {
        if (_startupEnvChecksDone) return;
        _startupEnvChecksDone = true;
        // 上代异常退出遗留的 Worker 先清理（它会占着玩家 1，导致开始挂机抢不到手柄）
        WorkerHost.KillOrphanedWorkers((lv, msg) =>
            AppendLog(msg, Enum.TryParse<LogLevel>(lv, out var l) ? l : LogLevel.Info));
        RunEnvChecks();
    }

    private void EnsureStartupEnvChecks() => RunStartupEnvChecks();

    private async Task ToggleScenarioAsync(Button btn, string? mode)
    {
        if (_starting || _stopping || _manualStopBusy) return;
        // W14：推迟的环境检查若还没跑（首帧后 ApplicationIdle 回调未到），就地同步补跑一次——
        // 孤儿清理必须在第一次 StartAsync 之前完成；幂等，已跑过直接返回。
        EnsureStartupEnvChecks();
        var host = GetOrCreateWorkerHost();

        bool switching = false;
        if (host.ScenarioRunning)
        {
            if (_activeStartBtn == btn || _activeStartBtn is null)
            {
                try { await StopScenarioAsync(); }
                catch (Exception ex) { AppendLogError($"[停止] 停止挂机失败：{ex.Message}", ex); }
                return;
            }
            switching = true;
        }

        // 开始前必须手动确认的两点（运行中直接切换模式时免二次弹窗）：
        // ① 真实手柄随时可拿：挂机检测到占用会自动让路（虚拟手柄暂时断开，你的手柄立刻可用）；
        // ② 全屏（尤其超宽）下定位与捕获均不稳定，720p 窗口模式是实测可靠配置。
        CancelAutoClose();
        if (!switching && BotModuleCatalog.RequiresGamepad(mode))
        {
            // 软件本体主题风格的确认对话框；首次阅读确定键带 5s 倒计时，之后直接确认
            var dialog = new EfootballBot.Views.StartConfirmDialog { Owner = this };
            if (dialog.ShowDialog() != true) return;
        }

        // HDR 检测警告：HDR 开启时捕获帧整体过曝，绝对色探针/OCR 全线漂移——只警告不拦截
        var hdrWarn = HdrStatus.BuildStartWarning();
        if (hdrWarn is not null)
            AppendLog(hdrWarn, LogLevel.Warn);

        _starting = true;
        string targetName = BotModuleCatalog.Find(mode ?? "")?.DisplayName ?? mode ?? "目标模式";
        try
        {
            if (switching)
            {
                string prevName = BotModuleCatalog.Find(_activeMode)?.DisplayName ?? _activeMode;
                RefreshRunButtons();
                btn.Content = "切换中…";
                AppendLog($"[切换] 正在切换模块：{prevName} → {targetName}…", LogLevel.Info);
                await StopScenarioAsync(allowAutoClose: false);
            }

            SaveUiToConfig();
            RefreshRunButtons();

            // 立即反馈：Worker 冷启动握手最长 30s，期间按钮必须显示"启动中…"而非无响应
            btn.Content = switching ? "切换中…" : "启动中…";
            AppendLog($"[启动] 正在启动「{targetName}」（首次冷启动可能需 10 秒以上）…", LogLevel.Info);
            // 总超时兜底：任何一步卡住都不允许「启动中…」永久驻留（按钮永久不可点）
            await host.StartAsync(mode!).WaitAsync(TimeSpan.FromSeconds(60));
            if (host.ScenarioRunning)
            {
                _activeStartBtn = btn;
                _activeMode = mode ?? "";
                _paused = false;
                ApplyStatsLayoutForMode(); // 立即按新模式重排统计框，不等 1 秒后的 stats timer
                RefreshRunButtons(); // 刷新三按钮：开始→一键结束，暂停/手动停止启用
                _statsTimer.Start();
                AutoOpenPreview(); // 自动开预览（非阻塞，帧看门狗负责重发直到引擎就绪出帧）
                MuteGameOnScenarioStarted(); // 勾了「挂机时静音游戏」就立刻静音（只静游戏，不动系统音量）
                // 启动后重新检测一次环境（用户 2026-11-26 要求）：此时手柄已接管、游戏窗口已定位，
                // 左栏「环境检测」显示的是本次挂机的真实状态，而不是启动前的旧快照。
                RunEnvChecks();

                // 引擎启动后注册全局热键（单热键：第一次暂停，第二次终止）
                if (_cfg.Hotkey.Enabled)
                {
                    try
                    {
                        if (_hotkey.Register(_cfg.Hotkey))
                            AppendLog($"[热键] 全局热键已注册：{_cfg.Hotkey.DisplayString()}（第一次暂停，第二次终止）", LogLevel.Info);
                        else
                            AppendLog("[热键] 全局热键注册失败（启动时）", LogLevel.Warn);
                    }
                    catch (Exception ex)
                    {
                        AppendLog($"[热键] 全局热键注册异常（启动时）：{ex.Message}", LogLevel.Warn);
                    }
                }
            }
            else
            {
                ResetButtons();
            }
        }
        catch (Exception ex)
        {
            string detail = ex.ToString();
            AppendLogError($"[启动] 「{targetName}」启动失败：{ex.Message}", ex);
            // 卡死/超时的极端情况：弃用当前 Worker 句柄（下次开始重建）。
            // 否则上一次操作可能永远占着启停锁，之后每次点开始都石沉大海。
            if (ex is TimeoutException)
            {
                // 启动超时：WaitAsync 只是放弃等待，底层 StartAsync 仍在另一线程跑。
                // 立即 Dispose 可能在 Process.Start 与 _process 赋值之间错过进程，留下孤儿 Worker（审查修复⑭）。
                // 改为延迟清理：等宽限期让在途 StartAsync 走完（它会自行赋值 _process），再统一回收。
                var hostToClean = _workerHost;
                _workerHost = null;
                _ = Task.Run(async () =>
                {
                    try { await global::System.Threading.Tasks.Task.Delay(3000); } catch { }
                    try { hostToClean?.Dispose(); } catch { }
                });
                AppendLog("[启动] 启动超时：已放弃等待并安排延后清理工作进程，请稍后重新点「开始」。", LogLevel.Warn);
            }
            // Worker 秒退/连不上时的高频原因提示（2026-10-13 用户案例：Worker 反复启动即死，
            // 日志只见会话头）。这类环境的日志文件里往往查不到细节，先给用户可自查的动作。
            if (detail.Contains("Worker 进程已退出") || detail.Contains("无法连接到 Worker"))
                AppendLog("[排查] ①把本程序加入杀毒软件/安全管家白名单（安全软件可能拦截 Worker 子进程）" +
                    "②右键 exe →属性→勾选「解除锁定」后确定 ③把整个程序文件夹解压到本地磁盘再运行" +
                    "（不要在微信/QQ 的下载目录里直接双击运行）④换一个磁盘目录（如 D:\\efootball-bot）重放一份再试", LogLevel.Warn);
            ResetButtons();
        }
        finally
        {
            _starting = false;
            // ★必须再刷一次：上面的 ResetButtons 执行时 _starting 仍为 true，
            // 算出来的按钮状态是"禁用"，不在这里重算就会一直禁用到下一个偶然事件
            //（用户报障的"永久点不动"两个成因之一：另一成因是 IsRunning 混用，见 WorkerHost）
            RefreshRunButtons();
        }
    }

    /// <summary>
    /// 兜底恢复被禁用的真实手柄：挂机中 Worker 崩溃/强杀没走停止流程时，pad-hide 禁用的
    /// 手柄会卡在禁用态。按禁用清单 + 已禁用节点兜底扫描进程内启用（需管理员；未提权则
    /// 下次启动重试，pad-restore 提权任务也会在登录/启动时兜底）。
    /// </summary>
    private void RestoreDisabledPadsIfNeeded(string trigger)
    {
        try
        {
            if (!EfootballBot.Core.Input.PhysicalPadControl.HasPendingRestore()
                && !EfootballBot.Core.Input.PhysicalPadControl.HasDisabledGamepad()) return;
            AppendLog($"检测到仍被禁用的真实手柄，正在恢复（{trigger}）…", LogLevel.Info);
            var (_, msg) = EfootballBot.Core.Input.PhysicalPadControl.RestoreAll();
            AppendLog($"手柄恢复：{msg}", LogLevel.Info);
        }
        catch { /* 恢复失败不影响启动流程，下次启动重试 */ }
    }

    private void SetStartButtonsEnabled(bool enabled)
    {
        foreach (var m in _moduleRuns) m.Start.IsEnabled = enabled;
    }

    // 暂停状态（仅 GUI 侧镜像，真实状态在 Worker 引擎；停止时复位）
    private bool _paused;
    /// <summary>当前运行中的模块启动按钮（决定哪个显示"停止"）。</summary>
    private Button? _activeStartBtn;
    /// <summary>当前运行模式（监控页展示用）。</summary>
    private string _activeMode = "";
    /// <summary>局域网监控页（配置开启时才创建）。</summary>
    private EfootballBot.Core.System.MonitorServer? _monitor;

    /// <summary>按配置启动局域网监控页（失败只记日志，不影响挂机）。</summary>
    private void StartMonitorIfEnabled()
    {
        if (!_cfg.Monitor.Enabled || _monitor is not null) return;
        _monitor = new EfootballBot.Core.System.MonitorServer(
            _cfg.Monitor,
            () =>
            {
                var s = _workerHost?.LastStats;
                return new EfootballBot.Core.System.MonitorStatus(
                    _workerHost is { ScenarioRunning: true },
                    _paused,
                    EfootballBot.Core.Bot.Modules.BotModuleCatalog.Find(_activeMode)?.DisplayName ?? _activeMode,
                    s?.MatchesDone ?? 0,
                    s?.KeyMatches ?? 0,
                    s?.PlayersMaxed ?? 0,
                    s?.StartedAt is { } st ? (DateTime.Now - st).ToString(@"hh\:mm\:ss") : "",
                    s?.LastScreen ?? "",
                    s?.LastError ?? "",
                    DateTime.Now);
            },
            HandleMonitorCommandAsync,
            AppendLog,
            n => GetRecentLogs(n),
            () => GetMonitorEvents());
        _monitor.Start();
    }

    /// <summary>监控页操作（HTTP 线程回调）：统一封送到 UI 线程执行。</summary>
    private Task HandleMonitorCommandAsync(string cmd)
        => Dispatcher.InvokeAsync(() => HandleMonitorCommandCoreAsync(cmd)).Task.Unwrap();

    private async Task HandleMonitorCommandCoreAsync(string cmd)
    {
        AppendLog($"[监控页] 收到操作：{cmd}", LogLevel.Info);
        if (_starting || _stopping || _manualStopBusy)
        {
            AppendLog("[监控页] 当前正在启停/切换挂机，操作已忽略", LogLevel.Info);
            return;
        }
        if (_workerHost is not { ScenarioRunning: true })
        {
            AppendLog("[监控页] 当前没有运行中的挂机，操作已忽略", LogLevel.Info);
            return;
        }
        switch (cmd)
        {
            case "pause":
                if (!_paused) await TogglePauseAsync();
                break;
            case "resume":
                if (_paused) await TogglePauseAsync();
                break;
            case "stop":
                await StopScenarioAsync();
                break;
            case "step":
                if (_paused) await _workerHost.SendStepAsync();
                break;
        }
    }

    private async void BtnPause_Click(object sender, RoutedEventArgs e)
        => await TogglePauseAsync();

    /// <summary>单步：暂停状态下让 Worker 走一拍（观察 + 决策），随后继续保持暂停。</summary>
    private async void BtnStep_Click(object sender, RoutedEventArgs e)
    {
        if (_workerHost is not { ScenarioRunning: true })
        {
            AppendLog("单步：当前没有运行中的挂机。", LogLevel.Info);
            return;
        }
        if (!_paused)
        {
            AppendLog("单步：请先暂停（单步只用于暂停状态下看一拍）。", LogLevel.Info);
            return;
        }
        try
        {
            await _workerHost.SendStepAsync();
            AppendLog("单步：已请求执行一拍。", LogLevel.Info);
        }
        catch (Exception ex)
        {
            AppendLog($"单步命令发送失败：{ex.Message}", LogLevel.Error);
        }
    }

    /// <summary>
    /// 一键测试满级换人（独立会话）：无需先开始挂机，直接以「满级换人测试」模式启动 Worker——
    /// 启动即排队一次巡检（无视每 N 场间隔与自动开关），回到我的联赛主页（无弹窗）后自动开始，
    /// 巡检结束或中途「一键结束」后自动停止。运行中受暂停/一键结束热键与按钮控制。
    /// </summary>
    private async void BtnTestSwap_Click(object sender, RoutedEventArgs e)
        => await ToggleScenarioAsync(BtnTestSwap, ModuleIds.IntlSwapTest);

    /// <summary>
    /// 手动操作智能采样（独立只读会话）：不接管手柄、不自动点击，
    /// 监听手柄与键盘操作并保存无损 PNG、未知页提示词与导航路径图到 data\samples\。再点一次＝停止。
    /// </summary>
    private async void BtnManualSample_Click(object sender, RoutedEventArgs e)
        => await ToggleScenarioAsync(BtnManualSample, ModuleIds.IntlManualSample);

    /// <summary>
    /// 开启「满级自动换人」时弹确认窗（SwapGuideWindow）：展示巡检路径图，要求用户先手动
    /// 验证路径能走完首发 11 人，并说明替补球员不参与换人；取消则回退勾选。
    /// 配置载入的 IsChecked 赋值由 _loadingConfig 守卫挡掉，弹窗只在用户手动勾选时出现。
    /// </summary>
    private void ChkAutoSwapMaxLevel_Checked(object sender, RoutedEventArgs e)
    {
        if (_loadingConfig || _cfg is null) return;
        if (SwapGuideWindow.Confirm(this))
        {
            AppendLog("【满级自动换人】已开启：每 N 场比赛结束回联赛主页时自动巡检（替补球员不参与）", LogLevel.Success);
            return;
        }
        ChkAutoSwapMaxLevel.IsChecked = false;
    }

    private void ResetButtons()
    {
        _paused = false;
        _activeStartBtn = null;
        _activeMode = "";
        RefreshRunButtons();
        RbIntl.IsEnabled = true;
        _runState.Reset();
        _statsTimer.Stop();
        ApplyStatsLayoutForMode(); // 停止后按「未启动」隐藏全部统计框
        EndDailySession();         // 会话结束：今日汇总立即落盘
    }

    private void UpdateStats()
    {
        var s = _workerHost?.LastStats;
        if (s is null) return;
        _runState.UpdateStats(s, DateTime.Now);
        if (!string.IsNullOrEmpty(s.ActiveMode) && s.ActiveMode != _activeMode)
            _activeMode = s.ActiveMode;
        StMatches.Text = s.MatchesDone.ToString();
        StKey.Text = s.KeyMatches.ToString();
        StMaxed.Text = s.PlayersMaxed.ToString();
        StElapsed.Text = s.StartedAt is null ? "—" : (DateTime.Now - s.StartedAt.Value).ToString(@"hh\:mm\:ss");
        // AI天梯当前组别（1~10；0=未读到）
        StDivision.Text = s.AiLadderDivision is >= 1 and <= 10 ? s.AiLadderDivision.ToString() : "—";
        // 软件内不带千位逗号显示（游戏画面带，用户 2026-11-26：软件里不需要）
        StRating.Text = s.AiLadderRating > 0 ? s.AiLadderRating.ToString() : "—";
        // 标签固定为「实力评分」（用户 2026-11-26 更正：不显示组别）
        RatingLabel.Text = "实力评分";
        StError.Text = string.IsNullOrEmpty(s.LastError) ? "" : $"最近错误：{s.LastError}";
        StError.Visibility = string.IsNullOrEmpty(s.LastError) ? Visibility.Collapsed : Visibility.Visible;
        StPerf.Text = string.IsNullOrEmpty(s.PerfNote) ? "" : $"性能：{s.PerfNote}";
        StPerf.Visibility = string.IsNullOrEmpty(s.PerfNote) ? Visibility.Collapsed : Visibility.Visible;
        ApplyStatsLayoutForMode();
        ObserveDailyStats(s); // 首页「今日」汇总（增量累加，30 秒落盘一次）
        RefreshRunBar();      // 顶栏胶囊运行条的场次/时长每秒随统计刷新
    }

    /// <summary>
    /// 统计框按当前挂机模式动态布局（2026-11-25 用户要求）：
    ///   · 未启动：四格全部隐藏（不再摆着一组跟本模式无关的 0）
    ///   · 我的联赛/种马培训：完成场次 / 关键比赛 / 球员满级 / 运行时长（原样 2×2）
    ///   · 周活动：只显示 完成场次 + 运行时长（并排第一行）
    ///   · AI天梯联赛：完成场次 + 当前组别 + 运行时长 + 实力评分（四格 2×2，与我的联赛同款；读不到显示「—」）
    ///   · 其它模式：保留原四格，行为不变。
    /// Grid 单元格按需要重排，保证少数框时不出现对角留空。
    /// </summary>
    private void ApplyStatsLayoutForMode()
    {
        string mode = _activeMode ?? "";
        bool running = !string.IsNullOrEmpty(mode);
        bool weekly = mode == ModuleIds.IntlWeekly;   // 周活动：完成+时长
        bool ladder = mode == ModuleIds.IntlAiLadder; // AI天梯：完成+时长+评分
        // 其余全部（我的联赛/种马/其它）保持原四格；仅这两种模式改布局。
        // ★必须含 running：停止后 _activeMode="" 时 full 不能为真，否则「关键比赛/满级」两格残留
        bool full = running && !weekly && !ladder;

        TileMatches.Visibility = running ? Visibility.Visible : Visibility.Collapsed;
        TileKey.Visibility = full ? Visibility.Visible : Visibility.Collapsed;
        TileMaxed.Visibility = full ? Visibility.Visible : Visibility.Collapsed;
        TileElapsed.Visibility = running ? Visibility.Visible : Visibility.Collapsed;
        // AI天梯四格（2026-11-26 用户要求）：完成场次 / 当前组别 / 运行时长 / 实力评分。
        // 组别与评分读到才显示，未读到隐藏（不摆空框）；Grid 位置固定，显示的框仍严格对齐。
        var ladderStats = _workerHost?.LastStats;
        TileDivision.Visibility = ladder && ladderStats?.AiLadderDivision is >= 1 and <= 10
            ? Visibility.Visible : Visibility.Collapsed;
        TileRating.Visibility = ladder && ladderStats?.AiLadderRating > 0
            ? Visibility.Visible : Visibility.Collapsed;

        if (!running) return;
        if (full)
        {
            Grid.SetRow(TileMatches, 0); Grid.SetColumn(TileMatches, 0);
            Grid.SetRow(TileKey, 0); Grid.SetColumn(TileKey, 1);
            Grid.SetRow(TileMaxed, 1); Grid.SetColumn(TileMaxed, 0);
            Grid.SetRow(TileElapsed, 1); Grid.SetColumn(TileElapsed, 1);
        }
        else if (ladder)
        {
            // AI天梯四格 2×2（与我的联赛同款整齐布局）
            // 左上完成场次 / 右上运行时长 / 左下当前组别 / 右下实力评分
            Grid.SetRow(TileMatches, 0); Grid.SetColumn(TileMatches, 0);
            Grid.SetRow(TileElapsed, 0); Grid.SetColumn(TileElapsed, 1);
            Grid.SetRow(TileDivision, 1); Grid.SetColumn(TileDivision, 0);
            Grid.SetRow(TileRating, 1); Grid.SetColumn(TileRating, 1);
        }
        else
        {
            // 周活动等非四格模式：完成场次 + 运行时长并排第一行
            Grid.SetRow(TileMatches, 0); Grid.SetColumn(TileMatches, 0);
            Grid.SetRow(TileElapsed, 0); Grid.SetColumn(TileElapsed, 1);
        }
    }

    /// <summary>把共享帧环里的 BGRA 帧显示到预览控件（不再解码 JPEG/base64）。</summary>
    private void ShowPreviewFrame(FrameData frame)
    {
        // 关闭预览后管道里仍有迟到通知（BeginInvoke 排队中），若不检查开关会把刚清空的画面
        // 又显示回来、停在最后一帧"关不掉"（审查修复⑨）
        if (!_previewOn) return;
        // 最小化期间 Worker 已停推（残留的在途帧直接丢掉），避免恢复窗口时闪一帧旧画面
        if (_previewSuspended) return;
        try
        {
            _lastPreviewAt = DateTime.Now;
            var bmp = _previewWriteBmp;
            if (bmp is null || bmp.PixelWidth != frame.Width || bmp.PixelHeight != frame.Height)
            {
                bmp = new WriteableBitmap(frame.Width, frame.Height, 96, 96, PixelFormats.Bgra32, null);
                _previewWriteBmp = bmp;
                Preview.Source = bmp;
            }
            // 复用同一块 WriteableBitmap 原位刷新：旧实现每帧 BitmapSource.Create 都在 LOH
            // 分配 ~900KB（20fps ≈ 18MB/s），GC 会把流畅的帧流变成周期性一顿。
            bmp.WritePixels(new Int32Rect(0, 0, frame.Width, frame.Height),
                frame.Bgra, frame.Width * 4, 0);
            if (!_previewFramesSeen)
            {
                _previewFramesSeen = true;
                AppendLog($"[预览] 已收到画面帧（{frame.Width}×{frame.Height}），此后按帧流显示", LogLevel.Info);
            }
        }
        catch { /* 帧损坏或控件已卸载：跳过这一帧 */ }
    }

    /// <summary>关窗流程已开始。长等待（停止 Worker、生成反馈包）回来后据此跳过弹窗——
    /// 关窗时若还有模态子窗或悬浮窗存活，Dispatcher 不会退出，await 的 continuation 照跑，
    /// 早先会在主窗已关之后弹出没有属主的孤儿窗口。</summary>
    internal bool IsWindowClosing { get; private set; }

    protected override void OnClosing(CancelEventArgs e)
    {
        IsWindowClosing = true;
        try { _daily?.EndSession(DateTime.Now); } catch { /* 关窗路径不因汇总落盘失败而受阻 */ }
        CancelAutoClose();
        SaveUiToConfig();
        StopDwmPreview();
        _previewTimer.Stop();
        _statsTimer.Stop();
        // 静音兜底：关程序时一定把游戏声音还回去（挂机中直接关窗也不会留下静音）
        _muteTimer.Stop();
        try
        {
            if (_muteApplied) EfootballBot.Core.System.GameAudioMute.Apply(false, out _);
            _muteApplied = false;
        }
        catch { /* 关闭流程不允许被音频异常打断 */ }
        _hotkey.Dispose();
        try { _monitor?.Dispose(); } catch { }
        _monitor = null;
        // 网络页：停游戏内连接监控 + 关闭悬浮窗 + 停 FastGithub 自愈看门狗。
        // hosts 加速段不随退出还原（与内核面板行为一致：写进去就一直生效，想撤销点「停止还原」）
        try { _inGame?.Stop(); } catch { }
        try { _overlay?.Close(); } catch { }
        EfootballBot.Core.System.FastGithubKernel.StopWatchdog();
        // 先杀 Worker（虚拟手柄随引擎停止断开），再走停靠还原——
        // ★必须先于停靠还原：Worker 里的停靠看门狗存活期间会把刚还原的窗口再移出屏幕，
        //   而还原记录已被删除，游戏就永远留在屏幕外（挂机中直接关主窗口的实测路径）
        // 先拉下手柄急停门控再杀 Worker（避免 XInputProxy 等 1.5s 心跳超时才松手），再走停靠还原
        try { Core.Input.PadPanicGate.Panic(); } catch { }
        // 不在这里置 _workerHost=null：Disconnected 回调靠 ReferenceEquals 判断是不是当前
        // 宿主，置空会让它跳过停靠/手柄兜底还原。弹窗问题由 IsWindowClosing 守卫解决。
        _workerHost?.Dispose();
        // 停靠中的游戏窗口还原兜底：Worker 已死，看门狗不会再对抗还原
        EfootballBot.Core.System.BackgroundParker.TryRestoreFromRecord();
        RestoreDisabledPadsIfNeeded("退出时");
        try { FileLogger.Instance.Write("[退出] 应用正在关闭，已完成工作进程清理与窗口/手柄/音频恢复。", LogLevel.Info); } catch { }
        FileLogger.Instance.Dispose();
        base.OnClosing(e);
    }
}



