//! MatchBrain 纯判定辅助与布局/记分牌/视觉签名谓词（从 match_brain.rs 拆出，v2.9.0）。

use super::*;

// ---------------- 内部辅助 ----------------

/// 词块中心 x（`Word.x/y` 是左上角，与 C# `OcrWord.CenterX` 对应关系：中心 = 左上 + 宽/2）。
pub(super) fn word_cx(w: &Word) -> f32 {
    w.x + w.w / 2.0
}

/// 词块中心 y。
pub(super) fn word_cy(w: &Word) -> f32 {
    w.y + w.h / 2.0
}

/// 检测框中心 x（`Detect.x/y` 也是左上角）。
pub(super) fn det_cx(d: &crate::Detect) -> f32 {
    d.x + d.w / 2.0
}

/// 检测框中心 y。
pub(super) fn det_cy(d: &crate::Detect) -> f32 {
    d.y + d.h / 2.0
}

/// 去掉全部空白字符（近似 C# `string.Replace(" ", "")`，还多去制表符等）。
pub(super) fn strip_spaces(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 一条排版行：行内词按 X 排序后的拼接文本 + 整行包围盒中心 y。
pub(crate) struct TextLine {
    pub(crate) text: String,
    pub(crate) center_y: f32,
}

/// 按排版行聚类，复用 `perception::grouped_lines`（C# `OcrResult::GetGroupedLines`
/// 同款），使 `text_lines` 与 `joined_text`/`compact_joined` 的行切分完全一致。
pub(crate) fn text_lines(obs: &Observation) -> Vec<TextLine> {
    // 与 perception::grouped_lines / C# `OcrResult::GetGroupedLines` 共用同一份聚类，
    // 避免三处（joined_text / compact_joined / text_lines）各写一份日后漂移。
    crate::perception::grouped_lines(&obs.words)
        .into_iter()
        .map(|ws| {
            let y0 = ws.iter().map(|w| w.y).fold(f32::INFINITY, f32::min);
            let y1 = ws
                .iter()
                .map(|w| w.y + w.h)
                .fold(f32::NEG_INFINITY, f32::max);
            TextLine {
                // C# `OcrResult::NormText` 对每个词都做 OcrText.Norm：繁→简、
                // 去标点、常见错词替换。原来这里拼的是原始词，繁体画面
                // 「關鍵比賽」永远匹配不上规则里的「关键比赛」。
                text: ws
                    .iter()
                    .map(|w| crate::ocr_norm::normalize_text(&w.text))
                    .collect::<Vec<_>>()
                    .join(""),
                center_y: (y0 + y1) / 2.0,
            }
        })
        .collect()
}

/// Read-only cache scoped to a single decision. Reuse the exact per-word
/// normalization used by the old matcher, not Observation's distinct
/// whole-string normalization. Never share it across frames or rereads.
pub(super) struct DecisionText<'a> {
    obs: &'a Observation,
    joined: OnceCell<String>,
    lower: OnceCell<String>,
}

impl<'a> DecisionText<'a> {
    pub(super) fn new(obs: &'a Observation) -> Self {
        Self { obs, joined: OnceCell::new(), lower: OnceCell::new() }
    }

    pub(super) fn contains(&self, needle: &str) -> bool {
        let joined = self.joined.get_or_init(|| compact_joined(self.obs));
        contains_compact(joined, needle, Some(&self.lower))
    }
}

/// 阅读顺序拼接（先 y 后 x），每个词走与 C# `OcrText::Norm` 同款归一化
///（FormKC + 去空白/标点/符号）：`ContainsJoined` 的匹配底本。
pub(super) fn compact_joined(obs: &Observation) -> String {
    // 与 C# `BuildJoinedText` 同口径：先按行聚类、行内按 x 拼，再对每个词
    // 做 NormText 归一。纯 y 全局排序会在同行字 Y 微抖时被邻行字插队。
    let mut out = String::new();
    for line in crate::perception::grouped_lines(&obs.words) {
        for w in line {
            // 只做字母数字过滤会让繁体字与「北赛/设量」这类高频 OCR 误识直接漏匹配。
            out.push_str(&crate::ocr_norm::normalize_text(&w.text));
        }
    }
    out
}

/// 全文拼接里找子串（C# `OcrResult::ContainsJoined`，拉丁词大小写不敏感）。
pub(super) fn contains(obs: &Observation, needle: &str) -> bool {
    contains_compact(&compact_joined(obs), needle, None)
}

