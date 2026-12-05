//! OCR 文本归一化：C# `OcrText.Norm` + `OcrLexiconCorrector` 的 Rust 移植。
//!
//! 对照基线：`src/EfootballBot/Core/Vision/OcrRecognizer.cs:509–552`
//!（`NormalizeChar` 约 50 字繁→简映射 + 7 组词组替换）与
//! `src/EfootballBot/Core/Vision/OcrLexiconCorrector.cs`。
//!
//! # 口径
//!
//! - [`normalize_text`] = C# `OcrText.Norm`：FormKC（全角 ASCII 折半角）
//!   + 去空白/标点/符号 + 繁→简单字映射 + 7 组词组替换。归一后文本**只用于
//!     匹配**，不改原始词的显示/日志；
//! - [`correct_word`] = `OcrLexiconCorrector.Correct`：仅低置信度纯中文词
//!   （4~8 字）做同长度汉明距离 1 的唯一词表匹配，多候选歧义时不猜，
//!   `NeverRewrite` 黑名单词一律原样返回；
//! - [`correct_raw`] = `CorrectRaw`：先归一再纠错，无改动时返回原文。
//!
//! 注意：`Word.score` 在 v2-vision 里是原始 logit 均值、不是 0~1 置信度
//!（见盘点 C10），引擎在调用纠错时只对落在 [0, 1] 区间内的 score 按
//! 0.85 阈值处理，区间外的 score 一律视为高置信、不纠错。

/// 繁→简单字映射（C# `NormalizeChar`，逐字照搬）。
#[must_use]
pub fn normalize_char(ch: char) -> char {
    // 全角 ASCII（U+FF01–U+FF5E）折半角；全角空格在调用方按空白去掉。
    if ('\u{FF01}'..='\u{FF5E}').contains(&ch) {
        return char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch);
    }
    match ch {
        '賽' => '赛',
        '歷' => '历',
        '階' => '阶',
        '組' => '组',
        '別' => '别',
        '聯' => '联',
        '確' => '确',
        '認' => '认',
        '繼' => '继',
        '續' => '续',
        '勝' => '胜',
        '負' => '负',
        '積' => '积',
        '獎' => '奖',
        '勵' => '励',
        '開' => '开',
        '結' => '结',
        '進' => '进',
        '選' => '选',
        '設' => '设',
        '項' => '项',
        '頂' => '顶',
        '級' => '级',
        '員' => '员',
        '傳' => '传',
        '對' => '对',
        '戰' => '战',
        '點' => '点',
        '擊' => '击',
        '過' => '过',
        '畫' => '画',
        '試' => '试',
        '練' => '练',
        '訓' => '训',
        '動' => '动',
        '報' => '报',
        '領' => '领',
        '經' => '经',
        '驗' => '验',
        '關' => '关',
        '鍵' => '键',
        '閉' => '闭',
        '準' => '准',
        '備' => '备',
        // C# 原表之外的 5 字扩展（标准繁简对）：实机误读帧
        // 「關鍵比賽」「橫幅設置」「強力搶斷」缺了它们归一不到
        // 「关键比赛」「横幅设置」「强力抢断」，见 `normalize_text` 单测。
        '橫' => '横',
        '強' => '强',
        '搶' => '抢',
        '斷' => '断',
        '擇' => '择',
        '務' => '务',
        '應' => '应',
        '導' => '导',
        '聲' => '声',
        '體' => '体',
        '處' => '处',
        '顧' => '顾',
        '夢' => '梦',
        '賬' => '账',
        '護' => '护',
        _ => ch,
    }
}

/// 词组替换表（C# `PhraseReplacements`，逐组照搬）。
pub const PHRASE_REPLACEMENTS: [(&str, &str); 7] = [
    ("北赛", "比赛"),
    ("黄幅设置", "横幅设置"),
    ("结引", "结束"),
    ("设量", "设置"),
    ("强力种断", "强力抢断"),
    ("强力抢斯", "强力抢断"),
    ("环间", "期间"),
];

