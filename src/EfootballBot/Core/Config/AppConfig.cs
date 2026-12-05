using System.Globalization;
using System.IO;
using System.Text.Json;
using System.Text.Json.Serialization;
using EfootballBot.Core.Input;
using EfootballBot.Core.System;
using EfootballBot.Core.Vision;

namespace EfootballBot.Core.Config;

/// <summary>画面捕获后端模式。</summary>
public enum CaptureMode
{
    /// <summary>DXGI Desktop Duplication：直接读桌面合成画面，性能高，但窗口不能被遮挡/最小化（无法后台挂机）。</summary>
    Dxgi,
    /// <summary>Windows Graphics Capture：窗口专属捕获，被遮挡/后台也能抓（后台挂机默认）。</summary>
    Wgc,
}

public sealed class TimingConfig
{
    public int TapHoldMs { get; set; } = 130;       // 单键保持时长
    public int TapGapMs { get; set; } = 220;        // 按键间隔
    public int DpadHoldMs { get; set; } = 140;
    public int OcrIntervalMs { get; set; } = 900;   // 屏幕识别间隔
    public int HumanJitterMs { get; set; } = 90;    // 随机人为抖动
    // 非必须立即的连点（比赛中挂机按 A、赛后弹窗确认）使用闭区间随机等待，降低行为机械感
    public int IdleTapMinMs { get; set; } = 1000;
    public int IdleTapMaxMs { get; set; } = 4000;

    /// <summary>
    /// 拟人节奏：按键时长/间隔改用对数正态分布随机化（真人反应时间的经典分布），
    /// 并按小概率插入「犹豫」停顿。关闭时退回固定值 ± HumanJitterMs 的均匀抖动。
    /// </summary>
    public bool HumanPacingEnabled { get; set; } = true;

    /// <summary>
    /// 解析秒数文本（支持小数）为毫秒并校验范围。
    /// 规则：0.2s ≤ min ≤ max ≤ 30s。先转毫秒整数再比较，规避 0.2 等二进制浮点边界误差。
    /// </summary>
    public static bool TryParseSeconds(
        string? minText, string? maxText,
        out int minMs, out int maxMs, out string error)
    {
        minMs = 0;
        maxMs = 0;
        error = "";

        if (!double.TryParse(minText, NumberStyles.Float, CultureInfo.InvariantCulture, out double minSec) ||
            !double.TryParse(maxText, NumberStyles.Float, CultureInfo.InvariantCulture, out double maxSec))
        {
            error = "请输入有效数字";
            return false;
        }

        int minRaw = (int)Math.Round(minSec * 1000);
        int maxRaw = (int)Math.Round(maxSec * 1000);

        if (minRaw < 200)
        {
            error = "最小不能小于 0.2 秒";
            return false;
        }
        if (maxRaw > 30000)
        {
            error = "最大不能大于 30 秒";
            return false;
        }
        if (minRaw > maxRaw)
        {
            error = "最小不能大于最大";
            return false;
        }

        minMs = minRaw;
        maxMs = maxRaw;
        return true;
    }

    /// <summary>
    /// 一次性迁移：旧版出厂默认 1~10s（此前无 UI，普通用户配置必为此值）收紧为 1~4s。
    /// 任何非旧默认对的值（用户手改过 json）保持不动。
    /// </summary>
    public void MigrateIdleTapDefaults()
    {
        if (IdleTapMinMs == 1000 && IdleTapMaxMs == 10000)
        {
            IdleTapMinMs = 1000;
            IdleTapMaxMs = 4000;
        }
    }
}

/// <summary>ONNX Runtime 推理执行提供者配置。</summary>
public sealed class InferenceConfig
{
    /// <summary>优先执行提供者：Auto（CUDA→DirectML→CPU 依次探测）/ CUDA / DML / CPU。</summary>
    public string PreferredProvider { get; set; } = "Auto";
}

/// <summary>
/// Unlimited-OCR（百度 2026 文档解析 VLM）客户端配置。模型只以 Python 服务形态存在
/// （vLLM / SGLang 均为 OpenAI 兼容接口），本程序通过 HTTP 逐帧请求。
/// </summary>
public sealed class UnlimitedOcrConfig
{
    /// <summary>OpenAI 兼容 chat/completions 地址（vLLM/SGLang 官方默认端口 10000）。</summary>
    public string Endpoint { get; set; } = "http://127.0.0.1:10000/v1/chat/completions";

    /// <summary>服务端模型名（--served-model-name）。</summary>
    public string Model { get; set; } = "Unlimited-OCR";

    /// <summary>解析提示词（官方 gundam 单图模式为 document parsing.）。</summary>
    public string Prompt { get; set; } = "document parsing.";

    /// <summary>单帧请求超时（CPU 推理实测可达数十秒；GPU 服务 1~3 秒）。</summary>
    public int TimeoutSeconds { get; set; } = 120;
}

/// <summary>YOLO 目标检测配置。</summary>
public sealed class YoloConfig
{
    /// <summary>模型就位（models/yolo/yolo26n.onnx）时是否启用目标检测。</summary>
    public bool Enabled { get; set; } = true;

    /// <summary>检测置信度阈值。</summary>
    public double ScoreThreshold { get; set; } = 0.25;

    /// <summary>NMS IoU 阈值（仅非端到端导出格式使用）。</summary>
    public double NmsIou { get; set; } = 0.45;

    /// <summary>共享层界面判定的最低置信度（MatchBrain.MinScore）。换模型后可微调；
    /// 默认 0.45 与历史行为一致。调低=更容易认出目标但误报增多，调高=更保守。</summary>
    public double ClassifyScore { get; set; } = 0.45;
}

/// <summary>
/// OCR 性能档（P0-9）：把已经存在、但此前只有测试工程在用的 OcrTuning 旋钮接到生产配置。
/// 默认值 = 全关 = 历史行为逐字节一致；用户显式开启后才改变检测参数。
/// </summary>
public sealed class OcrPerfConfig
{
    /// <summary>
    /// 检测阶段长边上限（像素）：0 = Sdcb 默认（960）。
    /// 降到 640 时检测像素量约 -55%，720p 帧上的按钮/状态条文字实测仍可读；
    /// 更小的美术字/描边字召回会下降，故默认关、由用户在「画面与性能」页自行开启。
    /// </summary>
    public int DetLimitSideLength { get; set; }

    /// <summary>难读文本行级重读（碎词行裁切放大重识别）：更准但更慢，默认关。</summary>
    public bool LineReread { get; set; }

    /// <summary>是否有任何非默认项（UI 回显用；不落盘）。</summary>
    [JsonIgnore]
    public bool AnyEnabled => DetLimitSideLength > 0 || LineReread;
}

/// <summary>训练数据采集配置：把观察帧按间隔存为 JPG（captures\日期\），供 YOLO 标注训练用。</summary>
public sealed class FrameDumpConfig
{
    /// <summary>是否开启自动存帧。</summary>
    public bool Enabled { get; set; } = false;

    /// <summary>存帧间隔毫秒（≥2000，过密会产生大量近似重复帧）。</summary>
    public int IntervalMs { get; set; } = 10000;
}

/// <summary>
/// 可疑帧自动收集（半自动学习闭环的输入）：判定卡住/低置信度时把当前画面存到
/// data\suspicious\日期\，供用户抽查后补进 OcrText 替换表/探针。只存图，不改任何判定行为。
/// </summary>
public sealed class LearningConfig
{
    /// <summary>是否自动收集可疑帧。默认关——需要时在「工具→开发者」主动开启；只写图片、不影响挂机动作。</summary>
    public bool CollectSuspicious { get; set; } = false;

