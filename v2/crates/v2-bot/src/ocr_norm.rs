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
        // Difficulty and league labels. Only exact script variants are
        // interchangeable. Never infer a short difficulty by edit distance.
        '業' => '业',
        '餘' => '余',
        '標' => '标',
        '職' => '职',
        '紀' => '纪',
        '錄' => '录',
        '記' => '记',
        '無' => '无',
        '兌' => '兑',
        '換' => '换',
        '隊' => '队',
        '陣' => '阵',
        '類' => '类',
        '難' => '难',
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
    if let Ok(guard) = overrides_store().read() {
        for (wrong, right) in &guard.phrase_aliases {
            if !wrong.is_empty() && normalized.contains(wrong.as_str()) {
                normalized = normalized.replace(wrong.as_str(), right.as_str());
            }
        }
    }
    normalized
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct RawLexiconOverrides {
    version: u32,
    updated_at: Option<String>,
    extra_lexicon: Vec<String>,
    never_rewrite: Vec<String>,
    phrase_aliases: std::collections::BTreeMap<String, String>,
    popup_aliases: std::collections::BTreeMap<String, String>,
}

#[derive(Default)]
struct LexiconOverrides {
    version: u32,
    updated_at: Option<String>,
    extra_lexicon: Vec<String>,
    never_rewrite: Vec<String>,
    phrase_aliases: Vec<(String, String)>,
}

fn overrides_store() -> &'static std::sync::RwLock<LexiconOverrides> {
    static STORE: std::sync::OnceLock<std::sync::RwLock<LexiconOverrides>> =
        std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::RwLock::new(LexiconOverrides::default()))
}

fn normalize_plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_whitespace() || ch.is_ascii_punctuation() || !ch.is_alphanumeric() {
            continue;
        }
        out.push(normalize_char(ch));
    }
    for (wrong, right) in PHRASE_REPLACEMENTS {
        if out.contains(wrong) {
            out = out.replace(wrong, right);
        }
    }
    out
}

const LEXICON_OVERRIDES_MAX_BYTES: usize = 256 * 1024;

fn parse_lexicon_overrides(raw: &str) -> Result<LexiconOverrides, String> {
    if raw.len() > LEXICON_OVERRIDES_MAX_BYTES {
        return Err("词典覆盖文件超过 256 KB 上限".to_string());
    }
    let val = serde_json::from_str::<serde_json::Value>(raw)
        .map_err(|e| format!("解析词典覆盖 JSON 失败：{e}"))?;
    if !val.is_object() {
        return Err("词典覆盖文件根节点必须是 JSON 对象".to_string());
    }
    let parsed = serde_json::from_value::<RawLexiconOverrides>(val)
        .map_err(|e| format!("解析词典覆盖字段失败：{e}"))?;
    let mut next = LexiconOverrides {
        version: parsed.version,
        updated_at: parsed.updated_at.and_then(|s| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }),
        ..LexiconOverrides::default()
    };
    for item in parsed.extra_lexicon {
        let norm = normalize_plain(&item);
        if !norm.is_empty() && !next.extra_lexicon.contains(&norm) {
            next.extra_lexicon.push(norm);
        }
    }
    for item in parsed.never_rewrite {
        let norm = normalize_plain(&item);
        if !norm.is_empty() && !next.never_rewrite.contains(&norm) {
            next.never_rewrite.push(norm);
        }
    }
    for (wrong, right) in parsed.phrase_aliases.into_iter().chain(parsed.popup_aliases) {
        let w = normalize_plain(&wrong);
        let r = normalize_plain(&right);
        if !w.is_empty() && !r.is_empty() && !next.phrase_aliases.iter().any(|(ew, _)| ew == &w) {
            next.phrase_aliases.push((w, r));
        }
    }
    Ok(next)
}

/// Validate a lexicon overrides JSON payload without modifying global state.
/// Returns the total number of normalized rules (`extra_lexicon + never_rewrite + phrase_aliases`).
pub fn validate_lexicon_overrides_json(raw: &str) -> Result<usize, String> {
    let parsed = parse_lexicon_overrides(raw)?;
    Ok(parsed.extra_lexicon.len() + parsed.never_rewrite.len() + parsed.phrase_aliases.len())
}