/// C# `OcrText.Norm`：去空白/标点/符号 + 繁→简 + 词组替换。
///
/// 拉丁字母不做大小写折叠（调用方按需 `to_lowercase`，与既有
/// `contains` 的拉丁分支同口径）。
#[must_use]
pub fn normalize_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_whitespace() || ch.is_ascii_punctuation() {
            continue;
        }
        // C# `char.IsPunctuation / IsSymbol`：中文标点与符号一律去掉；
        // 字母数字（含 CJK）保留。
        if !ch.is_alphanumeric() {
            continue;
        }
        out.push(normalize_char(ch));
    }
    let mut normalized = out;
    for (wrong, right) in PHRASE_REPLACEMENTS {
        if normalized.contains(wrong) {
            normalized = normalized.replace(wrong, right);
        }
    }
    normalized
}

/// 低置信度容错纠错的高置信度分界（C# `HighConfidenceCutoff`）。
pub const HIGH_CONFIDENCE_CUTOFF: f32 = 0.85;

/// 固定 UI 词表（C# `OcrLexiconCorrector.Lexicon`，逐字照搬）。
pub const LEXICON: &[&str] = &[
    "前往比赛",
    "下一场比赛",
    "赛事等级",
    "活动设置",
    "比赛计划",
    "自动控制",
    "弹性自动控制",
    "自动配置球员",
    "重视能力值",
    "球员卡限制",
    "无法进行比赛",
    "活动已完成",
    "挑战清单",
    "比赛历史",
    "横幅设置",
    "强力抢断",
    "对阵玩家",
    "巡回活动",
    "阵容挑战",
    "我的联赛",
    "关键比赛",
    "经验值",
    "主要奖励",
    "总活动积分",
    "胜场积分",
    "球员加分",
    "实时更新评价",
    "球员详细数据",
    "自定义锦标赛",
    "快速配对",
    "好友对战",
    "友谊赛",
    "下一步",
    "进入比赛",
    "选择地区",
    "选择球队",
    "活动列表",
    "比赛记录",
    "球队管理",
    "收件箱",
    "随机位置代币",
    "选择技巧代币",
    "随机加成代币",
];

/// 绝对禁止被纠错改写的真实反义/邻近 UI 词（C# `NeverRewrite`）。
pub const NEVER_REWRITE: &[&str] = &[
    "上一步",
    "活动未完成",
    "上一场比赛",
    "手动控制",
    "手动配置球员",
    "选择球员",
    "无法进入比赛",
    "取消比赛",
    "退出比赛",
];

fn is_cjk(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch)
}

/// C# `OcrLexiconCorrector.Correct`：对单个已归一化的低置信度中文词做
/// 同长度汉明距离 1 的唯一词表匹配；高置信度、短词（<4 字）、过长词
///（>8 字）、含非中文字符、精确命中、黑名单命中、多候选歧义时原样返回。
#[must_use]
pub fn correct_word(normalized_text: &str, confidence: f32) -> String {
    if confidence >= HIGH_CONFIDENCE_CUTOFF || normalized_text.is_empty() {
        return normalized_text.to_string();
    }
    let len = normalized_text.chars().count();
    if !(4..=8).contains(&len) {
        return normalized_text.to_string();
    }
    if LEXICON.contains(&normalized_text) || NEVER_REWRITE.contains(&normalized_text) {
        return normalized_text.to_string();
    }
    let chars: Vec<char> = normalized_text.chars().collect();
    if !chars.iter().all(|&c| is_cjk(c)) {
        return normalized_text.to_string();
    }
    let mut matched: Option<&str> = None;
    for cand in LEXICON {
        let cand_chars: Vec<char> = cand.chars().collect();
        if cand_chars.len() != len {
            continue;
        }
        let mut diff = 0usize;
        for i in 0..len {
            if chars[i] != cand_chars[i] {
                diff += 1;
                if diff > 1 {
                    break;
                }
            }
        }
        if diff == 1 {
            if matched.is_some() {
                return normalized_text.to_string(); // 歧义：不猜测
            }
            matched = Some(cand);
        }
    }
    matched.unwrap_or(normalized_text).to_string()
}