    /// <summary>同一类问题的转储节流秒数，防同一帧刷屏。</summary>
    public int ThrottleSeconds { get; set; } = 60;

    /// <summary>单日样本目录的帧数上限（0 或负数=不限）。默认 4000 帧≈1~2GB：
    /// 样本是辅助数据，到达上限停止写入而不是删旧帧，避免长期挂机把磁盘吃满。</summary>
    public int MaxFramesPerDay { get; set; } = 4000;

    /// <summary>自学习总开关。默认关 —— 开启后按 TeachingMode 决定录制/复现；
    /// 只监听物理手柄白名单按键、只在游戏前台生效、轨迹只写 data\traces\。</summary>
    public bool TeachingEnabled { get; set; } = false;

    /// <summary>Off / Record / ReplaySequential / ReplayRuleBook。
    /// Record=录一段流程；ReplaySequential=严格按序门控复现；ReplayRuleBook=按状态匹配任意步。</summary>
    public string TeachingMode { get; set; } = "Off";

    /// <summary>轨迹名（data\traces\{name}.json），只允许字母数字下划线连字符。</summary>
    public string TeachingTraceName { get; set; } = "demo";

    /// <summary>状态签名相似度阈值 0~1，默认 0.72。调低更宽松（误触发增多），调高更严格。</summary>
    public double TeachingSimilarity { get; set; } = 0.72;

    /// <summary>复现时连续多少帧画面不匹配就自动退出并交回正常挂机。</summary>
    public int TeachingMaxMisses { get; set; } = 3;
}

/// <summary>全局热键配置（低级钩子实现：支持键盘任意键与鼠标键，可不带修饰键）。
/// 主热键语义：第一次按=暂停，暂停中再按=彻底停止；恢复热键：从暂停恢复。</summary>
public sealed class HotkeyConfig
{
    /// <summary>虚拟键码（VK），默认 T。</summary>
    public int VirtualKey { get; set; } = 0x54; // VK_T

    /// <summary>主热键是否为鼠标键（true 时 VirtualKey 为鼠标键码：1=左 2=右 4=中 5=X1 6=X2）。</summary>
    public bool IsMouse { get; set; } = false;

    /// <summary>修饰键位：位掩码，Alt=1 Ctrl=2 Shift=4 Win=8。默认 Ctrl。</summary>
    public int Modifiers { get; set; } = 2; // Ctrl

    /// <summary>是否启用全局热键。</summary>
    public bool Enabled { get; set; } = true;

    /// <summary>恢复热键虚拟键码，默认 0（不启用隐藏恢复热键；可在 config.json 手动设为 0x52 等启用）。</summary>
    public int ResumeVirtualKey { get; set; } = 0;

    /// <summary>恢复热键是否为鼠标键。</summary>
    public bool ResumeIsMouse { get; set; } = false;

    /// <summary>恢复热键修饰键，默认 Ctrl+Shift。</summary>
    public int ResumeModifiers { get; set; } = 2 | 4;

    /// <summary>把一组键规格格式化为可读字符串，如「Ctrl+Shift+Q」「鼠标左键」。</summary>
    public static string SpecDisplay(int code, int modifiers, bool isMouse)
    {
        if (isMouse)
        {
            var name = code switch { 1 => "鼠标左键", 2 => "鼠标右键", 4 => "鼠标中键", 5 => "鼠标侧键1", 6 => "鼠标侧键2", _ => $"鼠标键{code}" };
            var sb = new global::System.Text.StringBuilder();
            if ((modifiers & 8) != 0) sb.Append("Win+");
            if ((modifiers & 2) != 0) sb.Append("Ctrl+");
            if ((modifiers & 4) != 0) sb.Append("Shift+");
            if ((modifiers & 1) != 0) sb.Append("Alt+");
            sb.Append(name);
            return sb.ToString();
        }
        var sb2 = new global::System.Text.StringBuilder();
        if ((modifiers & 8) != 0) sb2.Append("Win+");
        if ((modifiers & 2) != 0) sb2.Append("Ctrl+");
        if ((modifiers & 4) != 0) sb2.Append("Shift+");
        if ((modifiers & 1) != 0) sb2.Append("Alt+");
        sb2.Append(KeyName(code));
        return sb2.ToString();
    }

    /// <summary>主热键（暂停/停止）显示。</summary>
    public string DisplayString() => SpecDisplay(VirtualKey, Modifiers, IsMouse);

    /// <summary>恢复热键显示。</summary>
    public string ResumeDisplayString() => SpecDisplay(ResumeVirtualKey, ResumeModifiers, ResumeIsMouse);

    private static string KeyName(int vk) => vk switch
    {
        >= 0x41 and <= 0x5A => ((char)vk).ToString(), // A-Z
        >= 0x30 and <= 0x39 => ((char)vk).ToString(), // 0-9
        >= 0x70 and <= 0x87 => $"F{vk - 0x6F}",       // F1-F24
        0x0D => "Enter", 0x1B => "Esc", 0x09 => "Tab", 0x20 => "空格",
        0x21 => "PageUp", 0x22 => "PageDown", 0x23 => "End", 0x24 => "Home",
        0x2D => "Insert", 0x2E => "Delete",
        _ => $"0x{vk:X2}",
    };
}

/// <summary>自动更新配置（主源清单 + GitHub Releases 兜底）。</summary>
public sealed class UpdateConfig
{
    /// <summary>GitHub 仓库 owner/repo 格式（如 "myname/efootball-bot"）。</summary>
    public string Repository { get; set; } = "";

    /// <summary>
    /// 主更新源基址（对象存储 / CDN 直链根，如 Cloudflare R2 公开桶 https://pub-xxxx.r2.dev）。
    /// 客户端从 {基址}/latest.json（测试版 latest-pre.json）读版本，从 {基址}/{file} 下二进制；
    /// 任一环节失败自动回退「加速镜像 → GitHub 直连」，不影响装不上。
    /// 留空 = 用程序内置地址；内置也为空则不启用该通道。改这里不需要重新编译。
    /// </summary>
    public string PrimaryBaseUrl { get; set; } = "";

    /// <summary>启动时自动检查更新。</summary>
    public bool CheckOnStartup { get; set; } = true;

    /// <summary>使用 pre-release tag。</summary>
    public bool IncludePrerelease { get; set; } = false;

    /// <summary>发现新版本后自动下载并安装（无需手动点立即更新）。</summary>
    public bool AutoDownloadInstall { get; set; } = false;
}

/// <summary>虚拟手柄后端配置（唯一后端 ViGEm Xbox 360）。</summary>
public sealed class PadConfig
{
    /// <summary>
    /// 虚拟手柄后端。v6.5 起正式构建同时提供 XInputProxy（目标游戏进程内的 xinput1_3 代理，不占设备、不串前台）与
    /// Vigem（ViGEmBus 虚拟 Xbox 360）；新安装默认使用 XInputProxy（进程内代理），也可在设置里切回 ViGEmBus。
    /// </summary>
    public PadBackendKind Backend { get; set; } = PadBackendKind.XInputProxy;

    /// <summary>
    /// 旧版后端值归一化：一律归 Vigem（唯一后端；HIDMaestro 遗留枚举值同为 0 天然兼容，
    /// 其余遗留值强归，防止损坏/未知值流入）。
    /// </summary>
    public void MigrateDefaults()
    {
        // v6.5 起代理已在正式构建开放；Normalize 仍保留：未知值归 Vigem，
        // 且 ProxyBackendEnabled 可作为编译期急停位把代理压回 ViGEm。
        Backend = PadBackendInfo.Normalize(Backend);
    }
}