/// Return the number of currently active external lexicon override rules.
#[must_use]
pub fn lexicon_override_count() -> usize {
    overrides_store()
        .read()
        .map(|g| g.extra_lexicon.len() + g.never_rewrite.len() + g.phrase_aliases.len())
        .unwrap_or(0)
}

/// Return `(count, version, updated_at)` for the currently loaded lexicon overrides.
#[must_use]
pub fn lexicon_override_meta() -> (usize, u32, Option<String>) {
    overrides_store()
        .read()
        .map(|g| {
            let count = g.extra_lexicon.len() + g.never_rewrite.len() + g.phrase_aliases.len();
            (count, g.version, g.updated_at.clone())
        })
        .unwrap_or((0, 0, None))
}

/// Return up to `limit` human-readable preview lines of active external lexicon overrides.
#[must_use]
pub fn lexicon_override_preview(limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(g) = overrides_store().read() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (w, r) in &g.phrase_aliases {
        if out.len() >= limit { break; }
        out.push(format!("别名：{w} → {r}"));
    }
    for item in &g.extra_lexicon {
        if out.len() >= limit { break; }
        out.push(format!("词表：{item}"));
    }
    for item in &g.never_rewrite {
        if out.len() >= limit { break; }
        out.push(format!("保护：{item}"));
    }
    out
}

/// Remove `data_dir/lexicon-overrides.json` (if present) and clear active external overrides.
pub fn reset_lexicon_overrides(data_dir: &std::path::Path) -> Result<(), String> {
    let path = data_dir.join("lexicon-overrides.json");
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("删除词典覆盖文件失败（{}）：{e}", path.display())),
    }
    *overrides_store().write().unwrap_or_else(|e| e.into_inner()) = LexiconOverrides::default();
    Ok(())
}