pub(super) fn contains_compact(hay: &str, needle: &str, lower_cache: Option<&OnceCell<String>>) -> bool {
    if needle.chars().any(|c| c.is_ascii_alphabetic()) {
        let n: String = needle
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        match lower_cache {
            Some(cache) => cache.get_or_init(|| hay.to_lowercase()).contains(&n),
            None => hay.to_lowercase().contains(&n),
        }
    } else {
        let n: String = needle.chars().filter(|c| c.is_alphanumeric()).collect();
        hay.contains(&n)
    }
}

/// 某 YOLO 类别的检出数（置信度阈值可配；G38 引擎注入 `classify_score`）。
pub(super) fn count_class_scored(obs: &Observation, class: i32, min_score: f32) -> usize {
    obs.detects
        .iter()
        .filter(|d| d.c == class && d.s >= min_score)
        .count()
}

/// 落在右上角横幅区（中心 x>0.85 / y<0.15）的 btn_confirm 检测数。
///
/// 「跳过比赛✅」横幅右端的绿勾会被 YOLO 当成确认按钮，真正的确认按钮永远在
/// 画面中部/底部——按位置剔除，避免它把整帧从 InMatch 抢成 HasConfirm。
pub(crate) fn banner_corner_confirms(obs: &Observation, min_score: f32) -> usize {
    obs.detects
        .iter()
        .filter(|d| {
            d.c == CLASS_BTN_CONFIRM && d.s >= min_score && det_cx(d) > 0.85 && det_cy(d) < 0.15
        })
        .count()
}

/// 弹窗按钮候选数（C# `PopupBrain::FindButtons` 的 YOLO 侧近似：btn_confirm
/// 检出数，减去“跳过比赛”横幅角落的绿勾误检；PopupBrain 落地后由它接管）。
pub(super) fn popup_button_count(obs: &Observation, min_score: f32) -> usize {
    let mut n = count_class_scored(obs, CLASS_BTN_CONFIRM, min_score);
    if contains(obs, "跳过比赛") {
        n = n.saturating_sub(banner_corner_confirms(obs, min_score));
    }
    n
}

/// 是否含取消类按钮词（取消 / 关闭 / 稍后 / 离开 / 退出；不含底栏「返回」以对齐 C#）。
pub(crate) fn has_cancel_words(obs: &Observation) -> bool {
    contains(obs, "取消")
        || contains(obs, "关闭")
        || contains(obs, "稍后")
        || contains(obs, "离开")
        || contains(obs, "退出")
}

/// 记分牌时钟词（独立短词，如 0:57 / 45:00 / 38：28）。
/// 冒号放宽到 `: ： ;` 三种并允许空白（C# `ClockStandalone`）。
pub(crate) fn is_clock_standalone(text: &str) -> bool {
    let chars: Vec<char> = text.trim().chars().collect();
    let mut i = 0usize;
    let mut digits = 0usize;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if digits == 0 || digits > 3 {
        return false;
    }
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    if i >= chars.len() || !matches!(chars[i], ':' | '：' | ';') {
        return false;
    }
    i += 1;
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    if i + 2 != chars.len() {
        return false;
    }
    chars[i].is_ascii_digit() && chars[i] <= '5' && chars[i + 1].is_ascii_digit()
}

/// 比分框内嵌时钟（OCR 常把时钟与队名合并成一个词，如 "GS 14:47 e"）。
/// （C# `ClockEmbedded`。）
pub(super) fn contains_clock_embedded(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut start = 0usize;
    while start < n {
        if !chars[start].is_ascii_digit() {
            start += 1;
            continue;
        }
        let mut j = start;
        let mut digits = 0usize;
        while j < n && chars[j].is_ascii_digit() && digits < 3 {
            j += 1;
            digits += 1;
        }
        let mut k = j;
        while k < n && chars[k].is_whitespace() {
            k += 1;
        }
        if k < n && matches!(chars[k], ':' | '：' | ';') {
            let mut m = k + 1;
            while m < n && chars[m].is_whitespace() {
                m += 1;
            }
            if m + 1 < n
                && chars[m].is_ascii_digit()
                && chars[m] <= '5'
                && chars[m + 1].is_ascii_digit()
            {
                return true;
            }
        }
        start += 1;
    }
    false
}