/// <summary>真实手柄接管配置（v3.3.2 起 HidHide 隔离整链剔除，仅剩挂机禁用真实手柄；
/// JSON 键名保留 "HidHide" 以兼容旧配置——其中的 DisabledPadDevs 恢复清单不能丢，
/// 丢失会把用户被禁用的真实手柄卡在禁用态）。设备节点禁用清单由 PhysicalPadControl 维护。</summary>
public sealed class PadTakeoverConfig
{
    /// <summary>
    /// 挂机期间自动禁用真实手柄以释放 XInput 玩家 1（全权接管模型）。
    /// 虚拟手柄为 Xbox 360 形态，必须拿到 slot0 才被 eFootball 消费；
    /// 停止挂机自动恢复真实手柄。
    /// </summary>
    public bool HidePhysicalGamepad { get; set; } = true;

    /// <summary>被禁用的真实手柄节点恢复清单（先记录后禁用，崩溃也能按清单恢复；
    /// 由 pad-hide/pad-restore 提权任务与 GUI 启动兜底消费）。</summary>
    public List<string> DisabledPadDevs { get; set; } = new();

    /// <summary>
    /// 老默认迁移：3.2.x 曾把 HidePhysicalGamepad 压回 false（共存模式）；
    /// v3.3.0 起全权接管模型，一律翻回 true（挂机禁用真实手柄、停止恢复）。
    /// 只改内存，首次 Save 时落盘（同 TimingConfig 迁移模式）。
    /// </summary>
    public void MigrateDefaults() => HidePhysicalGamepad = true;
}

/// <summary>
/// 赛后活动任务页（全屏活动地图，随服务器推送轮换）配置。仅国际服独享。
/// 该页固定出现在比赛结束后 / 比赛开始前：右上「奖励」胶囊 + 右下「下一步」+
/// 底部「X 详情 / Y 当前位置」；活动名与小图标均为可变内容，不作判定点。
/// </summary>
public sealed class PostMatchActivityConfig
{
    /// <summary>
    /// 自动完成（推进）周任务：在活动地图上按 Y 回初始位置 →（↑ → 下一步 → 弹窗 ↑ → 下一步）
    /// 循环左侧小图标旁的数字次数 → 退出。默认关闭（关闭时只执行退出：→ 下一步）。
    /// </summary>
    public bool AutoAdvanceWeeklyTasks { get; set; } = false;
}

/// <summary>
/// 我的联赛道具自动购买配置（名称与游戏内「我的联赛物品」页一一对应）。
/// 经验值加成档位 2x/3x/4x；状态加成档位 普通+/好+/杰出。
/// 每次挂机运行中满足一次即不再购买（道具有效场数覆盖多场比赛）。
/// </summary>
public sealed class MyLeagueConfig
{
    /// <summary>购买经验值加成。</summary>
    public bool BuyExpBoost { get; set; } = false;

    /// <summary>经验值加成档位：2x / 3x / 4x。</summary>
    public string ExpBoostLevel { get; set; } = "2x";

    /// <summary>购买教练强化。</summary>
    public bool BuyCoachBoost { get; set; } = false;

    /// <summary>购买状态加成。</summary>
    public bool BuyConditionBoost { get; set; } = false;

    /// <summary>状态加成档位：普通+ / 好+ / 杰出。</summary>
    public string ConditionLevel { get; set; } = "普通+";

    /// <summary>
    /// 比赛难度（必选项，与游戏内「选择赛事等级」一一对应）：
    /// 新手 / 业余 / 标准 / 职业 / 顶尖球员 / 超级球星 / 传奇。
    /// </summary>
    public string Difficulty { get; set; } = "新手";

    /// <summary>
    /// 满级自动换人：每 <see cref="AutoSwapEveryMatches"/> 场比赛结束后回到联赛主页（无弹窗）时，
    /// 自动按 Y 打开比赛计划巡检首发 11 人；满级（等级 x/x 且能力点未用完）球员先分配能力点
    /// 再从后备球员换入最低等级球员。巡检优先级高于道具核验。
    /// </summary>
    public bool AutoSwapMaxLevel { get; set; } = false;

    /// <summary>自动换人间隔场次（每 N 场比赛结束后触发一次巡检，1~50）。</summary>
    public int AutoSwapEveryMatches { get; set; } = 5;

    /// <summary>完成场次后自动停止（本次挂机累计，含关键比赛）。0 = 无限跑。</summary>
    public int StopAfterMatches { get; set; } = 0;

    /// <summary>完成关键比赛场次后自动停止（本次挂机累计）。0 = 无限跑。</summary>
    public int StopAfterKeyMatches { get; set; } = 0;

    /// <summary>
    /// 只打关键比赛：开赛后确认这一场不是关键比赛就杀进程重启游戏，把普通比赛快速跳过。
    /// 国际服没有「放弃比赛」菜单项（与旧客户端不同），唯一可行路径就是终止进程——游戏重进后
    /// 会弹「上一场比赛被放弃」并推进一步赛程，随后由既有登录/接管链路自动回到联赛主页。
    /// 默认关闭（每次跳过都要重启游戏），仅国际服我的联赛生效（旧客户端子类恒为 false）。
    /// </summary>
    public bool OnlyKeyMatches { get; set; } = false;

    /// <summary>判定为普通比赛后，等比赛时钟走满该秒数再重启游戏：服务端要先登记这一场，
    /// 刚跳进比赛画面就杀进程等于白重启一次（赛程不推进）。</summary>
    public int SkipNormalMatchDelaySeconds { get; set; } = 60;
}

/// <summary>游戏路径记忆（赛前快捷设置）：Settings.exe 上次定位结果。
/// 游戏未启动时靠这条记忆兜底（首次定位成功后落盘）。</summary>
public sealed class GamePathsConfig
{
    /// <summary>Settings.exe 上次定位到的完整路径。</summary>
    public string IntlSettingsTool { get; set; } = "";
}

/// <summary>
/// 国际服 AI 天梯联赛（eFootball™联赛·对阵AI类别）挂机配置。
/// 组别 10 最低、1 最高；「达到组别停止」按主页左上角组别数字判定（数字 ≤ 设定值即达标）。
/// </summary>
public sealed class AiLadderConfig
{
    /// <summary>达到该组别后自动停止（1~10；0 = 不启用，一直打到完成场次或手动停止）。</summary>
    public int StopAtDivision { get; set; } = 0;

    /// <summary>完成场次后自动停止（本次挂机累计，无关键比赛概念）。0 = 无限跑。</summary>
    public int StopAfterMatches { get; set; } = 0;

    /// <summary>达到实力评分后自动停止（2026-11-26）：0 = 不启用/无限；
    /// 对应组别主页读到的「当前实力评分」（组 1~3 才有）。达到或超过即停。</summary>
    public int StopAtRating { get; set; } = 0;
}

/// <summary>
/// 种马球员培训（购买）配置（国际服）。两个子模块共用一段配置：
/// 购买=按价格升序反复签下 0GP 球员；培训=筛选非门将/未完成培育/最低评价球员后进入技能卡流程。
/// </summary>
public sealed class StudTrainingConfig
{
    /// <summary>本次买入门将种马数量（0 = 不买）。</summary>
    public int BuyGoalkeeperCount { get; set; } = 0;

