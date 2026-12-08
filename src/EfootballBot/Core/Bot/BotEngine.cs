using System.IO;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Inference;
using EfootballBot.Core.Input;
using EfootballBot.Core.Bot.Match;
using EfootballBot.Core.Bot.Scenarios.MyLeague;
using EfootballBot.Core.Bot.Scenarios.Weekly;
using EfootballBot.Core.Bot.Scenarios.AiLadder;
using EfootballBot.Core.Bot.Scenarios.Stud;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.Bot.Sampling;
using EfootballBot.Core.Observation;
using EfootballBot.Core.System;

#if CHILD_SESSION_BETA
using EfootballBot.Core.System.VirtualDisplay;

#endif
using EfootballBot.Core.Vision;
using SkiaSharp;

// ===========================================================================
// 架构锁 · 引擎层 Core/Bot/BotEngine.cs（v7.2）
// 引擎不认识具体场景：场景由 BotModuleCatalog 造，模块复位通过 IModuleLifecycle 回调。
// 硬约束（构建期 tools/arch-guard/arch-guard.ps1 强制，违反即编译失败）：
//   · 本文件不许出现任何 *Scenario 类型名
//   · 模块 id 一律用 ModuleIds / EngineModes 常量，不写字面量
// 除非用户明确要求更换写法，否则按本约定写。
// ===========================================================================

namespace EfootballBot.Core.Bot;

/// <summary>挂机统计：业务计数由场景插件更新，引擎维护感知摘要。</summary>
public sealed class BotStats
{
    public int MatchesDone;

    public int KeyMatches;
    /// <summary>跳过（重启游戏放弃）的普通比赛场次：只打关键比赛模式专用，不计入 MatchesDone。</summary>
    public int SkippedMatches;
    /// <summary>球员满级提示次数（比赛中"满级"通知检测；统计接口，GUI 可展示）。</summary>
    public int PlayersMaxed;

    /// <summary>
    /// AI 天梯实力评分：只在组别主页读「当前实力评分」（如 1869），开赛前读到一次即长期展示；
    /// 组 1~3 才有该字段，组 4~10 读到 0 则不显示。仅展示用，不参与判定。IPC 序列化字段。
    /// </summary>
    public int AiLadderRating;

    /// <summary>AI 天梯当前组别（1~10，0=未读到）；用于 GUI 展示「组别X · 评分」。</summary>
    public int AiLadderDivision;

    public DateTime? StartedAt;
    /// <summary>最近一次感知摘要（如 "OCR 12 词 / 检测 3 框"）。</summary>
    public string LastScreen = "";

    public string LastScreenEvidence = "";

    public string LastError = "";
    /// <summary>最近一次分段耗时摘要（1 分钟刷新一次，GUI 侧栏直接显示）。</summary>
    public string PerfNote = "";

    /// <summary>当前运行中的模块 id（接力切换时同步更新，供 GUI 刷新统计面板布局）。</summary>
    public string ActiveMode = "";
}

/// <summary>
/// 场景插件接口：感知→决策→执行的业务循环在此实现。
/// RunOnceAsync 内部自行观察（BotEngine.ObserveAsync）与操作（Pad/Pad360），
/// 返回建议的下一轮延时 ms。具体场景在 YOLO 模型就位后基于 Detection/Ocr 重建。
/// </summary>
public interface IScenario
{
    string Name { get; }
    /// <summary>
    /// 当前是否在比赛中。引擎用它把"手柄输入诊断"挡在比赛之外：
    /// 比赛里方向键会真的操控球员、摇杆微码探测也会让球员跑偏，菜单里才是安全的诊断窗口。
    /// 默认 false（观察模式/未来插件不实现也不会被误判成比赛）。
    /// </summary>
    bool InMatch => false;

    TargetedOcrRequest? RequestTargetedOcr(Observation obs, MatchScreen screen) => null;

    Task<int> RunOnceAsync(CancellationToken ct);
}

public sealed class BotEngine : IDisposable
{
    /// <summary>路径分隔符集合（文件名提取用；避免 System.IO 命名空间遮蔽问题）。</summary>
    private static readonly char[] PathSeparatorChars = { '\\', '/' };
    /// <summary>GDI 连续同图多少帧算陈旧帧（30 帧/秒下约 3 秒；比赛画面不可能 3 秒一个像素都不变）。</summary>
    private const int StaleFrameWarnStreak = 90;

    private readonly AppConfig _cfg;

    public AppConfig Config => _cfg;

    /// <summary>运行时热更新安全配置字段（时序 / 影子模式 / 调度 / 通知 / 场景阈值）。</summary>
    public void ApplyHotConfig(AppConfig next)
    {
        _cfg.Timing.TapHoldMs = next.Timing.TapHoldMs;
        _cfg.Timing.TapGapMs = next.Timing.TapGapMs;
        _cfg.Timing.DpadHoldMs = next.Timing.DpadHoldMs;
        _cfg.Timing.OcrIntervalMs = next.Timing.OcrIntervalMs;
        _cfg.Timing.HumanJitterMs = next.Timing.HumanJitterMs;
        _cfg.Timing.IdleTapMinMs = next.Timing.IdleTapMinMs;
        _cfg.Timing.IdleTapMaxMs = next.Timing.IdleTapMaxMs;
        _cfg.Timing.HumanPacingEnabled = next.Timing.HumanPacingEnabled;
        bool dryRunChanged = _cfg.DryRun != next.DryRun;
        if (!dryRunChanged || Pad360 is null)
            _cfg.DryRun = next.DryRun;
        _cfg.Schedule = next.Schedule;
        // 原地换配置，别 new：新调度器会把当日累计时长、休息日、短暂离开排程全部清零，
        // 热更新一次就等于凭空续了一天额度（见 SessionScheduler.ApplyConfig）。
        _scheduler?.ApplyConfig(_cfg.Schedule);
        _cfg.Notify = next.Notify;
        _cfg.PostMatchActivity = next.PostMatchActivity;
        _cfg.MyLeague = next.MyLeague;
        _cfg.AiLadder = next.AiLadder;
        _cfg.Weekly = next.Weekly;
        _cfg.Learning.CollectSuspicious = next.Learning.CollectSuspicious;
        _cfg.Learning.ThrottleSeconds = next.Learning.ThrottleSeconds;
        LogInternal("[热更新] 已实时应用最新配置（时序/作息/通知/赛后任务/场景阈值/采样）", LogLevel.Info);
        if (dryRunChanged && Pad360 is not null)
            LogInternal("[热更新] 影子模式开关已变更，为避免手柄与安全巡检状态失步，将在下次重启挂机时生效", LogLevel.Warn);
    }
    /// <summary>虚拟手柄（连接失败按 <see cref="PadBackendInfo.FallbackChain"/> 回退时整体换实例）。</summary>
    public IVirtualPad Pad360 { get; private set; }
    public Pad Pad { get; private set; }
    public readonly CaptureHost Capture;
    /// <summary>DXGI 桌面复制捕获器（Vortice 实现，实现 ICaptureProvider）。</summary>
    private ICaptureProvider? _dxgi;

    private bool _dxgiStepWired;

    private GdiWindowCapture? _gdi;

    public readonly OcrRecognizer Ocr;

    public readonly ObservationService Observation;

    private readonly OnnxSessionFactory _factory;

    private PerceptionPipeline? _perception;

    private SessionScheduler _scheduler;

    private BackgroundParker? _parker;
    /// <summary>「停靠后拍不到画面」的自动还原是否已执行（每次运行一次，避免反复横跳）。</summary>
    private bool _parkingBlindUnparked;
    /// <summary>停靠状态下连续全黑帧判定：进程内 WGC 靠 DWM 合成不受停靠影响；
    /// GDI / DXGI / 侧车都要求屏幕上有这个窗口，连续 3 帧全黑即判定"看不见屏外窗口"。</summary>
    private readonly ParkedBlindWatch _parkedBlindWatch = new();
    /// <summary>捕获熔断后是否已降级 GDI（每次运行一次，降级失败才真正停机）。</summary>
    private bool _gdiFallbackTried;
    /// <summary>本次运行已放弃 sidecar 捕获（运行期崩溃后切回进程内，不再重试拉起）。</summary>
    private bool _sidecarCaptureGivenUp;
    /// <summary>sidecar 分段耗时日志上次输出时间（60s 节流，验证默认路径是否真的更快）。</summary>
    private DateTime _lastSidecarStatAt;
    /// <summary>黑帧暂停告警上次输出时间（30s 节流）。</summary>
    private DateTime _lastBlackLogAt;
    /// <summary>连续全黑帧计数：单帧黑是过场/回放闪黑，连续 3 帧才是捕获看不见画面。
    /// 出现任一正常帧即清零（见决策前的黑帧分支）。</summary>
    private int _blackFrameStreak;
    /// <summary>不可信帧（软件自身界面/游戏被遮挡）暂停告警上次输出时间（30s 节流）。</summary>
    private DateTime _lastUntrustedLogAt;
    /// <summary>本轮观测到的帧为何不可信：null=可信，"own_gui"=拍到了本软件界面，
    /// "covered"=游戏被遮挡，"window_gone"=整屏捕获但游戏窗口已消失（拍到的是桌面）。</summary>
    private string? _lastObsUntrustedReason;
    /// <summary>陈旧帧告警上次输出时间（5 分钟节流）。</summary>
    private DateTime _lastStaleWarnAt;
    /// <summary>连续识别到掉线重连弹窗的轮数（连不上时按轮次升级日志，连着上就归零）。</summary>
    private int _reconnectRounds;
    /// <summary>掉线重连日志上次输出时间（30s 节流，避免一夜几千行）。</summary>
    private DateTime _lastReconnectLogAt;
    /// <summary>掉线弹窗连轮判定：文字证据一票通过，只有版式证据时要连成两轮才按键
    /// （2026-11-20 15:23 天梯活动页被单帧版式证据误判成掉线弹窗，连按「下 + A」）。</summary>
    private readonly ReconnectWatch _reconnectWatch = new();
    /// <summary>当前场景插件（null = 纯感知观察模式）。</summary>
    public IScenario? Scenario { get; set; }
    /// <summary>主循环本轮已采集的感知结果：供 Scenario.RunOnceAsync 首行一次性复用，
    /// 避免每轮重复调 ObserveAsync 导致同帧双跑 OCR/YOLO 与 [性能] 统计归零。</summary>
    private Observation? _roundObs;
    private long _lastRecognizedPadBusyMs;
    // 暂停标志：置位后主循环不再观察/操作，且立即清空手柄输出防残留半按状态
    private volatile bool _paused;
    /// <summary>单步请求：暂停状态下执行一轮「观察 + 决策」后自动回到暂停（见 RequestStep）。</summary>
    private volatile bool _stepOnce;

    // ---- 实时画面（右侧预览）----
    // 预览是唯一需要连续画面的消费者：开启时把捕获节流压到预览刷新间隔（默认 50ms≈20fps），
    // 关闭恢复主循环当前档位。此前的 300ms 固定节流让共享帧从源头就只有 ~3fps，预览再怎么做都卡。
    private volatile bool _previewActive;
    private volatile int _previewIntervalMs = 50;
    /// <summary>主循环当前是否处于省电档（暂停/作息休息，2000ms/帧）。关预览时据此恢复正确档位。</summary>
    private volatile bool _captureIdle;
    private const int MinPreviewIntervalMs = 33;
    private const int MaxPreviewIntervalMs = 2000;
    private const int NormalCaptureIntervalMs = 300;
    private const int IdleCaptureIntervalMs = 2000;

    /// <summary>实时画面开关 + 刷新间隔（毫秒）。开启时捕获节流跟随预览间隔，
    /// 关闭恢复主循环当前档位（常规 300ms / 暂停或作息休息 2000ms）。</summary>
    public void SetPreview(bool active, int intervalMs = 0)
    {
        if (intervalMs > 0)
            _previewIntervalMs = Math.Clamp(intervalMs, MinPreviewIntervalMs, MaxPreviewIntervalMs);
        bool changed = _previewActive != active;
        _previewActive = active;
        if (!changed && !active) return;
        try
        {
            // 捕获节流严格跟随用户选的预览间隔：界面有 500/1000ms 省电档，早先的
            // Math.Min(300, …) 会把这两档压回 300ms——推帧慢了但捕获还在全速跑，省电落空。
            Observation.ApplyCaptureThrottle(active
                ? _previewIntervalMs
                : (_captureIdle ? IdleCaptureIntervalMs : NormalCaptureIntervalMs));
        }
        catch { /* 捕获尚未启动：StartAsync 里会按 CaptureThrottleMs 重新应用 */ }
    }

    /// <summary>当前常规捕获节流间隔：预览开启时严格跟随所选刷新间隔（含 500/1000ms 省电档），否则 300ms。</summary>
    private int CaptureThrottleMs =>
        _previewActive ? _previewIntervalMs : NormalCaptureIntervalMs;

    /// <summary>常规抓帧节奏（画面/决策都在跑）。</summary>
    private void ApplyActiveThrottle()
    {
        _captureIdle = false;
        Observation.ApplyCaptureThrottle(CaptureThrottleMs);
    }

    /// <summary>省电抓帧节奏（暂停/作息休息）。</summary>
    private void ApplyIdleThrottle()
    {
        _captureIdle = true;
        Observation.ApplyCaptureThrottle(IdleCaptureIntervalMs);
    }
    /// <summary>暂停/继续场景循环（幂等）。暂停即刻清空手柄输出防残留半按状态
    /// （真实手柄本就处于禁用让位态，无需断开虚拟手柄）。</summary>
    public void SetPaused(bool on)
    {
        if (_paused == on) return;
        _paused = on;
        if (on)
        {
            // ①中断正在执行的按键序列（2026-11-26 实机：组别页暂停时正在跑的
            //   「左×4+上×6」连按没停、游戏还在动）——Pad 用 session+pause 链接令牌，
            //   取消 pause 即可让当前连按/等待立刻抛取消，不再发后续按键。
            try { Pad.PauseActions(); } catch { }
            // ②连续提交多次全零报告，确保游戏端读到"松开"、不留半按状态。
            //   本方法在 Worker 线程调用（非 UI），短暂延时不会卡界面。
            for (int i = 0; i < 4; i++)
            {
                try { Pad360.ResetAll(); } catch { }
                if (i < 3) global::System.Threading.Thread.Sleep(60);
            }
            LogInternal("已暂停：按键已停，手柄输出已清空（真实手柄仍处让位态，停止挂机后恢复）", LogLevel.Info);
        }
        else
        {
            try { Pad.ResumeActions(); } catch { }
        }
    }

    /// <summary>
    /// 单步执行一拍（仅暂停状态有效）：观察一次当前画面、让场景决策一次，然后继续暂停。
    /// 用于陌生界面排障——先看 Bot 对当前画面打算做什么，且只做一步（不会连按跑飞）。
    /// </summary>
    public void RequestStep()
    {
        if (!_paused)
        {
            LogInternal("单步：当前未暂停（挂机本就在连续执行），已忽略", LogLevel.Info);
            return;
        }
        _stepOnce = true;
        LogInternal("单步：执行一轮观察 + 决策…", LogLevel.Info);
    }

    public readonly BotStats Stats = new();
    /// <summary>
    /// 手动「一键测试换人」请求（GUI 按钮 → IPC 置位；我的联赛场景下一轮消费并清零，
    /// 排队等回联赛主页无弹窗时执行，无视每 N 场间隔与自动开关）。
    /// </summary>
    public volatile bool SwapTestRequested;
    /// <summary>请求一次满级换人巡检（GUI「一键测试换人」按钮入口）。</summary>
    public void RequestSwapInspection()
    {
        SwapTestRequested = true;
        LogInternal("[满级换人] 已收到测试请求，将在回到我的联赛主页且无弹窗时立即巡检", LogLevel.Info);
    }
    /// <summary>
    /// 「只打关键比赛」请求：场景判定当前这场是普通比赛后置位，由引擎在场景返回后执行
    /// 杀进程重启游戏（场景自身不改捕获/停靠/窗口，全部由引擎集中处理）。
    /// </summary>
    public volatile bool RestartGameRequested;
    /// <summary>请求重启游戏以跳过当前这场普通比赛（只打关键比赛模式）。</summary>
    public void RequestGameRestart()
    {
        RestartGameRequested = true;
        LogInternal("[关键比赛] 已请求重启游戏跳过当前普通比赛", LogLevel.Info);
    }

    // ---------------- 微信实时动态（WeChatFeed 接线） ----------------
    /// <summary>写会话摘要期间的日志不再转发推送（摘要本身以 Stop/Error 种类推送，避免双发）。</summary>
    private bool _summarizing;
    /// <summary>feed 内部日志直达事件、绕过 LogInternal，防「推送失败→Warn 日志→再进推送」回环。</summary>
    private void FeedQuietLog(string msg, LogLevel lv) => Log?.Invoke($"[{DateTime.Now:HH:mm:ss}] {msg}", lv);
    /// <summary>比赛完成 → 微信动态（合并/配额在 feed 内部）。各场景在 MatchesDone++ 落点调用。</summary>
    public void ReportMatchDone(bool keyMatch)
        => WeChatFeed.MatchDone(Scenario?.Name ?? "挂机", keyMatch, Stats.MatchesDone, Stats.KeyMatches, FeedQuietLog);
    /// <summary>满级球员 → 微信动态。detail 带「第 N/11 位」（巡检）或「比赛中满级提示」上下文。</summary>
    public void ReportMaxLevel(string detail)
        => WeChatFeed.MaxLevel(detail, Stats.PlayersMaxed, FeedQuietLog);
    /// <summary>运行中摘要正文（定时推送用；与停止摘要同一套口径）。</summary>
    private string BuildRunningSummaryText()
    {
        var s = Stats;
        TimeSpan dur = s.StartedAt is { } t ? DateTime.Now - t : TimeSpan.Zero;
        int suppressed = Pad360 is DryRunPad dr ? dr.SuppressedActions : 0;
        return $"{Scenario?.Name ?? EngineModes.Observe} · 场次 {s.MatchesDone}（关键 {s.KeyMatches}）" +
               $" · 满级 {s.PlayersMaxed} · 用时 {dur:hh\\:mm}" +
               (suppressed > 0 ? $" · 影子拦截 {suppressed}" : "");
    }

    private CancellationTokenSource? _cts;

    private Task? _loop;
    /// <summary>主循环所在线程（停止/释放时判断"不能自己等自己"）。</summary>
    private int _loopThreadId;

    private Observation? _lastObs;

    private long _lastOcrDumpTick;


    /// <summary>可疑帧转储节流（按 tag 分别计时），key=tag，value=上次转储的 TickCount64。</summary>
    private readonly global::System.Collections.Generic.Dictionary<string, long> _suspiciousDumpTicks = new();

    /// <summary>自学习（默认 Off）。显式开启时接管观察后的这一轮，跳过场景决策。</summary>
    private readonly TeachingController _teaching;

    // ---- 性能埋点（P1-14）：上一次观察的各段耗时（毫秒），由主循环汇总进 Perf ----
    private long _lastFrameWaitMs, _lastHashMs, _lastOcrMs, _lastYoloMs;

    private long _lastPerfLogTick;

