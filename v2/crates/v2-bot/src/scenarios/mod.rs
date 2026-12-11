//! 场景注册表 + 场景间共享的纯判定 helpers。
//!
//! 对应 C# `Core/Bot/Modules/BotModuleCatalog`（注册表唯一来源）与共享层
//! `Core/Bot/Match/MatchBrain.Classify` 的 OCR/YOLO 子集：
//! - 注册表：`all_scenarios()` 按 C# 注册表顺序造出五个场景；`MODULES`
//!   是同一份清单的元数据（id / 显示名 / 摘要 / 是否可接力），
//!   与 C# `BotModuleDescriptor` 同口径；
//! - 共享分类：`classify_menu` 是 `MatchBrain.Classify` 的纯 OCR+YOLO
//!   移植（像素探针——角区/亮度/草地绿占比——不在 `Observation` 里，
//!   见 [`MenuScreen`] 上的说明），供我的联赛/周活动/AI 天梯三个
//!   场景共用；场景之间不互相引用（`ARCH-SCENARIO-CROSS` 同款约束）。
//!
//! 动作序列：`Scenario::step` 每节拍只返回一个 `BotAction`，而 C#
//! 场景常在一轮里连发多个方向键 + 确认（如盲归位 左×4+上×6+A）。
//! [`Seq`] 是各场景私有的待发动作队列：`step` 先排空队列（每调一次
//! 发一个），再做新决策；多键序列的键序与 C# 完全一致，只是被引擎
//! 的 200ms 节拍摊开执行。
//!
//! 引擎侧约定（`BotAction` 里没有这些动作，见各场景结构体的文档）：
//! - 停止：引擎每轮后读场景的 `should_stop()`；
//! - 重启游戏（只打关键比赛跳过普通比赛）：引擎读
//!   `MyLeagueScenario::take_restart_request()`，执行完回调
//!   `on_restarted(success)`；
//! - 接力：引擎读 `WeeklyScenario::take_handoff()` 拿目标模块 id；
//! - 场次停止（`StopAfterMatches` / `StopAfterKeyMatches`）：场次记账
//!   只走引擎，场景只提供 `check_match_stop(...)` 纯判定，引擎在每场
//!   结束后调一次。

pub mod ai_ladder;
pub mod my_league;
pub mod stud;
pub mod weekly;

pub use ai_ladder::AiLadderScenario;
pub use my_league::MyLeagueScenario;
pub use stud::StudScenario;
pub use weekly::WeeklyScenario;

use std::collections::VecDeque;

use crate::{BotAction, Detect, Observation, Scenario, Word};

/// 一个挂机模块的注册表元数据（与 C# `BotModuleDescriptor` 同口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleInfo {
    /// 模块 id（与 C# `ModuleIds` 常量同名）。
    pub id: &'static str,
    /// GUI 里的显示名。
    pub display_name: &'static str,
    /// 摘要。
    pub summary: &'static str,
    /// 是否可作为周活动刷完后的接力目标。
    pub handoff_eligible: bool,
}

/// 注册表（顺序 = C# `BotModuleCatalog.Registry` 里 GUI 的模块顺序）。
/// G36：`intlswaptest`（满级换人测试，`MyLeagueScenario::swap_test()`）与
/// `intlmanualsample`（手动采样）已注册进元数据；`intlmanualsample` 没有
/// `Scenario` 实现（C# 侧它是工具页、不是挂机场景），仅元数据注册，
/// `all_scenarios()` 里没有它——不要在场景循环里按 id 找它。
pub const MODULES: &[ModuleInfo] = &[
    ModuleInfo {
        id: "intl",
        display_name: "我的联赛",
        summary: "我的联赛：道具核验/难度选择/开赛/满级换人巡检",
        handoff_eligible: true,
    },
    ModuleInfo {
        id: "intlweekly",
        display_name: "周活动",
        summary: "周活动：活动列表/介绍页/挑战清单/阵容挑战(Team Effort)/赛后活动地图",
        handoff_eligible: false,
    },
    ModuleInfo {
        id: "intlladder",
        display_name: "AI天梯联赛",
        summary: "AI 天梯联赛：组别主页→比赛循环",
        handoff_eligible: true,
    },
    ModuleInfo {
        id: "intlstudbuy",
        display_name: "种马购买",
        summary: "种马购买：合同页筛选/购买/到手确认",
        handoff_eligible: false,
    },
    ModuleInfo {
        id: "intlstudtrain",
        display_name: "种马培训",
        summary: "种马培训：筛选 + 技巧训练",
        handoff_eligible: false,
    },
    ModuleInfo {
        id: "intlswaptest",
        display_name: "满级换人测试",
        summary: "满级换人测试：站位页逐人读数",
        handoff_eligible: false,
    },
    ModuleInfo {
        id: "intlmanualsample",
        display_name: "手动采样",
        summary: "手动采样：按间隔保存游戏画面帧",
        handoff_eligible: false,
    },
];