    /// <summary>本次买入非门将种马数量（0 = 不买；默认 1，符合「非门将为默认」）。</summary>
    public int BuyOutfieldCount { get; set; } = 1;

    /// <summary>是否也培训门将种马。默认否：开启后筛选不再排除 GK，且无法单独限定只打几个门将。</summary>
    public bool TrainGoalkeepers { get; set; } = false;

    /// <summary>技能卡消耗个数（0/1/5/10/自定义）；配合 <see cref="SkillCardAll"/> 表示「全部」。</summary>
    public int SkillCardCount { get; set; } = 0;

    /// <summary>技能卡消耗选择「全部」。</summary>
    public bool SkillCardAll { get; set; } = false;
}

/// <summary>
/// 周活动挂机配置（国际服）。赛事等级与自动控制是活动设置浮层的核验项；
/// 自动控制强制开、弹性自动控制强制关（硬编码，不设配置）。
/// </summary>
public sealed class WeeklyConfig
{
    /// <summary>赛事等级（7 档与游戏内「活动设置」下拉一致）。默认传奇（加成最高）。</summary>
    public string EventLevel { get; set; } = "传奇";

    /// <summary>完成场次后自动停止（本次挂机累计）。0 = 无限跑（默认：刷到主要奖励完成）。</summary>
    public int StopAfterMatches { get; set; } = 0;

    /// <summary>
    /// 全部活动刷完后的接力模块：空 = 停止挂机；intl = 我的联赛；intlladder = AI天梯联赛。
    /// 接力在同一个挂机会话内完成（虚拟手柄与捕获会话不重建），场次计数从 0 重新开始。
    /// </summary>
    public string AfterCompleteModule { get; set; } = "";
}

/// <summary>
/// 后台停靠配置：挂机时把游戏窗口整体移到所有显示器之外（纯窗口坐标操作，
/// 不碰游戏进程），主屏幕完全看不到、点击其他软件也不会跳出；停止挂机自动还原。
/// 仅兼容 WGC/GDI 窗口捕获（DXGI 抓桌面区域，窗口不在屏幕上即失效）。
/// </summary>
public sealed class BackgroundParkingConfig
{
    /// <summary>是否启用后台停靠（挂机开始时停靠，停止时还原原位置）。</summary>
    public bool Enabled { get; set; } = true;

    /// <summary>看门狗校验间隔毫秒：游戏自行挪回窗口时重新移出屏幕。</summary>
    public int WatchdogIntervalMs { get; set; } = 2500;
}

/// <summary>
/// 虚拟显示器后台（测试版）：挂机时把游戏窗口停靠到一块虚拟显示器上——游戏跑在
/// 控制台会话（非 RDP，eFootball 不拒绝），物理屏幕完全不可见，也没有停靠缩窗问题。
/// 仅测试版构建（ChildSessionBeta=true）生效；正式版构建读到此配置也会忽略。
/// </summary>
public sealed class VirtualDisplayParkConfig
{
    /// <summary>启用虚拟显示器停靠（替代「移出屏幕」式后台停靠）。</summary>
    public bool Enabled { get; set; } = false;

    /// <summary>虚拟显示器分辨率（默认显示器分辨率，写入驱动注册表后对新激活生效）。</summary>
    public int DesktopWidth { get; set; } = 1920;

    /// <summary>虚拟显示器高度。</summary>
    public int DesktopHeight { get; set; } = 1080;
}

/// <summary>
/// 作息调度配置：模拟真人作息——每天只在活跃时段挂机、每日累计时长上限、
/// 启停时间每日随机漂移、运行中偶尔短暂离开。服务端行为检测的最强信号是
/// 7×24 在线与恒定节奏，本调度器直接消除前者。
/// </summary>
public sealed class ScheduleConfig
{
    /// <summary>是否启用作息调度（关闭 = 引擎持续运行）。</summary>
    public bool Enabled { get; set; } = false;

    /// <summary>每日活跃时段开始（HH:mm，本地时间）。支持跨午夜（如 22:00–02:00）。</summary>
    public string StartTime { get; set; } = "09:00";

    /// <summary>每日活跃时段结束（HH:mm）。</summary>
    public string EndTime { get; set; } = "23:30";

    /// <summary>每日累计挂机时长上限（小时，0 = 不限制）。</summary>
    public double DailyCapHours { get; set; } = 6;

    /// <summary>启停时间每日随机漂移幅度（分钟）：真人不会每天同一秒上线。</summary>
    public int DriftMinutes { get; set; } = 20;

    /// <summary>
    /// 随机整日休息概率（0~100，0 = 关闭）。每天按「日期 + 启动盐」确定性抽样：
    /// 抽中则当天完全不挂机。防的是「每天都挂满同样的时长」这一长期行为指纹——
    /// 单一账号天天 6 小时比偶尔休息更不像真人。
    /// </summary>
    public int RestDayChancePercent { get; set; } = 0;
}

/// <summary>
/// 挂机时的声音策略：只静音游戏（Windows 音频会话级，等价于音量合成器里单独把游戏静音）。
/// 不动系统音量、不静音其他软件；停止挂机自动恢复。开关挂在每个模块页的「本次运行」栏上。
/// </summary>
public sealed class AudioConfig
{
    /// <summary>挂机时静音游戏（默认开启；用户随时可在模块页点复选框开关）。</summary>
    public bool MuteGame { get; set; } = true;
}

/// <summary>
/// 完成/异常通知（Webhook）：POST 一段 JSON 到指定 URL。
/// 兼容 Bark / 飞书 / 钉钉群机器人 / Telegram Bot / ntfy 等常见「一个 URL 搞定」的服务。
/// 默认关闭且 URL 为空 —— 属于用户主动开启的外发行为，绝不自作主张联网。
/// </summary>
public sealed class NotifyConfig
{
    /// <summary>完整 Webhook URL（含 token/路径）。空 = 不发送。</summary>
    public string WebhookUrl { get; set; } = "";

    /// <summary>挂机正常停止（用户点停止 / 打完场次）时通知。</summary>
    public bool OnStop { get; set; } = true;

    /// <summary>异常终止（捕获熔断、窗口消失、崩溃兜底停止）时通知。建议保持开启。</summary>
    public bool OnError { get; set; } = true;

    /// <summary>每完成一场比赛推送一条（与下一条间隔小于合并窗口时自动合并，防刷屏）。</summary>
    public bool OnMatchDone { get; set; } = true;

    /// <summary>检出满级球员时推送（比赛中的满级提示与满级换人巡检都算）。</summary>
    public bool OnMaxLevel { get; set; } = true;

    /// <summary>转发警告/错误级日志（错误立即推，警告走合并窗口）。</summary>
    public bool OnWarnLog { get; set; } = true;

    /// <summary>挂机运行中按间隔推一条摘要（场次/满级/用时），适合免费渠道条数紧张时只留这一路。</summary>
    public bool OnRunningSummary { get; set; } = false;

    /// <summary>运行中摘要推送间隔（分钟）。</summary>
    public int SummaryIntervalMinutes { get; set; } = 60;

    /// <summary>每日推送总条数上限（0 = 不限制）。免费渠道（如 Server酱免费版每天 5 条）务必设置。</summary>
    public int DailySendLimit { get; set; } = 50;

    /// <summary>同类事件合并窗口（分钟）：窗口内多起事件并成一条推送，避免刷爆条数。</summary>
    public int MergeMinutes { get; set; } = 5;

    /// <summary>通知内容里带的实例名（多开时区分是哪个号）。</summary>
    public string InstanceName { get; set; } = "";
}