    // ---- 输入活性探针（P0-1）：同屏文字卡住判定 ----
    private string _stuckText = "";

    private long _stuckSinceTick;

    private long _stuckActionBase;

    private bool _livenessProbed;

    /// <summary>「判死」冷却到期时间（TickCount64）：探针两轮都没反应时先不停挂机，
    /// 安静等这么久再复核一次——加载慢/过场长的场景一次误判就白丢整晚（2026-11-20 00:52）。</summary>
    private long _livenessRetryAt;

    /// <summary>连续判死轮次：1 = 只警告并进入冷却；2 = 真停。签名离开失败页时才清零。</summary>
    private int _livenessDeadStreak;

    /// <summary>上一次进入 3 分钟冷却时锁定的卡死页面签名（用于冷却到期后核对是否仍停在同一页）。</summary>
    private string _livenessDeadSig = "";

    // ---- 玩家 1 归属巡检（P0-2）：启动验证过一次，运行中每 5 分钟再确认 ----
    private long _lastWitnessTick = Environment.TickCount64;

    private bool _padOwnershipLostLogged;
    /// <summary>观察循环分段耗时滚动统计（日志与侧栏共用；每次开始挂机重置）。</summary>
    public readonly PerfTrace Perf = new();

    /// <summary>智能训练素材与路径采样器（每次会话按日期目录初始化）。</summary>
    public DatasetSampleWriter SampleWriter { get; private set; } = new();

    /// <summary>当前会话是否需要接管手柄（手动采样等只读场景为 false）。</summary>
    private bool _requiresGamepad = true;

    private GameWindowInfo? _window;
    /// <summary>本次会话的停靠目标（虚拟显示器矩形；null = 屏外停靠）。重启游戏后据此重新停靠。</summary>
    private ParkRect? _parkTarget;

    public event Action<string, LogLevel>? Log;

    public event Action<BotStats>? StatsChanged;

    public event Action<Observation>? Observed;
    /// <summary>感知摘要事件（Worker→GUI），Screen 为摘要文本（管道协议旧字段名）。</summary>
    public event Action<ScreenEvent>? ScreenChanged;

    /// <summary>主观察循环退出时触发（参数为停止原因）：Worker 据此把场景自行结束/异常终止同步回 GUI。</summary>
    public event Action<string>? Stopped;

    public bool IsRunning => _loop is { IsCompleted: false };

    public GameWindowInfo? Window => _window;

    public FrameData? LatestFrame => Observation.LatestFrame;

    public OcrResult LatestOcr => Observation.LatestOcr;
    /// <summary>感知管线（StartAsync 后可用）；YOLO 模型缺失时仅 OCR。</summary>
    public PerceptionPipeline Perception => _perception
        ?? throw new InvalidOperationException("引擎尚未启动（StartAsync）。");
    public BotEngine(AppConfig cfg)
    {
        _cfg = cfg;
        Capture = new CaptureHost();
        Capture.SidecarLog += (level, text) =>
            LogInternal($"[sidecar] {text}", level switch
            {
                "Error" => LogLevel.Error,
                "Warn" => LogLevel.Warn,
                "Success" => LogLevel.Success,
                _ => LogLevel.Info,
            });
        // 手柄后端（AppConfig.Pad.Backend，唯一后端 Vigem=Xbox 360 形态、占用 XInput 玩家 1）。
        // 任一时刻只存在一只虚拟手柄。
        Pad360 = CreatePad(cfg.Pad.Backend);
        LogInternal($"虚拟手柄后端：{PadBackendInfo.DisplayName(cfg.Pad.Backend)}", LogLevel.Info);
        if (cfg.DryRun)
            LogInternal("影子模式：手柄输出全部拦截，只在日志记录「本来会按什么」——本次不会操作游戏", LogLevel.Warn);
        Pad = new Pad(Pad360, cfg.Timing);
        // EP 降级工厂：OCR 与 YOLO 共享同一 SessionOptions（进程内仅一份 onnxruntime.dll）
        // 推理资源走进程级缓存（P0-10）：停止挂机后 Worker 保活，下次开始直接复用，
        // 不再重新加载 30MB 级 OCR 模型（旧实现每次开始白花 1~3 秒）。
        _factory = EngineServices.AcquireFactory(cfg, LogInternal);
        Ocr = EngineServices.AcquireOcr(cfg, LogInternal, out bool ocrReused);
        if (Ocr.FallbackNote is { } fallbackNote)
            LogInternal($"OCR 引擎回退：{fallbackNote}（现用 {Ocr.LanguageTag}）", LogLevel.Warn);
        else if (ocrReused)
            LogInternal($"OCR 引擎：{Ocr.LanguageTag}（复用已加载实例，无需重新载入模型）", LogLevel.Info);
        else
            LogInternal($"OCR 引擎：{Ocr.LanguageTag}（{Ocr.EngineKind}）", LogLevel.Info);
        Observation = new ObservationService(Capture, Ocr, cfg);
        Observation.Log = LogInternal;
        _teaching = new TeachingController(cfg.Learning, LogInternal);
        _scheduler = new SessionScheduler(cfg.Schedule, LogInternal);
        Capture.CaptureClosed += (_, msg) => LogInternal($"画面捕获已结束：{msg}", LogLevel.Warn);
    }

    public IReadOnlyList<GameWindowInfo> DetectWindows() => GameWindow.FindAll();