/// 全部挂机场景（不含工具页），按注册表顺序。
/// 对应 C# `BotModuleCatalog.Scenarios`；场景只许在这里 `new`
///（`ARCH-SCENARIO-CREATE` 同款约束）。
/// G36：`intlswaptest`（`MyLeagueScenario::swap_test()`）已接线；
/// `intlmanualsample` 是工具页，无 `Scenario` 实现，不在此列。
#[must_use]
pub fn all_scenarios() -> Vec<Box<dyn Scenario>> {
    vec![
        Box::new(MyLeagueScenario::new()),
        Box::new(WeeklyScenario::new()),
        Box::new(AiLadderScenario::new()),
        Box::new(StudScenario::buy()),
        Box::new(StudScenario::train()),
        Box::new(MyLeagueScenario::swap_test()),
    ]
}

/// 按 id 找模块元数据；未注册返回 `None`（C# `Find` 同款：不抛异常）。
#[must_use]
pub fn find_module(id: &str) -> Option<&'static ModuleInfo> {
    MODULES.iter().find(|m| m.id == id)
}

/// id 是否是已注册的挂机场景。
#[must_use]
pub fn is_scenario_mode(id: &str) -> bool {
    find_module(id).is_some()
}

// ---------------------------------------------------------------------------
// 词几何 / 按钮探针（OCR+YOLO 子集）
// ---------------------------------------------------------------------------

/// 词中心 x（归一化）。
#[must_use]
pub fn cx(w: &Word) -> f32 {
    w.x + w.w / 2.0
}

/// 词中心 y（归一化）。
#[must_use]
pub fn cy(w: &Word) -> f32 {
    w.y + w.h / 2.0
}

/// 检测框中心 y（归一化；`Detect` 的 x/y 是左上角）。
#[must_use]
pub fn dcy(d: &Detect) -> f32 {
    d.y + d.h / 2.0
}