/// <summary>
/// 局域网监控页（默认关闭）：手机/平板同 WiFi 打开即可查看运行状态并暂停/继续。
/// 只监听本机网卡，页面需要 token 才能操作；不会上传任何数据。
/// </summary>
public sealed class MonitorConfig
{
    public bool Enabled { get; set; } = false;

    /// <summary>监听端口（http://本机IP:端口/）。</summary>
    public int Port { get; set; } = 18321;

    /// <summary>访问 token（URL 里 ?t=... 或页面输入）；空 = 只允许查看、禁止操作。</summary>
    public string Token { get; set; } = "";
}

/// <summary>
/// 页面动效偏好（H9 三态覆盖）：跟随系统（默认）/ 强制开启 / 强制关闭。
/// 序列化与 <see cref="OcrEngineKind"/> 等现有枚举一致（数字），不引入新转换器。
/// </summary>
public enum MotionPreference
{
    /// <summary>跟随系统：按 Windows 设置 → 辅助功能 → 视觉效果 → “动画效果”决定。</summary>
    FollowSystem = 0,
    /// <summary>强制开启：忽略系统减弱动态设置。</summary>
    ForceOn = 1,
    /// <summary>强制关闭：忽略系统设置，一律无动效。</summary>
    ForceOff = 2,
}

/// <summary>
/// 界面外观：窗口材质（Win11 Mica/Acrylic）与切页动效。
/// 两项都是纯观感开关，不支持的系统/关闭时行为与旧版完全一致。
/// </summary>
public sealed class AppearanceConfig
{
    /// <summary>
    /// 视觉世界：Fluent（默认，Windows 11 云母 + 系统强调蓝，v7.3 的原始观感）/
    /// Glass（Liquid Glass 黑玻璃：近纯黑毛玻璃 + 中性浅灰选中 + 玻璃渐变卡片）。
    /// 只影响颜色/材质/投影/噪点与窗口不透明度，版式与字体阶梯两个世界共用。
    /// 由左栏「主题外观」里的「外观风格」切换，改完即时生效，不需要重启。
    /// </summary>
    public string World { get; set; } = "Glass";

    /// <summary>窗口材质：Acrylic（默认，毛玻璃）/ Mica / Tabbed / Auto（Win11 用 Mica）/ None。Win10 自动回退纯色。</summary>
    public string Backdrop { get; set; } = "Acrylic";

    /// <summary>液态玻璃浓度 0~100：0 最通透，100 色调最重；50 为默认观感。只影响玻璃渐变与窗口不透明度。</summary>
    public int GlassTint { get; set; } = 50;

    /// <summary>
    /// 切页动效旧二态开关（180 ms 淡入 + 4 px 上浮；关闭后页面瞬时切换）。
    /// 仅作旧配置兼容镜像：新代码以 <see cref="MotionMode"/> 为准，不读本字段；
    /// 旧配置首次加载时由 TryLoadFrom 读本字段一次性迁移（false → ForceOff），
    /// 保存时由 MainWindow.Settings 回写 AnimationsEnabled 的等效值，供降级旧版读取。
    /// </summary>
    [Obsolete("仅作旧配置兼容镜像：新代码请读 Appearance.MotionMode / AnimationsEnabled，不要读写本字段。")]
    public bool PageTransition { get; set; } = true;

    /// <summary>
    /// 页面动效偏好（H9）：跟随系统（默认）/ 强制开启 / 强制关闭。
    /// 旧版只有二态 <see cref="PageTransition"/>；旧配置首次加载时由 TryLoadFrom 一次性迁移
    ///（PageTransition=false → ForceOff，其余 → FollowSystem），之后以本字段为准。
    /// </summary>
    public MotionPreference MotionMode { get; set; } = MotionPreference.FollowSystem;

    /// <summary>
    /// 系统是否要求减弱动态（Windows 设置 → 辅助功能 → 视觉效果 → “动画效果”关闭时为 true，
    /// 底层 SPI_GETCLIENTAREAANIMATION 的 WPF 映射即 SystemParameters.ClientAreaAnimation=false）。
    /// 全局只读标志位：启动时由 <see cref="RefreshMotionReduced"/> 算一次并缓存，不落盘；
    /// 动画入口不要重复读系统值。Worker/无界面进程不初始化，恒为 false。
    /// </summary>
    [JsonIgnore]
    public static bool MotionReduced { get; private set; }

    /// <summary>
    /// 本次启动的动效总开关（H1–H8 全部 Storyboard 与切页动效共用此门控）：
    /// ForceOff 一律关；ForceOn 一律开；跟随系统时取系统值（MotionReduced 时关）。
    /// </summary>
    [JsonIgnore]
    public bool AnimationsEnabled => MotionMode switch
    {
        MotionPreference.ForceOn => true,
        MotionPreference.ForceOff => false,
        _ => !MotionReduced,
    };

    /// <summary>
    /// 启动时调用一次：把读到的 SystemParameters.ClientAreaAnimation 换算后缓存到
    /// <see cref="MotionReduced"/>。参数由调用方（MainWindow 静态初始化 / App 启动入口）
    /// 在 WPF 线程上读一次传入；本类不直接引用 WPF，保持 Core 配置层无界面依赖。
    /// </summary>
    public static void RefreshMotionReduced(bool clientAreaAnimation) => MotionReduced = !clientAreaAnimation;

    /// <summary>右栏记忆宽度（像素，0 表示使用默认比例 0.55*）。</summary>
    public double RightPanelWidth { get; set; } = 0;
}

/// <summary>
/// Rust 视觉 sidecar（vision-svc）配置。默认关闭：关闭时捕获/OCR 全走原有进程内实现，
/// 行为与旧版一致；打开后由外置 Rust 进程接管捕获（可再选它跑 OCR/YOLO），失败自动回退。
/// </summary>
public sealed class VisionSidecarConfig
{
    /// <summary>总开关。默认关：发布包未随附 vision-svc.exe（Rust CI 只产出 artifact），
    /// 开启后启动时自检，exe/模型/握手任一失败自动回退进程内实现并留日志。</summary>
    public bool Enabled { get; set; } = false;

    /// <summary>vision-svc.exe 路径；空 = 自动查找（程序目录 / 开发期 rust/bin）。</summary>
    public string ExePath { get; set; } = "";

    /// <summary>models 目录（v6/*.onnx + yolo/*）；空 = 自动查找（程序目录 / 仓库 src\EfootballBot\models）。</summary>
    public string ModelsDir { get; set; } = "";

    /// <summary>捕获后端："auto"（默认：有窗口时优先 WGC，失败回退 DXGI；整屏走 DXGI）/ "dxgi" / "wgc"。</summary>
    public string Backend { get; set; } = "auto";

    /// <summary>目标抓帧率（Desktop Duplication 有变化才会出帧，这里只是上限）。</summary>
    public int Fps { get; set; } = 30;

    /// <summary>是否用 sidecar 接管画面捕获（关闭则只用它的推理能力）。</summary>
    public bool UseForCapture { get; set; } = true;

    /// <summary>是否用 sidecar 跑 YOLO 检测。默认 true：用户一旦勾上「交给 vision-svc」，
    /// <summary>是否让 sidecar 跑 YOLO 检测。默认关闭（走进程内 YOLO，避免纯 CPU 侧车开销；需要时可在配置手动开启）。</summary>
    public bool UseForYolo { get; set; } = false;

    /// <summary>把 sidecar 的 stdout/stderr 也打进日志（排障用）。</summary>
    public bool Verbose { get; set; } = false;