/// C# `OcrLexiconCorrector.CorrectRaw`：先归一再纠错，无改动时返回原文。
#[must_use]
pub fn correct_raw(raw_text: &str, confidence: f64) -> String {
    if confidence >= f64::from(HIGH_CONFIDENCE_CUTOFF) || raw_text.is_empty() {
        return raw_text.to_string();
    }
    let norm = normalize_text(raw_text);
    let fixed = correct_word(&norm, confidence as f32);
    if fixed == norm {
        raw_text.to_string()
    } else {
        fixed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_traditional_to_simplified() {
        assert_eq!(normalize_text("關鍵比賽"), "关键比赛");
        assert_eq!(normalize_text("前往比賽"), "前往比赛");
        assert_eq!(normalize_text("賽事等級"), "赛事等级");
        assert_eq!(normalize_text("橫幅設置"), "横幅设置");
        assert_eq!(normalize_text("強力搶斷"), "强力抢断");
        // 选择赛事等级页的繁体标题，C# 原表缺「擇」会漏匹配。
        assert_eq!(normalize_text("選擇賽事等級"), "选择赛事等级");
        assert_eq!(normalize_text("導出護照"), "导出护照");
        // 全角 + 空白 + 标点去掉。
        assert_eq!(normalize_text("比 賽！"), "比赛");
        assert_eq!(normalize_text("ＮＥＸＴ"), "NEXT");
    }

    #[test]
    fn normalize_phrase_replacements() {
        assert_eq!(normalize_text("北赛"), "比赛");
        assert_eq!(normalize_text("黄幅设置"), "横幅设置");
        assert_eq!(normalize_text("结引"), "结束");
        assert_eq!(normalize_text("设量"), "设置");
        assert_eq!(normalize_text("强力种断"), "强力抢断");
        assert_eq!(normalize_text("强力抢斯"), "强力抢断");
        assert_eq!(normalize_text("环间"), "期间");
    }

    #[test]
    fn lexicon_corrects_unique_hamming_one() {
        // “关键比寒”与“关键比赛”汉明距离 1 且唯一 → 纠成“关键比赛”。
        assert_eq!(correct_word("关键比寒", 0.5), "关键比赛");
        // 高置信度不纠。
        assert_eq!(correct_word("关键比寒", 0.9), "关键比寒");
        // 精确命中不改。
        assert_eq!(correct_word("关键比赛", 0.5), "关键比赛");
        // 黑名单不改。
        assert_eq!(correct_word("活动未完成", 0.5), "活动未完成");
        // 短词不纠。
        assert_eq!(correct_word("下一步", 0.5), "下一步");
        // 含 ASCII 不纠。
        assert_eq!(correct_word("关键比赛X", 0.5), "关键比赛X");
    }

    #[test]
    fn lexicon_ambiguous_does_not_guess() {
        // 含 ASCII 不纠（C# `Correct` 要求全字在 0x4E00–0x9FFF 内）：
        // “我的联X”“选择X队”都原样返回。
        assert_eq!(correct_word("选择X队", 0.5), "选择X队");
        assert_eq!(correct_word("我的联X", 0.5), "我的联X");
        // 真歧义：纯中文“选择球区”与“选择球队”“选择地区”都只差 1 字 → 不猜。
        assert_eq!(correct_word("选择球区", 0.5), "选择球区");
    }

    #[test]
    fn correct_raw_round_trips() {
        assert_eq!(correct_raw("關鍵比寒", 0.5), "关键比赛");
        assert_eq!(correct_raw("关键比赛", 0.5), "关键比赛");
        assert_eq!(correct_raw("关键比寒", 0.95), "关键比寒");
    }
}