/// 去空格后的词文本（与 C# `NormText` 同语义）。
#[must_use]
pub fn norm(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 词文本（繁简归一、去空白与标点）是否包含 `needle`。
#[must_use]
pub fn word_contains(w: &Word, needle: &str) -> bool {
    crate::ocr_norm::normalize_text(&w.text)
        .contains(&crate::ocr_norm::normalize_text(needle))
}

/// 某 YOLO 类别的检出数（`score >= 0.45`，与 C# `MatchBrain.MinScore` 同值）。
/// 类别 id 见 `v2_vision::YOLO_CLASSES`：0 player_card，1 btn_back，
/// 2 btn_confirm，3 coin_bar，4 main_menu，5 item_row，
/// 6 skill_slot_empty，7 sort_arrow_up，8 sort_arrow_down。
#[must_use]
pub fn count_detect(obs: &Observation, class_id: i32) -> usize {
    obs.detects
        .iter()
        .filter(|d| d.c == class_id && d.s >= 0.45)
        .count()
}

/// 屏幕中部（`cy < 0.85`）是否有确认按钮：OCR 的 `OK` 整词
///（`0K` 归一为 `OK`，C# `HasOkButton` 同款）或 YOLO `btn_confirm`。
/// 底栏「B 返回」蓝框会被 YOLO 判 `btn_confirm`，故限 `cy < 0.85`。
#[must_use]
pub fn has_ok_button(obs: &Observation) -> bool {
    let ocr_ok = obs
        .words
        .iter()
        .any(|w| cy(w) < 0.85 && norm(&w.text).replace('0', "O").eq_ignore_ascii_case("OK"));
    let yolo_ok = obs
        .detects
        .iter()
        .any(|d| d.c == 2 && d.s >= 0.45 && dcy(d) < 0.85);
    ocr_ok || yolo_ok
}

/// 仅 OCR 的 `OK` 整词（`cy < 0.85`），不含 YOLO 证据。
/// 用于周活动/种马里「标题漏读时靠副标题 + OK 兜底」的判定。
#[must_use]
pub fn has_ocr_ok_button(obs: &Observation) -> bool {
    obs.words
        .iter()
        .any(|w| cy(w) < 0.85 && norm(&w.text).replace('0', "O").eq_ignore_ascii_case("OK"))
}

/// 左上比分板时钟词（`HasScoreboard` 的 OCR 部分）：左上区
///（`cx < 0.45`，`cy < 0.25`）含冒号/全角冒号/分号的数字对，支持嵌入式如 `RMA 38:28 BAR`。
#[must_use]
pub fn has_scoreboard_clock(obs: &Observation) -> bool {
    obs.words.iter().any(|w| {
        if cx(w) >= 0.45 || cy(w) >= 0.25 {
            return false;
        }
        let chars: Vec<char> = w.text.chars().collect();
        for (i, &ch) in chars.iter().enumerate() {
            if matches!(ch, ':' | '：' | ';') {
                let left_digit = i > 0 && chars[i - 1].is_ascii_digit();
                let right_digit = i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
                if left_digit && right_digit {
                    return true;
                }
            }
        }
        false
    })
}

/// 难度名（与游戏内「选择赛事等级」一一对应，顺序 = 列表行序第 1~7 行）。
/// 对应 C# `MatchBrain.Difficulties`。
pub const DIFFICULTIES: [&str; 7] = [
    "新手",
    "业余",
    "标准",
    "职业",
    "顶尖球员",
    "超级球星",
    "传奇",
];

/// 在一帧 OCR 里找出读到的难度名（按 y 排序，与 C# `DetectDifficultyOptions` 同款）。
#[must_use]
pub fn detect_difficulty_options(obs: &Observation) -> Vec<String> {
    let mut found: Vec<(f32, String)> = Vec::new();
    for name in DIFFICULTIES {
        if let Some(w) = obs.words.iter().find(|w| word_contains(w, name)) {
            found.push((cy(w), name.to_string()));
        }
    }
    found.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    found.into_iter().map(|(_, n)| n).collect()
}

/// 磁贴行里目标磁贴的槽位（0 起）：把候选磁贴词按中心 x 排序，
/// 目标在第几格就返回几。OCR 读不全/目标不在行里返回 `None`
///（调用方回退固定扫描，绝不瞎猜）。
/// 对应 C# `HubTileLocator.FindTileOffset` 的 OCR 部分。
#[must_use]
pub fn find_tile_offset(obs: &Observation, target: &str, tiles: &[&str]) -> Option<usize> {
    let target_norm = crate::ocr_norm::normalize_text(target);
    let mut slots: Vec<(f32, String)> = Vec::new();
    for w in &obs.words {
        let t = crate::ocr_norm::normalize_text(&w.text);
        for tile in tiles {
            let tile_norm = crate::ocr_norm::normalize_text(tile);
            if t.contains(&tile_norm) && !slots.iter().any(|(_, s)| s == &tile_norm) {
                slots.push((cx(w), tile_norm));
                break;
            }
        }
    }
    slots.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    slots.iter().position(|(_, s)| s == &target_norm)
}

// ---------------------------------------------------------------------------
// 通用菜单界面分类（MatchBrain.Classify 的 OCR+YOLO 子集）
// ---------------------------------------------------------------------------

/// 通用菜单/比赛界面（`MatchBrain.Classify` 的子集）。
///
/// 移植口径：只用 OCR 词 + YOLO 框。C# 原版还用的像素探针
///（角区内容 `CornerHasContent`、亮度 `IsMostlyLightPage`、草地绿占比
///`LooksLikePitch`、蓝勾/白框亮度）需要原始帧像素，`Observation`
///里没有，故这里不做：角区兜底 `InMatch`、草地帧守卫、焦点白框检测
///均未移植，见各场景文件的遗留说明。分类顺序与 C# 原版一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuScreen {
    /// 认不出（加载帧/过场/新版改版页）。
    Unknown,
    /// 游戏主菜单。
    MainMenu,
    /// 比赛页磁贴行。
    MatchHub,
    /// 我的联赛主页（或其它含「前往比赛」的联赛类主页）。
    LeaguePage,
    /// 我的联赛首发站位页。
    LeagueSquadPage,
    /// 我的联赛说明页。
    LeagueInfoPage,
    /// 兑换积分页。
    PointsPage,
    /// 物品列表页。
    ItemList,
    /// 购买确认弹窗。
    PurchaseDialog,
    /// 关键比赛预告弹窗。
    KeyMatchDialog,
    /// 难度选择页。
    DifficultyPage,
    /// 比赛起始页。
    MatchStartPage,
    /// 比赛中。
    InMatch,
    /// 比赛暂停菜单。
    MatchPause,
    /// 全场结束。
    FullTime,
    /// 通用确认弹窗（下一步/确认/OK/比赛回放…）。
    HasConfirm,
    /// 标题画面（eFootball 品牌页）。
    TitleScreen,
    /// 付款确认弹窗。
    PaymentConfirm,
}