    /// <summary>推理执行后端："cpu"（默认）/ "auto"（优先 DirectML，失败自动回落 CPU）/ "dml"。</summary>
    public string Ep { get; set; } = "cpu";
}

public sealed class AppConfig
{
    /// <summary>
    /// 配置结构版本。用于「删功能后不再靠枚举兼容 hack 养老」：
    /// 读取旧版本时由 <see cref="Migrate"/> 逐级升级（升到当前版本后立刻回写）。
    /// 1 = 隐式老版本（在引入本字段之前写出的配置）。
    /// </summary>
    public const int CurrentSchemaVersion = 3;

    /// <summary>
    /// 本次实例是"加载失败后的默认配置"（文件被锁/读取异常，不是"文件不存在"）。
    /// 这种实例禁止 Save：否则默认值会整份覆盖用户的真实配置（审查修复）。
    /// </summary>
    [JsonIgnore]
    public bool LoadFailed { get; set; }

    [JsonPropertyName("SchemaVersion")]
    public int SchemaVersion { get; set; } = CurrentSchemaVersion;

    public string Theme { get; set; } = "Obsidian"; // Obsidian / Silver / Violet / Emerald / Crimson / Sky
    /// <summary>OCR 识别引擎：SimdPaddle（纯托管 PP-OCR，默认）/ RapidV6（ONNX Runtime CPU）/
    /// Sidecar（Rust vision-svc）/ UnlimitedOcr（外部 VLM 服务，HTTP 接入）。
    /// 旧版按 index 逐条比对得到的「约 12% 一致率」会在两侧框数/排序不同时整体错位，
    /// 不能作为质量结论（`VisionProbe --ocr-ab` 已改为 IoU 匹配）；
    /// 加上发布包不随附 vision-svc.exe，默认仍用 SimdPaddle，需要时可在设置里手动切 Sidecar。
    /// 旧值 Windows(1)=已删除的 Windows 内置 OCR，读取后按 SimdPaddle 处理。下次启动挂机生效。</summary>
    public OcrEngineKind OcrEngine { get; set; } = OcrEngineKind.SimdPaddle;

    /// <summary>PP-OCRv6 模型档位：Small（默认，精度优先）/ Tiny（更快）。下次开始挂机生效。</summary>
    public OcrModelTier OcrTier { get; set; } = OcrModelTier.Small;

    /// <summary>Unlimited-OCR 外部服务配置（仅 OcrEngine=UnlimitedOcr 时使用）。</summary>
    public UnlimitedOcrConfig UnlimitedOcr { get; set; } = new();
    public bool AutoLaunchGame { get; set; }
    /// <summary>画面捕获后端：WGC 窗口捕获（默认，支持后台挂机/窗口被遮挡；已绑定真实 GPU 适配器）或 DXGI 桌面复制（高性能但窗口须可见）。</summary>
    public CaptureMode CaptureMode { get; set; } = CaptureMode.Wgc;
    public TimingConfig Timing { get; set; } = new();

    // —— 推理（ONNX Runtime EP 降级 + YOLO 目标检测）——
    public InferenceConfig Inference { get; set; } = new();

    // —— Rust 视觉 sidecar（方案 A）：默认关闭时行为与旧版完全一致 ——
    public VisionSidecarConfig VisionSidecar { get; set; } = new();
    public YoloConfig Yolo { get; set; } = new();

    /// <summary>OCR 性能档（检测降采样 / 行级重读）：默认全关。</summary>
    public OcrPerfConfig OcrPerf { get; set; } = new();

    // —— 训练数据采集 ——
    public FrameDumpConfig FrameDump { get; set; } = new();

    // —— 可疑帧自动收集（半自动学习的输入；只存图不改判定）——
    public LearningConfig Learning { get; set; } = new();

    // —— 设置面板：结束行为 ——
    public bool AutoCloseWhenDone { get; set; } = false;

    // —— 设置面板：性能 / 内存 ——
    /// <summary>右侧实时画面的刷新间隔（毫秒）。50ms ≈ 20fps；预览开启时捕获节流也会跟随它。</summary>
    public int PreviewIntervalMs { get; set; } = 50;
    /// <summary>预览间隔默认值迁移标记：老配置里 300ms 是历史默认（实际只有 ~3fps），
    /// 首次加载时一次性迁到 50ms；之后用户显式选择的档位不再改动。</summary>
    public bool PreviewIntervalMigrated { get; set; }
    /// <summary>一次性迁移标记：老配置里历史默认 OcrEngine=0（RapidV6）已自动升级为 SimdPaddle。</summary>
    public bool OcrEngineMigrated { get; set; } = true;
    /// <summary>一次性迁移标记：历史默认模型档位 Tiny 已切到 Small（精度优先）；之后用户显式选择不再改动。</summary>
    public bool OcrTierMigrated { get; set; }

    // —— 设置面板：日志 ——
    public bool FileLogEnabled { get; set; } = true;
    public int MaxLogFiles { get; set; } = 10;
    /// <summary>日志保留天数：启动时删除超过该天数的旧日志。</summary>
    public int LogRetentionDays { get; set; } = 7;
    public string FileLogLevel { get; set; } = "Debug";

    // —— UI 偏好 ——
    public bool ShowRuntimeLog { get; set; } = true;

    /// <summary>应用内运行日志显示过滤：All=全部 / Key=仅关键流程（Success 绿字）/ Warn=仅报错与提醒（Warn+Error）。仅影响 UI 显示，文件日志始终全量。</summary>
    public string RuntimeLogFilter { get; set; } = "All";

    /// <summary>日志历史查看器显示过滤：取值同 RuntimeLogFilter。</summary>
    public string HistoryLogFilter { get; set; } = "All";

    // —— 界面外观：窗口材质 / 切页动效（失败自动回退，不影响功能）——
    public AppearanceConfig Appearance { get; set; } = new();

    // —— 全局停止热键 ——
    public HotkeyConfig Hotkey { get; set; } = new();
    public UpdateConfig Update { get; set; } = new();

    // —— 真实手柄接管（JSON 键名 "HidHide" 为旧配置兼容保留）——
    public PadTakeoverConfig HidHide { get; set; } = new();

    // —— 虚拟手柄后端 ——
    public PadConfig Pad { get; set; } = new();

    // —— 我的联赛道具 ——
    public MyLeagueConfig MyLeague { get; set; } = new();

    // —— 赛后活动任务页（全屏活动地图，仅国际服）——
    public PostMatchActivityConfig PostMatchActivity { get; set; } = new();

    // —— 周活动（国际服）——
    public WeeklyConfig Weekly { get; set; } = new();

    // —— AI天梯联赛（国际服，eFootball™联赛·对阵AI类别）——
    public AiLadderConfig AiLadder { get; set; } = new();

    // —— 种马球员培训（购买，国际服）——
    public StudTrainingConfig StudTraining { get; set; } = new();

    // —— 游戏路径记忆（赛前快捷设置）——
    public GamePathsConfig GamePaths { get; set; } = new();

    // —— 防检测（后台停靠 / 作息调度）——
    public BackgroundParkingConfig BackgroundParking { get; set; } = new();
    public VirtualDisplayParkConfig VirtualDisplayPark { get; set; } = new();
    public ScheduleConfig Schedule { get; set; } = new();

    // —— 影子模式：不实际按键，只把「本来会按什么」写进日志 ——
    /// <summary>影子模式（dry-run）：感知/判定照常跑，手柄输出被吞掉并记日志。
    /// 用于新 UI 版本上零风险验证决策、以及产出「Bot 想做什么」的排障证据。</summary>
    public bool DryRun { get; set; } = false;