    // ---------------- 生命周期 ----------------
    public async Task StartAsync(string mode)
    {
        if (IsRunning) return;
        _summaryWritten = false; // 新会话：允许再写一次摘要
        Interlocked.Exchange(ref _stopped, 0);
        Interlocked.Exchange(ref _stopReason, null);
        _pendingRestoreTask = null;
        // 新会话场次基线 = 当前累计值（从现在起算）：当前 Worker 每次 start 都 new BotEngine
        // （Stats 从 0 开始，等价于 0），但引擎若被复用则必须扣掉上一会话的累计，
        // 否则 ModuleMatchesDone 会把旧场次算进来、提前触发「完成场次停止」。
        _matchBaseline = Stats.MatchesDone;
        _keyMatchBaseline = Stats.KeyMatches;
        Stats.StartedAt ??= DateTime.Now;
        // 模块清单只在 BotModuleCatalog 里维护（场景/工具、接力白名单都是那张表）。
        // 引擎这里只问一件事：这个 id 是不是挂机场景（要不要接管手柄）。加模块不需要动引擎。
        bool scenarioMode = BotModuleCatalog.IsScenarioMode(mode);
        bool needsPad = BotModuleCatalog.RequiresGamepad(mode);
        _requiresGamepad = needsPad;
        Stats.ActiveMode = mode;
        SampleWriter = new DatasetSampleWriter(maxFramesPerDay: _cfg.Learning.MaxFramesPerDay);
        // 注册表自检：结构性错误（重复 id / 场景缺工厂）只会在运行期表现为
        // 「点了没反应」，所以每次启动都写一条日志留证（正常时一条都不打）
        if (BotModuleCatalog.SelfCheck() is { Count: > 0 } registryProblems)
            LogInternal($"模块注册表自检未通过（请把这份日志反馈）：{string.Join("；", registryProblems)}",
                LogLevel.Warn);
        CancellationToken token;
        try
        {
            token = await PrepareSessionAsync(null, connectPad: needsPad);
            // 常规节流 300ms（场景决策周期 ≥2s，300ms 感知粒度足够）；实时画面开启时
            // ApplyActiveThrottle 会跟随预览间隔（默认 50ms）临时提速，关闭后自动回到 300ms。
            // 全速 30fps 逐帧 SoftwareBitmap 拷贝 + CPU 降采样（LOH 高速 churn）会打满 CPU，故不设全速。
            ApplyActiveThrottle();
            // 感知管线（YOLO 模型缺失时仅 OCR，不阻塞启动）；同样跨会话复用，
            // 避免每次开始都重建 ONNX 会话（DirectML/CPU 会话初始化本身就是百毫秒级）
            _perception = EngineServices.AcquirePerception(_cfg, _factory, LogInternal, out bool yoloReused);
            if (yoloReused && _perception.YoloEnabled)
                LogInternal($"目标检测：复用已加载会话（{_perception.YoloLabel}）", LogLevel.Info);
            // 场景由注册表造（BotModuleCatalog.Create）：本引擎不认识任何具体场景类型
            Scenario = scenarioMode ? CreateScenario(mode) : null;
        }
        catch
        {
            // 启动中途失败（如找不到窗口/捕获异常/感知或场景初始化异常）：捕获会话与虚拟手柄/会话标记可能已开启，
            // 必须一并清干净，否则 Worker 空闲却在后台全速抓帧或留存假标记/占用槽位；并标停以防 Dispose 误写"正常停止"摘要与推送。
            Interlocked.Exchange(ref _stopped, 1);
            _summaryWritten = true;
            try
            {
                Input.PhysicalPadControl.RemoveSessionMarker();
                if (_cfg.HidHide.HidePhysicalGamepad && Input.PhysicalPadControl.HasPendingRestore())
                    _pendingRestoreTask = Input.PhysicalPadControl.RestoreAsyncFireAndForget();
            }
            catch { }
            try { Pad360.Disconnect(); } catch { }
            try { Capture.Stop(); } catch { }
            try { _dxgi?.Stop(); } catch { }
            try { _gdi?.Stop(); } catch { }
            throw;
        }
        string captureSummary = _dxgi is not null ? "DXGI" : (_gdi is not null ? "GDI" : _cfg.CaptureMode.ToString());
        string parkSummary = _cfg.BackgroundParking.Enabled
            ? (_cfg.VirtualDisplayPark.Enabled ? "虚拟屏" : "屏外")
            : "关";
        string epSummary = string.IsNullOrWhiteSpace(_factory.ActiveProvider) ? "" : $" · EP={_factory.ActiveProvider}";
        LogInternal(
            $"[启动] 场景就绪：{Scenario?.Name ?? mode} · 捕获={captureSummary} · " +
            $"OCR={Ocr.EngineKind}{epSummary} · 手柄={PadBackendInfo.DisplayName(_cfg.Pad.Backend)} · " +
            $"停靠={parkSummary}{(_cfg.DryRun ? " · 影子模式" : "")} · " +
            (_perception.YoloEnabled ? $"YOLO={_perception.YoloLabel}" : "YOLO=无"),
            LogLevel.Success);
        if (Scenario is not null && !_perception.YoloEnabled)
            LogInternal("YOLO 模型缺失，场景决策将大量退化为等待模式", LogLevel.Warn);
        else if (Scenario is null)
            LogInternal("当前为感知观察模式（无场景插件）", LogLevel.Info);
        if (_cfg.Learning.CollectSuspicious)
            LogInternal($"智能自动采样已开启：无损 PNG 落盘至 data\\samples\\（节流 {_cfg.Learning.ThrottleSeconds}s，自动过滤黑屏/重复/反标）", LogLevel.Info);
        // 微信实时动态：会话期间的事件合并/配额/定时摘要（配置为 Worker 启动时快照，
        // 设置页改动在下次开始挂机生效——与 Webhook 一致）
        WeChatFeed.SessionStart(_cfg, BuildRunningSummaryText, FeedQuietLog);
        // 后台停靠：仅接管手柄的挂机场景才把游戏窗口移出屏幕（手动采样/观察模式用户要亲眼操作，不隐藏）。
        // 放在捕获会话建立之后：WGC/GDI 绑定的是窗口本身，与窗口是否在屏幕上无关。
        // 测试版可改用虚拟显示器停靠：游戏停靠到一块"看不见的屏幕"上，非 RDP，游戏不拒绝。
        if (needsPad && _cfg.BackgroundParking.Enabled && _window is { } parkWin)
        {
            ParkRect? parkTarget = null;
#if CHILD_SESSION_BETA
            if (_cfg.VirtualDisplayPark.Enabled)
            {
                if (VirtualDisplayManager.EnsureEnabled(
                        _cfg.VirtualDisplayPark.DesktopWidth, _cfg.VirtualDisplayPark.DesktopHeight, LogInternal)
                    && VirtualDisplayManager.FindVirtualScreen() is { } vs)
                {
                    parkTarget = new ParkRect(vs.X, vs.Y, vs.Width, vs.Height);
                }
                else
                {
                    LogInternal("虚拟显示器不可用：本次回退为屏外停靠", LogLevel.Warn);
                }
            }
#endif
            _parkTarget = parkTarget; // 重启游戏后按同一目标重新停靠（虚拟屏矩形不随进程变化）
            _parker ??= new BackgroundParker(LogInternal, _cfg.BackgroundParking.WatchdogIntervalMs);
            _parker.Start(parkWin.Handle, parkTarget);
            if (_parker.IsParked && Capture.SidecarActive &&
                !string.Equals(Capture.Sidecar?.Backend, "wgc", StringComparison.OrdinalIgnoreCase))
                LogInternal($"后台停靠与 Rust 侧车捕获同时开启（侧车后端={Capture.Sidecar?.Backend ?? "auto"}）：" +
                    "侧车走 dxgi/桌面复制时拍到的是整屏，窗口移出屏幕后画面里没有游戏——" +
                    "若连续 3 帧全黑会自动还原窗口并停用本次停靠（放弃隐藏保挂机）", LogLevel.Warn);
        }
        // 共存让步传感器已随 3.3.0 共存模式移除（全权接管：真实手柄挂机期间禁用让位）
        _gdiFallbackTried = false;
        Perf.Reset();
        _lastPerfLogTick = Environment.TickCount64;
        Stats.PerfNote = Perf.Describe();
        _loop = Task.Run(async () =>
        {
            Volatile.Write(ref _loopThreadId, Environment.CurrentManagedThreadId);
            // 每轮把分段耗时记进 PerfTrace；每 60s 打一条「[性能]」并同步侧栏。
            // 只记"观察 + 决策"这一段，场景返回后引擎自己的 Task.Delay 是刻意等待，不计入。
            void RecordPerf(long roundStartTick, long actionStartMs)
            {
                long now = Environment.TickCount64;
                Perf.Record(_lastFrameWaitMs, _lastHashMs, _lastOcrMs, _lastYoloMs,
                    Pad.BusyMs - actionStartMs, now - roundStartTick);
                if (now - _lastPerfLogTick < 60_000) return;
                _lastPerfLogTick = now;
                Stats.PerfNote = Perf.Describe();
                LogInternal($"[性能] {Stats.PerfNote}", LogLevel.Info);
            }
            try
            {
                int failStreak = 0;
                int reconnectFails = 0;
                bool faultEscalated = false; // 持续异常是否已升级成 Error 提示（成功一轮后复位）
                bool idleThrottled = false; // 暂停/作息休息期间已把捕获降到 2s/帧
                while (!token.IsCancellationRequested)
                {
                    long pauseEpochBefore = Pad.PauseEpoch;
                    try
                    {
                        // 暂停：不再观察/操作，只轮询等待恢复或取消。
                        // 捕获同时降到 2s/帧——暂停可能持续整夜，300ms 全速抓帧是纯空转
                        if (_paused)
                        {
                            if (!idleThrottled) { idleThrottled = true; ApplyIdleThrottle(); }
                            // 单步：临时恢复常规捕获节奏跑一轮「观察 + 场景决策」，然后回到暂停。
                            // 排障用——陌生界面上先看 Bot 会做什么，且只做一步。
                            if (_stepOnce)
                            {
                                ApplyActiveThrottle();
                                // 单步要真正走一拍按键：暂停令牌此刻是取消态，临时恢复让 Pad 动作能执行；
                                // finally 里再 Pause 回去保持暂停（审查修复）
                                try { Pad.ResumeActions(); } catch { }
                                try
                                {
                                    var stepObs = await ObserveAsync(token, forceOcr: true);
                                    if (!HasCurrentEvidence(stepObs) || _lastObsUntrustedReason is not null ||
                                        IsMostlyBlack(stepObs.Frame))
                                    {
                                        await Task.Delay(350, token);
                                        continue;
                                    }
                                    _stepOnce = false;
                                    if (Scenario is not null)
                                    {
                                        int delay;
                                        if (ExplicitProtectedReplay(stepObs) is { } stepPopupAction)
                                        {
                                            await MatchActionExecutor.ExecuteProtectedPopupAsync(
                                                this, stepPopupAction, LogInternal, "比赛");
                                            delay = stepPopupAction.WaitMs;
                                        }
                                        else
                                        {
                                            _roundObs = stepObs;
                                            try { delay = await Scenario.RunOnceAsync(token); }
                                            finally { _roundObs = null; }
                                        }
                                        LogInternal($"单步完成（场景建议下一轮 {delay}ms），继续暂停", LogLevel.Info);
                                    }
                                    else
                                    {
                                        LogInternal("单步完成（观察模式无场景，仅刷新感知），继续暂停", LogLevel.Info);
                                    }
                                }
                                catch (OperationCanceledException) { throw; }
                                catch (Exception ex)
                                {
                                    LogInternal($"单步执行失败：{ex.Message}", LogLevel.Warn);
                                }
                                finally
                                {
                                    ApplyIdleThrottle();
                                    if (_paused) { try { Pad.PauseActions(); } catch { } }
                                }
                            }
                            await Task.Delay(400, token);
                            continue;
                        }
                        // 纯手动采样等只读场景（_requiresGamepad == false）：
                        // 不受作息休眠影响、不重复前置 ObserveAsync、不触发掉线弹窗/自学习/手柄活性检测。
                        if (!_requiresGamepad)
                        {
                            if (idleThrottled)
                            {
                                idleThrottled = false;
                                ApplyActiveThrottle();
                            }
                            int readOnlyDelayMs = 400;
                            if (Scenario is not null)
                            {
                                readOnlyDelayMs = await Scenario.RunOnceAsync(token);
                            }
                            else
                            {
                                await ObserveAsync(token);
                            }
                            CheckCaptureStaleness();
                            await Task.Delay(readOnlyDelayMs, token);
                            if (failStreak > 0)
                            {
                                failStreak = 0;
                                faultEscalated = false;
                                Stats.LastError = "";
                                EmitStats();
                            }
                            continue;
                        }

                        // 作息调度：超出活跃时段/当日上限/模拟短暂离开时，复位手柄空转等待自动恢复
                        if (!_scheduler.ShouldRunNow(DateTime.Now))
                        {
                            if (!idleThrottled) { idleThrottled = true; ApplyIdleThrottle(); }
                            if (_scheduler.PauseJustBegan)
                            {
                                try { Pad360.ResetAll(); } catch { }
                            }
                            await Task.Delay(2500, token);
                            continue;
                        }
                        // 恢复活跃：还原常规捕获节奏
                        if (idleThrottled)
                        {
                            idleThrottled = false;
                            ApplyActiveThrottle();
                        }
                        long roundStartTick = Environment.TickCount64;
                        long actionStartMs = Pad.BusyMs;
                        // sidecar 捕获进程运行期崩溃/断连：`IsRunning` 归 false、帧永久停在最后一帧。
                        // 旧实现只有启动时 6s 超时，运行期崩溃会让挂机静默空转，这里主动切回进程内链路。
                        if (Capture.SidecarActive && !Capture.IsRunning)
                        {
                            _sidecarCaptureGivenUp = true;
                            Observation.SidecarObserver = null;
                            LogInternal("vision-svc 捕获进程已退出，自动切回进程内捕获", LogLevel.Warn);
                            var fw = Observation.LatestFrame?.Width ?? 0;
                            var fh = Observation.LatestFrame?.Height ?? 0;
                            Capture.DisableSidecar();
                            try
                            {
                                await StartCaptureAsync(fw > 0 ? fw : 1280, fh > 0 ? fh : 720);
                                ApplyActiveThrottle();
                                Observation.ResetCaptureHealth();
                            }
                            catch (Exception ex)
                            {
                                LogInternal($"切回进程内捕获失败：{ex.Message}", LogLevel.Error);
                                await Task.Delay(1000, token);
                                continue;
                            }
                        }
                        // 每 60s 落一条 sidecar 分段耗时：让"快不快"在日常日志里可见，而不是只能靠探针。
                        if (Capture.SidecarActive && (DateTime.Now - _lastSidecarStatAt).TotalSeconds >= 60)
                        {
                            _lastSidecarStatAt = DateTime.Now;
                            if (Vision.Sidecar.VisionSidecarRuntime.SharedClient is { } sc &&
                                (sc.LastOcrStages is not null || sc.LastDetectStages is not null))
                            {
                                var txt = sc.LastOcrStages is { } o
                                    ? $"[sidecar 耗时] OCR 往返 {o.RoundTrip:F0}ms（预处理 {o.Prep:F1} / 推理 {o.Infer:F1} / 后处理 {o.Post:F1}）"
                                    : "[sidecar 耗时] 本轮无 OCR 样本";
                                if (sc.LastDetectStages is { } d)
                                    txt += $"；YOLO 往返 {d.RoundTrip:F0}ms（推理 {d.Infer:F1}）";
                                LogInternal(txt, LogLevel.Info);
                            }
                        }
                        var obs = await ObserveAsync(token);
                        // 停靠 + 黑帧（2026-11-29 实机）：窗口移出屏幕后，只有进程内 WGC 还能拿到画面
                        //（窗口捕获走 DWM 合成，与窗口在不在屏幕上无关）。其余链路都要求"屏幕上有这个窗口"：
                        // GDI PrintWindow 取不到屏外 D3D 内容；桌面复制（进程内 DXGI / 侧车 dxgi）拍的是整屏，
                        // 屏外窗口根本不在画面里；侧车 WGC 依赖 DWM 合成，窗口离屏后同样常拿不到新帧。
                        // 现场：18:50 停靠后侧车连续报全黑 → 18:54 重启退回 DXGI 整屏 → 之后整夜对着桌面按键。
                        // 连续 3 帧全黑（每轮间隔 ≥1s）才动手，避开加载/切页那类真实短黑屏。
                        // 兜不住就还原窗口、放弃本次隐藏——比起整夜空转，看得见画面更重要。
                        if (_cfg.BackgroundParking.Enabled && _parker is { } parker && !_parkingBlindUnparked
                            && _parkedBlindWatch.Observe(
                                parker.IsParked,
                                windowCaptureProvider: Observation.Provider is CaptureHost { SidecarActive: false },
                                frameIsBlack: IsMostlyBlack(obs.Frame)))
                        {
                            _parkingBlindUnparked = true;
                            LogInternal("后台停靠期间连续 3 帧拍不到画面" +
                                $"（当前捕获={DescribeCaptureKindForPark()}）：游戏窗口移出屏幕后这组捕获取不到游戏内容，" +
                                "已自动还原窗口并停用本次运行的停靠——放弃隐藏，优先保证挂机可用", LogLevel.Warn);
                            try { parker.Stop(); } catch { }
                        }
                        // 不可信帧防护：拍到的不是游戏（软件自己的窗口在前台/游戏被别的窗口盖住）。
                        // 这种情况下识别结果与按键必然错位——实机里表现为在聊天窗口上连按 A、
                        // 把「球员满级 0」「满级换人」这类软件界面文案当成满级提示（一场误报 5 次）。
                        // 与其猜，不如停手等画面恢复；与黑帧分支同口径，按轮节流只记一条告警。
                        if (_lastObsUntrustedReason is { } untrusted)
                        {
                            if (untrusted == "window_gone")
                            {
                                var procName = _window?.ProcessName ?? GameWindow.GlobalProcessName;
                                if (GameWindow.FindFirst(procName) is { } found)
                                {
                                    var (fw, fh) = GameWindow.GetClientSize(found.Handle);
                                    if (fw > 100 && fh > 100)
                                    {
                                        _window = found;
                                        Observation.Window = found;
                                        try
                                        {
                                            await StartCaptureAsync(fw, fh);
                                            Observation.ResetCaptureHealth();
                                            _lastObsUntrustedReason = null;
                                            LogInternal($"已重新接管游戏窗口：{found.ProcessName} ({fw}x{fh})", LogLevel.Success);
                                            continue;
                                        }
                                        catch (Exception ex)
                                        {
                                            LogInternal($"重接游戏窗口捕获失败：{ex.Message}", LogLevel.Warn);
                                        }
                                    }
                                }
                            }
                            if ((DateTime.Now - _lastUntrustedLogAt).TotalSeconds >= 30)
                            {
                                _lastUntrustedLogAt = DateTime.Now;
                                LogInternal(untrusted switch
                                    {
                                        "own_gui" => "捕获画面是挂机软件自己的窗口：已暂停挂机操作（读到的是软件界面文字，按键会落在错误位置）…请把游戏窗口露出来",
                                        "window_gone" => "游戏窗口已关闭或已重启：当前捕获拍的是整个桌面，画面里没有游戏，已暂停挂机操作（不再按键）…请重新启动游戏，窗口就绪后会自动接管",
                                        _ => "游戏窗口被其他窗口遮挡：已暂停挂机操作（桌面复制拍的是整屏，被遮挡时识别到的是别的窗口画面）…请把游戏窗口露出来",
                                    },
                                    LogLevel.Warn);
                            }
                            RecordPerf(roundStartTick, actionStartMs);
                            await Task.Delay(1000, token);
                            continue;
                        }
                        // 盲操作防护：捕获产出全黑帧（PrintWindow 取不到屏外 D3D 内容/驱动异常/
                        // 输出属主不匹配）→ 感知全盲，此时的任何"识别"都是噪声。挂起场景决策，
                        // 绝不盲按：2026-10-11 用户实机，黑帧被角区探针连续判成 InMatch，
                        // 随机按 A 把联赛主页当比赛挂机、误开新比赛、不选难度不买道具。
                        //
                        // 但单帧全黑不等于捕获坏了：比赛里的回放、慢镜头、庆祝与场景切换会闪出一帧
                        // 纯黑（2026-11-30 实机日志：00:35 / 00:42 / 00:55 / 01:02 各一次，下一轮就有
                        // 画面）。原实现单帧即 WARN 并停 1 秒，日志看着像故障、实际只是过场。现在按
                        // "连续"分档：前两帧只静默跳过本轮（照样不按键，安全性不变），连续 3 帧才
                        // 判定捕获真的看不见画面并告警（30 秒节流）。
                        // 必须用本轮实际要决策的帧：OCR 期间捕获线程仍在刷新 LatestFrame，
                        // 用 LatestFrame 可能放行「本轮全黑帧」，场景会拿空 OCR 盲按。
                        if (obs.Frame is { } blindFrame && IsMostlyBlack(blindFrame))
                        {
                            _blackFrameStreak++;
                            bool sustained = _blackFrameStreak >= 3;
                            if (sustained && (DateTime.Now - _lastBlackLogAt).TotalSeconds >= 30)
                            {
                                _lastBlackLogAt = DateTime.Now;
                                LogInternal($"捕获画面连续 {_blackFrameStreak} 帧全黑：已暂停挂机操作（黑帧下不识别不按键），等待画面恢复…" +
                                    "若持续出现，请勿最小化游戏窗口，或到设置里切换捕获模式", LogLevel.Warn);
                            }
                            RecordPerf(roundStartTick, actionStartMs);
                            await Task.Delay(sustained ? 1000 : 350, token);
                            continue;
                        }
                        _blackFrameStreak = 0;
                        // OCR 与新像素不同帧时，不推进状态机，也不发出玩家输入。下一拍按正常
                        // 节奏复核（若是 Bot 自己刚移动焦点，观察层允许一次限频提前刷新）。
                        if (!HasCurrentEvidence(obs))
                        {
                            RecordPerf(roundStartTick, actionStartMs);
                            await Task.Delay(100, token);
                            continue;
                        }
                        // 掉线重连弹窗（系统级）：与服务器通讯中断时游戏自己弹出，盖在任何界面上
                        // （实机 2026-11-20 11:10：天梯巅峰赛跑到一半弹出「要重新连接吗？」
                        //   和 实况足球 进行通讯时发生未知错误 / 上＝取消（默认焦点）、下＝重试）。
                        // 场景层对此页只有「Unknown → 盲按」，而盲按 A 正好落在「取消」上 = 放弃重连，
                        // 游戏随后退回标题/黑屏，挂机整夜空转。统一在引擎层拦截：向下挪一格到
                        // 「重试」再 A，场内场外、所有模块都逃不掉。识别不到就不碰（绝不盲按）。
                        // 判定分三档（ReconnectWatch）：文字证据（弹窗带里的标题整词 + 「重试」整词）
                        // 一票通过；只有版式证据要连成两轮才动手；没证据就什么都不做。
                        // 2026-11-20 15:23 实机：天梯活动页被老版「四周暗 + 中央亮」判成掉线弹窗，
                        // 于是每 6 秒「下 + A」在活页面上乱点 —— 单帧版式证据从此一律不按键。
                        bool reconnectText = false;
                        var reconnectVerdict = _requiresGamepad && Scenario is not null
                            ? _reconnectWatch.Observe(obs.Frame, obs.Ocr, out reconnectText)
                            : ReconnectVerdict.None;
                        if (reconnectVerdict == ReconnectVerdict.None)
                        {
                            // 弹窗消失 = 已连回服务器，连着上的计数清零
                            _reconnectRounds = 0;
                        }
                        else if (reconnectVerdict == ReconnectVerdict.Pending)
                        {
                            // 只版式、才第一轮：加载页/过场页会闪出同样的版式，先观察一轮
                            if ((DateTime.Now - _lastReconnectLogAt).TotalSeconds >= 30)
                            {
                                _lastReconnectLogAt = DateTime.Now;
                                LogInternal("[掉线重连] 画面版式像掉线弹窗，但没有文字证据：先观察一轮，暂不按键",
                                    LogLevel.Warn);
                            }
                            RecordPerf(roundStartTick, actionStartMs);
                            await Task.Delay(1200, token);
                            continue;
                        }
                        else
                        {
                            await HandleReconnectDialogAsync(obs, reconnectText);
                            RecordPerf(roundStartTick, actionStartMs);
                            await Task.Delay(2500, token);
                            continue;
                        }
                        if (ExplicitProtectedReplay(obs) is { } popupAction)
                        {
                            await MatchActionExecutor.ExecuteProtectedPopupAsync(
                                this, popupAction, LogInternal, "比赛");
                            RecordPerf(roundStartTick, actionStartMs);
                            await Task.Delay(popupAction.WaitMs, token);
                            continue;
                        }
                        // 自学习（v8.0.16，默认 Off）：录制只记物理手柄白名单按键，
                        // 复现只在画面签名匹配时发键，不匹配就停手/退出，绝不在陌生界面盲按。
                        // 放在黑帧与掉线重连等引擎级门控之后、场景决策之前。
                        if (_teaching.Mode != TeachingMode.Off)
                        {
                            bool taught = _teaching.Tick(obs.Ocr, obs.Detections,
                                out PadButton? teachButton, out bool teachRt, out int teachDelay, out _);
                            if (teachRt) await Pad.RT();
                            else if (teachButton is { } tb) await Pad.Press(tb);
                            if (taught)
                            {
                                RecordPerf(roundStartTick, actionStartMs);
                                await Task.Delay(Math.Clamp(teachDelay, 100, 5000), token);
                                continue;
                            }
                        }
                        int delayMs = 300;
                        if (Scenario is not null)
                        {
                            _roundObs = obs;
                            try { delayMs = await Scenario.RunOnceAsync(token); }
                            finally { _roundObs = null; }
                        }
                        RecordPerf(roundStartTick, actionStartMs);
                        // 输入活性（P0-1）与玩家 1 归属（P0-2）：都是"游戏到底还收不收得到 bot 输入"
                        // 这一件事的两面——前者看按键有没有效果，后者看槽位还是不是我们的。
                        await CheckInputLivenessAsync(obs, token);
                        await CheckPadOwnershipAsync(token);
                        CheckCaptureStaleness();
                        // 只打关键比赛：场景判定当前场次是普通比赛后置位，这里集中执行重启
                        // （捕获/停靠/窗口状态全部由引擎自己管，场景侧只管判定与统计）。
                        // 重启本身耗时长（启动+登录+回联赛约 1~2 分钟），不计入 failStreak。
                        if (RestartGameRequested)
                        {
                            RestartGameRequested = false;
                            bool restarted = await RestartGameAsync(token);
                            // 无论成败都要复位场景状态：成功=清旧记忆按冷启动续接；
                            // 失败=本场保持请求标记（场景侧避免重复杀同一场），连续失败由场景自己熔断
                            // 模块自己复位（引擎只认 IModuleLifecycle 接口，不认识具体场景类型）
                            (Scenario as IModuleLifecycle)?.OnGameRestarted(restarted);
                            if (!restarted)
                            {
                                // 重启失败：场景已复位，当前比赛按正常流程打完（有熔断，不会循环重启）
                                LogInternal("游戏重启失败：本次不再尝试跳过，当前比赛按正常流程打完", LogLevel.Warn);
                            }
                        }
                        await Task.Delay(delayMs, token);
                        if (failStreak > 0)
                        {
                            failStreak = 0;
                            faultEscalated = false;
                            Stats.LastError = "";
                            EmitStats();
                        }
                    }
                    catch (OperationCanceledException) when (token.IsCancellationRequested)
                    {
                        // 会话停止令牌取消 → 正常退出循环（外层 catch 记"[停止]"）
                        throw;
                    }
                    catch (OperationCanceledException) when (_paused || Pad.IsPauseCanceled || Pad.PauseEpoch != pauseEpochBefore)
                    {
                        // 暂停中断按键序列产生的取消 ≠ 会话停止：绝不能让挂机终止。
                        // 下一轮循环开头会看到 _paused 并进入等待分支；非暂停类的取消（如内部超时）
                        // 落入下方 Exception 分支走退避重试，防止 0ms 死循环刷日志。
                        try { Pad360.ResetAll(); } catch { }
                    }
                    catch (CaptureUnrecoverableException ex)
                    {
                        // 后台监察熔断：捕获链路短时间内反复中断，停止重建防止"重建→崩溃→再重建"
                        // 死亡循环拖垮系统。但先给一次 GDI 降级机会——PrintWindow 不创建 D3D 设备、
                        // 不走 DWM，WGC/DXGI 因显卡环境系统性失效（无输出矿卡/驱动异常/远程会话）
                        // 时仍能出图（2026-10-13 矿卡用户：WGC 绑 CMP 30HX 后停靠即断帧，重建无效）。
                        if (!_gdiFallbackTried && Observation.Provider is not GdiWindowCapture)
                        {
                            _gdiFallbackTried = true;
                            LogInternal($"捕获链路熔断，自动降级 GDI 捕获继续挂机：{ex.Message}", LogLevel.Error);
                            var gdiWin = Observation.Window ?? _window;
                    var (gw, gh) = gdiWin is { } wwin ? GameWindow.GetClientSize(wwin.Handle) : (1280, 720);
                            if (gw <= 0 || gh <= 0) (gw, gh) = (1280, 720);
                            if (await TryStartGdiCaptureAsync(gw, gh))
                            {
                                // 只有 GDI 首帧验证通过后才落盘本机判定：下次启动直连 GDI、不再重撞探测链。
                                // （旧实现在 GDI 尚未验证时就写 Gdi，导致下次启动基于未经验证的判定直连；
                                //  ObservationService 出帧后还会再写一次，这里的写入只为把原因记准。）
                                CaptureBackendMemory.Save(CaptureBackendKind.Gdi, "WGC/DXGI 捕获熔断降级（GDI 首帧已验证）");
                                Observation.ResetCaptureHealth();
                                ApplyActiveThrottle();
                                Stats.LastError = "捕获反复中断，已降级 GDI PrintWindow 捕获";
                                EmitStats();
                                continue;
                            }
                        }
                        Stats.LastError = ex.Message;
                        LogInternal($"捕获反复中断，已降级 GDI 捕获（{ex.Message}）", LogLevel.Error);
                        EmitStats();
                        StopWithError("捕获熔断终停");
                        return;
                    }
                    catch (InputNotRespondingException ex)
                    {
                        // 输入链路已死（Steam Input 卡死等）：继续盲按只会让用户以为程序坏了。
                        // 文案由 InputLivenessProbe 提供，只有一句人话 + 处理办法，不带堆栈。
                        Stats.LastError = "游戏未响应手柄输入";
                        LogInternal(ex.Message, LogLevel.Error);
                        EmitStats();
                        StopWithError("手柄输入无响应");
                        return;
                    }
                    catch (PadSubmitException ex)
                    {
                        // 虚拟手柄提交失败：先按指数退避重试；连续 3 次仍失败 → 重建控制器自愈
                        // （ViGEm 客户端与总线驱动通信失效/设备掉线）
                        failStreak = Math.Min(failStreak + 1, 10);
                        Stats.LastError = ex.Message;
                        LogInternal($"虚拟手柄提交失败（连续第 {failStreak} 次）：{ex.Message}", LogLevel.Warn);
                        if (failStreak >= 3)
                        {
                            if (await ReconnectPadAsync())
                            {
                                failStreak = 0;
                                reconnectFails = 0;
                                Stats.LastError = "";
                            }
                            else
                            {
                                reconnectFails++;
                                if (reconnectFails >= 2)
                                {
                                    Stats.LastError = "虚拟手柄重建失败";
                                    EmitStats();
                                    StopWithError("虚拟手柄重建失败，请检查 ViGEmBus 驱动后重试");
                                    return;
                                }
                                await Task.Delay(2000, token);
                            }
                        }
                        else
                            await Task.Delay(1000, token);
                    }
                    catch (GameWindowClosedException ex)
                    {
                        StopWithError(ex.Message);
                        break;
                    }
                    catch (Exception ex)
                    {
                        // 系统级瞬时故障（如 DWM 崩溃重启导致捕获会话失效、设备丢失）：
                        // 指数退避重试而非终止任务，黑屏恢复后挂机自动继续
                        // 重启请求在异常路径上必须丢弃：置位后若场景抛异常，留着这个标志会让
                        // 之后每一轮都触发一次重启（无限重启游戏）
                        RestartGameRequested = false;
                        failStreak = Math.Min(failStreak + 1, 10);
                        int backoffMs = Math.Min(1000 << (failStreak - 1), 8000);
                        Stats.LastError = ex.Message;
                        LogInternal($"观察循环异常（连续第 {failStreak} 次，{backoffMs / 1000.0:F0}s 后重试）：{ex.Message}", LogLevel.Warn);
                        if (failStreak == 3)
                            SaveFailureDump("观察循环连续异常");
                        if (failStreak >= 10 && !faultEscalated)
                        {
                            // 退避已封顶仍无法恢复：升级为 Error 并留档一次，避免挂机无声空转到用户发现
                            faultEscalated = true;
                            LogInternal("观察循环连续异常且未恢复，挂机已停止识别画面：请停止挂机并导出日志反馈", LogLevel.Error);
                            SaveFailureDump("观察循环持续异常");
                        }
                        await Task.Delay(backoffMs, token);
                    }
                }
                LogInternal("[停止] 挂机引擎循环已结束（正常退出）", LogLevel.Info);
            }
            catch (OperationCanceledException)
            {
                LogInternal("[停止] 挂机引擎循环已结束（已取消）", LogLevel.Info);
            }
            finally
            {
                StatsChanged?.Invoke(Stats);
                string reason = Volatile.Read(ref _stopReason)
                    ?? (string.IsNullOrEmpty(Stats.LastError) ? "正常结束" : Stats.LastError);
                try { Stopped?.Invoke(reason); } catch { }
            }
        }, token);
        EmitStats();
    }