pub(super) fn needs_nonblank_frame(screen: MenuScreen, obs: &Observation) -> bool {
    !matches!(
        screen,
        MenuScreen::TitleScreen
            | MenuScreen::InMatch
            | MenuScreen::FullTime
            | MenuScreen::MatchStartPage
            | MenuScreen::HasConfirm
    ) && !crate::match_brain::has_live_match_hud(obs)
        && !obs.probes.pitch_like
        && !obs.probes.blue_advance_button
        && crate::match_brain::MatchBrain::new().classify(obs)
            != crate::match_brain::PageKind::BootSplash
}

/// 通用菜单界面分类（纯函数，可单测）。
#[must_use]
pub fn classify_menu(obs: &Observation) -> MenuScreen {
    if crate::match_brain::has_boot_splash_prompt(obs) {
        return MenuScreen::TitleScreen;
    }
    if crate::match_brain::is_login_reward_overlay(obs) {
        return MenuScreen::HasConfirm;
    }
    // 难度选择页置顶：该页盖在联赛主页上，不先判会被 LeaguePage 抢走。
    if obs
        .words
        .iter()
        .any(|w| cy(w) < 0.15 && word_contains(w, "选择赛事等级"))
    {
        return MenuScreen::DifficultyPage;
    }
    // 关键比赛弹窗：含「关键比赛」/「重要比赛」+ OK。
    if crate::match_brain::is_key_match_dialog(obs) {
        return MenuScreen::KeyMatchDialog;
    }
    // 首发站位页：侧栏 + 右侧「整体实力」，无「前往比赛」。
    if !obs.contains_joined("前往比赛")
        && !obs.contains_joined("下个赛季")
        && (obs.contains_joined("替补球员") || obs.contains_joined("自动配置球员"))
        && obs.contains_joined("整体实力")
    {
        return MenuScreen::LeagueSquadPage;
    }
    // 比赛起始页：球场 + 底栏推进词 / 设置+球场 + 底栏词。
    let stadium = obs.contains_joined("球场")
        || obs.contains_joined("Stadium")
        || obs.contains_joined("体育场");
    let bottom_next = obs
        .words
        .iter()
        .any(|w| cy(w) > 0.80 && word_contains(w, "下一步"));
    let bottom_word = obs.words.iter().any(|w| cy(w) > 0.78);
    if stadium
        && (bottom_next
            || (!obs.contains_joined("取消")
                && !obs.contains_joined("关闭")
                && obs.contains_joined("设置")
                && bottom_word))
    {
        return MenuScreen::MatchStartPage;
    }
    // 暖身/替补名单形态的起始页：替补/首发名单 + 前往比赛，或比赛计划 +
    // 底栏前往比赛（与 MatchBrain::classify 的暖身形态同款）。
    if !obs.contains_joined("整体实力")
        && !obs.contains_joined("赛程表")
        && !obs.contains_joined("活动设置")
        && (((obs.contains_joined("替补球员")
            || obs.contains_joined("首发球员")
            || obs.contains_joined("首发阵容"))
            && obs.contains_joined("前往比赛"))
            || (obs.contains_joined("比赛计划")
                && obs
                    .words
                    .iter()
                    .any(|w| cy(w) > 0.80 && word_contains(w, "前往比赛"))))
    {
        return MenuScreen::MatchStartPage;
    }
    // 付款确认弹窗（最先判：底下抽取页含「取消」，落 HasConfirm 会误操作）。
    if obs.contains_joined("付款确认") {
        return MenuScreen::PaymentConfirm;
    }
    // 全场结束：顶部「全场」或终场标题词；「比赛历史」页里的终场比分不算。
    if !obs.contains_joined("比赛历史")
        && obs.words.iter().any(|w| {
            (cy(w) < 0.35 && word_contains(w, "全场"))
                || (cy(w) < 0.45
                    && (word_contains(w, "比赛结束")
                        || word_contains(w, "终场")
                        || word_contains(w, "赛事结束")
                        || norm(&w.text).to_ascii_uppercase().contains("MATCHEND")
                        || norm(&w.text).to_ascii_uppercase().contains("FULLTIME")))
        })
    {
        return MenuScreen::FullTime;
    }
    // 比赛暂停菜单：「跳过比赛」+ 左列词。
    if obs.contains_joined("跳过比赛")
        && (obs.contains_joined("比赛回放")
            || obs.contains_joined("重新开始")
            || obs.contains_joined("放弃"))
    {
        return MenuScreen::MatchPause;
    }
    // 购买确认弹窗。
    if obs.contains_joined("覆盖目前的物品")
        || obs.contains_joined("要覆盖")
        || (obs.contains_joined("取消")
            && (obs.contains_joined("使用物品") || obs.contains_joined("消耗我的联赛积分")))
    {
        return MenuScreen::PurchaseDialog;
    }
    // 主菜单：YOLO main_menu（先排除抽卡/公告/未登录/活动地图/启动图/设置弹窗误检）。
    let non_main_menu_guard = obs.contains_any(&[
        "特殊球员名单",
        "组合包",
        "公告",
        "收件箱",
        "登录奖励",
        "重新连接",
        "画面模式",
        "分辨率",
    ]);
    if crate::match_brain::has_main_menu_nav_bar(obs)
        || (!non_main_menu_guard && count_detect(obs, 4) >= 1)
    {
        return MenuScreen::MainMenu;
    }
    // 物品列表：item_row ≥ 2 + btn_back ≥ 1。
    if count_detect(obs, 5) >= 2 && count_detect(obs, 1) >= 1 {
        return MenuScreen::ItemList;
    }
    // 通用确认弹窗：确认按钮即判（与共享层 `MatchBrain::classify`
    //（`match_brain.rs:612-632`）同款，不再要求弹窗词），或回放类词。
    // P1-19：对方阵容页的蓝色推进键（前往比赛/开始比赛/开球）是 YOLO
    // `btn_confirm`，但文案不是弹窗词，旧判据（按钮 + 弹窗词）漏判成
    // LeaguePage，天梯 Home 门再把它当组别主页盲归位、原地死循环。
    // 唯一例外与共享层同款：无弹窗词 + 草地球场 + 比分板 → 赛中画面，
    // 不判 HasConfirm，照旧往下走（难度选择/游戏设置子判据从略：场景
    // 在 HasConfirm 上交 MatchBrain，共享层会补全套规则）。
    let popup_words = obs.contains_any(&[
        "取消",
        "关闭",
        "确定",
        "确认",
        "下一步",
        "今天的进球",
        "比赛回放",
    ]);
    if count_detect(obs, 2) > crate::match_brain::banner_corner_confirms(obs, 0.45) {
        let pitch_scoreboard = !popup_words
            && obs.probes.pitch_like
            && crate::match_brain::has_scoreboard(obs);
        if !pitch_scoreboard {
            return MenuScreen::HasConfirm;
        }
    }
    if obs.contains_joined("今天的进球") || obs.contains_joined("比赛回放") {
        return MenuScreen::HasConfirm;
    }
    // 标题画面：与 MatchBrain::classify 同款门槛（纯 ASCII、1~5 词、含 footbal）。
    // 旧门槛（≤8 词 + 含 efootball）太松：水印页（eFootball + 实况足球）
    // 也被判标题页，而 MatchBrain 判水印页，两边对同一帧决策打架（B1 修完后
    // 场景回 Nothing、MatchBrain 接管，门槛不一会让同一帧在两边走不同分支）。
    if obs.word_count() > 0
        && obs.word_count() <= 5
        && obs
            .words
            .iter()
            .all(|w| !w.text.chars().any(|ch| ch >= '\u{2E80}'))
        && obs.joined_text().to_lowercase().contains("footbal")
    {
        return MenuScreen::TitleScreen;
    }
    // 比赛中：左上比分板时钟，或半场词。
    if has_scoreboard_clock(obs) || obs.contains_any(&["上半场", "下半场", "加时赛", "点球大战"])
    {
        return MenuScreen::InMatch;
    }
    // 联赛主页可能同时出现「兑换积分」入口、积分余额和带
    // 「租借球员」的挑战描述。优先识别真实的主页结构，而非关键词碰撞。
    if (obs.contains_joined("兑换积分") || obs.contains_joined("我的联赛积分"))
        && obs.contains_joined("租借球员")
    {
        let league_home = !obs.probes.pitch_like
            && obs.contains_any(&["前往比赛", "下个赛季"])
            && obs.contains_any(&["赛程表", "最近5场比赛", "赛季纪录", "赛季记录", "赛事信息"]);
        return if league_home { MenuScreen::LeaguePage } else { MenuScreen::PointsPage };
    }
    // 我的联赛说明页（亮色整页 + 至少 5 词，对齐 C# IsMostlyLightPage 守卫）。
    if obs.contains_joined("联赛介绍")
        && (!obs.probes.has_pixels || obs.probes.mostly_light_page)
        && obs.word_count() >= 5
    {
        return MenuScreen::LeagueInfoPage;
    }
    // 比赛页磁贴行：顶部含「比赛」的标题行 + 磁贴词，且无「前往比赛」且非球场绿地。
    let hub_title = obs
        .words
        .iter()
        .any(|w| cy(w) < 0.25 && word_contains(w, "比赛"));
    let hub_tile = obs.contains_any(&["锦标赛", "自定义", "初出茅庐", "活动", "我的联赛", "友谊", "联赛"]);
    if !obs.probes.pitch_like && hub_title && hub_tile && !obs.contains_joined("前往比赛") {
        return MenuScreen::MatchHub;
    }
    // 联赛主页。
    if !obs.probes.pitch_like && (obs.contains_joined("前往比赛") || obs.contains_joined("下个赛季")) {
        return MenuScreen::LeaguePage;
    }
    // 兜底：有返回键且不是其它模块页 → 联赛类页面。
    // 但要求画面至少读到一个中文词：黑屏/加载/过场或只露出性能浮层时，YOLO 仍
    // 可能检出一个返回键框，旧判据会把这种帧当联赛页，然后一路按 A 乱走
    //（用户实机日志：整帧只读出「FPS 142 CPU 88C GPU 86℃」一条 ASCII）。
    if count_detect(obs, 1) >= 1
        && obs
            .words
            .iter()
            .any(|w| w.text.chars().any(|c| c >= '\u{2E80}'))
        && !obs.contains_any(&["对阵AI", "对阵玩家", "特殊球员名单", "组合包"])
    {
        return MenuScreen::LeaguePage;
    }
    MenuScreen::Unknown
}