    // —— 完成/异常通知 与 局域网监控 ——
    public NotifyConfig Notify { get; set; } = new();
    public MonitorConfig Monitor { get; set; } = new();

    // —— 声音：挂机时只把游戏静音（音频会话级，不动系统音量、不影响其他软件）——
    public AudioConfig Audio { get; set; } = new();

    private static readonly JsonSerializerOptions JsonOpts = new()
    {
        WriteIndented = true,
        Encoder = global::System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        DefaultIgnoreCondition = JsonIgnoreCondition.Never,
    };

    /// <summary>配置目录：exe 旁 data\（原 %APPDATA%\EfootballBot，AppPaths.MigrateLegacyData 已迁移老数据）。
    /// 配置跟程序文件夹走，拷贝文件夹即完整迁移，不在 C 盘用户目录留数据。</summary>
    public static string ConfigDir { get; } = AppPaths.DataDir;

    public static string ConfigPath => ConfigDir + "\\config.json";

    public static AppConfig Load() => LoadFrom(ConfigPath, saveOnUpgrade: true);

    internal static bool TryLoad(out AppConfig? cfg) => TryLoadFrom(ConfigPath, out cfg, saveOnUpgrade: false);

    internal static AppConfig LoadFrom(string path, bool saveOnUpgrade = false)
    {
        if (TryLoadFrom(path, out var cfg, saveOnUpgrade) && cfg is not null) return cfg;
        // 文件不存在（含「损坏文件已被改名 .bad 留档」）：这是干净重建，允许写新配置。
        if (!File.Exists(path)) return new AppConfig();
        // 文件还在但读不出来（被锁/无权限）：静默回默认 + 后续 Save 会清空用户设置，
        // 因此进入只读降级，配置原文件保持不动。
        try
        {
            global::EfootballBot.Core.Logging.FileLogger.Instance.Write(
                $"配置读取失败（文件可能被占用/无权限）：{path}。本次以默认值运行，且不会写回配置，避免覆盖用户设置。",
                LogLevel.Warn);
        }
        catch { }
        return new AppConfig { LoadFailed = true };
    }

    internal static bool TryLoadFrom(string path, out AppConfig? result, bool saveOnUpgrade = false)
    {
        for (int attempt = 0; attempt < 3; attempt++)
        {
            try
            {
                if (!File.Exists(path))
                {
                    result = new AppConfig();
                    return true;
                }
                string text = File.ReadAllText(path);
                var cfg = JsonSerializer.Deserialize<AppConfig>(text, JsonOpts) ?? new AppConfig();
                cfg.EnsureSectionsNonNull();
                // 老配置没有 SchemaVersion 字段：反序列化会保留属性默认值（=当前版本），
                // 单看属性无法区分「新配置」与「老配置」。以原始文本为准判定。
                if (!text.Contains("\"SchemaVersion\"", StringComparison.Ordinal))
                    cfg.SchemaVersion = 1;
                bool upgraded = cfg.SchemaVersion < CurrentSchemaVersion;
                // 实时画面默认值迁移（不升 SchemaVersion，避免误触其它按版本执行的迁移）：
                // 老配置没有 PreviewIntervalMigrated 字段 → 300ms 是历史默认，一次性提到 50ms。
                bool previewMigrated = !text.Contains("\"PreviewIntervalMigrated\"", StringComparison.Ordinal);
                if (previewMigrated)
                {
                    if (cfg.PreviewIntervalMs == 300) cfg.PreviewIntervalMs = 50;
                    cfg.PreviewIntervalMigrated = true;
                }
                // OCR 默认引擎一次性迁移：老配置没有 OcrEngineMigrated 字段且仍停在历史默认 RapidV6(0) → 切到 SimdPaddle。
                // 迁移后若用户主动再切回 RapidV6，因已含 OcrEngineMigrated=true，不再覆盖。
                bool ocrEngineMigrated = !text.Contains("\"OcrEngineMigrated\"", StringComparison.Ordinal);
                if (ocrEngineMigrated)
                {
                    if (cfg.OcrEngine == OcrEngineKind.RapidV6) cfg.OcrEngine = OcrEngineKind.SimdPaddle;
                    cfg.OcrEngineMigrated = true;
                }
                // OCR 默认档位一次性迁移：老配置没有 OcrTierMigrated 字段且仍是历史默认 Tiny(0) → 切到 Small。
                // 迁移后若用户主动再切回 Tiny，因已含 OcrTierMigrated=true，不再覆盖。
                bool ocrTierMigrated = !text.Contains("\"OcrTierMigrated\"", StringComparison.Ordinal);
                if (ocrTierMigrated)
                {
                    if (cfg.OcrTier == OcrModelTier.Tiny) cfg.OcrTier = OcrModelTier.Small;
                    cfg.OcrTierMigrated = true;
                }
                // H9 动效三态迁移：旧配置只有二态 PageTransition，无 MotionMode 字段时一次性映射
                //（false → ForceOff；true → FollowSystem，默认），之后以 MotionMode 为准，不再回看。
                bool motionMigrated = !text.Contains("\"MotionMode\"", StringComparison.Ordinal);
#pragma warning disable CS0618 // 旧配置迁移：有意读旧二态字段，一次性映射后不再回看
                if (motionMigrated && !cfg.Appearance.PageTransition)
                    cfg.Appearance.MotionMode = MotionPreference.ForceOff;
#pragma warning restore CS0618
                cfg.Migrate();
                // 旧默认 1~10s 收紧只在老 schema 升级时做（审查修复②）：
                // 无条件调用会把用户经 UI 合法设置的 1~10s 也悄悄重置成 1~4s。
                if (upgraded) cfg.Timing.MigrateIdleTapDefaults();
                if (upgraded) cfg.HidHide.MigrateDefaults();
                cfg.Pad.MigrateDefaults();
                if ((upgraded || previewMigrated || ocrEngineMigrated || ocrTierMigrated || motionMigrated) && saveOnUpgrade)
                {
                    // 升级结果立即回写到本次加载的路径（审查修复③）：
                    // 此前无条件 cfg.Save() 固定写默认路径，自定义路径永远重复迁移且覆盖主配置。
                    try { cfg.Save(path); } catch { /* 回写失败不影响本次运行 */ }
                }
                result = cfg;
                return true;
            }
            catch (JsonException)
            {
                // 配置损坏（写入中途崩溃/被杀软占用截断）：把坏文件改名留档再回退默认启动，
                // 防止「静默回退默认值 → 运行中任何一次 Save 用默认值覆盖用户全部配置」后无从排查
                try
                {
                    var bad = path + ".bad";
                    if (File.Exists(bad)) File.Delete(bad);
                    File.Move(path, bad);
                }
                catch { /* 留档失败不阻塞启动 */ }
                result = null;
                return false;
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                // 瞬时文件锁（例如 GUI/Worker 并发替换刚结束）：短暂重试，绝不误判为坏文件并改名留档
                if (attempt < 2) Thread.Sleep(50 * (attempt + 1));
            }
            catch
            {
                result = null;
                return false;
            }
        }
        result = null;
        return false;
    }