/// 左上比分框内的队名缩写（2~4 位 ASCII 全大写字母，如 FRA / ALB / GS）。
pub(super) fn has_team_abbrev(obs: &Observation) -> bool {
    obs.words.iter().any(|w| {
        if word_cx(w) >= 0.45 || word_cy(w) >= 0.25 {
            return false;
        }
        let t = w.text.trim();
        let len = t.chars().count();
        (2..=4).contains(&len) && t.chars().all(|c| c.is_ascii_uppercase())
    })
}

/// 左上比分框的「数字排」：同一行两枚 1~2 位纯数字，且该区有队名缩写。
pub(super) fn has_split_hud_row(obs: &Observation) -> bool {
    if !has_team_abbrev(obs) {
        return false;
    }
    let nums: Vec<(f32, f32)> = obs
        .words
        .iter()
        .filter(|w| word_cx(w) < 0.45 && word_cy(w) < 0.25)
        .map(|w| (word_cx(w), word_cy(w), w.text.trim()))
        .filter(|(_, _, t)| {
            let len = t.chars().count();
            (1..=2).contains(&len) && t.chars().all(|c| c.is_ascii_digit())
        })
        .map(|(x, y, _)| (x, y))
        .collect();
    for i in 0..nums.len() {
        for j in (i + 1)..nums.len() {
            if (nums[i].1 - nums[j].1).abs() < 0.02 && (nums[i].0 - nums[j].0).abs() < 0.20 {
                return true;
            }
        }
    }
    false
}

/// 比分框区（左上，x<0.45 / y<0.25）有时钟词 = 比赛进行中（主判据）。
pub(super) fn has_scoreboard_inner(obs: &Observation, allow_glued_clock: bool) -> bool {
    obs.words.iter().any(|w| {
        if word_cx(w) >= 0.45 || word_cy(w) >= 0.25 {
            return false;
        }
        let t = w.text.trim();
        if is_clock_standalone(t) {
            return true;
        }
        if t.chars().count() <= 20 && contains_clock_embedded(t) {
            return true;
        }
        if !allow_glued_clock || t.chars().count() != 4 || !t.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
        // 「3828」= 38:28 丢了冒号。要求秒位 ≤59，且同一帧左上确实有队名缩写。
        let secs: u32 = t[2..].parse().unwrap_or(99);
        secs <= 59 && has_team_abbrev(obs)
    })
}

/// 难度选择页特征（标题行或 ≥2 难度名列表）。
pub(crate) fn is_difficulty_choice(obs: &Observation) -> bool {
    text_lines(obs)
        .iter()
        .any(|l| strip_spaces(&l.text).contains("选择赛事等级"))
        || has_difficulty_list(obs)
}

/// 游戏启动设定窗（画面模式 / 分辨率）。
pub(crate) fn is_game_settings_dialog(obs: &Observation) -> bool {
    contains(obs, "画面模式") || contains(obs, "分辨率")
}

/// OCR 里是否出现「纵向排列的 ≥2 个难度名」（难度列表页特征）。
pub(super) fn has_difficulty_list(obs: &Observation) -> bool {
    let mut rows: Vec<i32> = Vec::new();
    for d in DIFFICULTIES {
        if let Some(w) = obs.words.iter().find(|w| strip_spaces(&w.text).contains(d)) {
            rows.push((word_cy(w) * 10.0).round() as i32);
        }
    }
    rows.sort_unstable();
    rows.dedup();
    rows.len() >= 2
}

pub(crate) fn has_boot_splash_prompt(obs: &Observation) -> bool {
    contains(obs, "法律及隐私政策")
        || (contains(obs, "确认按钮")
            && (contains(obs, "footbal") || contains(obs, "konami") || contains(obs, "版本")))
}

/// 标题页上弹出的实时更新进度条弹窗；此时背景仍透出登录提示，不能抢按方向/确认键。
/// 注意：不会匹配球员详情里的「实时更新评价」。
pub(crate) fn is_live_update_in_progress(obs: &Observation) -> bool {
    contains(obs, "实时更新正在进行")
        || contains(obs, "应用实时更新")
        || contains(obs, "liveupdateinprogress")
}

/// 登录奖励盖住主菜单时，背后的顶栏仍可见。
pub(crate) fn is_login_reward_overlay(obs: &Observation) -> bool {
    contains(obs, "登录奖励")
        && (contains(obs, "金币") || obs.words.iter().any(|word| {
            let text = word.text.trim();
            text.ends_with("GP") && text.chars().any(|c| c.is_ascii_digit())
        }))
}