    /// <summary>
    /// 按模块 id 创建场景插件（启动与「全部完成后接力」共用注册表）。
    /// 表在 <see cref="BotModuleCatalog"/>：引擎不再认识任何具体场景类型，
    /// 加一个模块 = 表里加一条，这里零改动。
    /// </summary>
    private IScenario? CreateScenario(string mode)
    {
        var scenario = BotModuleCatalog.Create(this, mode, LogInternal);
        if (scenario is null)
            LogInternal($"模块「{mode}」未在注册表里登记为挂机场景，本次不建场景", LogLevel.Warn);
        return scenario;
    }

    /// <summary>接力起点的场次基线：接力模块的「完成场次停止」只算自己跑的场次。</summary>
    private int _matchBaseline;

    private int _keyMatchBaseline;
    /// <summary>
    /// 接力目标是否合法（必须是在 <see cref="BotModuleCatalog"/> 里标了 HandoffEligible 的场景模块）。
    /// </summary>
    public static bool IsHandoffTarget(string mode) => BotModuleCatalog.IsHandoffTarget(mode);
    /// <summary>当前模块已完成的场次（不含接力前模块的场次）。</summary>
    public int ModuleMatchesDone => Stats.MatchesDone - _matchBaseline;
    /// <summary>当前模块已完成的关键比赛场次（不含接力前模块的场次）。</summary>
    public int ModuleKeyMatchesDone => Stats.KeyMatches - _keyMatchBaseline;
    /// <summary>
    /// 模块接力：当前模块「全部完成」后换成另一个模块继续挂机。同一会话内切换——
    /// 虚拟手柄、捕获会话、后台停靠、作息调度全部保持不动，只替换决策插件；
    /// 场次计数按接力点重新起算（否则新模块的「完成场次停止」会把前一个模块的场次算进去，
    /// 一进去就误判达标停止）。返回 false = 目标模块无效（调用方按原逻辑停止挂机）。
    /// </summary>
    public bool HandoffTo(string mode, string fromModule)
    {
        var next = IsHandoffTarget(mode) ? CreateScenario(mode) : null;
        if (next is null)
        {
            LogInternal($"[{fromModule}] 接力目标「{mode}」无效，改为停止挂机", LogLevel.Warn);
            return false;
        }
        _matchBaseline = Stats.MatchesDone;
        _keyMatchBaseline = Stats.KeyMatches;
        Stats.ActiveMode = mode;
        Scenario = next;
        EmitStats();
        LogInternal($"[{fromModule}] 全部完成 → 接力「{next.Name}」继续挂机（同一会话，场次从 0 重新计数）",
            LogLevel.Success);
        return true;
    }

    /// <summary>确保 ViGEmBus 驱动就绪，并在需要时禁用物理手柄以释放玩家 1 槽位（主路径与代理回退共用）。</summary>
    private async Task EnsureVigemReadyAsync()
    {
        if (!Input.VigemPad.IsDriverInstalled())
        {
            LogInternal("正在安装 ViGEmBus 驱动（首次约 10–30 秒）…", LogLevel.Warn);
            try
            {
                var result = await new EfootballBot.Core.System.DriverInstaller(m => LogInternal(m, LogLevel.Info))
                    .InstallAsync();
                LogInternal(result.Message, result.DriverReady ? LogLevel.Success : LogLevel.Error);
                if (!result.DriverReady && result.Kind != EfootballBot.Core.System.DriverSetupResultKind.RebootRequired)
                    throw new InvalidOperationException(result.Message);
                if (result.Kind == EfootballBot.Core.System.DriverSetupResultKind.RebootRequired)
                    throw new InvalidOperationException(result.Message);
            }
            catch (InvalidOperationException) { throw; }
            catch (Exception ex)
            {
                throw new InvalidOperationException($"ViGEmBus 驱动安装失败：{ex.Message}", ex);
            }
        }
        if (_cfg.DryRun && _cfg.HidHide.HidePhysicalGamepad)
            LogInternal("影子模式：跳过真实手柄禁用（不会影响你正常使用手柄）", LogLevel.Info);
        if (!Pad360.IsConnected && _cfg.HidHide.HidePhysicalGamepad && !_cfg.DryRun)
        {
            var padNodes = HidDeviceEnumerator.FindPhysicalGamepadDevNodes();
            var connectedPads = HidDeviceEnumerator.FindConnectedPhysicalGamepadDevNodes();
            if (connectedPads.Count == 0 && padNodes.Count > 0 && PadBackendProbe.IsSlot0Occupied())
                connectedPads = padNodes;
            else if (padNodes.Count > connectedPads.Count)
                LogInternal("发现手柄设备节点但均未连接（蓝牙配对但已关机），跳过真实手柄禁用", LogLevel.Info);

            if (connectedPads.Count > 0)
            {
                LogInternal("检测到真实手柄，已自动禁用（停止挂机后恢复），让虚拟手柄独占输入", LogLevel.Warn);
                var (inProcess, _, hideMsg) = await Task.Run(Input.PhysicalPadControl.HidePhysicalPads);
                if (inProcess)
                {
                    LogInternal($"[pad-hide] {hideMsg}", LogLevel.Info);
                    var settleDeadline = Environment.TickCount64 + 2000;
                    while (PadBackendProbe.IsSlot0Occupied() && Environment.TickCount64 < settleDeadline)
                        await Task.Delay(200);
                }
                else
                {
                    var swWait = global::System.Diagnostics.Stopwatch.StartNew();
                    long? nodesZeroAt = null;
                    while (swWait.ElapsedMilliseconds < 20_000)
                    {
                        bool slot0 = PadBackendProbe.IsSlot0Occupied();
                        int enabled = HidDeviceEnumerator.FindPhysicalGamepadDevNodes().Count;
                        if (enabled == 0) nodesZeroAt ??= swWait.ElapsedMilliseconds;
                        else nodesZeroAt = null;
                        long zeroMs = nodesZeroAt is { } t ? swWait.ElapsedMilliseconds - t : 0;
                        if (PadSlotWitness.ShouldExitHideWait(slot0, enabled, zeroMs)) break;
                        await Task.Delay(250);
                    }
                }

                if (!PadBackendProbe.IsSlot0Occupied())
                    LogInternal("真实手柄已暂时禁用（虚拟手柄独占输入）", LogLevel.Success);
                else
                {
                    string tail = Input.PhysicalPadControl.LastControlLogLine() ?? "（data\\pad-control.log 无记录）";
                    string msg = "自动禁用未完全生效——玩家 1 仍被占用（可能被其他虚拟手柄软件/非物理设备占用），" +
                        "真实手柄若仍响应请手动关闭其电源。pad-hide 最后一条：" + tail;
                    LogInternal(msg, LogLevel.Warn);
                    Stats.LastError = "真实手柄禁用未完全生效：" + tail;
                    EmitStats();
                }
            }
        }
    }

    /// <summary>会话初始化：驱动检测 → 找窗口 → 启动捕获 → 接手柄 → 建取消令牌。
    /// 感知观察模式传 connectPad=false：不连接虚拟手柄、不做 slot0 冲突检测、不禁用真实手柄，真实手柄可直接使用。</summary>
    private async Task<CancellationToken> PrepareSessionAsync(string? processName = null, bool connectPad = true)
    {
        // 双显卡笔记本独显直连（HKCU 用户级，无需管理员）：GUI 启动时已写入 → 本 Worker
        // 进程创建时即按独显运行；此处校验兜底并把显卡环境写进日志（远程排障必需）
        try
        {
            var (written, multiGpu, adapters) = GpuPreference.EnsureHighPerformance();
            if (multiGpu && written)
                LogInternal($"检测到多显卡（{adapters}）：已自动设置本程序使用高性能独显运行" +
                    "（等效 Windows 图形设置-高性能），完全生效请重启软件一次", LogLevel.Warn);
            else if (multiGpu)
                LogInternal($"多显卡环境（{adapters}）：独显直连偏好已就绪", LogLevel.Info);
        }
        catch (Exception ex)
        {
            LogInternal($"独显偏好检查失败（不影响使用）：{ex.Message}", LogLevel.Debug);
        }
        processName ??= GameWindow.GlobalProcessName;
        _window = GameWindow.FindFirst(processName)
            ?? throw new InvalidOperationException(
                "未找到正在运行的 eFootball 游戏窗口，请先启动游戏。");
        // 管理员权限失配检测：游戏提权而本程序未提权时，UIPI 会拦截跨完整性级别的窗口操作与
        // 窗口消息（后台停靠 SetWindowPos 恒 ERROR_ACCESS_DENIED、后台鼠标注入失效；
        // WGC 捕获走 DWM，部分环境仍正常出图——2026-10-15 实机：画面正常但停靠失效）。
        // 只提示不强提——UAC 弹窗由用户决定。
        try
        {
            if (!Elevation.IsCurrentProcessElevated() && Elevation.IsProcessElevated(_window.ProcessId))
                LogInternal("检测到游戏正以管理员权限运行，而本程序未提权：系统(UIPI)会拦截本程序的窗口停靠与后台鼠标注入" +
                    "（后台停靠失效；画面捕获部分环境黑屏）。请右键本程序选「以管理员身份运行」，" +
                    "或到 属性→兼容性 勾选「以管理员身份运行此程序」", LogLevel.Warn);
        }
        catch { /* 权限检测失败不影响启动 */ }
        // 非 720p 只在开始捕获时给一条性能提醒；高分辨率的捕获开销由帧池高≤720 降采样缓解。
        // 已在捕获另一个窗口（如切换模块）时，先停掉旧捕获
        if (Capture.IsRunning && Capture.Hwnd != _window.Handle)
        {
            LogInternal("切换游戏模块：重新绑定画面捕获窗口", LogLevel.Info);
            Capture.Stop();
        }
        if (_dxgi is { IsRunning: true } && _dxgi.Hwnd != _window.Handle)
            _dxgi.Stop();
        if (!Capture.IsRunning && !(_dxgi?.IsRunning ?? false))
        {
            var (w, h) = GameWindow.GetClientSize(_window.Handle);
            if (w <= 0 || h <= 0) (w, h) = (1280, 720);
            if (h > 760)
                LogInternal($"游戏分辨率 {w}×{h} 超过 720p，已自动降采样；想更省性能可切 DXGI 捕获", LogLevel.Warn);
            await StartCaptureAsync(w, h);
        }
        Observation.Window = _window;
        if (connectPad)
        {
            // ★尽早写会话标记：防止此前 Stop 留下的延迟 pad-restore 或 GUI 启动自愈在接管过程中复活真实手柄
            Input.PhysicalPadControl.WriteSessionMarker();
            // ViGEmBus 驱动缺失时静默安装（内置官方安装器；本程序自 v2.0.6 强制管理员启动，
            // 提权上下文内 runas 不再弹 UAC）。失败不阻断——Connect 还会再报一次明确错误。
            // 进程内代理不占系统槽位：驱动安装、真实手柄让位、玩家 1 微码验证统统不需要。
            bool primaryIsVigem = PadBackendInfo.FallbackChain(_cfg.Pad.Backend)[0] == PadBackendKind.Vigem;
            if (primaryIsVigem)
                await EnsureVigemReadyAsync();
            // 代理模式：XInput 已被进程内代理隔离，但 DirectInput / raw HID（客户端的
            // SDL2 会走这些路径）仍然能看到真实手柄——按设置做一次设备级禁用兜底，
            // 代价是其他应用在挂机期间也看不到手柄，停止挂机自动恢复。
            if (!primaryIsVigem && !_cfg.DryRun && _cfg.HidHide.HidePhysicalGamepad)
            {
                var connected = HidDeviceEnumerator.FindConnectedPhysicalGamepadDevNodes();
                if (connected.Count > 0)
                {
                    LogInternal("检测到真实手柄：设备级禁用以阻止它给游戏输入（停止挂机自动恢复）。" +
                        "XInput 侧已被代理隔离，这一步兜底 DirectInput/HID 路径", LogLevel.Warn);
                    await Task.Run(Input.PhysicalPadControl.HidePhysicalPads);
                }
            }
            await ConnectPadWithFallbackAsync();
            if (Pad360 is ProxyPad proxy)
            {
                // 代理模式：系统槽位无关紧要，真实手柄可以照常插着；只验证"游戏真的读到了"。
                // 游戏进程比代理 DLL 更早启动时，这个进程不会加载新代理，等待探测没有意义；
                // 先确认模块是否已加载，没加载就直接提示重启，不再白等 15 秒。
                bool restartRequired = await Task.Run(() =>
                    !IsProxyModuleLoaded(_window.ProcessId) && ProxyDeployedAfterGameStart(_window.ProcessId));
                if (!restartRequired)
                    LogInternal("代理已连接，等待游戏确认读取输入（最长 15 秒）…", LogLevel.Info);
                // 探测是同步轮询（最长 15s），放到线程池，避免开始挂机时卡住 UI 线程。
                bool proxyReady = !restartRequired
                    && await Task.Run(() => proxy.WaitForProxy(ProxyPad.DefaultProbeTimeoutMs));
                if (!proxyReady)
                {
                    // 游戏刚启动/还在启动画面时，代理 DLL 往往已经加载，但游戏尚未调用
                    // XInputGetState，proxySeenMs 不会更新。先确认模块是否真的加载，
                    // 已加载就继续运行并等待首次输入，避免误报“无法接管手柄”。
                    if (!restartRequired && await Task.Run(() => IsProxyModuleLoaded(_window.ProcessId)))
                    {
                        LogInternal("[手柄代理] 代理 DLL 已加载，但游戏尚未开始轮询手柄；" +
                            "继续挂机，等待游戏首次读取输入", LogLevel.Warn);
                    }
                    else
                    {
                        // 代理没被游戏加载时，旧实现会偷偷换成 ViGEmBus。用户明明选了「不占设备」，
                        // 却被创建了一个占玩家 1 的系统手柄，还弹出「无法接管手柄 / 手柄占用」。
                        // 现在严格尊重选择：说清怎么修，然后停机，绝不擅自占设备。
                        string? binDir = null;
                        try { binDir = GameSettingsLocator.LocateGameBinDir(); } catch { }
                        string where = binDir ?? "（未能定位游戏的 Binaries\\Win64 目录）";
                        bool hasDll = !string.IsNullOrWhiteSpace(binDir)
                            && File.Exists(Path.Combine(binDir, PadProxyAssets.Dll13))
                            && PadProxyAssets.IsOwnProxyDll(Path.Combine(binDir, PadProxyAssets.Dll13))
                            && File.Exists(Path.Combine(binDir, PadProxyAssets.IniName))
                            && (!PadProxyAssets.HasSource(PadProxyAssets.Dll14)
                                || (File.Exists(Path.Combine(binDir, PadProxyAssets.Dll14))
                                    && PadProxyAssets.IsOwnProxyDll(Path.Combine(binDir, PadProxyAssets.Dll14))));
                        if (restartRequired)
                            LogInternal("[手柄代理] 游戏启动早于代理投放，需重启游戏后再试", LogLevel.Warn);
                        else
                            LogInternal($"[手柄代理] 探测未就绪，目录={where}，已存在DLL={hasDll}", LogLevel.Warn);
                        string headline = restartRequired
                            ? "游戏启动早于手柄代理投放，需要重启游戏。"
                            : hasDll
                                ? "游戏目录已有手柄代理，但当前进程尚未加载。"
                                : "游戏目录缺少手柄代理（xinput1_3.dll）。";
                        string deployStep = !hasDll
                            ? "\n2. 点击「投放代理」，等待文件检测完成。"
                            : "";
                        string fail = $"{headline}\n\n" +
                            "1. 完全退出 eFootball，确认任务管理器里没有 eFootball.exe。" +
                            deployStep + "\n" +
                            $"{(hasDll ? 2 : 3)}. 从 Steam 重新启动 eFootball，进入主菜单后再开始挂机。\n\n" +
                            "重启后仍无法接管时，在 Steam 库右键 eFootball → 属性 → 控制器，" +
                            "在游戏的覆盖设置中选「禁用 Steam 输入」，然后完全退出并重新启动游戏。\n\n" +
                            (hasDll ? "也可退出游戏后重新投放代理，或" : "也可") +
                            "到「设置 → 手柄与输入」切换为 ViGEmBus。";
                        LogInternal(headline, LogLevel.Error);
                        Stats.LastError = headline;
                        EmitStats();
                        try { Pad360.Dispose(); } catch { }
                        throw new PadTakeoverBlockedException(PadTakeoverBlockedException.Code + " " + fail);
                    }
                }
                else
                {
                    LogInternal("代理已接管 XInput 玩家 1：游戏已在读取挂机按键（进程内生效）",
                        LogLevel.Success);
                }
            }
            else if (Pad360 is DryRunPad { Kind: PadBackendKind.XInputProxy })
            {
                LogInternal("影子模式（代理后端）：跳过代理就绪探测，不会激活手柄接管", LogLevel.Info);
            }
            else
            {
                await VerifyVirtualPadSlotAsync();
            }
        }
        else
        {
            LogInternal("感知观察模式：不接管手柄，真实手柄可直接使用", LogLevel.Info);
        }
        Stats.StartedAt = DateTime.Now;
        _cts = new CancellationTokenSource();
        Pad.SetSessionToken(_cts.Token);
        return _cts.Token;
    }

    /// <summary>按后端种类创建虚拟手柄实例（仅构造不连接）。唯一后端 ViGEm Xbox 360。
    /// 影子模式（cfg.DryRun）下包一层 <see cref="DryRunPad"/>：连接/断开照常，输入全部拦下并记日志。</summary>
    private IVirtualPad CreatePad(PadBackendKind kind)
    {
        IVirtualPad pad = PadBackendInfo.Normalize(kind) switch
        {
            // 目标位固定给国际服这一位（与游戏目录 xinput_proxy.ini 的 TargetId 对应）。
            PadBackendKind.XInputProxy => new ProxyPad(
                SharedPadWriter.TargetGlobal,
                log: m => LogInternal(m, LogLevel.Info)),
            _ => new VigemPad(m => LogInternal(m, LogLevel.Info)),
        };
        return _cfg.DryRun ? new DryRunPad(pad, LogInternal) : pad;
    }