// ---------------------------------------------------------------------------
// 待发动作队列
// ---------------------------------------------------------------------------

/// 待发动作队列：C# 一轮里连发的方向键序列在这里排队，
/// `step` 每节拍发一个（见模块文档）。
#[derive(Debug, Default)]
pub(crate) struct Seq {
    q: VecDeque<BotAction>,
    main_menu_lowered: bool,
    main_menu_confirm_queued: bool,
    main_menu_wait_frames: u8,
}

impl Seq {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn push(&mut self, a: BotAction) {
        self.q.push_back(a);
    }

    /// 同一个动作连发 `n` 次（对应 C# `DpadRepeat`）。
    pub(crate) fn push_n(&mut self, a: BotAction, n: usize) {
        for _ in 0..n {
            self.q.push_back(a.clone());
        }
    }

    /// 对应 C# EnterMatchFromMainMenuAsync：下×4，观察底部，再归左与定位。
    pub(crate) fn enter_match_from_main_menu(&mut self, obs: &Observation) -> BotAction {
        self.enter_main_menu_tile(obs, "比赛", 0, 3000)
    }

    /// C# EnterMainMenuTileAsync：下移完成后的新帧定位，之后固定本次偏移。
    pub(crate) fn enter_main_menu_tile(
        &mut self, obs: &Observation, target: &str, fallback: usize, settle_ms: u64,
    ) -> BotAction {
        if self.main_menu_lowered {
            self.main_menu_lowered = false;
            let offset = crate::hub_tiles::main_menu_tile_offset(obs, target).unwrap_or(fallback);
            self.push_n(BotAction::DpadLeft, 6);
            self.push_n(BotAction::DpadRight, offset);
            self.main_menu_confirm_queued = target == "比赛";
            self.push(BotAction::Confirm.with_wait(settle_ms));
        } else {
            self.main_menu_lowered = true;
            self.push_n(BotAction::DpadDown, 4);
        }
        self.next().unwrap_or(BotAction::Nothing)
    }

