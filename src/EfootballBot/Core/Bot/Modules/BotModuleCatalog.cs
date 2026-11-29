using EfootballBot.Core.Bot.Scenarios;
using EfootballBot.Core.Bot.Scenarios.AiLadder;
using EfootballBot.Core.Bot.Scenarios.MyLeague;
using EfootballBot.Core.Bot.Scenarios.Sampling;
using EfootballBot.Core.Bot.Scenarios.Stud;
using EfootballBot.Core.Bot.Scenarios.Weekly;

// ===========================================================================
// 架构锁 · 注册表层 Core/Bot/Modules（v7.2）
// 本层职责：模块清单 —— id / 场景或工具 / 工厂 / 是否可接力。
// 硬约束（构建期 tools/arch-guard/arch-guard.ps1 强制，违反即编译失败）：
//   · 模块 id 字面量只许出现在本层；别处一律用 ModuleIds 常量
//   · 具体场景只许在本层 new（BotModuleCatalog 是唯一工厂入口）
//   · 本层不写业务逻辑，不引用任何场景的内部状态
// 改写法前先读 docs/MODULES.md §7 与 AGENTS.md；除非用户明确要求更换写法，否则按本层约定写。
// ===========================================================================

namespace EfootballBot.Core.Bot.Modules;

/// <summary>
/// 挂机模块注册表：**全系统唯一的模块清单**。
///
/// 它替掉了此前散落在四个地方的字符串魔法：
/// <list type="bullet">
/// <item>引擎里 <c>mode is "..." ...</c> 的场景模式白名单；</item>
/// <item>引擎里 <c>CreateScenario</c> 的 switch 工厂；</item>
/// <item>引擎与设置页各一份的「接力目标白名单」。</item>
/// </list>
/// 现在加一个模块只有两步：<see cref="ModuleIds"/> 加一个 id，本表加一条记录。
/// 引擎、GUI 按钮接线、接力下拉、配置校验全部自动生效——不会「改一处漏三处」。
///
/// 分层约定（谁都不许越层）：
/// <code>
///   ├─ 赛前设置（工具页：不接引擎）
///   ├─ AI 天梯联赛
///   ├─ 周活动
///   └─ 我的联赛（含满级换人）
/// 共享层 Core/Bot/Match/：界面判定、决策、赛中匹配、赛后弹窗、流程记忆
/// </code>
/// 模块之间不互相引用；需要共用的一律下沉到 <c>Core/Bot/Match</c>。
/// </summary>
public static class BotModuleCatalog
{
    /// <summary>注册表（顺序 = GUI 里的模块顺序）。新增模块在这里加一条。</summary>
    private static readonly BotModuleDescriptor[] Registry =
    {
        new()
        {
            Id = ModuleIds.IntlMyLeague, Kind = ModuleKind.Scenario,
            DisplayName = "我的联赛",
            Summary = "我的联赛：道具核验/难度选择/开赛/满级换人巡检",
            HandoffEligible = true,
            Factory = (engine, log) => new MyLeagueScenario(engine, log),
        },
        new()
        {
            Id = ModuleIds.IntlWeekly, Kind = ModuleKind.Scenario,
            DisplayName = "周活动",
            Summary = "周活动：活动列表/介绍页/挑战清单/阵容挑战(Team Effort)/赛后活动地图",
            Factory = (engine, log) => new WeeklyEventScenario(engine, log),
        },
        new()
        {
            Id = ModuleIds.IntlAiLadder, Kind = ModuleKind.Scenario,
            DisplayName = "AI天梯联赛",
            Summary = "AI 天梯联赛：组别主页→比赛循环",
            HandoffEligible = true,
            Factory = (engine, log) => new AiLadderScenario(engine, log),
        },
        new()
        {
            Id = ModuleIds.IntlStudBuy, Kind = ModuleKind.Scenario,
            DisplayName = "种马购买",
            Summary = "种马购买：合同页筛选/购买/到手确认",
            Factory = (engine, log) => new StudTrainingScenario(engine, log, training: false),
        },
        new()
        {
            Id = ModuleIds.IntlStudTrain, Kind = ModuleKind.Scenario,
            DisplayName = "种马培训",
            Summary = "种马培训：筛选 + 技巧训练",
            Factory = (engine, log) => new StudTrainingScenario(engine, log, training: true),
        },
        new()
        {
            Id = ModuleIds.IntlSwapTest, Kind = ModuleKind.Scenario,
            DisplayName = "满级换人测试",
            Summary = "只跑一次满级换人巡检即自动停止（排障用）",
            Factory = (engine, log) => new MyLeagueScenario(engine, log, swapTestOnly: true),
        },
        new()
        {
            Id = ModuleIds.IntlManualSample, Kind = ModuleKind.Scenario,
            DisplayName = "手动操作采样",
            Summary = "不接管手柄、不自动点击：监听手柄/键盘操作并智能采样无损 PNG、未知页提示词与导航路径",
            RequiresGamepad = false,
            Factory = (engine, log) => new ManualSampleScenario(engine, log),
        },
        new()
        {
            Id = ModuleIds.IntlPreMatch, Kind = ModuleKind.Tool,
            DisplayName = "赛前快捷设置",
            Summary = "启动游戏本体/打开游戏自带设置工具/打开游戏目录",
        },
    };