/// 主菜单顶部导航条的 OCR 证据（四项固定 UI 词同在 y≈0.08 一行）。
pub(crate) fn has_main_menu_nav_bar(obs: &Observation) -> bool {
    text_lines(obs)
        .iter()
        .any(|l| l.center_y < 0.20 && l.text.contains("游戏主菜单"))
        && contains(obs, "商店")
        && contains(obs, "学院")
}

/// The same three sections appear on the My League dashboard, not the card hub.
pub(crate) fn has_my_league_home_layout(obs: &Observation) -> bool {
    !obs.probes.pitch_like
        && !obs.contains_joined("赛季结束")
        && obs.contains_joined("赛程表")
        && obs.contains_any(&["赛季纪录", "赛季记录"])
        && obs.contains_any(&["比赛记录", "最近5场比赛", "兑换积分"])
}

/// 赛季结束的联赛主页。按钮可被拆成「下」和「个赛季」；
/// 只在左上推进卡片内合并，不把赛程表里的提示当作可操作按钮。
pub(crate) fn is_league_season_end(obs: &Observation) -> bool {
    if obs.probes.pitch_like
        || !obs.contains_joined("赛季结束")
        || !obs.contains_joined("赛程表")
        || !obs.contains_any(&["赛季纪录", "赛季记录", "兑换积分"])
    {
        return false;
    }
    crate::probes::league_season_end_button(&obs.words).is_some()
}

/// 比赛选择页判定（新旧 UI 双形态）。
pub(super) fn is_match_hub(obs: &Observation) -> bool {
    if has_weekly_evidence(obs)
        || obs.contains_any(&["对阵AI类别", "对阵玩家类别", "自定义物品", "联赛介绍", "比赛历史"])
    {
        return false;
    }
    let has_tile_words = contains(obs, "锦标赛")
        || contains(obs, "自定义")
        || contains(obs, "活动")
        || contains(obs, "我的联赛")
        || contains(obs, "友谊")
        || contains(obs, "联赛");
    if !has_tile_words {
        return false;
    }
    if contains(obs, "锦标赛") && contains(obs, "争取升级至更高组别") {
        return true;
    }
    text_lines(obs).iter().any(|l| {
        l.center_y < 0.25
            && strip_spaces(&l.text).contains("比赛")
            && !l.text.contains("前往")
            && !l.text.contains("排名")
            && !l.text.contains("记录")
            && !l.text.contains("场次")
            && !l.text.contains("历史")
    })
}

/// 主菜单顶栏特征：含「游戏主菜单」及商店/学院/额外选项等顶栏页签，且不含周活动页签。
/// 用于防止主菜单右侧轮播横幅（含「结束倒数 / Championship / 排名活动（主题）」）
/// 被误判成周活动页导致无线按 B 卡死在主菜单。
pub(crate) fn has_main_menu_top_bar(obs: &Observation) -> bool {
    contains(obs, "游戏主菜单")
        && ["商店", "学院", "额外选项", "合同", "俱乐部", "我的球队"]
            .iter()
            .any(|k| contains(obs, k))
        && !contains(obs, "对阵AI")
        && !contains(obs, "对阵玩家")
}

/// 周活动板块页的 OCR 证据（与联赛门控同一份词表）。
///
/// 场景层的「别家残留页」判定也复用这一份（`pub(crate)`），否则两处词表
/// 各写一份，迟早不一致——本次卡死就是场景层多加了「对阵AI 必须同时有活动卡词」
/// 这个额外条件造成的。
pub(crate) fn has_weekly_evidence(obs: &Observation) -> bool {
    if has_main_menu_top_bar(obs) {
        return false;
    }
    (contains(obs, "对阵AI") && !contains(obs, "对阵AI类别"))
        || (contains(obs, "对阵玩家") && !contains(obs, "对阵玩家类别"))
        || contains(obs, "赛事等级")
        || contains(obs, "Team Effort")
        || contains(obs, "巡回活动")
        || contains(obs, "结束倒数")
}

/// 其它模块页的 OCR 证据（联赛门控用）。
pub(super) fn has_other_module_evidence(obs: &Observation) -> bool {
    has_weekly_evidence(obs)
        || contains(obs, "特殊球员名单")
        || contains(obs, "组合包")
        || contains(obs, "锦标赛")
        || contains(obs, "Championship")
        || contains(obs, "淘汰赛")
        || contains(obs, "小组赛")
}