    /// <summary>
    /// 连接虚拟手柄。单后端后无回退可言（保留换实例重连的骨架：连接失败时重建一次实例再试，
    /// ViGEm 客户端连接态异常时重建实例可跳过损坏的控制器对象）。
    /// </summary>
    /// <summary>连上虚拟手柄后验证「玩家 1 到底是虚拟手柄还是真实手柄」（真实手柄晚到/抢槽的兜底）。
    /// 归属不对就带结构化诊断整体停机——游戏收不到输入时继续跑只会把画面停在原地。</summary>
    private async Task VerifyVirtualPadSlotAsync()
    {
        LogInternal("虚拟手柄已连接（Xbox 360 形态，需占玩家 1 才能被游戏消费）", LogLevel.Success);
        var (outcome, message) = await PadSlotWitness.EnsureVirtualPadInSlot0Async(
            () => Pad360, _cfg.HidHide.HidePhysicalGamepad, _cfg.DryRun, LogInternal);
        if (outcome == PadSlotWitness.YieldOutcome.AbortAskUser)
        {
            string diag = Input.PadDiagnostics.Collect(_cfg.HidHide.HidePhysicalGamepad, Pad360);
            LogInternal("手柄接管失败诊断：" + Environment.NewLine + diag, LogLevel.Error);
            Stats.LastError = "手柄接管失败：玩家 1 不是本程序的虚拟手柄";
            EmitStats();
            try { Pad360.Disconnect(); } catch { }
            throw new PadTakeoverBlockedException(
                PadTakeoverBlockedException.Code + " " + message + Environment.NewLine + diag);
        }
        if (outcome is PadSlotWitness.YieldOutcome.Ready or PadSlotWitness.YieldOutcome.Recovered)
            LogInternal("玩家 1 归属已确认：虚拟手柄独占游戏输入", LogLevel.Success);
    }

    private async Task ConnectPadWithFallbackAsync()
    {
        PadBackendKind[] chain = PadBackendInfo.FallbackChain(_cfg.Pad.Backend);
        for (int i = 0; i < chain.Length; i++)
        {
            if (Pad360.Kind != chain[i])
            {
                try { Pad360.Dispose(); } catch { }
                Pad360 = CreatePad(chain[i]);
                Pad = new Pad(Pad360, _cfg.Timing);
            }
            try
            {
                if (!_cfg.HidHide.HidePhysicalGamepad && Pad360 is VigemPad vigem)
                    vigem.Connect(allowSlot0Occupied: true);
                else
                    Pad360.Connect();
                if (i > 0)
                    LogInternal($"已回退到 {PadBackendInfo.DisplayName(chain[i])}（第 {i} 次回退）", LogLevel.Warn);
                return;
            }
            catch (Exception ex) when (
                chain[i] == PadBackendKind.Vigem
                && _cfg.HidHide.HidePhysicalGamepad && !_cfg.DryRun
                && PadBackendProbe.IsSlot0Occupied())
            {
                LogInternal($"虚拟手柄首次连接失败：{ex.Message}，正在检查新连入的手柄并重试一次", LogLevel.Warn);
                if (HidDeviceEnumerator.FindPhysicalGamepadDevNodes().Count > 0)
                    await Task.Run(Input.PhysicalPadControl.HidePhysicalPads);
                await Task.Delay(500);
                try
                {
                    Pad360.Connect();
                    if (i > 0)
                        LogInternal($"已回退到 {PadBackendInfo.DisplayName(chain[i])}（第 {i} 次回退）", LogLevel.Warn);
                    return;
                }
                catch (Exception retryEx)
                {
                    LogInternal($"{PadBackendInfo.DisplayName(chain[i])} 重试连接失败：{retryEx.Message}", LogLevel.Warn);
                }
            }
            catch (Exception ex)
            {
                LogInternal($"{PadBackendInfo.DisplayName(chain[i])} 连接失败：{ex.Message}", LogLevel.Warn);
            }
        }
        // 三个后端/重试全败：把结构化诊断一起抛出去（GUI 弹窗直接显示这一条，用户不用翻日志）
        string diag = Input.PadDiagnostics.Collect(_cfg.HidHide.HidePhysicalGamepad, Pad360);
        LogInternal("虚拟手柄连接失败诊断：" + Environment.NewLine + diag, LogLevel.Error);
        throw new InvalidOperationException("虚拟手柄连接失败（详见上方日志与弹窗诊断）。" +
            Environment.NewLine + diag);
    }

    /// <summary>
    /// 杀进程重启游戏（只打关键比赛：国际服没有「放弃比赛」菜单项，这是跳过普通比赛的唯一路径）。
    /// 游戏重进后会弹「上一场比赛被放弃」并推进一步赛程，随后由既有登录/接管链路自动回到联赛。
    /// 顺序要点：
    /// ① 先停捕获（捕获句柄绑死在旧 hwnd 上，进程一死就会抛「游戏窗口已关闭」）；
    /// ② 停靠不调 <c>_parker.Stop()</c> 还原——旧窗口已死，还原毫无意义，直接让看门狗随旧 hwnd 失效退出；
    /// ③ 杀进程用整棵进程树（eFootball 有反作弊/启动器子进程）；
    /// ④ 拉起优先 Steam 正式链路（与「快速打开游戏」一致），无 Steam 时回退定位 exe 直启；
    /// ⑤ 等新窗口出现后重绑 Observation.Window 与捕获，再按本次会话的停靠目标重新停靠。
    /// 虚拟手柄不用重连：ViGEm 是系统级常驻设备，游戏重启自己会重新枚举到它。
    /// 返回 false = 重启失败（调用方退回正常比赛流程，绝不无限重启）。
    /// </summary>
    /// <returns>true = 新窗口已就绪且捕获/停靠已恢复。</returns>
    /// <summary>重启失败但游戏仍存活时，恢复被停掉的停靠看门狗（审查修复⑥）。</summary>
    private void ResumeParkingWatchdogAfterRestartFailure(string procName)
    {
        if (!_cfg.BackgroundParking.Enabled || _parker is null) return;
        var win = GameWindow.FindFirst(procName);
        if (win is null) return;
        try
        {
            _parker.Start(win.Handle, _parkTarget);
            // 重新停靠是一次新的尝试：上一次「看不见屏外窗口」的结论不适用于新窗口/新链路，
            // 否则重启游戏后停靠直接黑屏、兜底却已被判定用过一次，又要整夜空转。
            _parkingBlindUnparked = false;
            LogInternal("[跳过普通比赛] 重启失败但游戏仍在，已恢复后台停靠看门狗", LogLevel.Info);
        }
        catch (Exception ex)
        {
            LogInternal($"[跳过普通比赛] 恢复后台停靠失败：{ex.Message}", LogLevel.Warn);
        }
    }

    public async Task<bool> RestartGameAsync(CancellationToken ct)
    {
        string procName = GameWindow.GlobalProcessName;
        LogInternal($"[跳过普通比赛] 正在重启游戏（{procName}）…", LogLevel.Warn);
        // ① 停捕获（旧 hwnd 即将失效）
        try { Capture.Stop(); } catch { }
        try { _dxgi?.Stop(); } catch { }
        try { _gdi?.Stop(); } catch { }
        // ② 停靠看门狗：不还原窗口（旧窗口已死），只停任务
        try { _parker?.StopWatchdogOnly(); } catch { }
        // ③ 杀进程（整棵进程树，等它真的退出）
        try
        {
            var procs = global::System.Diagnostics.Process.GetProcessesByName(procName);
            foreach (var p in procs)
            {
                using (p)
                {
                    try { p.Kill(entireProcessTree: true); } catch { /* 已退出/无权限 */ }
                }
            }
            if (procs.Length > 0)
            {
                var deadline = DateTime.Now.AddSeconds(15);
                while (DateTime.Now < deadline && GameWindow.FindFirst(procName) is not null)
                    await Task.Delay(300, ct);
            }
        }
        catch (OperationCanceledException) { throw; }
        catch (Exception ex)
        {
            LogInternal($"[跳过普通比赛] 结束游戏进程失败：{ex.Message}", LogLevel.Error);
            // 游戏可能仍存活但看门狗已停（复查修复⑤）：恢复停靠
            ResumeParkingWatchdogAfterRestartFailure(procName);
            return false;
        }
        // 进程没退干净 → 不拉起新的（会两个实例抢窗口/抢手柄）
        if (GameWindow.FindFirst(procName) is not null)
        {
            bool elevated = false;
            try { elevated = Elevation.IsCurrentProcessElevated(); } catch { }
            LogInternal("[跳过普通比赛] 游戏进程 15s 内未退出，放弃本次跳过" +
                (elevated ? "。" : "——游戏可能以管理员权限运行，而本程序未提权（UIPI 拒绝结束提权进程），" +
                    "请右键本程序选「以管理员身份运行」"), LogLevel.Error);
            // 游戏还活着：重启已停的停靠看门狗，否则窗口永久不再停靠（审查修复⑥）
            ResumeParkingWatchdogAfterRestartFailure(procName);
            return false;
        }
        // ④ 拉起游戏
        if (!TryLaunchGame(out string launchError))
        {
            LogInternal($"[跳过普通比赛] 启动游戏失败：{launchError}——游戏已被关闭且无法拉起，停止挂机", LogLevel.Error);
            StopWithError("跳过普通比赛时游戏无法重新启动：" + launchError);
            return false;
        }
        // ⑤ 等新窗口（启动器 + 引擎初始化，实测 20~60s，给 120s 余量）
        var winDeadline = DateTime.Now.AddSeconds(120);
        GameWindowInfo? win = null;
        while (DateTime.Now < winDeadline)
        {
            ct.ThrowIfCancellationRequested();
            if (GameWindow.FindFirst(procName) is { } found)
            {
                // 还需要客户区有尺寸：窗口刚创建时可能是 0×0
                var (cw, ch) = GameWindow.GetClientSize(found.Handle);
                if (cw > 100 && ch > 100) { win = found; break; }
            }
            await Task.Delay(500, ct);
        }
        if (win is null)
        {
            LogInternal("[跳过普通比赛] 等待游戏窗口超时（120s）——游戏已被关闭且未恢复，停止挂机", LogLevel.Error);
            StopWithError("跳过普通比赛后游戏窗口 120s 内未出现，请检查 Steam/游戏启动");
            return false;
        }
        LogInternal($"[跳过普通比赛] 游戏已重启（窗口 {win.Title}），恢复捕获与停靠…", LogLevel.Success);
        // 重绑窗口与捕获；Observation 切到新窗口后，登录/标题页/弹窗链全部走既有恢复链路
        _window = win;
        Observation.Window = win;
        try
        {
            var (w, h) = GameWindow.GetClientSize(win.Handle);
            if (w <= 0 || h <= 0) (w, h) = (1280, 720);
            await StartCaptureAsync(w, h);
            Observation.ResetCaptureHealth();
            ApplyActiveThrottle();
        }
        catch (Exception ex)
        {
            // 旧进程已杀且新窗口已重绑，返回 true 让场景重置本场状态，避免强退的普通场次被误计为已完成；
            // 捕获由主循环自动重建。
            LogInternal($"[跳过普通比赛] 新窗口捕获启动失败：{ex.Message}，主循环将自动重建捕获", LogLevel.Warn);
            return true;
        }
        // 重新停靠到本次会话的同一目标（虚拟屏矩形不变；屏外停靠按新窗口原位重算）。
        // 停靠失败不影响挂机（窗口留在屏幕上），但要让用户知道，否则他会看到游戏突然出现在桌面。
        if (_cfg.BackgroundParking.Enabled && _parker is not null)
        {
            try
            {
                _parker.Start(win.Handle, _parkTarget);
                // 新窗口 = 新的一次尝试：捕获链路与窗口都是新的，兜底预算要重置
                //（否则上一轮判定"看不见屏外窗口"会一直生效到本次运行结束）。
                _parkingBlindUnparked = false;
                if (!_parker.IsParked)
                    LogInternal("[跳过普通比赛] 游戏已重启，但后台停靠未生效——窗口会留在屏幕上" +
                        "（独占全屏模式下无法移出，请在游戏内改为无边框窗口）", LogLevel.Warn);
            }
            catch (Exception ex)
            {
                LogInternal($"[跳过普通比赛] 重新停靠失败（不影响挂机）：{ex.Message}", LogLevel.Warn);
            }
        }
        return true;
    }

    /// <summary>
    /// 拉起游戏：优先 Steam 正式链路（steam://rungameid/1665460，等效库内快捷方式，
    /// Steam 未启动会自动带起且不依赖安装位置），无 Steam 时回退定位到的 exe 直启。
    /// </summary>
    /// <summary>拉起游戏：先走 Steam 协议，失败再直接启动本体 exe。</summary>
    private bool TryLaunchGame(out string error)
    {
        error = "";
        try
        {
            global::System.Diagnostics.Process.Start(new global::System.Diagnostics.ProcessStartInfo
            {
                FileName = $"steam://rungameid/{GameSettingsLocator.IntlSteamAppId}",
                UseShellExecute = true,
            });
            return true;
        }
        catch (Exception ex)
        {
            // URI 协议未注册（没装 Steam）→ 回退定位 exe
            error = $"Steam 链路不可用（{ex.Message}），尝试直接启动游戏本体";
            LogInternal($"[跳过普通比赛] {error}", LogLevel.Warn);
        }
        var settingsPath = _cfg.GamePaths.IntlSettingsTool;
        string? exe = GameSettingsLocator.LocateGameExe(global::System.IO.Path.GetDirectoryName(settingsPath));
        if (exe is null)
        {
            error = "未定位到游戏本体（eFootball.exe），且 Steam 链路不可用";
            return false;
        }
        try
        {
            global::System.Diagnostics.Process.Start(new global::System.Diagnostics.ProcessStartInfo
            {
                FileName = exe,
                UseShellExecute = true,
                WorkingDirectory = global::System.IO.Path.GetDirectoryName(exe),
            });
            return true;
        }
        catch (Exception ex)
        {
            error = $"启动 {exe} 失败：{ex.Message}";
            return false;
        }
    }

    private bool HasCurrentEvidence(Observation obs) =>
        obs.OcrMatchesFrame && Observation.IsCurrentGeneration(obs.CaptureGeneration);

    private MatchAction? ExplicitProtectedReplay(Observation obs) =>
        Scenario is { InMatch: true } &&
        (MatchBrain.IsReplayCutscene(obs.Ocr) || MatchBrain.IsSkipOverlay(obs.Ocr) ||
         MatchBrain.HasCompetingButtonBoxes(obs.Detections))
            ? MatchBrain.TryDecideProtectedPopup(MatchScreen.InMatch, obs.Ocr, obs.Frame,
                detections: obs.Detections)
            : null;

    /// <summary>
    /// 处理「要重新连接吗？」掉线弹窗：焦点默认停在「取消」上，直接 A 就是放弃重连
    /// （游戏退回标题/黑屏，挂机整夜空转）。按 <see cref="PopupBrain.DecideReconnect"/>
    /// 的焦点判定只发已核验的当拍动作；移动后下一帧再确认。
    /// 日志 30s 一条，第 6 / 30 轮各升级一次（连不上时让用户知道该手动看网络了）。
    /// <paramref name="textEvidence"/> 只是日志用：说明本轮是画面文字认出来的，还是版式兜底认出来的。
    /// </summary>

    private async Task HandleReconnectDialogAsync(Observation obs, bool textEvidence)
    {
        _reconnectRounds++;
        var action = PopupBrain.DecideReconnect(obs.Frame, obs.Ocr, out string note);
        bool due = _reconnectRounds == 1 || _reconnectRounds == 6 || _reconnectRounds == 30 ||
                   (DateTime.Now - _lastReconnectLogAt).TotalSeconds >= 30;
        if (due)
        {
            _lastReconnectLogAt = DateTime.Now;
            LogInternal($"[掉线重连] 检测到游戏掉线弹窗（第 {_reconnectRounds} 轮，依据：{(textEvidence ? "画面文字" : "画面版式")}）：{note}",
                _reconnectRounds >= 6 ? LogLevel.Error : LogLevel.Warn);
        }
        if (_reconnectRounds == 6)
            LogInternal("[掉线重连] 已连续 6 轮未恢复：若持续无进展，请手动确认网络/服务器状态（挂机保持运行，连上会自动继续）",
                LogLevel.Error);
        switch (action)
        {
            case PopupAction.PressConfirm:
                await Pad.Confirm();
                break;
            case PopupAction.MoveDown:
                await Pad.Dpad(PadDir.Down);
                break;
            case PopupAction.MoveUp:
                await Pad.Dpad(PadDir.Up);
                break;
            case PopupAction.MoveLeft:
                await Pad.Dpad(PadDir.Left);
                break;
            case PopupAction.MoveRight:
                await Pad.Dpad(PadDir.Right);
                break;
        }
        Stats.LastError = action == PopupAction.PressConfirm
            ? "游戏掉线：已点「重试」重连"
            : "游戏掉线：等待确认「重试」位置";
        EmitStats();
    }

    /// <summary>
    /// 运行期手柄级自愈：断开→重建控制器→（Connect 内部）重新探测槽位。
    /// 提交失败多为 ViGEm 客户端与总线驱动通信失效（设备掉线/服务重启），
    /// 重建实例可跳过损坏的控制器对象。失败不抛——交回主循环退避，
    /// 下一轮提交失败会再次触发重建。
    /// </summary>
    private async Task<bool> ReconnectPadAsync()
    {
        LogInternal("虚拟手柄提交连续失败或玩家 1 归属漂移，正在重建控制器自愈…", LogLevel.Warn);
        try { Pad360.Disconnect(); } catch { }
        if (_cfg.HidHide.HidePhysicalGamepad && !_cfg.DryRun && PadBackendInfo.RequiresSlotZero(Pad360.Kind))
        {
            var padNodes = HidDeviceEnumerator.FindConnectedPhysicalGamepadDevNodes();
            if (padNodes.Count == 0)
            {
                var allNodes = HidDeviceEnumerator.FindPhysicalGamepadDevNodes();
                if (allNodes.Count > 0 && PadBackendProbe.IsSlot0Occupied())
                    padNodes = allNodes;
            }
            if (padNodes.Count > 0)
            {
                LogInternal("重连前重新隐藏物理手柄，确保虚拟手柄抢回玩家 1 (slot0)…", LogLevel.Info);
                var (_, _, hideMsg) = await Task.Run(Input.PhysicalPadControl.HidePhysicalPads);
                LogInternal($"[pad-hide] {hideMsg}", LogLevel.Info);
                await Task.Delay(300);
            }
        }
        await Task.Delay(500);
        try
        {
            Pad360.Connect();
            if (Pad360.IsConnected)
            {
                LogInternal("虚拟手柄已重建，挂机继续。", LogLevel.Success);
                return true;
            }
            LogInternal("虚拟手柄重建未就绪（IsConnected=false）。", LogLevel.Error);
            return false;
        }
        catch (Exception ex)
        {
            LogInternal($"虚拟手柄重建失败：{ex.Message}", LogLevel.Error);
            return false;
        }
    }