    pub(crate) fn reset_main_menu_on_exit(&mut self, screen: MenuScreen) {
        if !matches!(screen, MenuScreen::MainMenu | MenuScreen::Unknown) {
            self.clear_main_menu_position();
            self.main_menu_wait_frames = 0;
        }
    }

    fn wants_main_menu_ocr(&self) -> bool {
        self.q.is_empty() && (self.main_menu_lowered || self.main_menu_wait_frames > 0)
    }

    fn wait_for_match_hub(&mut self) -> Option<BotAction> {
        if self.main_menu_wait_frames == 0 {
            return None;
        }
        self.main_menu_wait_frames -= 1;
        Some(BotAction::Wait(500))
    }

    pub(crate) fn main_menu_lowered(&self) -> bool {
        self.main_menu_lowered
    }

    pub(crate) fn clear_main_menu_position(&mut self) {
        self.main_menu_lowered = false;
    }

    pub(crate) fn dismiss_startup_overlay(&mut self, obs: &Observation) -> Option<BotAction> {
        let action = if crate::match_brain::is_login_reward_overlay(obs) {
            BotAction::Confirm.with_wait(2000)
        } else if obs.contains_joined("添加控制器")
            && (obs.contains_joined("主场") || obs.contains_joined("客场"))
        {
            BotAction::Back.with_wait(1800)
        } else {
            return None;
        };
        self.clear();
        Some(action)
    }