/// Load optional external lexicon/phrase overrides from `data_dir/lexicon-overrides.json`.
/// Missing file clears active overrides and returns `Ok(0)`.
pub fn load_lexicon_overrides(data_dir: &std::path::Path) -> Result<usize, String> {
    let path = data_dir.join("lexicon-overrides.json");
    let next = match std::fs::read_to_string(&path) {
        Ok(raw) => parse_lexicon_overrides(&raw)
            .map_err(|e| format!("加载词典覆盖文件失败（{}）：{e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => LexiconOverrides::default(),
        Err(e) => return Err(format!("读取词典覆盖文件失败（{}）：{e}", path.display())),
    };
    let total = next.extra_lexicon.len() + next.never_rewrite.len() + next.phrase_aliases.len();
    *overrides_store().write().unwrap_or_else(|e| e.into_inner()) = next;
    Ok(total)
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
    replacement(normalized_text, confidence).unwrap_or_else(|| normalized_text.to_owned())
}

// The caller owns the original word. Only allocate for a unique correction.
fn replacement(normalized_text: &str, confidence: f32) -> Option<String> {
    if confidence >= HIGH_CONFIDENCE_CUTOFF || normalized_text.is_empty() {
        return None;
    }
    let len = normalized_text.chars().count();
    if !(4..=8).contains(&len) {
        return None;
    }
    let guard = overrides_store().read().ok();
    let in_extra_lex = guard
        .as_ref()
        .is_some_and(|g| g.extra_lexicon.iter().any(|w| w == normalized_text));
    let in_extra_never = guard
        .as_ref()
        .is_some_and(|g| g.never_rewrite.iter().any(|w| w == normalized_text));
    if LEXICON.contains(&normalized_text)
        || NEVER_REWRITE.contains(&normalized_text)
        || in_extra_lex
        || in_extra_never
    {
        return None;
    }
    if !normalized_text.chars().all(is_cjk) {
        return None;
    }
    let mut matched = None;
    let extra_iter = guard
        .as_ref()
        .into_iter()
        .flat_map(|g| g.extra_lexicon.iter().map(String::as_str));
    for cand in LEXICON.iter().copied().chain(extra_iter) {
        // Both iterators stop after at most eight characters. Avoid allocating
        // a vector per dictionary entry on weak OCR frames.
        if cand.chars().count() != len { continue; }
        let diff = normalized_text.chars().zip(cand.chars()).filter(|(a,b)| a != b).take(2).count();
        if diff == 1 {
            if matched.is_some() {
                return None; // 歧义：不猜测
            }
            matched = Some(cand);
        }
    }
    matched.map(str::to_owned)
}

/// C# `OcrLexiconCorrector.CorrectRaw`：先归一再纠错，无改动时返回原文。
#[must_use]
pub fn correct_raw(raw_text: &str, confidence: f64) -> String {
    raw_replacement(raw_text, confidence).unwrap_or_else(|| raw_text.to_owned())
}

pub(crate) fn raw_replacement(raw_text: &str, confidence: f64) -> Option<String> {
    if confidence >= f64::from(HIGH_CONFIDENCE_CUTOFF) || raw_text.is_empty() {
        return None;
    }
    replacement(&normalize_text(raw_text), confidence as f32)
}

// ---- Windows 窗口标题栏词过滤（C# `OcrResult.IsWindowTitlebarWord` 对齐） ----

/// 判断一个 OCR 词是否属于 Windows 窗口顶部标题栏噪声。
///
/// C# 的实机记录：窗口化 WGC 捕获整窗时（如 1282×759），顶部约 31px 的
/// eFootball™ 标题、左上角图标和右上角窗口控制按钮会被 OCR 读出，导致比赛中
/// OCR 降频失效、加载帧误判 TitleScreen。这里只过滤词块，不裁切图像，YOLO
/// 与像素探针坐标保持不变。
///
/// 边界刻意收得很窄：必须是顶部极窄带，且词形/位置同时符合标题栏特征；
/// 游戏画面顶部的比分缩写（FRA）、赛季数字（2026）和中部说明文字都不会命中。
#[must_use]
pub fn is_window_titlebar_word(text: &str, x: f32, y: f32, w: f32, h: f32) -> bool {
    let cy = y + h / 2.0;
    if y >= 0.035 || cy >= 0.042 || h >= 0.055 {
        return false;
    }
    let norm = normalize_text(text);
    let folded = norm.to_ascii_lowercase();
    if x < 0.30
        && (folded.contains("footbal")
            || folded.contains("ootbal")
            || folded.contains("otball")
            || folded.contains("efoot")
            || norm.contains("实况足球")
            || (text.contains('™') && x < 0.25))
    {
        return true;
    }
    // 左上角窗口图标：C# 只认至多 2 个 ASCII 字符的小词块。
    if x < 0.055 && w < 0.055 && norm.chars().count() <= 2 && norm.chars().all(|c| c.is_ascii()) {
        return true;
    }
    // 右上角窗口控制按钮（关闭/最小化/最大化）。
    if x > 0.86 && w < 0.08 {
        if norm.is_empty() {
            return true;
        }
        if matches!(folded.as_str(), "x" | "一" | "口") {
            return true;
        }
        if matches!(text.trim(), "-" | "—" | "_" | "□" | "×") {
            return true;
        }
    }
    false
}

/// 返回标题栏词过滤掩码：`true` = 保留，`false` = 剔除。
#[must_use]
pub fn titlebar_keep_mask(words: &[(&str, f32, f32, f32, f32)]) -> Vec<bool> {
    words
        .iter()
        .map(|(text, x, y, w, h)| !is_window_titlebar_word(text, *x, *y, *w, *h))
        .collect()
}

// ---- 顶部性能监控 OSD 词过滤（C# `OcrResult.DetectTopBandPerfOsd` 精简移植） ----

/// EPS（毫秒帧时）需后跟数字才算性能 token，避免 "Steps" 之类含 eps 的词误命中。
/// 对应 C# `ContainsEpsWithDigits`。
fn contains_eps_with_digits(upper: &str) -> bool {
    let chars: Vec<char> = upper.chars().collect();
    let mut i = 0;
    while i + 3 <= chars.len() {
        if chars[i] == 'E' && chars[i + 1] == 'P' && chars[i + 2] == 'S' {
            let mut j = i + 3;
            let mut checked = 0;
            while j < chars.len() && checked < 3 {
                if chars[j].is_ascii_digit() {
                    return true;
                }
                if chars[j] != ' ' && chars[j] != ':' {
                    break;
                }
                j += 1;
                checked += 1;
            }
        }
        i += 1;
    }
    false
}

/// 单个词是否是性能监控标签/读数（FPS / CPU / GPU / ℃ / EPS / 带温度单位的短读数）。
/// 对应 C# `HasPerfOsdKeyword` + `IsPerfOsdToken` 的保守合并：只认明确的监控 token，
/// 不认「比赛 / 对阵 / 积分」这类游戏 UI 词。
fn is_perf_token(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let u = text.to_uppercase();
    if u.contains("FPS") || u.contains("CPU") || u.contains("GPU")
        || u.contains('℃') || u.contains("°C") || contains_eps_with_digits(&u)
    {
        return true;
    }
    // 温度/延迟读数：短词，含 ° 且带数字（如 "86°"、"12ms"）。
    let t = u.trim();
    t.len() <= 8 && t.contains('°') && t.chars().any(|c| c.is_ascii_digit())
}

/// 词是否是纯数值碎片（剔除标签后面紧跟的 "142" / "75 C" / "71°" 等）。
fn is_telemetry_fragment(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.len() > 10 {
        return false;
    }
    let mut has_digit = false;
    let mut has_unit = false;
    for c in t.chars() {
        if c.is_ascii_digit() {
            has_digit = true;
            continue;
        }
        if matches!(c, '°' | '℃' | '%' | 'C' | 'c' | 'M' | 'm' | 's' | 'S') {
            has_unit = true;
            continue;
        }
        if matches!(c, ' ' | '.' | ',' | ':' | '/' | '|' | '(' | ')' | '-') {
            continue;
        }
        return false;
    }
    has_digit || has_unit
}

/// 剔除顶部性能监控浮层的 OCR 词（C# `FilterWindowTitlebar` 中 OSD 部分的精简移植）。
///
/// 背景（实机事故）：DXGI 整屏兜底时用户桌面的 RTSS / MSI Afterburner 浮层会被一起抓进来，
/// 加载帧整帧只剩 "FPS 142 CPU 88C GPU 86℃"，被兜底判成联赛主页并按下 A。C# 用
/// `DetectTopBandPerfOsd` 在这些词进入大脑前剔掉；v2 此前完全没有，只在场景层用
/// 「中文词为 0 就 Wait」打补丁。这里把过滤前移到 OCR 词集。
///
/// 保守条件（对齐 C#，避免误伤积分/阵型数字）：
/// 1. 只看顶部带：`y < 0.12` 且词中心 y < 0.14 且词高 < 0.06；
/// 2. 顶部带里至少一枚明确的监控 token；
/// 3. 同行（|Δ中心y| < max(h)*0.85）里：≥2 类监控 token 且有数字，或有 FPS+数字，
///    或有 CPU/GPU+温度；只有满足才判定这是一条 OSD 行；
/// 4. 命中行里剔除监控 token 及紧跟其后（横向间距 < 0.08）的数值碎片。
///
/// `words` 元素的 `(text, x, y, w, h)` 口径与 `Word` 一致（左上角 + 宽高，归一化 0..1）。
/// 返回的布尔掩码长度与 `words` 相同，`true` = 保留，`false` = 剔除；无命中时全部 `true`。
#[must_use]
pub fn perf_osd_keep_mask(words: &[(&str, f32, f32, f32, f32)]) -> Vec<bool> {
    let keep = vec![true; words.len()];
    if words.len() < 2 {
        return keep;
    }
    // 顶部带候选索引（性能 token 已在其中）。
    let mut candidates: Vec<usize> = Vec::new();
    let mut any_perf = false;
    for (i, (text, x, y, w, h)) in words.iter().enumerate() {
        let _ = x;
        let _ = w;
        let cy = y + h / 2.0;
        if *y >= 0.12 || cy >= 0.14 || *h >= 0.06 {
            continue;
        }
        candidates.push(i);
        if is_perf_token(text) {
            any_perf = true;
        }
    }
    if !any_perf {
        return keep;
    }
    // 按中心 y 聚成行。
    candidates.sort_by(|a, b| {
        let ca = words[*a].2 + words[*a].4 / 2.0;
        let cb = words[*b].2 + words[*b].4 / 2.0;
        ca.total_cmp(&cb)
    });
    let mut lines: Vec<Vec<usize>> = Vec::new();
    for idx in candidates {
        let cy = words[idx].2 + words[idx].4 / 2.0;
        let h = words[idx].4;
        let mut hit = None;
        for (li, line) in lines.iter().enumerate() {
            let last = line[line.len() - 1];
            let lcy = words[last].2 + words[last].4 / 2.0;
            let lh = words[last].4;
            if (lcy - cy).abs() <= h.max(lh) * 0.85 {
                hit = Some(li);
                break;
            }
        }
        match hit {
            Some(li) => lines[li].push(idx),
            None => lines.push(vec![idx]),
        }
    }
    let mut keep = keep;
    for mut line in lines {
        line.sort_by(|a, b| words[*a].1.total_cmp(&words[*b].1));
        let mut has_fps = false;
        let mut has_cpu = false;
        let mut has_gpu = false;
        let mut has_temp = false;
        let mut has_digits = false;
        for &i in &line {
            let (text, _, _, _, _) = words[i];
            let u = text.to_uppercase();
            if u.contains("FPS") || contains_eps_with_digits(&u) {
                has_fps = true;
            }
            if u.contains("CPU") {
                has_cpu = true;
            }
            if u.contains("GPU") {
                has_gpu = true;
            }
            if u.contains('℃') || u.contains("°C") || (u.contains('°') && u.chars().any(|c| c.is_ascii_digit())) {
                has_temp = true;
            }
            if text.chars().any(|c| c.is_ascii_digit()) {
                has_digits = true;
            }
        }
        let cats = [has_fps, has_cpu, has_gpu, has_temp]
            .iter()
            .filter(|b| **b)
            .count();
        let is_osd = (cats >= 2 && has_digits) || (has_fps && has_digits) || ((has_cpu || has_gpu) && has_temp);
        if !is_osd {
            continue;
        }
        // 标记本行要剔除的词：监控 token + 紧跟的数值碎片。
        let mut drop = vec![false; line.len()];
        for (k, &i) in line.iter().enumerate() {
            if is_perf_token(words[i].0) {
                drop[k] = true;
            }
        }
        for k in 1..line.len() {
            if !drop[k - 1] || drop[k] {
                continue;
            }
            let (_, px, _, pw, _) = words[line[k - 1]];
            let (text, cx, _, _, _) = words[line[k]];
            let gap = cx - (px + pw);
            if gap <= 0.08 && is_telemetry_fragment(text) {
                drop[k] = true;
            }
        }
        for (k, &i) in line.iter().enumerate() {
            if drop[k] {
                keep[i] = false;
            }
        }
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_variants_preserve_negation_and_distinct_ranks() {
        for (raw, expected) in [
            ("業餘", "业余"), ("標準", "标准"), ("職業", "职业"),
            ("頂尖球員", "顶尖球员"), ("超級球星", "超级球星"), ("傳奇", "传奇"),
            ("賽季紀錄", "赛季纪录"), ("比賽記錄", "比赛记录"), ("兌換積分", "兑换积分"),
            ("對陣ＡＩ類別", "对阵AI类别"), ("無法進入比賽", "无法进入比赛"),
        ] { assert_eq!(normalize_text(raw),expected); }
        for s in ["职亚", "标淮", "取消比赛", "退出比赛", "活动未完成"] {
            assert_eq!(correct_word(s,0.55),s);
        }
    }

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

    /// 窗口标题、左上角图标、右上角窗口按钮：命中 C# 标题栏条件才剔除。
    #[test]
    fn titlebar_filters_window_decorations_only() {
        // 元组 = (text, x, y, w, h)
        let words = vec![
            ("eFootball™", 0.05, 0.010, 0.18, 0.020),
            ("E", 0.010, 0.012, 0.020, 0.018), // 左上角窗口图标
            ("X", 0.950, 0.010, 0.025, 0.020), // 右上角关闭按钮
            ("□", 0.910, 0.010, 0.025, 0.020), // 归一后为空，仍是窗口按钮
            ("前往比赛", 0.40, 0.50, 0.20, 0.05),
        ];
        let keep = titlebar_keep_mask(&words);
        assert_eq!(keep, vec![false, false, false, false, true]);
    }

    /// 游戏画面顶部的比分缩写、赛季数字、居中标志和中部文字都不能误伤。
    #[test]
    fn titlebar_does_not_touch_game_ui() {
        let words = vec![
            ("FRA", 0.10, 0.010, 0.040, 0.020),
            ("2026", 0.30, 0.010, 0.060, 0.020),
            ("eFootball", 0.50, 0.010, 0.180, 0.020), // 不在标题栏左侧
            ("eFootball", 0.05, 0.200, 0.180, 0.020), // 不在顶部极窄带
            ("eFootball", 0.05, 0.005, 0.180, 0.060), // 词块过高
        ];
        let keep = titlebar_keep_mask(&words);
        assert_eq!(keep, vec![true, true, true, true, true]);
    }

    /// 标题栏几何边界必须严格：越界一个像素级归一化阈值就保留。
    #[test]
    fn titlebar_geometry_boundaries_are_strict() {
        let words = vec![
            ("eFootball", 0.300, 0.010, 0.180, 0.020), // x 不 < 0.30
            ("eFootball", 0.050, 0.035, 0.180, 0.020), // y 不 < 0.035
            ("AB", 0.020, 0.010, 0.060, 0.020),       // 左上图标 w 不 < 0.055
            ("X", 0.860, 0.010, 0.025, 0.020),        // 右上按钮 x 不 > 0.86
        ];
        let keep = titlebar_keep_mask(&words);
        assert_eq!(keep, vec![true, true, true, true]);
    }

    /// 顶部 OSD 行：FPS/CPU/GPU/温度 + 数值 → 全部剔除（含紧跟的数值碎片）。
    #[test]
    fn perf_osd_filters_top_band() {
        // 元组 = (text, x, y, w, h)
        let words = vec![
            ("FPS", 0.10, 0.02, 0.04, 0.03),
            ("142", 0.15, 0.02, 0.03, 0.03),
            ("CPU", 0.22, 0.02, 0.04, 0.03),
            ("88C", 0.27, 0.02, 0.03, 0.03),
            ("GPU", 0.34, 0.02, 0.04, 0.03),
            ("86℃", 0.39, 0.02, 0.04, 0.03),
            // 下面这些是真正要保留的游戏 UI 词。
            ("前往比赛", 0.40, 0.50, 0.20, 0.05),
        ];
        let keep = perf_osd_keep_mask(&words);
        assert_eq!(keep, vec![false, false, false, false, false, false, true]);
    }

    /// 游戏 UI 顶部数字（积分/编号）不能被误伤：没有性能 token 就一个都不剔。
    #[test]
    fn perf_osd_does_not_touch_game_ui_digits() {
        let words = vec![
            ("3828", 0.10, 0.05, 0.06, 0.03),  // 积分
            ("1200", 0.20, 0.05, 0.06, 0.03),  // 编号
            ("2026", 0.30, 0.05, 0.06, 0.03),  // 赛季
        ];
        let keep = perf_osd_keep_mask(&words);
        assert_eq!(keep, vec![true, true, true]);
    }

    /// "Steps" 含 eps 但不是帧时读数，不能当 OSD token 误剔。
    #[test]
    fn perf_osd_steps_is_not_eps_token() {
        let words = vec![
            ("Steps", 0.10, 0.03, 0.05, 0.03),
            ("12", 0.16, 0.03, 0.03, 0.03),
            ("FRA", 0.10, 0.08, 0.04, 0.03),
        ];
        let keep = perf_osd_keep_mask(&words);
        assert_eq!(keep, vec![true, true, true]);
    }

    /// 单个 FPS 词 + 数字也剔除（C# `hasFps && hasDigits`），但中部（y 大）的不动。
    #[test]
    fn perf_osd_single_fps_row_and_center_guard() {
        let words = vec![
            ("FPS", 0.10, 0.03, 0.04, 0.03),
            ("304", 0.15, 0.03, 0.04, 0.03),
            // 中部同名词（如「按 FPS 模式」说明文字）不在顶部带，不剔。
            ("FPS", 0.10, 0.50, 0.04, 0.03),
        ];
        let keep = perf_osd_keep_mask(&words);
        assert_eq!(keep, vec![false, false, true]);
    }

    #[test]
    fn external_lexicon_overrides_apply_aliases_and_protect_never_rewrite() {
        let dir = std::env::temp_dir().join(format!("v2-lexicon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Missing file -> Ok(0)
        assert_eq!(load_lexicon_overrides(&dir).unwrap(), 0);
        assert_eq!(lexicon_override_count(), 0);

        // Invalid JSON -> Err
        std::fs::write(dir.join("lexicon-overrides.json"), "{bad").unwrap();
        assert!(load_lexicon_overrides(&dir).is_err());

        // Valid overrides
        std::fs::write(
            dir.join("lexicon-overrides.json"),
            r#"{
              "phrase_aliases": { "赛季巡迥": "赛季巡回" },
              "extra_lexicon": ["赛季巡回"],
              "never_rewrite": ["赛季退回"]
            }"#,
        )
        .unwrap();
        assert_eq!(load_lexicon_overrides(&dir).unwrap(), 3);
        assert_eq!(lexicon_override_count(), 3);
        assert_eq!(lexicon_override_preview(10).len(), 3);
        assert_eq!(normalize_text("赛季巡迥"), "赛季巡回");
        assert_eq!(correct_word("赛季巡回", 0.5), "赛季巡回");
        assert_eq!(correct_word("赛季退回", 0.5), "赛季退回");
        assert_eq!(correct_word("赛季巡口", 0.5), "赛季巡回");

        // Reset removes the file and clears active overrides.
        reset_lexicon_overrides(&dir).unwrap();
        assert!(!dir.join("lexicon-overrides.json").exists());
        assert_eq!(lexicon_override_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_lexicon_overrides_json_checks_schema_and_limits() {
        let template = r#"{"version": 1, "phrase_aliases": {}, "extra_lexicon": [], "never_rewrite": []}"#;
        assert_eq!(validate_lexicon_overrides_json(template).unwrap(), 0);

        let valid = r#"{
          "version": 1,
          "updated_at": "2026-12-13",
          "phrase_aliases": { "赛季巡迥": "赛季巡回" },
          "popup_aliases": { "活动巳完成": "活动已完成" },
          "extra_lexicon": ["赛季巡回"],
          "never_rewrite": ["赛季退回"]
        }"#;
        assert_eq!(validate_lexicon_overrides_json(valid).unwrap(), 4);

        assert!(validate_lexicon_overrides_json("{bad").is_err());
        assert!(validate_lexicon_overrides_json(r#"{"phrase_aliases": ["bad"]}"#).is_err());
        assert!(validate_lexicon_overrides_json("[]").is_err());

        let oversized = format!(
            "{{\"extra_lexicon\":[\"{}\"]}}",
            "a".repeat(LEXICON_OVERRIDES_MAX_BYTES + 1)
        );
        assert!(validate_lexicon_overrides_json(&oversized).is_err());
    }
}