    /// <summary>
    /// observe 合并钩子：一次往返返回帧指纹 +（可选）YOLO/OCR。
    /// 只在「这一帧就是侧车刚捕获的帧」时生效，其余情况返回 null 交给进程内链路。
    /// </summary>
    private async Task<SidecarObserveResult?> ObserveViaSidecarAsync(
        FrameData frame, SidecarObserveRequest req, CancellationToken ct)
    {
        var client = Vision.Sidecar.VisionSidecarRuntime.SharedClient;
        if (client is not { IsDisconnected: false }) return null;
        // The live capture slot may advance while the RPC is queued. Use the existing sequenced
        // upload ring, not the mutable latest capture slot, so YOLO/OCR match the pixels we decide on.
        bool wantOcr = req.WantOcr && _cfg.OcrEngine == OcrEngineKind.Sidecar;
        bool wantDetect = req.WantDetect && _cfg.Yolo.Enabled && _cfg.VisionSidecar.UseForYolo;
        // Main process compares exact pixels; no sampled hash needed in the sidecar.
        var r = await client.ObserveAsync(frame, fromCapture: false, wantOcr, wantDetect, req.Masks,
                wantHash: false, ct)
            .ConfigureAwait(false);
        if (r is null) return null;

        var ocr = r.Words is null
            ? null
            : OcrResult.FilterWindowTitlebar(new OcrResult(r.Words, frame.Width, frame.Height));
        var dets = r.Boxes is null ? null : SidecarDetector.MapDetections(r.Boxes);
        return new SidecarObserveResult(r.Hash, ocr, dets, r.Boxes is not null);
    }

    /// <summary>目标进程是否已加载游戏目录里的 XInput 代理 DLL（用于区分“没加载”和“已加载但游戏还没轮询手柄”）。</summary>
    private static bool IsProxyModuleLoaded(int pid)
    {
        try
        {
            using var p = global::System.Diagnostics.Process.GetProcessById(pid);
            string? gameDir = null;
            try { gameDir = Path.GetDirectoryName(p.MainModule?.FileName); } catch { }
            gameDir ??= GameSettingsLocator.LocateGameBinDir();
            if (string.IsNullOrWhiteSpace(gameDir)) return false;

            // 必须比对完整路径：系统目录的 xinput1_3.dll 同名，只看模块名会把“没投放”误判成已加载。
            string expected13 = Path.GetFullPath(Path.Combine(gameDir, "xinput1_3.dll"));
            string expected14 = Path.GetFullPath(Path.Combine(gameDir, "xinput1_4.dll"));
            foreach (global::System.Diagnostics.ProcessModule m in p.Modules)
            {
                string? file = m.FileName;
                if (string.IsNullOrEmpty(file)) continue;
                if (string.Equals(file, expected13, StringComparison.OrdinalIgnoreCase) ||
                    string.Equals(file, expected14, StringComparison.OrdinalIgnoreCase))
                    return true;
            }
        }
        catch { /* 游戏提权/权限不足时读不到模块列表，退回原有报错路径 */ }
        return false;
    }

    /// <summary>
    /// 代理 DLL 的写入时间是否晚于游戏进程启动时间（= 代理是在游戏启动后才投放/更新的）。
    /// 这种进程不会加载新代理，等待探测没有意义；只在模块确实未加载时用它做快速失败。
    /// </summary>
    private static bool ProxyDeployedAfterGameStart(int pid)
    {
        try
        {
            using var p = global::System.Diagnostics.Process.GetProcessById(pid);
            DateTime started = p.StartTime;
            string? gameDir = null;
            try { gameDir = Path.GetDirectoryName(p.MainModule?.FileName); } catch { }
            gameDir ??= GameSettingsLocator.LocateGameBinDir();
            if (string.IsNullOrWhiteSpace(gameDir)) return false;

            DateTime? written = null;
            foreach (string name in new[] { "xinput1_3.dll", "xinput1_4.dll" })
            {
                string file = Path.Combine(gameDir, name);
                if (!File.Exists(file)) continue;
                DateTime t = File.GetLastWriteTime(file);
                if (written is null || t > written) written = t;
            }
            // 留 1 秒余量：文件时间与进程启动时间在同一秒内时无法比较先后
            return written is DateTime w && w > started.AddSeconds(1);
        }
        catch { return false; }
    }

    /// <summary>
    /// 按配置启动捕获后端，失败逐级降级：WGC / DXGI（按配置优先）→ GDI PrintWindow 兜底。
    /// WGC 在无硬件 GPU（WARP）时被 WindowCapture 拒绝启动——WGC 帧池建在 WARP 设备上
    /// 会确定性触发 dwm.exe (d3d10warp.dll) 崩溃（系统卡死黑屏），降级链保证任何环境
    /// 下要么用上安全后端、要么明确报错，绝不走 WARP+WGC 的致命路径。
    /// </summary>
    private async Task StartCaptureAsync(int w, int h)
    {
        var failures = new List<string>();
        // observe 合并钩子只对「侧车捕获在跑」有效：换捕获链路时先摘掉，成功再挂回。
        Observation.SidecarObserver = null;
        // —— 方案 A：Rust sidecar 接管捕获（默认路径；启动自检失败则静默回退原 WGC/DXGI/GDI 链）——
        if (_cfg.VisionSidecar.Enabled && _cfg.VisionSidecar.UseForCapture && !_sidecarCaptureGivenUp)
        {
            // 每次开始挂机重测一次（exe/模型/握手），结论只留一条日志
            Vision.Sidecar.VisionSidecarSelfCheck.Reset();
            var health = await Vision.Sidecar.VisionSidecarSelfCheck.EnsureAsync(_cfg.VisionSidecar, LogInternal);
            if (health.Usable && await TryStartSidecarAsync(w, h, failures)) return;
        }
        async Task<bool> TryStartSidecarAsync(int sw, int sh, List<string> fails)
        {
            try
            {
                var effectiveSidecar = Vision.Sidecar.SidecarCaptureProvider.ResolveEffectiveConfig(
                    _cfg.VisionSidecar, _cfg.BackgroundParking.Enabled);
                if (!ReferenceEquals(effectiveSidecar, _cfg.VisionSidecar))
                {
                    LogInternal(
                        $"检测到「后台停靠」已开启，侧车捕获后端已自动锁定为 wgc（原设置：{_cfg.VisionSidecar.Backend}），避免窗口移出屏幕后黑帧",
                        LogLevel.Info);
                }
                LogInternal($"开始捕获游戏窗口（Rust sidecar vision-svc，{sw}×{sh}，后端={effectiveSidecar.Backend}）", LogLevel.Info);
                Capture.EnableSidecar(effectiveSidecar);
                if (!Capture.IsRunning) Capture.Start(_window!.Handle, sw, sh);
                var deadline = DateTime.Now.AddSeconds(6);
                while (DateTime.Now < deadline && Capture.LastFrameAt == DateTime.MinValue)
                    await Task.Delay(80);
                if (Capture.LastFrameAt == DateTime.MinValue)
                    throw new TimeoutException("sidecar 6s 内未产出帧（exe 缺失/管道未连接/DXGI 被占用）");
                // 黑帧校验（与 DXGI 路径同口径）：HDR 降位失败/虚拟显示器会产出全黑帧
                var checkDeadline = DateTime.Now.AddSeconds(3);
                bool sawContent = false;
                while (DateTime.Now < checkDeadline)
                {
                    await Task.Delay(200);
                    var probeFrame = Capture.TryGetLatest();
                    if (probeFrame is not null && !IsMostlyBlack(probeFrame)) { sawContent = true; break; }
                }
                if (!sawContent)
                    throw new TimeoutException("sidecar 捕获画面全黑（显示器输出/HDR 降位异常）");
                if (Observation.Provider != Capture)
                {
                    try { _dxgi?.Stop(); } catch { }
                    try { _gdi?.Stop(); } catch { }
                    Observation.AttachProvider(Capture);
                }
                Observation.SidecarObserver = ObserveViaSidecarAsync;
                LogInternal("Rust sidecar 捕获已就绪（vision-svc 独立进程）", LogLevel.Success);
                return true;
            }
            catch (Exception ex)
            {
                LogInternal($"sidecar 捕获不可用：{ex.Message}", LogLevel.Warn);
                Capture.DisableSidecar();
                fails.Add($"sidecar：{ex.Message}");
                return false;
            }
        }
        async Task<bool> TryStartDxgiAsync()
        {
            try
            {
                _dxgi ??= new DxgiDesktopCaptureVortice();
                if (!_dxgiStepWired)
                {
                    ((DxgiDesktopCaptureVortice)_dxgi).StepLog += s => LogInternal($"[捕获] {s}", LogLevel.Info);
                    _dxgiStepWired = true;
                }
                if (!_dxgi.IsRunning)
                {
                    LogInternal($"开始捕获游戏窗口（DXGI 桌面复制，{w}×{h}，高性能全分辨率）", LogLevel.Info);
                    LogInternal("DXGI 捕获的是整屏：挂机时别最小化游戏，也别让别的窗口盖住它", LogLevel.Warn);
                    await Task.Run(() => _dxgi.Start(_window!.Handle, w, h));
                }
                // Desktop Duplication 仅在桌面内容变化时产出帧，等待首帧最多 5s
                var deadline = DateTime.Now.AddSeconds(5);
                while (DateTime.Now < deadline && _dxgi.LastFrameAt == DateTime.MinValue)
                    await Task.Delay(100);
                if (_dxgi.LastFrameAt == DateTime.MinValue)
                    throw new TimeoutException("DXGI 5s 内未收到桌面帧（画面静止/设备不支持/被远程桌面占用）");
                // 黑帧校验（3s 窗口）：驱动异常/虚拟显示器环境下桌面复制会产出全黑帧
                // （2026-10-10 15:48 实机：帧在流但 OCR 0 词，感知全盲）。全黑=假成功，
                // 判失败走 GDI 兜底；正常桌面首帧即有内容，开销仅 ~250ms。
                var checkDeadline = DateTime.Now.AddSeconds(3);
                bool sawContent = false;
                while (DateTime.Now < checkDeadline)
                {
                    await Task.Delay(250);
                    var probeFrame = _dxgi.TryGetLatest();
                    if (probeFrame is not null && !IsMostlyBlack(probeFrame)) { sawContent = true; break; }
                }
                if (!sawContent)
                    throw new TimeoutException("DXGI 捕获画面全黑（显示器输出/显卡驱动异常），不可用于感知");
                if (Observation.Provider != _dxgi)
                {
                    try { Capture.Stop(); } catch { }
                    try { _gdi?.Stop(); } catch { }
                    Observation.AttachProvider(_dxgi);
                }
                LogInternal("DXGI 桌面复制捕获已就绪", LogLevel.Success);
                return true;
            }
            catch (Exception ex)
            {
                LogInternal($"DXGI 捕获不可用：{ex.Message}", LogLevel.Warn);
                try { _dxgi?.Stop(); } catch { }
                failures.Add($"DXGI：{ex.Message}");
                return false;
            }
        }
        async Task<bool> TryStartWgcAsync()
        {
            try
            {
                if (!Capture.IsRunning)
                {
                    LogInternal($"开始捕获游戏窗口（WGC 窗口捕获，{w}×{h}，后台可捕获/可被遮挡）", LogLevel.Info);
                    await Task.Run(() => Capture.Start(_window!.Handle, w, h));
                }
                if (Observation.Provider != Capture)
                {
                    try { _dxgi?.Stop(); } catch { }
                    try { _gdi?.Stop(); } catch { }
                    Observation.AttachProvider(Capture);
                }
                return true;
            }
            catch (Exception ex)
            {
                LogInternal($"WGC 捕获不可用：{ex.Message}", LogLevel.Warn);
                try { Capture.Stop(); } catch { }
                failures.Add($"WGC：{ex.Message}");
                return false;
            }
        }
        // 上次运行的本机判定（data\capture-backend.json）：Wgc 模式下直连已验证的后端，
        // 免撞完整探测链（虚拟显示器/无输出显卡机器上探测全程曾需约 1 分钟）。
        // 用户显式选择 DXGI 模式时不消费记忆——那是"我就要用 DXGI"的明确意图。
        CaptureBackendMemory.Entry? remembered =
            _cfg.CaptureMode == CaptureMode.Wgc ? CaptureBackendMemory.Load() : null;
        // 2026-11-19 反馈包 R6：这条记忆一旦写入就永久生效，机器被钉死在 GDI PrintWindow 上；
        // 而 GDI 在全屏 D3D 场景会成片返回陈旧帧 → 画面停更 → 输入活性探针误判「游戏没响应」。
        // 给判定加有效期与消费上限：过期就强制重探一次（探不过自然会再落一次盘）。
        if (remembered is not null && CaptureBackendMemory.ShouldReprobe(remembered))
        {
            LogInternal($"上次的 GDI 判定已过期或已被复用 {remembered.Hits} 次" +
                $"（判定于 {remembered.At:yyyy-MM-dd HH:mm}），本次重新探测捕获后端", LogLevel.Info);
            remembered = null;
        }
        if (remembered is not null)
        {
            switch (remembered.Kind)
            {
                case CaptureBackendKind.Gdi:
                    LogInternal($"上次运行判定本机 WGC 捕获始终无帧（{remembered.At:yyyy-MM-dd HH:mm}），" +
                        "本次直接使用 GDI 捕获。若显卡驱动已修复，删除 data\\capture-backend.json 可恢复自动探测", LogLevel.Info);
                    if (await TryStartGdiCaptureAsync(w, h))
                    {
                        CaptureBackendMemory.NoteHit();
                        return;
                    }
                    LogInternal("GDI 捕获启动失败，忽略上次判定，走完整探测链", LogLevel.Warn);
                    break;
                case CaptureBackendKind.Warp:
                    Capture.ForceWarpDevice = true;
                    LogInternal("上次判定本机要用兼容模式，WGC 已用软渲染启动", LogLevel.Info);
                    break;
            }
        }
        // 后台停靠会把窗口移出屏幕：DXGI 桌面复制抓的是屏幕上那块区域，窗口不在屏幕上即黑屏失效，
        // 此时无论用户选什么都强制走 WGC → GDI 链（两者按窗口捕获，窗口在屏幕外照常出帧）
        bool park = _cfg.BackgroundParking.Enabled;
        if (park && _cfg.CaptureMode == CaptureMode.Dxgi)
            LogInternal("后台停靠已开：游戏窗口已移出屏幕，自动改用 WGC/GDI 捕获", LogLevel.Warn);
        if (!park && _cfg.CaptureMode == CaptureMode.Dxgi)
        {
            if (await TryStartDxgiAsync()) return;
            if (await TryStartWgcAsync()) return;
        }
        else
        {
            if (await TryStartWgcAsync()) return;
            if (!park && await TryStartDxgiAsync()) return;
        }
        if (await TryStartGdiCaptureAsync(w, h, failures)) return;
        throw new InvalidOperationException(
            "所有捕获后端均不可用：" + string.Join("；", failures) +
            "。请确认游戏窗口存在、显卡驱动正常（事件查看器查 dwm.exe 记录），必要时重启电脑。");
    }

    /// <summary>启动/切换到 GDI PrintWindow 捕获（无 D3D 依赖的最终兜底）。
    /// 启动降级链与运行期熔断降级共用：GDI 不创建 D3D 设备、不参与 DWM，
    /// WGC/DXGI 因显卡环境系统性失效（矿卡/无头卡/远程会话/驱动挂起）时仍能出图。
    ///
    /// 2026-10-29 实机故障修正：旧实现 `Start()` 一返回就打"已就绪"，于是日志出现
    /// 「21:28:14 已就绪」紧接「21:28:16 迟迟没有产出画面」的自相矛盾，并让下次启动
    /// 基于未经验证的判定直连 GDI。现在改为**等首帧（最多 2s）**才宣称就绪；
    /// 拿不到就把 GDI 自己的失败原因（PrintWindow/BitBlt/窗口是否响应）如实报出来。</summary>
    private async Task<bool> TryStartGdiCaptureAsync(int w, int h, ICollection<string>? failures = null)
    {
        try
        {
            _gdi ??= new GdiWindowCapture();
            bool firstFrame;
            if (!_gdi.IsRunning)
            {
                LogInternal("开始捕获游戏窗口（GDI PrintWindow 兜底，无 D3D 依赖，后台可捕获）", LogLevel.Warn);
                firstFrame = await Task.Run(() => _gdi.StartAndWaitFirstFrame(_window!.Handle, w, h));
            }
            else
            {
                // 已在运行却来"重建"：旧实现这里是空操作（Start 里 `if (_running) return`），
                // 但观察层照常计一次无帧重建、烧掉熔断预算 → 12 秒内三次"重建"全自动判死。
                // 现在改成真正的重启（停旧线程 + 重建 DIB），让这次重建名副其实。
                LogInternal("GDI 捕获重建（重启抓帧线程）", LogLevel.Debug);
                _gdi.Stop();
                await Task.Delay(150);
                firstFrame = await Task.Run(() => _gdi.StartAndWaitFirstFrame(_window!.Handle, w, h));
            }
            if (!firstFrame)
            {
                string reason = _gdi.LastError ?? "启动后 2 秒内未产出任何画面";
                string hang = GameWindow.IsResponding(_window!.Handle)
                    ? "窗口有响应"
                    : "★窗口无响应（游戏已卡死，重启游戏才能恢复）";
                LogInternal($"GDI 捕获启动后没有取到画面：{reason}；{hang}", LogLevel.Error);
                try { _gdi.Stop(); } catch { }
                failures?.Add($"GDI：{reason}（{hang}）");
                return false;
            }
            if (Observation.Provider != _gdi)
            {
                try { Capture.DisableSidecar(); } catch { }
                try { Capture.Stop(); } catch { }
                try { _dxgi?.Stop(); } catch { }
                Observation.SidecarObserver = null;
                Observation.AttachProvider(_gdi);
            }
            LogInternal($"GDI 兜底捕获已就绪（首帧已验证，{_gdi.FrameCount} 帧）", LogLevel.Success);
            return true;
        }
        catch (Exception ex)
        {
            LogInternal($"GDI 捕获不可用：{ex.Message}", LogLevel.Warn);
            try { _gdi?.Stop(); } catch { }
            failures?.Add($"GDI：{ex.Message}");
            return false;
        }
    }

    private Task? _pendingRestoreTask;
    private int _stopped;
    private string? _stopReason;

    /// <summary>等待停止时触发的后台手柄恢复任务简要完成（避免 Worker 立刻被杀导致恢复中途中断）。</summary>
    internal async Task WaitPendingRestoreAsync(int timeoutMs = 1200)
    {
        var t = _pendingRestoreTask;
        if (t is null || t.IsCompleted) return;
        await Task.WhenAny(t, Task.Delay(timeoutMs));
    }

    public void Stop() => StopInternal("正常停止", isError: false);

    /// <summary>
    /// 停止并等待主循环真正退出（审查修复）：StopInternal 只 Cancel，主循环可能仍在
    /// ObserveAsync/Pad 里；调用方紧接着 Dispose 会释放主循环正在用的 Observation/Pad360/_cts，
    /// 触发 ObjectDisposedException，甚至漏发 Stopped。停止路径应先 await 本方法再释放。
    /// 超时只记警告不抛出：宁可残留一次竞态，也不让"停止"卡死界面。
    /// </summary>
    public async Task StopAsync(int timeoutMs = 3000)
    {
        Interlocked.CompareExchange(ref _stopReason, "正常停止", null);
        try { _cts?.Cancel(); } catch { }
        var loop = _loop;
        if (loop is not null && !loop.IsCompleted
            && Volatile.Read(ref _loopThreadId) != Environment.CurrentManagedThreadId)
        {
            if (await Task.WhenAny(loop, Task.Delay(timeoutMs)) != loop)
                LogInternal($"[停止] 主循环 {timeoutMs}ms 内未退出，继续回收（可能有一次资源竞态）", LogLevel.Warn);
        }
        StopInternal("正常停止", isError: false);
    }