    /// Await current-frame destination evidence after confirming a match-hub tile.
    /// An acknowledged destination or a settled hub releases the scenario to replan.
    fn verify_hub_entry(
        obs: &Observation,
        rounds: &mut u8,
        at_hub: bool,
        destination: bool,
        wrong_page: bool,
    ) -> Option<BotAction> {
        if obs.evidence_stale {
            return Some(BotAction::Wait(500));
        }
        if at_hub && *rounds < 2 {
            *rounds += 1;
            return Some(BotAction::Wait(500));
        }
        if at_hub || (destination && !wrong_page) {
            *rounds = 0;
            return None;
        }
        Some(Self::unverified_hub_entry(obs, rounds, wrong_page))
    }

    /// 进卡后没有本模块证据时，等待新画面。识别到错页或超时就退出。
    fn unverified_hub_entry(
        obs: &Observation,
        rounds: &mut u8,
        wrong_page: bool,
    ) -> BotAction {
        if obs.evidence_stale {
            return BotAction::Wait(500);
        }
        *rounds = if wrong_page { 8 } else { rounds.saturating_add(1) };
        let loading = obs.words.is_empty() && obs.detects.is_empty();
        let limit = if loading { 8 } else { 3 };
        if *rounds >= limit {
            BotAction::Back.with_wait(2200)
        } else {
            BotAction::Wait(1500)
        }
    }

    /// 下一个待发动作；队空返回 `None`。
    pub(crate) fn next(&mut self) -> Option<BotAction> {
        let action = self.q.pop_front()?;
        if self.main_menu_confirm_queued && action.is_confirm() {
            self.main_menu_confirm_queued = false;
            self.main_menu_wait_frames = 2;
        }
        Some(action)
    }