/// 在 OCR 排版行里找包含任一关键词的行，返回命中词（C# `FindLine`）。
pub(super) fn find_line(obs: &Observation, keywords: &[&'static str]) -> Option<&'static str> {
    for line in text_lines(obs) {
        let compact = strip_spaces(&line.text);
        for kw in keywords {
            if compact.contains(kw) {
                return Some(kw);
            }
        }
    }
    None
}

/// 拉丁词整词匹配（避免 Opoku 含 ok 之类的子串误判），中文走子串包含。
pub(super) fn push_word_hit(line_text: &str, word: &str) -> bool {
    if word.chars().all(|c| c.is_ascii_alphabetic()) {
        let lower = line_text.to_lowercase();
        lower.split_whitespace().any(|t| t == word.to_lowercase()) || lower == word.to_lowercase()
    } else {
        line_text.contains(word)
    }
}

/// 「跳过比赛」横幅 vs 挑战目标提示 toast 的排除词。
pub(super) fn is_challenge_goal_toast(obs: &Observation) -> bool {
    contains(obs, "累计进球") || contains(obs, "至少打进")
}

/// 水印词剥离：去掉水印词、版本号里的数字与标点，只留字母/汉字。
pub(super) fn strip_watermark(text: &str) -> String {
    let mut t = text.to_lowercase();
    for frag in WATERMARK_FRAGMENTS {
        t = t.replace(frag, "");
    }
    t.chars().filter(|c| c.is_alphabetic()).collect()
}

/// 词块规范化后是否等于 "OK"（O/0 归一，白底白字小字常读成 0K）。
pub(super) fn norm_is_ok(text: &str) -> bool {
    let n: String = text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .replace('0', "O")
        .to_lowercase();
    n == "ok"
}

// ---------------- 对外复用的公开判据（C# 侧同为 public static） ----------------

/// 比赛进行中（左上比分框时钟可见，严格口径，不放宽粘连时钟）。
#[must_use]
pub fn has_scoreboard(obs: &Observation) -> bool {
    has_scoreboard_inner(obs, false)
}

/// 比赛内「这帧真在踢」的证据：比分框（含全角冒号、冒号被吞、拆行数字）。
/// 只给 InMatch 分支用——那里画面已由草地/角区探针确认为球场。
#[must_use]
pub fn has_live_match_hud(obs: &Observation) -> bool {
    has_scoreboard_inner(obs, true) || has_split_hud_row(obs)
}

/// 赛后结算页证据（C# `MatchBrain.IsSettlementEvidence`：全场比分 / 球员评分 /
/// 本场最佳 / 比赛数据）。只用于结算链上禁用 B 逃生与过场快跳。
#[must_use]
pub fn is_settlement_evidence(obs: &Observation) -> bool {
    contains(obs, "全场")
        || contains(obs, "球员评分")
        || crate::screen_predicates::focused_ratings_next(obs)
        || contains(obs, "本场最佳")
        || contains(obs, "比赛数据")
}

/// 一帧 OCR 的内容签名：排序后的归一化词 + 量化中心坐标（P1-2）。
///
/// 对照 C# `WeeklyEventScenario.VisualSignature`（词 + 归一化坐标）：Rust 版多排
/// 一次序，OCR 词序抖动不改变签名。0 词帧签名为空串——与 C# 一致（`""`），
/// 空帧之间不算内容变化。场景层复用同一份签名判断「这一屏到底变没变」
///（结算多页链 / 卡片翻页：界面名不变但内容变了，streak 必须重置）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VisualSignature(String);

/// 计算一帧 OCR 的内容签名（见 [`VisualSignature`]）。
///
/// 每个词取归一化文本（`ocr_norm::normalize_text`，C# `NormText` 同款）与
/// 中心坐标 ×1000 四舍五入后的整数，按（文本，x，y）排序后拼成
/// `文本@x,y;…`。
#[must_use]
pub fn visual_signature(obs: &Observation) -> VisualSignature {
    let mut parts: Vec<(String, i32, i32)> = obs
        .words
        .iter()
        .map(|w| {
            (
                crate::ocr_norm::normalize_text(&w.text),
                (word_cx(w) * 1000.0).round() as i32,
                (word_cy(w) * 1000.0).round() as i32,
            )
        })
        .collect();
    parts.sort();
    let mut s = String::new();
    for (text, cx, cy) in parts {
        s.push_str(&text);
        s.push('@');
        s.push_str(&cx.to_string());
        s.push(',');
        s.push_str(&cy.to_string());
        s.push(';');
    }
    VisualSignature(s)
}

/// 比赛中覆盖层/小弹窗上的推进键（下一步/继续/确认/OK）。
/// OK 走整词 O/0 归一——球员名 Koke / Opoku 不会误命中。
#[must_use]
pub fn is_in_match_advance(obs: &Observation) -> bool {
    if IN_MATCH_PUSH_WORDS.iter().any(|w| contains(obs, w)) {
        return true;
    }
    obs.words.iter().any(|w| norm_is_ok(&w.text))
}

/// Recognize the exact modal title even during a missing button label.
pub(crate) fn is_key_match_dialog(obs: &Observation) -> bool {
    let mentions_key = obs.contains_joined("关键比赛");
    ((mentions_key || obs.contains_joined("重要比赛")) && has_ok_button(obs))
        || (mentions_key && (has_centered_key_match_title(obs, "即将进行的是关键比赛")
            || has_key_match_announcement_title(obs)))
}

pub(crate) fn has_key_match_announcement_title(obs: &Observation) -> bool {
    has_centered_key_match_title(obs, "下一场是关键比赛")
}

pub(super) fn has_centered_key_match_title(obs: &Observation, title: &str) -> bool {
    obs.words.iter().chain(&obs.merged_words()).any(|word| {
        let cx = word.x + word.w / 2.0;
        let cy = word.y + word.h / 2.0;
        (0.33..=0.67).contains(&cx) && (0.25..=0.66).contains(&cy)
            && crate::ocr_norm::normalize_text(&word.text) == title
    })
}

/// OK 按钮词证据：拼接文含 OK，或某词做 O/0 归一后恰为 OK。
#[must_use]
pub fn has_ok_button(obs: &Observation) -> bool {
    contains(obs, "OK") || obs.words.iter().any(|w| norm_is_ok(&w.text))
}

/// 比赛中的过场动画提示（进球回放 / 庆祝 / 入场）：出现「跳过」就算。
/// 排除「跳过比赛」（旧客户端右上角横幅）与暂停菜单的「比赛回放」。
#[must_use]
pub fn is_skip_overlay(obs: &Observation) -> bool {
    if contains(obs, "跳过比赛") || contains(obs, "比赛回放") {
        return false;
    }
    if contains(obs, "跳过")
        || contains(obs, "重播")
        || contains(obs, "回放")
        || contains(obs, "快进")
        || contains(obs, "按任意键")
    {
        return true;
    }
    obs.words
        .iter()
        .any(|w| word_cy(w) > 0.45 && norm_is_skip(&w.text))
}

/// 回放 / 过场 / 过渡画面的「标题词」证据（668de24 新增）。
///
/// 覆盖 今天的进球 / 比赛回放 / 进球回放 / 精彩回放 / 集锦 / 全场最佳；
/// 暂停菜单与旧客户端横幅（同屏印着「跳过比赛 / 重新开始 / 放弃」）一律不成立。
#[must_use]
pub fn is_replay_cutscene(obs: &Observation) -> bool {
    if contains(obs, "跳过比赛") || contains(obs, "重新开始") || contains(obs, "放弃") {
        return false;
    }
    contains(obs, "今天的进球")
        || contains(obs, "比赛回放")
        || contains(obs, "进球回放")
        || contains(obs, "精彩回放")
        || contains(obs, "集锦")
        || contains(obs, "全场最佳")
}

/// Opponent preview is a shared pre-match page, not a league squad editor.
/// Require independent layout anchors; OCR may miss one or split the labels.
pub(crate) fn opponent_preview_layout(obs: &Observation) -> bool {
    if !obs.probes.has_pixels || obs.mostly_black
        || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || obs.contains_any(&["付款", "购买", "兑换", "消耗", "覆盖", "取消", "关闭", "退出比赛", "放弃"])
        || has_ok_button(obs)
        || obs.popup_buttons.iter().any(|b| !matches!(b.label.as_str(), "下一步" | "继续"))
    {
        return false;
    }
    let title = obs.words.iter().any(|w| word_cx(w) < 0.30 && word_cy(w) < 0.29
        && matches!(crate::ocr_norm::normalize_text(&w.text).as_str(), "对手" | "opponent" | "Opponent"));
    let left_labels: String = obs.words.iter().filter(|w| word_cx(w) < 0.36
        && (0.15..=0.56).contains(&word_cy(w)))
        .map(|w| crate::ocr_norm::normalize_text(&w.text)).collect();
    let strength = left_labels.contains("整体实力") || left_labels.contains("整体实")
        || left_labels.to_ascii_lowercase().contains("teamstrength");
    let featured = left_labels.contains("值得关注") || left_labels.contains("关注的球员")
        || left_labels.contains("关注球员") || left_labels.to_ascii_lowercase().contains("playertowatch");
    let cards = obs.detects.iter().filter(|d| d.c == CLASS_PLAYER_CARD && d.s >= 0.40
        && det_cx(d) > 0.38 && (0.09..=0.86).contains(&det_cy(d))).count() >= 3;
    (title && (strength || featured || cards)) || (featured && (strength || cards))
}

/// Confirm only the current bright advance control. A missed footer label is
/// tolerated on the verified layout; a conflicting visible control is not.
pub(crate) fn opponent_preview_ready(obs: &Observation) -> bool {
    opponent_preview_layout(obs) && !obs.evidence_stale
        && !obs.probes.loading_veto(true) && obs.probes.blue_advance_button
        && !obs.words.iter().any(|w| word_cx(w) > 0.68 && word_cy(w) > 0.82
            && matches!(crate::ocr_norm::normalize_text(&w.text).as_str(), "返回" | "取消" | "关闭" | "确认" | "确定" | "OK" | "ok"))
}

/// Shared C-style pre-match classification. The scenario and match brain must
/// agree on the same text, independent of which one owns the next input.
pub(super) fn match_start_from_text(
    obs: &Observation,
    contains_text: impl Fn(&str) -> bool,
    bottom_line: impl Fn(&str) -> bool,
) -> bool {
    if ["付款确认", "选择赛事等级", "取消", "关闭"].into_iter().any(&contains_text)
        || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button
        || has_ok_button(obs)
        || obs
            .popup_buttons
            .iter()
            .any(|b| !matches!(b.label.as_str(), "下一步" | "继续"))
    {
        return false;
    }
    if opponent_preview_ready(obs) {
        return true;
    }
    let stadium = (contains_text("球场") && !contains_text("自定义球场"))
        || contains_text("Stadium")
        || contains_text("体育场");
    let bottom_word = |label: &str| obs.words.iter().any(|w| {
        word_cy(w) > 0.80 && crate::ocr_norm::normalize_text(&w.text).contains(label)
    }) || bottom_line(label)
        || crate::perception::find_local_label(&obs.words, label, |w| {
            word_cy(w) > 0.80 && w.x + w.w * 0.5 > 0.68
        }).is_some();
    if stadium && (bottom_word("下一步") || find_bottom_push_word(obs, 0.80).is_some()
        || (contains_text("设置") && obs.words.iter().any(|w| word_cy(w) > 0.78)))
    {
        return true;
    }
    // Kit selection screen right before the pre-kickoff cutscene.
    let kit_select = contains_text("主场球衣") && contains_text("客场球衣");
    if kit_select
        && (bottom_word("下一步")
            || find_bottom_push_word(obs, 0.80).is_some()
            || obs.probes.blue_advance_button)
    {
        return true;
    }
    // Tiny OCR may drop "球场" and split bottom-right "下一步" into "下" + "步"
    // on certain stadium backgrounds (e.g. diag-20261226-115025 frame #15157).
    let non_stadium_menu = [
        "前往比赛", "下个赛季", "整体实力", "赛程表", "活动设置",
        "比赛历史", "兑换积分", "我的联赛积分", "特殊球员名单", "组合包",
        "合同", "我的球队",
    ].into_iter().any(&contains_text);
    let bottom_settings = obs.words.iter().any(|w| {
        word_cy(w) > 0.78 && w.x < 0.45 && crate::ocr_norm::normalize_text(&w.text).contains("设置")
    });
    // Keep a clipped "下-" with a blue footer, but never use color alone
    // or an unrelated push word as evidence of the stadium page.
    let right = |w: &crate::Word| word_cy(w) > 0.78 && w.x + w.w * 0.5 > 0.60;
    if bottom_settings && !non_stadium_menu && !obs.probes.dialog_panel_on_black
        && obs.popup_buttons.is_empty()
        && !["奖励已发送", "活动奖励", "使用物品", "覆盖", "购买", "消耗", "收件箱"]
            .into_iter().any(&contains_text)
        && obs.words.iter().any(|w| {
            if !right(w) { return false; }
            let label = crate::ocr_norm::normalize_text(&w.text);
            label.contains("下一步") || (label.starts_with('下') && label.chars().count() <= 2
                && (obs.probes.blue_advance_button || obs.words.iter().any(|b| {
                    right(b) && (word_cy(w) - word_cy(b)).abs() < 0.05
                        && (0.0..=0.20).contains(&(b.x - w.x))
                        && crate::ocr_norm::normalize_text(&b.text).ends_with('步')
                })))
        })
    {
        return true;
    }
    !["整体实力", "赛程表", "活动设置"].into_iter().any(&contains_text)
        && ((["替补球员", "首发球员", "首发阵容"].into_iter().any(&contains_text)
            && contains_text("前往比赛"))
            || (contains_text("比赛计划") && bottom_word("前往比赛")))
}

pub(crate) fn has_match_start_text(obs: &Observation) -> bool {
    let lines = OnceCell::new();
    match_start_from_text(obs, |label| obs.contains_joined(label), |label| {
        lines.get_or_init(|| text_lines(obs)).iter()
            .any(|line| line.center_y > 0.80 && line.text.contains(label))
    })
}

/// 底栏（y ≥ `y_min`）里命中的第一枚推进键，没有则 `None`（C# `FindBottomPushWord`）。
#[must_use]
pub fn find_bottom_push_word(obs: &Observation, y_min: f32) -> Option<&'static str> {
    for line in text_lines(obs) {
        if line.center_y < y_min {
            continue;
        }
        for word in PUSH_WORDS {
            if push_word_hit(&line.text, word) {
                return Some(word);
            }
        }
    }
    None
}

/// 判断这一屏是不是“只有水印”（C# `InputLivenessProbe::IsWatermarkPage`）。
///
/// 只剩游戏名与版本号，别的一个字都没有。0 词返回 false（完全空页另有处理）；
/// 两个以上字母/汉字 = 真内容；单个汉字也算真内容；单个拉丁字母算水印噪声。
#[must_use]
pub fn is_watermark_page(obs: &Observation) -> bool {
    if obs.word_count() == 0 {
        return false;
    }
    let mut texts: Vec<String> = obs.words.iter().map(|w| w.text.clone()).collect();
    for line in text_lines(obs) {
        texts.push(line.text);
    }
    for text in texts {
        let rest = strip_watermark(&text);
        let len = rest.chars().count();
        if len >= 2 {
            return false;
        }
        if len == 1 {
            let ch = rest.chars().next().unwrap_or('\0');
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                return false;
            }
        }
    }
    true
}