    private void StopInternal(string summaryReason, bool isError)
    {
        Interlocked.CompareExchange(ref _stopReason, summaryReason, null);
        try { _cts?.Cancel(); } catch { }
        if (Interlocked.Exchange(ref _stopped, 1) != 0) return;
        if (_requiresGamepad)
        {
            // 先断开再清零（顺序不能反）：Disconnect 会把 IsConnected 置 false + 撤代理 ACTIVE/PANIC，
            // 之后即使还有一拍场景线程在跑，SetButton 也已经进不去。
            try { Pad360.Disconnect(); } catch { }
            try { Pad360.ResetAll(); } catch { }
            // 全权接管收尾：恢复被禁用的真实手柄
            try
            {
                Input.PhysicalPadControl.RemoveSessionMarker();
                if (_cfg.HidHide.HidePhysicalGamepad && Input.PhysicalPadControl.HasPendingRestore())
                    _pendingRestoreTask = Input.PhysicalPadControl.RestoreAsyncFireAndForget();
            }
            catch { }
        }
        // 先还原后台停靠的窗口位置，再断捕获（还原依赖窗口仍在捕获会话里无影响，但先还原能让用户立刻看到游戏）
        try { _parker?.Stop(); } catch { }
        // 显式停止捕获会话：挂机停止后不再后台抓帧。
        // 长时间运行的 WGC 捕获会使 dwm.exe 内存累积膨胀，空闲期必须断开。
        try { Capture.Stop(); } catch { }
        try { _dxgi?.Stop(); } catch { }
        try { _gdi?.Stop(); } catch { }
        _lastObs = null;
        _roundObs = null;
        // 注意：上面 Disconnect 只在停止时发生。挂机运行期间绝不反复断开/重连虚拟手柄——
        // 手柄一旦被游戏看到「断开→重连」，eFootball 会把光标停靠到顶部头部的「手柄归属」图标上，
        // 重连设备的 Left/A 全部失效（焦点不在磁贴行）。运行期自愈走 ReconnectPadAsync，
        // 仅在提交连续失败（手柄实质已失效）时才重建。
        WriteSessionSummary(summaryReason, isError);
        try { (Scenario as IModuleLifecycle)?.OnModuleStopped(); } catch { }
        WeChatFeed.SessionStop();
    }

    /// <summary>异常停止（场景报错终止）：自动留档当前画面并写入异常会话摘要后停止。
    /// 用户反馈排障从「读日志猜画面」变成直接看帧。</summary>
    public void StopWithError(string reason)
    {
        SaveFailureDump(reason);
        StopInternal($"异常停止：{reason}", isError: true);
    }

    /// <summary>本次运行是否已写过会话摘要（Stop 可能被多处调用，摘要只写一次）。</summary>
    private bool _summaryWritten;
    /// <summary>
    /// 会话摘要：一行日志 + 一条 JSONL（data\session-summary.jsonl）。
    /// 用途是把「这次挂了多久、打了多少场、为什么停」变成可聚合数据——
    /// 此前这些信息只散落在日志里，想比较两天的成绩得自己翻。
    /// </summary>
    private void WriteSessionSummary(string reason, bool isError)
    {
        if (_summaryWritten) return;
        _summaryWritten = true;
        _summarizing = true;
        try
        {
            var s = Stats;
            TimeSpan dur = s.StartedAt is { } t ? DateTime.Now - t : TimeSpan.Zero;
            int suppressed = Pad360 is DryRunPad dr ? dr.SuppressedActions : 0;
            string line = $"本次会话摘要：场次 {s.MatchesDone}（关键 {s.KeyMatches}）· 用时 {dur:hh\\:mm} · " +
                          (Scenario is not null ? $"场景 {Scenario.Name} · " : "") +
                          (suppressed > 0 ? $"影子模式拦截 {suppressed} 次输入 · " : "") +
                          $"结束原因：{reason}";
            LogInternal(line, isError ? LogLevel.Warn : LogLevel.Success);
            var record = new
            {
                at = DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss"),
                mode = Scenario?.Name ?? EngineModes.Observe,
                matches = s.MatchesDone,
                keyMatches = s.KeyMatches,
                playersMaxed = s.PlayersMaxed,
                durationMinutes = Math.Round(dur.TotalMinutes, 1),
                dryRun = _cfg.DryRun,
                reason,
                error = isError,
            };
            string path = Path.Combine(AppPaths.DataDir, "session-summary.jsonl");
            Directory.CreateDirectory(AppPaths.DataDir);
            File.AppendAllText(path, global::System.Text.Json.JsonSerializer.Serialize(record) + Environment.NewLine);
            Notifier.Send(_cfg, $"挂机{(isError ? "异常停止" : "已停止")}", line,
                isError ? NotifyKind.Error : NotifyKind.Stop, FeedQuietLog);
        }
        catch (Exception ex)
        {
            LogInternal($"会话摘要写入失败：{ex.Message}", LogLevel.Debug);
        }
        finally
        {
            _summarizing = false;
        }
    }

    /// <summary>
    /// 异常留档：当前帧存 JPG 到 data\failures\日期\（文件名带原因），滚动保留最近 7 天 / 200MB。
    /// 存图失败静默（留档不影响挂机）。
    /// </summary>
    public void SaveFailureDump(string reason)
    {
        try
        {
            if (LatestFrame is not { } f || f.Bgra.Length == 0) return;
            var pixels = (byte[])f.Bgra.Clone();
            string safeReason = new string(reason.Select(c => char.IsLetterOrDigit(c) ? c : '_').Take(40).ToArray());
            string day = DateTime.Now.ToString("yyyyMMdd");
            string dir = Path.Combine(AppPaths.DataDir, "failures", day);
            LogInternal($"已保存异常画面留档：data\\failures\\{day}\\", LogLevel.Info);
            _ = Task.Run(() =>
            {
                try
                {
                    Directory.CreateDirectory(dir);
                    var info = new SKImageInfo(f.Width, f.Height, SKColorType.Bgra8888, SKAlphaType.Premul);
                    unsafe
                    {
                        fixed (byte* p = pixels)
                        {
                            using var bmp = new SKBitmap();
                            if (!bmp.InstallPixels(info, (nint)p, info.RowBytes)) return;
                            using var img = SKImage.FromBitmap(bmp);
                            using var data = img.Encode(SKEncodedImageFormat.Jpeg, 85);
                            using var fs = File.Create(Path.Combine(dir, $"{DateTime.Now:HHmmss_fff}_{safeReason}.jpg"));
                            data.SaveTo(fs);
                        }
                    }
                    CleanupFailureDumps();
                }
                catch { /* 留档失败静默 */ }
            });
        }
        catch { }
    }

    /// <summary>failure 留档滚动清理：删 7 天前的日目录；总量超 200MB 从最旧开始删。</summary>
    private static void CleanupFailureDumps()
    {
        try
        {
            string root = Path.Combine(AppPaths.DataDir, "failures");
            if (!Directory.Exists(root)) return;
            var cutoff = DateTime.Now.AddDays(-7);
            long totalBytes = 0;
            var dayDirs = Directory.GetDirectories(root).OrderBy(d => d).ToList();
            foreach (var d in dayDirs.Where(d => global::System.DateTime.TryParseExact(
                         Path.GetFileName(d), "yyyyMMdd", null,
                         global::System.Globalization.DateTimeStyles.None, out var t) && t < cutoff).ToList())
            {
                try { Directory.Delete(d, recursive: true); } catch { }
            }
            dayDirs = Directory.GetDirectories(root).OrderBy(d => d).ToList();
            var files = dayDirs.SelectMany(Directory.EnumerateFiles).Select(f => new FileInfo(f)).ToList();
            totalBytes = files.Sum(fi => fi.Length);
            const long cap = 200L * 1024 * 1024;
            foreach (var fi in files)
            {
                if (totalBytes <= cap) break;
                try
                {
                    totalBytes -= fi.Length;
                    fi.Delete();
                }
                catch { }
            }
        }
        catch { }
    }

    // ---------------- 输入活性 / 玩家 1 归属 ----------------
    /// <summary>
    /// 输入活性探针（P0-1）：同一屏文字连续 <see cref="InputLivenessProbe.StuckMs"/> 一字不差、
    /// 期间又按过键 → 按 下/A/B 验证游戏是否真的收到了输入；三次都没反应就判死并抛出
    /// <see cref="InputNotRespondingException"/>（主循环转成一句可操作提示后停止）。
    ///
    /// 为什么用「文字指纹」而不是像素差：菜单有背景动画，像素永远在变，像素口径会把
    /// "动画在动、输入全死"误判成正常。文字指纹只有在页面内容变化时才变——真正卡住时
    /// 它是一字不差的。比赛中的比分/计时每秒都在变，因此比赛绝不会误触发。
    /// </summary>
    private async Task CheckInputLivenessAsync(Observation obs, CancellationToken ct)
    {
        // 影子模式不操作游戏；未接管手柄说明本来就没在给游戏发输入
        if (_cfg.DryRun || !_cfg.HidHide.HidePhysicalGamepad) return;
        if (Pad360 is DryRunPad || !Pad360.IsConnected) return;
        // 比赛里按键有游戏语义（会真的踢球/暂停），且比分与计时天然在变——
        // 只在菜单类页面做输入诊断；比赛进行中直接清空计时。
        if (Scenario is { InMatch: true } || RestartGameRequested)
        {
            _stuckText = "";
            _livenessProbed = false;
            _livenessDeadStreak = 0;
            return;
        }
        string sig = InputLivenessProbe.TextSignature(obs.Ocr);
        if (!InputLivenessProbe.IsReadable(sig))
        {
            // 黑屏/加载页/比赛中（文字不足）：不参与判定，并清空计时
            _stuckText = "";
            _livenessProbed = false;
            return;
        }
        // 只有水印的一屏（加载/开赛过场）与满屏球场的画面（进球庆祝/回放/镜头切换）都不吃
        // 下/A/B 这三下，文字也天然不变——拿它们做活性判据必然误判。2026-11-20 00:52 实机：
        // 开赛加载停在球场全景，OCR 只剩「eFootball | X | 版本号…」，签名长度够长，
        // 45 秒后探针判「手柄输入已死」直接停掉挂机（用户看到的是"没出错却自己停了"）。
        if (InputLivenessProbe.IsWatermarkPage(obs.Ocr) || ScreenProbe.LooksLikePitch(obs.Frame))
        {
            _stuckText = "";
            _livenessProbed = false;
            _livenessDeadSig = "";
            _livenessDeadStreak = 0;
            return;
        }
        long now = Environment.TickCount64;
        if (now < _livenessRetryAt) return; // 上一次判死已进入冷却，等复核点
        if (sig != _stuckText)
        {
            _stuckText = sig;
            _stuckSinceTick = now;
            _stuckActionBase = Pad.ActionCount;
            _livenessProbed = false;
            // 仅当画面文字真正离开失败签名时清零连续判死计数；冷却结束回到同一失败页须保留计数=1
            if (sig != _livenessDeadSig)
            {
                _livenessDeadStreak = 0;
                _livenessDeadSig = "";
            }
            return;
        }
        if (_livenessProbed) return;                       // 本轮卡住只探一次，避免反复按键
        if (now - _stuckSinceTick < InputLivenessProbe.StuckMs) return;
        if (Pad.ActionCount - _stuckActionBase < InputLivenessProbe.MinActionsDuringStuck) return;
        _livenessProbed = true;
        LogInternal($"[输入自检] 页面文字 {InputLivenessProbe.StuckMs / 1000}s 未变且期间按过键，" +
            "开始探测游戏是否还收得到手柄输入…", LogLevel.Warn);
        var r = await InputLivenessProbe.ProbeAsync(obs, o => ObserveAsync(o, forceOcr: true), Pad, null, ct);
        if (r.Alive)
        {
            LogInternal("[输入自检] 通过：第一轮探针正常，继续挂机", LogLevel.Info);
            _stuckText = "";
            _livenessDeadStreak = 0;
            _livenessDeadSig = "";
            return;
        }
        // 给"刚好在加载/过场"留一条退路：等 2 秒看页面文字会不会自己更新（加载页的提示语、
        // 对战双方信息都会变）。慢机器上 45 秒的加载画面不该被判成"手柄已死"。
        await Task.Delay(2000, ct);
        var after = await ObserveAsync(ct, forceOcr: true);
        if (InputLivenessProbe.TextSignature(after.Ocr) != sig)
        {
            LogInternal("[输入自检] 通过：页面自行更新（加载/过场），继续挂机", LogLevel.Info);
            _stuckText = "";
            _livenessDeadStreak = 0;
            _livenessDeadSig = "";
            return;
        }
        // 第二轮确认：仍然三次按键都无反应才判死
        var r2 = await InputLivenessProbe.ProbeAsync(after, o => ObserveAsync(o, forceOcr: true), Pad, null, ct);
        if (r2.Alive)
        {
            LogInternal("[输入自检] 通过：第二轮探针正常，继续挂机", LogLevel.Info);
            _stuckText = "";
            _livenessDeadStreak = 0;
            _livenessDeadSig = "";
            return;
        }
        // 判死前最后一道复核：探针前后已经花掉 6 秒，画面可能刚好切进加载/过场
        var last = await ObserveAsync(ct, forceOcr: true);
        if (InputLivenessProbe.IsWatermarkPage(last.Ocr) || ScreenProbe.LooksLikePitch(last.Frame))
        {
            LogInternal("[输入自检] 通过：已进加载或球场画面，继续挂机", LogLevel.Info);
            _stuckText = "";
            _livenessDeadStreak = 0;
            _livenessDeadSig = "";
            return;
        }
        _livenessDeadStreak++;
        if (_livenessDeadStreak < 2)
        {
            // 一次判死就停挂机会白丢整晚（加载慢/过场长/网络抖动都可能让按键"没反应"）：
            // 先停机不安置，改成"安静等 3 分钟再复核"，期间不盲按（恢复轮询节奏由签名变化/冷却到期触发）。
            LogInternal($"[输入自检] 两轮按键都没反应（{r.Detail} / 二轮 {r2.Detail}），" +
                $"但先不停挂机：安静等 {LivenessRetryCooldownMs / 60_000} 分钟再复核一次" +
                "（加载慢/长过场也会这样；确实已死的话下一轮会停）", LogLevel.Warn);
            _livenessDeadSig = sig;
            _livenessRetryAt = Environment.TickCount64 + LivenessRetryCooldownMs;
            _stuckText = "";
            _livenessProbed = false;
            return;
        }
        LogInternal($"[输入自检] 输入无响应（{r.Detail} / 二轮 {r2.Detail}）", LogLevel.Error);
        throw new InputNotRespondingException(InputLivenessProbe.DeadMessage);
    }

    /// <summary>判死后的复核冷却：第一次只警告并等这么久，第二次才真停。</summary>
    private const long LivenessRetryCooldownMs = 3 * 60_000;

    /// <summary>
    /// 玩家 1 归属巡检（P0-2）：启动时用摇杆微码验证过一次，但真实手柄蓝牙重连、
    /// 其他手柄软件启动、ViGEm 设备重枚举都会让 slot0 在中途易主——此后 bot 每个键都会被游戏忽略，
    /// 而日志看起来一切正常。每 5 分钟零副作用探测一次（只写摇杆值，不按任何键）：
    /// 连续两次读不到微码才认定归属漂移，然后重连一次抢回；仍抢不回就明确报错并写入"最近错误"，
    /// 不再让用户对着"在跑但没反应"的界面猜。
    /// </summary>
    private async Task CheckPadOwnershipAsync(CancellationToken ct)
    {
        if (_cfg.DryRun || !_cfg.HidHide.HidePhysicalGamepad) return;
        // 进程内代理不占系统槽位：slot0 上是真实手柄也无所谓（游戏读的是代理喂的状态）。
        if (!PadBackendInfo.RequiresSlotZero(Pad360.Kind)) return;
        if (Pad360 is DryRunPad || !Pad360.IsConnected) return;
        // 摇杆微码探测会把左摇杆打到 (-31000,-31000) 120ms：比赛里那是在操控球员，必须避开。
        if (Scenario is { InMatch: true }) return;
        long now = Environment.TickCount64;
        if (now - _lastWitnessTick < 5 * 60_000) return;
        _lastWitnessTick = now;
        var r1 = PadSlotWitness.Probe(Pad360);
        if (r1.VirtualInSlot0)
        {
            if (_padOwnershipLostLogged)
            {
                _padOwnershipLostLogged = false;
                Stats.LastError = "";
                LogInternal("已抢回玩家 1：虚拟手柄重新独占游戏输入（引擎监控）", LogLevel.Success);
                EmitStats();
            }
            return;
        }
        // 单次读不到可能是 XInput 状态刷新的一拍抖动：连续两次复测（共 3 次读）都失败才动手。
        // 重连会让游戏看到"手柄断开→重连"，代价不小，宁可多等 3 秒也不能误触发。
        await Task.Delay(1500, ct);
        if (PadSlotWitness.Probe(Pad360).VirtualInSlot0) return;
        await Task.Delay(1500, ct);
        if (PadSlotWitness.Probe(Pad360).VirtualInSlot0) return;
        LogInternal("玩家 1 归属漂移：虚拟手柄已不在 slot0（游戏会无视 bot 的所有按键），正在重连抢回…",
            LogLevel.Warn);
        await ReconnectPadAsync();
        await Task.Delay(800, ct);
        if (PadSlotWitness.Probe(Pad360).VirtualInSlot0)
        {
            LogInternal("已抢回玩家 1：虚拟手柄重新独占游戏输入（引擎监控）", LogLevel.Success);
            return;
        }
        _padOwnershipLostLogged = true;
        Stats.LastError = "虚拟手柄不在玩家 1，游戏收不到任何操作（真实手柄或其他手柄软件占用了 slot0）";
        LogInternal("玩家 1 仍不属于本程序的虚拟手柄：游戏不会响应 bot 的任何按键。\n" +
            "请关闭真实手柄电源，或退出 DS4Windows / reWASD / Steam Input 等手柄模拟软件后重新开始挂机。",
            LogLevel.Error);
        EmitStats();
    }

    // ---------------- 感知观察 ----------------
    /// <summary>
    /// 按需碎词重读（零空闲成本）：仅在场景连续判 Unknown 且帧内有碎词时调用，
    /// 对逐字碎词行做 ×2 裁切放大重读并更新 <paramref name="obs"/>。
    /// </summary>
    public async Task<Observation> RereadFragmentsAsync(Observation obs, CancellationToken ct)
    {
        var (enriched, stats) = await Ocr.RereadFragmentsAsync(obs.Frame, obs.Ocr, ct);
        if (stats.LinesChanged <= 0) return obs;
        LogInternal($"[OCR] 未知画面触发碎词重读：改写 {stats.LinesChanged}/{stats.LinesReread} 行", LogLevel.Info);
        var updated = obs with { Ocr = enriched };
        _lastObs = updated;
        return updated;
    }

