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
//! 发一个），再做新决策；开赛归位后另取新帧验证，其余按键由引擎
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

mod navigation;
use navigation::Seq;

use crate::{Detect, Observation, Scenario, Word};
#[cfg(test)]
use crate::BotAction;

/// Only tasks with a count-based stopping condition can resume a completed tally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchGoal {
    League,
    Weekly,
    Ladder,
    None,
}

impl ModuleInfo {
    /// Do not infer support from a name prefix or a task queue position.
    pub fn resume_limits(&self, cfg: &v2_core::AppConfig) -> Option<(i32, i32)> {
        let counts = match self.match_goal {
            MatchGoal::League => (cfg.my_league.stop_after_matches, cfg.my_league.stop_after_key_matches),
            MatchGoal::Weekly => (cfg.weekly.stop_after_matches, 0),
            MatchGoal::Ladder => (cfg.ai_ladder.stop_after_matches, 0),
            MatchGoal::None => return None,
        };
        (counts.0 > 0 || counts.1 > 0).then_some(counts)
    }
}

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
    match_goal: MatchGoal,
    /// Mutually exclusive alternatives share the same queue slot.
    pub queue_slot: Option<&'static str>,
}

/// 注册表（顺序 = C# `BotModuleCatalog.Registry` 里 GUI 的模块顺序）。
/// G36：`intlswaptest`（满级换人测试，`MyLeagueScenario::swap_test()`）与
/// `intlmanualsample`（手动采样）已注册进元数据；`intlmanualsample` 没有
/// `Scenario` 实现（C# 侧它是工具页、不是挂机场景），仅元数据注册，
/// `all_scenarios()` 里没有它——不要在场景循环里按 id 找它。
pub const MODULES: &[ModuleInfo] = &[
    ModuleInfo {
        id: "intl",
        queue_slot: Some("league"),
        match_goal: MatchGoal::League,
        display_name: "我的联赛",
        summary: "我的联赛：道具核验/难度选择/开赛/满级换人巡检",
        handoff_eligible: true,
    },
    ModuleInfo {
        id: "intlweekly",
        queue_slot: Some("weekly"),
        match_goal: MatchGoal::Weekly,
        display_name: "每周活动",
        summary: "每周活动：活动列表/介绍页/挑战清单/阵容挑战(Team Effort)/赛后活动地图",
        handoff_eligible: false,
    },
    ModuleInfo {
        id: "intlladder",
        queue_slot: Some("ladder"),
        match_goal: MatchGoal::Ladder,
        display_name: "AI排位",
        summary: "AI 排位：组别主页→比赛循环",
        handoff_eligible: true,
    },
    ModuleInfo {
        id: "intlstudbuy",
        queue_slot: Some("stud"),
        match_goal: MatchGoal::None,
        display_name: "胚子购买",
        summary: "胚子购买：合同页筛选/购买/到手确认",
        handoff_eligible: true,
    },
    ModuleInfo {
        id: "intlstudtrain",
        queue_slot: Some("stud"),
        match_goal: MatchGoal::None,
        display_name: "技巧工坊",
        summary: "技巧工坊：筛选 + 技巧训练",
        handoff_eligible: true,
    },
    ModuleInfo {
        id: "intlstud",
        queue_slot: Some("stud"),
        match_goal: MatchGoal::None,
        display_name: "技巧买+训",
        summary: "技巧买+训：先购买 0GP 胚子，再自动筛选并技巧培训",
        handoff_eligible: true,
    },
    ModuleInfo {
        id: "intlswaptest",
        queue_slot: None,
        match_goal: MatchGoal::None,
        display_name: "满级换人测试",
        summary: "满级换人测试：站位页逐人读数",
        handoff_eligible: false,
    },
    ModuleInfo {
        id: "intlmanualsample",
        queue_slot: None,
        match_goal: MatchGoal::None,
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
        Box::new(StudScenario::buy_and_train()),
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
/// 类别 id 见 `v2_vision::YOLO_CLASSES_11`：0 player_card，1 btn_back，
/// 2 btn_confirm，3 main_menu，4 item_row，5 popup_panel，
/// 6 button_focused，7 event_card，8 reward_claimed，9 loading_indicator，10 skip_prompt。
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
/// 7 档难度名（单一真源见 `crate::screen_predicates::DIFFICULTIES`）。
pub use crate::screen_predicates::DIFFICULTIES;

/// 在一帧 OCR 里找出读到的难度名（按 y 排序，与 C# `DetectDifficultyOptions` 同款）。
#[must_use]
pub fn detect_difficulty_options(obs: &Observation) -> Vec<String> {
    let mut found: Vec<(f32, String)> = Vec::new();
    for name in DIFFICULTIES {
        if let Some(w) = obs.words.iter().find(|w| word_contains(w, name)) {
            found.push((cy(w), name.to_string()));
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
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
    slots.sort_by(|a, b| a.0.total_cmp(&b.0));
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
    // 稳：过期且无 OCR 词的空白过渡帧直接拒判，避免残留 YOLO 框误触发页面。
    if obs.evidence_stale && obs.words.is_empty() {
        return MenuScreen::Unknown;
    }
    if crate::match_brain::has_boot_splash_prompt(obs) {
        return MenuScreen::TitleScreen;
    }
    if crate::match_brain::is_login_reward_overlay(obs) {
        return MenuScreen::HasConfirm;
    }
    // 难度选择页置顶：该页盖在联赛主页上，不先判会被 LeaguePage 抢走。
    // 准：弹窗遮挡时不误判为难度页；支持 Tiny OCR 漏掉「选择」只读出「赛事等级」且命中 ≥2 个难度项时兜底。
    if !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
        && !obs.mostly_black && !obs.evidence_stale
        && !obs.contains_joined("付款确认") && !crate::match_brain::is_key_match_dialog(obs)
        && (obs
            .words
            .iter()
            .any(|w| cy(w) < 0.15 && word_contains(w, "选择赛事等级"))
            || (obs
                .words
                .iter()
                .any(|w| cy(w) < 0.18 && word_contains(w, "赛事等级"))
                && detect_difficulty_options(obs).len() >= 2))
    {
        return MenuScreen::DifficultyPage;
    }
    // 关键比赛弹窗：含「关键比赛」/「重要比赛」+ OK。
    if crate::match_brain::is_key_match_dialog(obs) {
        return MenuScreen::KeyMatchDialog;
    }
    // 付款确认弹窗（最先判：底下抽取页含「取消」，落 HasConfirm 会误操作）。
    if obs.contains_joined("付款确认") {
        return MenuScreen::PaymentConfirm;
    }
    // 购买确认弹窗（排除技巧工坊「选择要使用的物品」）。
    if crate::screen_predicates::is_purchase_dialog_text(obs) {
        return MenuScreen::PurchaseDialog;
    }
    // 首发站位页：侧栏 + 右侧「整体实力」，无「前往比赛」。
    if !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && !crate::match_brain::has_ok_button(obs)
        && obs.popup_buttons.is_empty()
        && !obs.contains_joined("前往比赛")
        && !obs.contains_joined("下个赛季")
        && (obs.contains_joined("替补球员") || obs.contains_joined("自动配置球员"))
        && obs.contains_joined("整体实力")
    {
        return MenuScreen::LeagueSquadPage;
    }
    if crate::match_brain::has_match_start_text(obs) {
        return MenuScreen::MatchStartPage;
    }
    // 全场结束：顶部「全场」或终场标题词；「比赛历史」页里的终场比分不算。
    if !obs.contains_joined("比赛历史")
        && (obs.words.iter().any(|w| {
            let y = cy(w);
            if y >= 0.45 {
                return false;
            }
            let wn = crate::ocr_norm::normalize_text(&w.text);
            (y < 0.35 && wn.contains("全场"))
                || wn.contains("比赛结束")
                || wn.contains("终场")
                || wn.contains("赛事结束")
                || {
                    let up = wn.to_ascii_uppercase();
                    up.contains("MATCHEND") || up.contains("FULLTIME")
                }
        }) || crate::match_brain::text_lines(obs).iter().any(|l| {
            (l.center_y < 0.35 && l.text.contains("全场"))
                || (l.center_y < 0.45
                    && (l.text.contains("比赛结束")
                        || l.text.contains("终场")
                        || l.text.contains("赛事结束")))
        }))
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
    // 购买后的「使用物品 / OK」与 AI 排位「跳过剩余比赛」优先于 MainMenu / ItemList / MatchHub。
    if crate::screen_predicates::is_post_purchase_item_receipt(obs)
        || crate::screen_predicates::is_ladder_skip_modal(obs)
    {
        return MenuScreen::HasConfirm;
    }
    // 通用确认弹窗：确认按钮即判（与共享层 `MatchBrain::classify` 同款），先于 MainMenu/ItemList。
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
    if crate::screen_predicates::is_foreground_modal_fallback(obs) {
        return MenuScreen::HasConfirm;
    }
    // 主菜单：YOLO main_menu（先排除抽卡/公告/未登录/活动地图/启动图/设置弹窗误检）。
    let non_main_menu_guard = crate::screen_predicates::is_non_main_menu_guard(obs);
    if crate::match_brain::has_main_menu_nav_bar(obs)
        || (!non_main_menu_guard && count_detect(obs, crate::match_brain::CLASS_MAIN_MENU) >= 1)
    {
        return MenuScreen::MainMenu;
    }
    // 物品列表：item_row ≥ 2 + btn_back ≥ 1。
    let item_row_yolo_ok = crate::screen_predicates::is_item_row_yolo_ok(
        obs,
        count_detect(obs, crate::match_brain::CLASS_ITEM_ROW),
        count_detect(obs, crate::match_brain::CLASS_BTN_BACK),
        count_detect(obs, crate::match_brain::CLASS_BTN_CONFIRM),
    );
    if crate::match_brain::has_item_list_focus(obs)
        || crate::match_brain::has_league_item_list_layout(obs)
        || item_row_yolo_ok
    {
        return MenuScreen::ItemList;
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
        && (obs.contains_joined("租借球员") || obs.probes.league_points_focus.is_some())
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
    if crate::match_brain::is_league_season_end(obs) || crate::match_brain::has_my_league_home_layout(obs) {
        return MenuScreen::LeaguePage;
    }
    // 比赛历史页：与 classify_page 对齐，绝不落入 MatchHub / LeaguePage。
    if !obs.contains_joined("前往比赛")
        && obs.contains_joined("返回")
        && obs
            .words
            .iter()
            .any(|w| cy(w) < 0.22 && word_contains(w, "比赛历史"))
    {
        return MenuScreen::Unknown;
    }
    // 比赛页磁贴行：顶部含「比赛」的标题行 + 磁贴词，且无「前往比赛」且非球场绿地。
    let hub_title = obs.words.iter().any(|w| {
        cy(w) < 0.25
            && word_contains(w, "比赛")
            && !word_contains(w, "前往")
            && !word_contains(w, "排名")
            && !word_contains(w, "记录")
            && !word_contains(w, "场次")
            && !word_contains(w, "历史")
    });
    let hub_tile = obs.contains_any(&["锦标赛", "自定义", "初出茅庐", "活动", "我的联赛", "友谊", "联赛"]);
    if !obs.probes.pitch_like
        && !crate::match_brain::has_weekly_evidence(obs)
        && !obs.contains_any(&["对阵AI类别", "对阵玩家类别", "自定义物品", "联赛介绍", "比赛历史"])
        && hub_title
        && hub_tile
        && !obs.contains_joined("前往比赛")
    {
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
        && !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && obs.popup_buttons.is_empty()
        && !crate::screen_predicates::is_other_module_btn_back_excluded(obs)
        && !(obs.contains_joined("我的球队") && !obs.contains_joined("前往比赛"))
        && obs
            .words
            .iter()
            .any(|w| w.text.chars().any(|c| c >= '\u{2E80}'))
    {
        return MenuScreen::LeaguePage;
    }
    MenuScreen::Unknown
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
    fn difficulty_title_cannot_override_payment_or_obscured_focus() {
        let mut o = obs(vec![w("选择赛事等级", 0.1, 0.08)], vec![]);
        assert_eq!(classify_menu(&o), MenuScreen::DifficultyPage);
        o.probes.unlabelled_popup_button = true;
        assert_ne!(classify_menu(&o), MenuScreen::DifficultyPage);
        let pay = obs(vec![w("选择赛事等级", 0.1, 0.08), w("付款确认", 0.4, 0.45)], vec![]);
        assert_eq!(classify_menu(&pay), MenuScreen::PaymentConfirm);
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

    #[test]
    fn stadium_pre_match_missing_stadium_word_is_not_league_page() {
        // Regression from diag-20261226-115025 frame #15157: Tiny OCR dropped
        // "球场" and split "下一步" into "下" + "步", while YOLO mis-tagged the
        // bottom-right blue advance button as class 1 (btn_back).
        let o = obs(
            vec![
                w("Sabaclell AB", 0.12, 0.36),
                w("-", 0.48, 0.36),
                w("Madrid Chamartin B", 0.65, 0.36),
                w("Coliseo de los Deportes", 0.38, 0.62),
                w("设置", 0.12, 0.88),
                w("下", 0.74, 0.88),
                w("步", 0.80, 0.88),
            ],
            vec![Detect { c: 1, s: 0.46, x: 0.775, y: 0.900, w: 0.193, h: 0.066 }],
        );
        assert_eq!(classify_menu(&o), MenuScreen::MatchStartPage);

        let mut with_blue = obs(
            vec![w("设置", 0.12, 0.88), w("下", 0.74, 0.88)],
            vec![Detect { c: 1, s: 0.46, x: 0.775, y: 0.900, w: 0.193, h: 0.066 }],
        );
        with_blue.probes.blue_advance_button = true;
        assert_eq!(classify_menu(&with_blue), MenuScreen::MatchStartPage);

        let league_home = obs(
            vec![w("前往比赛", 0.45, 0.88), w("设置", 0.12, 0.88), w("下", 0.74, 0.88), w("步", 0.80, 0.88)],
            vec![],
        );
        assert_eq!(classify_menu(&league_home), MenuScreen::LeaguePage);
    }
}