    /// <summary>全部模块（含工具页）。</summary>
    public static IReadOnlyList<BotModuleDescriptor> All => Registry;
    /// <summary>全部挂机场景（不含工具页）。</summary>
    public static IReadOnlyList<BotModuleDescriptor> Scenarios
        => Registry.Where(d => d.IsScenario).ToArray();
    /// <summary>按 id 找模块；未注册返回 null（不抛异常——配置手改/旧版本残留也要能安全降级）。</summary>
    public static BotModuleDescriptor? Find(string? id)
        => string.IsNullOrWhiteSpace(id) ? null : Registry.FirstOrDefault(d => d.Id == id);
    /// <summary>id 是否是已注册的挂机场景。</summary>
    public static bool IsScenarioMode(string? id) => Find(id)?.IsScenario == true;
    /// <summary>id 是否需要接管/连接虚拟手柄（纯手动采样等只读场景返回 false）。</summary>
    public static bool RequiresGamepad(string? id) => Find(id)?.RequiresGamepad == true;

    /// <summary>
    /// 按 id 造场景；未注册/工具页/工厂缺失都返回 null（调用方按「无效模式」处理，
    /// 绝不静默跑成另一个模块）。
    /// </summary>
    public static IScenario? Create(BotEngine engine, string? id, Action<string, LogLevel> log)
        => Find(id) is { IsScenario: true, Factory: { } factory } ? factory(engine, log) : null;
    /// <summary>
    /// 可接力的模块（全部完成后自动接力的候选）。<paramref name="excludeId"/> 用于把
    /// 「自己」排除掉（周活动不会接力到周活动）。
    /// </summary>
    public static IReadOnlyList<BotModuleDescriptor> HandoffCandidates(string? excludeId = null)
        => Registry.Where(d => d.HandoffEligible && d.Id != excludeId).ToArray();
    /// <summary>接力目标是否合法：必须是「可接力」的场景模块。</summary>
    public static bool IsHandoffTarget(string? id)
    {
        var d = Find(id);
        return d is not null && d.HandoffEligible && d.IsScenario;
    }

    /// <summary>
    /// 注册表自检（单测与启动自检共用）：返回问题清单，空 = 通过。
    /// 校验的是「结构性错误」——重复 id、场景缺工厂、工具页带工厂、接力目标非场景、
    /// 空名字。这些错误在运行期表现为「点了没反应」，很难从日志看出来。
    /// </summary>
    public static IReadOnlyList<string> SelfCheck()
    {
        var problems = new List<string>();
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var d in Registry)
        {
            if (string.IsNullOrWhiteSpace(d.Id)) problems.Add("存在空 id 的模块");
            else if (!seen.Add(d.Id)) problems.Add($"模块 id 重复：{d.Id}");
            if (string.IsNullOrWhiteSpace(d.DisplayName)) problems.Add($"{d.Id}: DisplayName 为空");
            if (d.Kind == ModuleKind.Scenario && d.Factory is null) problems.Add($"{d.Id}: 场景模块缺少工厂");
            if (d.Kind == ModuleKind.Tool && d.Factory is not null) problems.Add($"{d.Id}: 工具页不应带场景工厂");
            if (d.HandoffEligible && !d.IsScenario) problems.Add($"{d.Id}: 接力目标必须是挂机场景");
            if (!string.IsNullOrEmpty(d.Id) && d.Id.Any(char.IsUpper)) problems.Add($"{d.Id}: id 必须小写（管道/配置契约）");
        }
        return problems;
    }
}