/// 词块规范化后是否等于 "SKIP"（拉丁词整词匹配）。
pub(super) fn norm_is_skip(text: &str) -> bool {
    let n: String = text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    n == "skip"
}


/// Recognize the store page even when no current item is identifiable.
pub(crate) fn has_league_item_list_layout(obs: &Observation) -> bool {
    if !obs.probes.has_pixels || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button
        || obs.contains_any(&["取消", "积分不足", "付款确认", "使用物品", "要覆盖", "选择要使用的物品"])
    {
        return false;
    }
    let label = |text, x: std::ops::Range<f32>, y: std::ops::Range<f32>| {
        crate::perception::find_local_label(&obs.words, text, |w| {
            x.contains(&(w.x + w.w * 0.5)) && y.contains(&(w.y + w.h * 0.5))
        }).is_some()
    };
    if !label("我的联赛物品", 0.12..0.42, 0.05..0.24)
        || !label("商品详情", 0.53..0.77, 0.85..0.98)
        || !label("返回", 0.05..0.22, 0.85..0.98)
    {
        return false;
    }
    let mut row_y = None;
    for w in &obs.words {
        let (x, y) = (w.x + w.w * 0.5, w.y + w.h * 0.5);
        if !(0.19..0.48).contains(&x) || !(0.17..0.84).contains(&y) {
            continue;
        }
        let s = crate::ocr_norm::normalize_text(&w.text);
        if !["有效场数", "状态", "经验值", "教练强化", "教练加成"].iter().any(|prefix| s.starts_with(prefix)) {
            continue;
        }
        if row_y.is_some_and(|first: f32| (y - first).abs() > 0.08) {
            return true;
        }
        if row_y.is_none() { row_y = Some(y); }
    }
    false
}

pub(crate) fn has_item_list_focus(obs: &Observation) -> bool {
    obs.probes.has_pixels && obs.probes.league_item_focus.is_some()
        && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
        && !obs.contains_any(&["取消", "积分不足", "付款确认", "使用物品", "要覆盖"])
}