    /// <summary>
    /// 获取一帧新鲜画面 → OCR（节流）→ YOLO 检测（仅新帧）→ 组装 Observation 并派发事件。
    /// 捕获自愈 + OCR 节流由 ObservationService 负责。
    /// </summary>
    /// <param name="forceOcr">true = 绕过 OCR 节流（输入活性探针按键后必须读到"按键之后"的画面，
    /// 否则拿到的是按键前的缓存结果，探测必然误判为无变化）。静帧去重仍然生效——像素逐像素相同
    /// 的帧本来就不需要重跑 OCR。</param>
    public async Task<Observation> ObserveAsync(CancellationToken ct, bool forceOcr = false)
    {
        if (!forceOcr && _roundObs is { } cached)
        {
            _roundObs = null;
            return cached;
        }
        // 比赛画面（OCR 零词 + YOLO 零框）文字密度天然为零——全帧 OCR 是观察循环里最大
        // 单项 CPU，比赛中基本全浪费（比赛判定靠角区探针 + YOLO，见下方注释）。上一轮感知
        // 为全空时把 OCR 间隔放宽 3 倍，但封顶 2.5s：纯文字弹窗没有 YOLO 框可提前触发，
        // 旧上限 5s 会让它最多晚 5 秒才被识别；YOLO 一出现框，下一轮立刻恢复常规节奏。
        int ocrIntervalMs = forceOcr ? 0 : _cfg.Timing.OcrIntervalMs;
        if (!forceOcr && _lastObs is { } prev && prev.Ocr.Words.Count == 0 && prev.Detections.Count == 0)
            ocrIntervalMs = Math.Min(ocrIntervalMs * 3, 2500);
        long padBusyMs = Pad.BusyMs;
        var res = await Observation.ObserveAsync(ct, ocrIntervalMs,
            afterInput: padBusyMs != _lastRecognizedPadBusyMs);
        if (res.Recognized) _lastRecognizedPadBusyMs = padBusyMs;
        var f = res.Frame;
        var ocr = res.Ocr;
        // 分段耗时留给主循环的 PerfTrace（P1-14）：命中缓存时为 0，如实反映"这轮没花 OCR 时间"
        _lastFrameWaitMs = res.FrameWaitMs;
        _lastHashMs = res.HashMs;
        _lastOcrMs = res.OcrMs;
        _lastYoloMs = 0;
        // 距上次 OCR 不足间隔时返回缓存帧，直接复用上一次感知结果（仍刷新窗口可信度，避免遮挡/最小化/关窗滞后）
        if (_lastObs is not null && _lastObs.Frame == f && _lastObs.Ocr == ocr &&
            _lastObs.OcrMatchesFrame == res.OcrMatchesFrame &&
            _lastObs.CaptureGeneration == res.CaptureGeneration)
        {
            UpdateUntrustedReason(res.OcrMatchesFrame ? ocr : OcrResult.Empty);
            return _lastObs;
        }
        long tYolo0 = Environment.TickCount64;
        // observe 合并路径已经顺带跑过检测（同一帧、同一侧车进程），直接复用；
        // 没有缓存（侧车未启用/未请求/失败）才走原来的进程内或独立侧车检测。
        var dets = Observation.TakeRoundDetections(f);
        if (dets is null) dets = await _perception!.DetectAsync(f, ct);
        _lastYoloMs = Environment.TickCount64 - tYolo0;
        var obs = new Observation(f, ocr, dets)
        {
            OcrMatchesFrame = res.OcrMatchesFrame && Observation.IsCurrentGeneration(res.CaptureGeneration),
            CaptureGeneration = res.CaptureGeneration,
        };
        UpdateUntrustedReason(obs.OcrMatchesFrame ? ocr : OcrResult.Empty);
        if (res.Recognized && _requiresGamepad && Scenario is { } scenario &&
            _lastObsUntrustedReason is null && Ocr.EngineKind != OcrEngineKind.UnlimitedOcr &&
            TargetedOcr.CanRead(obs))
        {
            long started = Environment.TickCount64;
            bool pitch = ScreenProbe.LooksLikePitch(f);
            var page = MatchBrain.Classify(dets, ocr, ScreenProbe.CornerHasContent(f),
                allowCornerInMatch: false, mostlyLightPage: ScreenProbe.IsMostlyLightPage(f), pitchLike: pitch);
            var request = scenario.RequestTargetedOcr(obs, page);
            try
            {
                var refined = await TargetedOcr.RecoverAsync(obs, page, pitch, request, Ocr.RecognizeTargetCropAsync, ct);
                if (!ReferenceEquals(ocr, refined) &&
                    Observation.TryRefineOcr(f, ocr, refined, res.CaptureGeneration))
                {
                    ocr = refined;
                    obs = obs with { Ocr = refined };
                }
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
            catch (Exception) { /* Optional local OCR must not invalidate successful full OCR. */ }
            _lastOcrMs += Environment.TickCount64 - started;
            // A capture switch during the crop must not authorize actions on the old snapshot.
            if (!Observation.IsCurrentGeneration(res.CaptureGeneration))
            {
                ocr = OcrResult.Empty;
                obs = obs with { Ocr = ocr, OcrMatchesFrame = false };
            }
            UpdateUntrustedReason(obs.OcrMatchesFrame ? ocr : OcrResult.Empty);
        }
        _lastObs = obs;
        // 挂机智能自动采样（仅当开启且非手动采样场景自身时触发，避免双写）：
        // 统一经过黑屏/重复/反标清洗，以无损 PNG + 标准 YOLO/OCR/未知页提示词写入 data\samples\。
        if (obs.OcrMatchesFrame && _cfg.Learning.CollectSuspicious && _requiresGamepad && _lastObsUntrustedReason is null)
        {
            var screen = MatchBrain.Classify(dets, ocr,
                ScreenProbe.CornerHasContent(f),
                allowCornerInMatch: false,
                ScreenProbe.IsMostlyLightPage(f),
                pitchLike: ScreenProbe.LooksLikePitch(f));
            var training = MatchBrain.CollectTrainingFrame(ocr, dets);
            // 水印/加载页只是过场，不是需要“应变”的未知界面；写进 unknown 只会污染数据集。
            bool loadingPage = screen == MatchScreen.Unknown && training is null && InputLivenessProbe.IsWatermarkPage(ocr);
            if (!loadingPage)
            {
                string? tag = training?.Tag ?? (screen == MatchScreen.Unknown ? null : screen.ToString());
                string reason = training?.Reason ?? (screen == MatchScreen.Unknown ? "挂机遇到未知页面" : $"挂机采样：{screen}");
                // 未知页按聚类分别节流：原来共用一个 unknown_auto，60 秒内只能抓到一种未知页。
                string throttleKey = tag ?? UnknownPagePromptBuilder.BuildUnknownThrottleKey(ocr);
                long nowSample = Environment.TickCount64;
                int throttleMs = Math.Max(5, _cfg.Learning.ThrottleSeconds) * 1000;
                bool allow = false;
                lock (_suspiciousDumpTicks)
                {
                    if (!_suspiciousDumpTicks.TryGetValue(throttleKey, out long last) || nowSample - last >= throttleMs)
                    {
                        _suspiciousDumpTicks[throttleKey] = nowSample;
                        allow = true;
                    }
                }
                if (allow)
                {
                    var saved = SampleWriter.TryRecordFrame(f, ocr, dets, screen, "auto",
                        pageTagOverride: training?.Tag, note: reason);
                    if (saved.Saved && saved.Bucket == "unknown")
                        LogInternal($"采样 → 未知页 {saved.PageId}（{ocr.Words.Count} 词）", LogLevel.Debug);
                }
            }
        }
        // ---------------- 事件派发 ----------------
        bool yoloOn = _perception!.YoloEnabled;
        string summary = $"OCR {ocr.Words.Count} 词" + (yoloOn ? $" / 检测 {dets.Count} 框" : "");
        var evidence = dets.Select(d => $"{d.ClassName} {d.Score:F2}").Take(8).ToList();
        ScreenChanged?.Invoke(new ScreenEvent
        {
            Screen = summary,
            Score = yoloOn ? dets.Count : ocr.Words.Count,
            Evidence = evidence,
        });
        if (Stats.LastScreen != summary)
        {
            Stats.LastScreen = summary;
            Stats.LastScreenEvidence = string.Join(",", evidence);
            LogInternal($"感知 → {summary}（{Stats.LastScreenEvidence}）", LogLevel.Debug);
            EmitStats();
        }
        // 周期性输出 OCR 原文（Debug 级：比赛中 YOLO 无检测是常态，Warn 会刷屏）。
        // 零检测帧 5s 一条（过场/比赛画面）；有检测帧 30s 一条——此前只在零检测时输出，
        // 带按钮框的弹窗帧（如关键比赛弹窗）恰恰永远没有 OCR 线索，远程排障抓瞎
        // （2026-10-15 关键比赛弹窗反馈包实测）。
        long now = Environment.TickCount64;
        if (now - _lastOcrDumpTick > (dets.Count == 0 ? 5000 : 30000))
        {
            _lastOcrDumpTick = now;
            // 全量输出：Take(25) 在 90~125 词的页面上只见零头（2026-10-21 反馈包：
            // 组别主页的 前往比赛/组别分布 是否在剩余 66 词里全靠猜，远程排障瞎子）
            var words = ocr.MergedWords.Select(w => w.Text);
            LogInternal($"[OCR原文] {string.Join(" | ", words)}", LogLevel.Debug);
        }
        Observed?.Invoke(obs);
        return obs;
    }

    // ---------------- 杂项 ----------------

    /// <summary>
    /// 可疑帧自动收集：判定卡住/低置信度时把当前画面存到 data\samples\日期\，
    /// 供用户抽查后补进 OcrText 替换表/探针。只写图，不读回、不改任何判定行为，失败静默。
    /// 按 tag 分别节流（默认60s），防同一问题刷屏。线程安全：供各场景状态机调用。
    /// </summary>
    public void DumpSuspiciousFrame(FrameData f, string tag, string reason)
    {
        var cfg = _cfg.Learning;
        if (!cfg.CollectSuspicious) return;
        // 拍到的是软件自身界面/被遮挡的桌面截图时不落盘：这类帧会被打上 InMatch/LeaguePage
        // 之类的游戏标签，混进 data\samples 就是把错标样本喂给训练（2026-11-29 实机混进 11 帧）。
        if (_lastObsUntrustedReason is not null) return;
        long now = Environment.TickCount64;
        int throttleMs = Math.Max(5, cfg.ThrottleSeconds) * 1000;
        lock (_suspiciousDumpTicks)
        {
            if (_suspiciousDumpTicks.TryGetValue(tag, out long last) && now - last < throttleMs) return;
            _suspiciousDumpTicks[tag] = now;
        }
        var obs = _lastObs;
        var ocr = obs?.Ocr ?? OcrResult.Empty;
        var dets = obs?.Detections ?? Array.Empty<Core.Vision.Yolo.YoloDetection>();
        var screen = MatchBrain.Classify(dets, ocr);
        SampleWriter.TryRecordFrame(f, ocr, dets, screen, "auto_suspicious",
            pageTagOverride: tag, note: reason);
    }

    public void LogInternal(string msg, LogLevel lv)
    {
        Log?.Invoke($"[{DateTime.Now:HH:mm:ss}] {msg}", lv);
        // 警告/错误同步进微信动态（错误立即推、警告合并；摘要期间跳过防双发）
        if (!_summarizing && lv is LogLevel.Warn or LogLevel.Error)
        {
            WeChatFeed.LogLine(msg, lv, FeedQuietLog);
            EmitStats();
        }
    }

    /// <summary>
    /// 当前捕获是否"拍整屏"（桌面复制 / 侧车 dxgi 后端）。
    /// 只有这类捕获会被别的窗口遮挡影响：WGC 窗口捕获与 PrintWindow 取的都是游戏自己的窗口内容，
    /// 被遮挡照样可用，所以不能对它们做遮挡暂停，否则用户把界面摆在游戏上就会被无辜停掉。
    /// 注意侧车跑在 <see cref="CaptureHost"/> 里——旧实现只判 <c>Provider is SidecarCaptureProvider</c>，
    /// 而 Provider 永远是宿主本身，于是侧车 dxgi 的遮挡判定从未生效（2026-11-29 复查）。
    /// </summary>
    private void UpdateUntrustedReason(OcrResult ocr)
    {
        // 帧可信度：这一帧到底是不是"游戏画面"。桌面复制拍整屏，软件自己的窗口或任何聊天/
        // 浏览器窗口压在游戏上时，帧里就是别人的界面——分类器仍会硬判成 InMatch/LeaguePage，
        // 于是连按 A、满级计数误报、桌面截图还被当样本写进 data\samples（2026-11-29 实机）。
        // 判据两条：① OCR 里有 ≥2 条本软件界面专有控件文案；②（仅桌面复制）游戏客户区中心
        // 的顶层窗口已不是游戏。都不成立才认为这帧可信。
        _lastObsUntrustedReason = null;
        if (_requiresGamepad)
        {
            if (OwnWindowGuard.LooksLikeOwnGui(ocr))
                _lastObsUntrustedReason = "own_gui";
            else if (IsDesktopWideCapture())
            {
                if (_window is null || !GameWindow.IsGameWindowAlive(_window.Handle))
                    _lastObsUntrustedReason = "window_gone";
                else if (GameWindow.IsClientCovered(_window.Handle))
                    _lastObsUntrustedReason = "covered";
            }
        }
    }

    private bool IsDesktopWideCapture()
    {
        if (Observation.Provider is DxgiDesktopCaptureVortice) return true;
        var sidecar = (Observation.Provider as CaptureHost)?.Sidecar;
        return sidecar is not null && SidecarBackendIsDesktopWide(sidecar.Backend);
    }

    /// <summary>侧车后端是否"拍整屏"（纯函数便于单测）。后端要等第一帧通知才填（auto 可能是 wgc），
    /// 未知时按整屏对待：这条路径只决定"要不要多判一道遮挡/窗口存活"，误判的代价是短暂停手，
    /// 漏判的代价是对着别人的窗口连按 A。</summary>
    internal static bool SidecarBackendIsDesktopWide(string? backend) =>
        backend is not { Length: > 0 } || string.Equals(backend, "dxgi", StringComparison.OrdinalIgnoreCase);

    /// <summary>停靠黑帧日志里描述当前捕获链路（说明它为什么看不见屏外的游戏窗口）。</summary>
    private string DescribeCaptureKindForPark()
    {
        var sidecar = (Observation.Provider as CaptureHost)?.Sidecar;
        if (sidecar is not null)
            return $"Rust sidecar（{sidecar.Backend ?? "auto"}）";
        return Observation.Provider switch
        {
            GdiWindowCapture => "GDI PrintWindow",
            DxgiDesktopCaptureVortice => "DXGI 桌面复制",
            _ => Observation.Provider?.GetType().Name ?? "未知",
        };
    }

    /// <summary>
    /// 采样判定一帧是否接近全黑（RGB 均 &lt;8 的采样点 ≥99%）。
    /// 用于 DXGI 启动黑帧校验：驱动异常/虚拟显示器下桌面复制产出黑帧，感知不可用。
    /// </summary>
    internal static bool IsMostlyBlack(FrameData f)
    {
        var bgra = f.Bgra;
        if (bgra.Length < 4) return true;
        const int step = 97; // 步长取素数散布采样，覆盖整幅画面
        int total = 0, dark = 0;
        for (int i = 0; i + 3 < bgra.Length; i += step * 4)
        {
            total++;
            if (bgra[i] < 8 && bgra[i + 1] < 8 && bgra[i + 2] < 8) dark++;
        }
        return total > 0 && dark * 100 / total >= 99;
    }

    /// <summary>
    /// GDI 陈旧帧告警。菜单页静止是合法状态，只在比赛中判断：比赛画面不可能连续 3 秒像素完全一致，
    /// 一旦如此就是捕获在反复返回同一张旧图。这种故障不抛异常（LastError 为空、帧数照涨），
    /// 只会让所有「画面变没变」的判断整体失效，现场表现就是挂机卡在某一页 —— 必须变成可见告警。
    /// </summary>
    private void CheckCaptureStaleness()
    {
        if (Scenario is not { InMatch: true }) return;
        if (Observation.Provider is not GdiWindowCapture gdi) return;
        if (gdi.StaleFrameStreak < StaleFrameWarnStreak) return;
        if ((DateTime.Now - _lastStaleWarnAt).TotalMinutes < 5) return;
        _lastStaleWarnAt = DateTime.Now;
        LogInternal($"捕获疑似陈旧帧：GDI 已连续 {gdi.StaleFrameStreak} 帧画面完全一致（比赛中不应出现）。" +
            "画面可能已停止更新，按键与识别都在基于旧画面判断 —— 请改用 WGC/DXGI 捕获，" +
            "或删除 data\\capture-backend.json 让程序下次重新探测", LogLevel.Warn);
    }

    private void EmitStats() => StatsChanged?.Invoke(Stats);

    /// <summary>场景主动触发统计推送（如赛后实力评分读到后立即刷新 GUI，不等统计周期）。</summary>
    public void EmitStatsNow() => EmitStats();

    public void Dispose()
    {
        // 先取消并等待主循环退出，再执行 StopInternal()，避免 _loop 与 OnModuleStopped/_parker.Stop 并发竞态
        try { _cts?.Cancel(); } catch { }
        var loop = _loop;
        if (loop is { IsCompleted: false }
            && Volatile.Read(ref _loopThreadId) != Environment.CurrentManagedThreadId)
        {
            try
            {
                if (!loop.Wait(1500))
                    LogInternal("[停止] 主循环 1.5 秒内未退出，Dispose 仍继续清理", LogLevel.Warn);
            }
            catch { /* 循环内部异常由循环自己记录，这里只关心是否退出 */ }
        }
        Stop();
        Pad.SetSessionToken(CancellationToken.None);
        // 推理资源（OCR/YOLO/ONNX）由 EngineServices 进程级持有，这里只回收引擎自己的
        // 捕获/观察资源；下次开始挂机直接复用，不要再 Dispose（否则模型又得重载一遍）
        try { _teaching.Flush(); } catch { }
        try { Observation.Dispose(); } catch { }
        try { Capture.Dispose(); } catch { }
        try { _dxgi?.Dispose(); } catch { }
        try { _gdi?.Dispose(); } catch { }
        try { Pad360.Dispose(); } catch { }
        // 释放会话令牌源（每次 start 都 new 一个，反复启停会累积泄漏）
        try { _cts?.Dispose(); } catch { }
        _cts = null;
        GC.SuppressFinalize(this);
    }
}

/// <summary>后台监察熔断异常：捕获链路短时间内反复中断，继续重试只会拖垮系统（典型：WGC 反复触发 DWM 崩溃黑屏）。主循环收到后直接停止任务，不再自愈重试。</summary>
public sealed class CaptureUnrecoverableException : Exception
{
    public CaptureUnrecoverableException(string message) : base(message) { }
}