    /// <summary>
    /// 旧配置逐级升级到 <see cref="CurrentSchemaVersion"/>。
    /// 原则：只做「结构性补全 + 已删除功能的等价替换」，绝不重置用户已有取值。
    /// </summary>
    public void Migrate()
    {
        if (SchemaVersion >= CurrentSchemaVersion) return;

        if (SchemaVersion < 2)
        {
            // v1 → v2：无结构变更。Windows 内置 OCR 引擎已在 OcrEngine 读取处静默迁移为 SimdPaddle，
            // HidHide 键名兼容等历史兼容逻辑各自保留在对应配置类里。
        }
        if (SchemaVersion < 3)
        {
            // v2 → v3：新增 DryRun / Notify / Monitor 段，默认值即正确行为（全关），无需搬运数据。
        }

        SchemaVersion = CurrentSchemaVersion;
    }

    private void EnsureSectionsNonNull()
    {
        UnlimitedOcr ??= new();
        Timing ??= new();
        Inference ??= new();
        VisionSidecar ??= new();
        Yolo ??= new();
        OcrPerf ??= new();
        FrameDump ??= new();
        Learning ??= new();
        Appearance ??= new();
        Hotkey ??= new();
        Update ??= new();
        HidHide ??= new();
        Pad ??= new();
        MyLeague ??= new();
        PostMatchActivity ??= new();
        Weekly ??= new();
        AiLadder ??= new();
        StudTraining ??= new();
        GamePaths ??= new();
        BackgroundParking ??= new();
        VirtualDisplayPark ??= new();
        Schedule ??= new();
        Notify ??= new();
        Monitor ??= new();
        Audio ??= new();
    }

    /// <summary>按目标路径派生锁名后缀：默认路径与自定义路径互不阻塞，同一路径跨进程串行。</summary>
    private static string PathLockSuffix(string path)
    {
        var hash = global::System.Security.Cryptography.SHA256.HashData(
            global::System.Text.Encoding.UTF8.GetBytes(path));
        return Convert.ToHexString(hash.AsSpan(0, 4));
    }

    private static bool WithConfigMutex(Action action, int timeoutMs = 3000)
    {
        string mutexName = AppIdentity.ConfigSaveMutex
            + (AppPaths.Profile.Length == 0 ? "" : "-" + AppPaths.Profile);
        using var mutex = new Mutex(false, mutexName);
        bool owned = false;
        try
        {
            try { owned = mutex.WaitOne(timeoutMs); }
            catch (AbandonedMutexException) { owned = true; }   // 上个持有者崩溃：锁已归我们
            if (!owned) return false;
            action();
            return true;
        }
        finally
        {
            if (owned)
            {
                try { mutex.ReleaseMutex(); } catch { /* 已释放/句柄失效 */ }
            }
        }
    }

    /// <summary>
    /// 「只改一小块配置」的安全写法：跨进程加锁 → 重新读磁盘上的最新配置 → 改 → 写回。
    ///
    /// 为什么需要：GUI 与 Worker 各持一份完整 <see cref="AppConfig"/> 快照，任何一方
    /// <see cref="Save"/> 都是整份序列化。若直接改自己内存里的旧快照再存，会把另一个进程
    /// 刚写进去的字段静默覆盖（文件不会损坏，但设置丢失）。改单个字段时走这里。
    /// </summary>
    internal static void UpdateOnDisk(Action<AppConfig> mutate)
    {
        bool ok = WithConfigMutex(() =>
        {
            var fresh = LoadFrom(ConfigPath);
            if (fresh.LoadFailed)
            {
                try
                {
                    global::EfootballBot.Core.Logging.FileLogger.Instance.Write(
                        "UpdateOnDisk 跳过：config.json 读取失败（只读降级）。", LogLevel.Warn);
                }
                catch { }
                return;
            }
            mutate(fresh);
            fresh.Save();
        });
        if (!ok)
        {
            try
            {
                global::EfootballBot.Core.Logging.FileLogger.Instance.Write(
                    "UpdateOnDisk 等待跨进程配置锁超时（3s），本次未写盘。", LogLevel.Warn);
            }
            catch { }
        }
    }

    /// <summary>保存配置；path 为空写默认 ConfigPath，否则写指定路径（审查修复③）。</summary>
    public void Save(string? path = null)
    {
        if (LoadFailed)
        {
            LogReadOnlySkip("本次不写回 config.json。");
            return;
        }
        string target = string.IsNullOrWhiteSpace(path) ? ConfigPath : path;
        bool isDefaultConfigPath = string.IsNullOrWhiteSpace(path) ||
                                   string.Equals(Path.GetFullPath(target), Path.GetFullPath(ConfigPath),
                                       StringComparison.OrdinalIgnoreCase);
        if (isDefaultConfigPath)
        {
            if (!WithConfigMutex(() => WriteCore(target)))
            {
                LogMutexTimeout("Save");
            }
        }
        else
        {
            // 显式路径也要走跨进程锁：迁移回写（TryLoadFrom → cfg.Save(path)）与
            // GUI/Worker 的 reloadConfig 可能同时发生，锁外整份序列化会覆盖对方刚写的字段。
            // 锁名按目标路径派生，自定义路径与默认配置互不阻塞。
            string pathLock = AppIdentity.ConfigSaveMutex + "-" + PathLockSuffix(target);
            using var mutex = new Mutex(false, pathLock);
            bool owned = false;
            try
            {
                try { owned = mutex.WaitOne(3000); }
                catch (AbandonedMutexException) { owned = true; }
                if (!owned) { LogMutexTimeout("Save(path)"); return; }
                WriteCore(target);
            }
            finally
            {
                if (owned) { try { mutex.ReleaseMutex(); } catch { } }
            }
        }
    }

    /// <summary>
    /// 在跨进程互斥锁内回读磁盘上的跨进程共享字段（DisabledPadDevs / GamePaths）并原子写回，
    /// 彻底消除锁外 TryLoad 再加锁 Save 导致的 TOCTOU 覆盖竞态。
    /// </summary>
    public void SavePreservingCrossProcessFields()
    {
        if (LoadFailed)
        {
            LogReadOnlySkip("本次不写回 config.json。");
            return;
        }
        if (!WithConfigMutex(() =>
        {
            var fresh = LoadFrom(ConfigPath);
            if (!fresh.LoadFailed)
            {
                HidHide.DisabledPadDevs = fresh.HidHide.DisabledPadDevs;
                GamePaths = fresh.GamePaths;
            }
            WriteCore(ConfigPath);
        }))
        {
            LogMutexTimeout("SavePreservingCrossProcessFields");
        }
    }

    private void WriteCore(string target)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(target)!);
        // 原子替换：进程+GUID 唯一临时文件，防止 GUI 与 Worker 并发 Save 时互踩同一 .tmp
        var tmp = $"{target}.{Environment.ProcessId}.{Guid.NewGuid():N}.tmp";
        try
        {
            File.WriteAllText(tmp, JsonSerializer.Serialize(this, JsonOpts));
            for (int attempt = 0; attempt < 3; attempt++)
            {
                try
                {
                    File.Move(tmp, target, overwrite: true);
                    break;
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException && attempt < 2)
                {
                    Thread.Sleep(50 * (attempt + 1));
                }
            }
        }
        finally
        {
            try { if (File.Exists(tmp)) File.Delete(tmp); } catch { }
        }
    }

    private static void LogReadOnlySkip(string tail)
    {
        try
        {
            global::EfootballBot.Core.Logging.FileLogger.Instance.Write(
                $"配置处于只读降级（启动时读取失败），{tail}", LogLevel.Warn);
        }
        catch { }
    }

    private static void LogMutexTimeout(string op)
    {
        try
        {
            global::EfootballBot.Core.Logging.FileLogger.Instance.Write(
                $"{op} 等待跨进程配置锁超时（3s），本次未写盘。", LogLevel.Warn);
        }
        catch { }
    }
}