    /// 队列是否为空。
    pub(crate) fn is_empty(&self) -> bool {
        self.q.is_empty()
    }

    /// 清空队列（页面变了：排队的键不再属于当前界面，交回决策）。
    pub(crate) fn clear(&mut self) {
        self.q.clear();
        self.main_menu_lowered = false;
        self.main_menu_confirm_queued = false;
        self.main_menu_wait_frames = 0;
    }
}

// ---------------------------------------------------------------------------
// 单测（P1-19）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probes::ScreenProbes;

    fn w(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.to_string(),
            x,
            y,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        }
    }

    fn btn_confirm(x: f32, y: f32) -> Detect {
        Detect {
            c: 2,
            s: 0.9,
            x,
            y,
            w: 0.12,
            h: 0.05,
        }
    }

    fn obs(words: Vec<Word>, detects: Vec<Detect>) -> Observation {
        Observation {
            words,
            detects,
            ..Default::default()
        }
    }

    #[test]
    fn lineup_like_frame_is_has_confirm_not_league_page() {
        // P1-19：对方阵容页——一个 btn_confirm + 开赛词（前往比赛），无弹窗词，
        // 无替补/首发/首发阵容/球场词 → HasConfirm，不再漏判成 LeaguePage。
        let o = obs(
            vec![w("前往比赛", 0.45, 0.88), w("对方阵容", 0.4, 0.10)],
            vec![btn_confirm(0.45, 0.88)],
        );
        assert_eq!(classify_menu(&o), MenuScreen::HasConfirm);
    }

    #[test]
    fn division_home_like_frame_stays_league_page() {
        // 组别主页形态：前往比赛词，无 btn_confirm → 仍是 LeaguePage。
        let o = obs(
            vec![
                w("前往比赛", 0.45, 0.88),
                w("组别分布", 0.2, 0.20),
                w("当前积分", 0.2, 0.30),
            ],
            vec![],
        );
        assert_eq!(classify_menu(&o), MenuScreen::LeaguePage);
    }

    #[test]
    fn corner_skip_badge_is_not_a_confirmation_dialog() {
        let o = obs(
            vec![w("38:28", 0.05, 0.05)],
            vec![btn_confirm(0.87, 0.04)],
        );
        assert_eq!(classify_menu(&o), MenuScreen::InMatch);
    }

    #[test]
    fn english_match_frames_reach_the_shared_engine_in_both_scenarios() {
        let cfg = v2_core::AppConfig::default();
        let mut league = my_league::MyLeagueScenario::new();
        let mut ladder = ai_ladder::AiLadderScenario::new();
        let frame = obs(vec![w("38:28", 0.05, 0.05)], vec![]);
        assert_eq!(league.step(&frame, &cfg), BotAction::Nothing);
        assert_eq!(ladder.step(&frame, &cfg), BotAction::Nothing);

        let full_time = obs(vec![w("Full Time", 0.45, 0.10)], vec![]);
        assert_eq!(league.step(&full_time, &cfg), BotAction::Confirm);
        assert_eq!(ladder.step(&full_time, &cfg), BotAction::Confirm);
    }

    #[test]
    fn pitch_plus_scoreboard_is_not_has_confirm() {
        // 共享层同款例外：无弹窗词 + 草地球场 + 左上比分板时钟 → 不判 HasConfirm。
        let mut o = obs(
            vec![w("38:28", 0.05, 0.05), w("皇家马德里", 0.10, 0.12)],
            vec![btn_confirm(0.45, 0.88)],
        );
        o.probes = ScreenProbes {
            pitch_like: true,
            ..Default::default()
        };
        assert_ne!(classify_menu(&o), MenuScreen::HasConfirm);
        assert_eq!(classify_menu(&o), MenuScreen::InMatch);
    }

    #[test]
    fn find_tile_offset_normalizes_and_avoids_duplicate_slot() {
        let o = obs(
            vec![
                w("锦标赛", 0.15, 0.45),
                w("eFootball™联赛", 0.35, 0.45),
                w("我的联赛", 0.55, 0.45),
            ],
            vec![],
        );
        let tiles = ["锦标赛", "我的联赛", "活动", "eFootball联赛", "友谊赛"];
        assert_eq!(find_tile_offset(&o, "我的联赛", &tiles), Some(2));
    }
}
