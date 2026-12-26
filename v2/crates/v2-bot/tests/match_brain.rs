//! `MatchBrain` 对照测试：C# `ReplayCutsceneSkipTests`（668de24，21 例）与
//! `RecogWalkHardeningTests` / `InMatchRealFrameTests` 关键期望的 Rust 对照。
//!
//! 全部用合成 `Observation` 夹具，离线跑，不碰游戏 / 捕获 / Windows。
//! 注意两处与 C# 单测的驱动差异（行为本身与 C# 一致）：
//! - C# `Decide(screen, ocr, streak, inMatchRecently: true)` 是把界面与上下文
//!   当参数传进来；Rust 的 `decide()` 自己分类、自己记流程记忆，所以“比赛
//!   上下文”要先喂一帧比赛画面（`brain_in_match`）来建立，`screen_streak`
//!   则靠对同一帧连调 `decide` 来推到目标值（首见 streak 为 0，调 n 次后为 n-1）。
//! - C# 有帧像素输入（绿勾 / 蓝按钮探针）；Rust 的 `Observation` 没有像素，
//!   对应分支按 C# `frame == null` 的降级路径走，见各用例注释。

use std::time::Duration;

use v2_bot::match_brain::{
    has_live_match_hud, is_in_match_advance, is_replay_cutscene, is_skip_overlay,
    is_watermark_page, MatchBrain, PageKind, ScreenProbes,
};
use v2_bot::{BotAction, Detect, Observation, Word};

/// 词块（中心坐标，与 C# 测试的 `W(text, cx, cy)` 同义）。
fn w(text: &str, cx: f32, cy: f32) -> Word {
    Word {
        text: text.to_string(),
        x: cx - 0.05,
        y: cy - 0.015,
        w: 0.1,
        h: 0.03,
        score: 0.9,
    }
}

fn obs(words: Vec<Word>) -> Observation {
    Observation {
        words,
        ..Default::default()
    }
}

fn obs_d(words: Vec<Word>, detects: Vec<Detect>) -> Observation {
    Observation {
        words,
        detects,
        ..Default::default()
    }
}

/// YOLO 检测（中心坐标）。
fn det(class: i32, score: f32, cx: f32, cy: f32) -> Detect {
    Detect {
        c: class,
        s: score,
        x: cx - 0.03,
        y: cy - 0.03,
        w: 0.06,
        h: 0.06,
    }
}

/// 真在踢的比赛帧：左上比分框时钟 + 队名缩写。
fn clock_obs() -> Observation {
    obs(vec![
        w("12:34", 0.15, 0.08),
        w("RMA", 0.08, 0.08),
        w("BAR", 0.30, 0.08),
    ])
}

/// 已建立比赛上下文的大脑（先喂一帧比赛画面，对应 C# `inMatchRecently: true`）。
fn brain_in_match() -> MatchBrain {
    let mut brain = MatchBrain::new();
    let _ = brain.decide(&clock_obs());
    assert!(brain.in_match_recently());
    brain
}

/// 对同一帧连调 `decide` n 次，返回最后一次动作。
fn drive(brain: &mut MatchBrain, o: &Observation, n: usize) -> BotAction {
    let mut last = BotAction::Nothing;
    for _ in 0..n {
        last = brain.decide(o);
    }
    last
}

/// 对同一帧连调 `decide` n 次，返回全部动作。
fn drive_all(brain: &mut MatchBrain, o: &Observation, n: usize) -> Vec<BotAction> {
    let mut out = Vec::new();
    for _ in 0..n {
        out.push(brain.decide(o));
    }
    out
}

// ---------------- ① 判据本身 ----------------

#[test]
fn is_replay_cutscene_recognizes_title_words() {
    for word in [
        "今天的进球",
        "比赛回放",
        "精彩回放",
        "进球回放",
        "集锦",
        "全场最佳",
    ] {
        assert!(is_replay_cutscene(&obs(vec![w(word, 0.5, 0.2)])), "{word}");
    }
}

#[test]
fn is_replay_cutscene_excludes_pause_menu_and_plain_frame() {
    assert!(!is_replay_cutscene(&obs(vec![
        w("跳过比赛", 0.14, 0.13),
        w("比赛回放", 0.14, 0.35),
    ])));
    assert!(!is_replay_cutscene(&obs(vec![
        w("重新开始", 0.14, 0.28),
        w("比赛回放", 0.14, 0.35),
    ])));
    assert!(!is_replay_cutscene(&obs(vec![
        w("放弃", 0.14, 0.45),
        w("比赛回放", 0.14, 0.35),
    ])));
    assert!(!is_replay_cutscene(&obs(vec![
        w("REAL MADRID", 0.30, 0.40),
        w("BARCELONA", 0.60, 0.40),
    ])));
}

#[test]
fn is_skip_overlay_rules() {
    assert!(is_skip_overlay(&obs(vec![w("跳过", 0.5, 0.5)])));
    assert!(is_skip_overlay(&obs(vec![w("回放", 0.5, 0.5)])));
    assert!(is_skip_overlay(&obs(vec![w("SKIP", 0.5, 0.6)])));
    assert!(!is_skip_overlay(&obs(vec![w("SKIP", 0.5, 0.3)])));
    assert!(!is_skip_overlay(&obs(vec![w("跳过比赛", 0.5, 0.5)])));
    assert!(!is_skip_overlay(&obs(vec![w("比赛回放", 0.5, 0.5)])));
}

#[test]
fn has_live_match_hud_variants() {
    // 全角冒号 / 分号抖动照认。
    assert!(has_live_match_hud(&obs(vec![
        w("FRA", 0.06, 0.055),
        w("38：28", 0.27, 0.055),
    ])));
    // 粘连时钟 3828 + 队名缩写照认；无队名不认。
    assert!(has_live_match_hud(&obs(vec![
        w("FRA", 0.06, 0.055),
        w("3828", 0.27, 0.055),
    ])));
    assert!(!has_live_match_hud(&obs(vec![w("3828", 0.27, 0.055)])));
    // 时钟被拆成两个词 + 队名照认；菜单页左上之外的数字不认。
    assert!(has_live_match_hud(&obs(vec![
        w("FRA", 0.06, 0.055),
        w("38", 0.27, 0.055),
        w("28", 0.33, 0.055),
    ])));
    assert!(!has_live_match_hud(&obs(vec![
        w("FRA", 0.60, 0.50),
        w("38:28", 0.70, 0.50),
    ])));
}

#[test]
fn in_match_advance_player_name_with_ok_substring_is_not_advance() {
    assert!(is_in_match_advance(&obs(vec![w("下一步", 0.5, 0.9)])));
    assert!(is_in_match_advance(&obs(vec![w("0K", 0.5, 0.9)])));
    assert!(!is_in_match_advance(&obs(vec![w("Koke", 0.5, 0.5)])));
}

// ---------------- ② Unknown 分支：词数 >5 的回放帧 ----------------

#[test]
fn decide_unknown_in_match_replay_many_words_taps_fast() {
    // 实机过场帧：标题字 + 队名 + 时钟 + 球员名（7 词，超旧版 5 词上限），
    // streak 推到 12（C# 用例同值）。旧实现掉进 Wait(4000) 干等。
    // Rust 里这帧因有时钟先判 InMatch，走 IsSkipOverlay 快按 A——动作同为 Confirm。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("精彩回放", 0.50, 0.12),
        w("FRA", 0.06, 0.055),
        w("ALB", 0.20, 0.055),
        w("38:28", 0.27, 0.055),
        w("Kylian Mbappe", 0.55, 0.62),
        w("控球率", 0.30, 0.78),
        w("射门", 0.62, 0.78),
    ]);
    let actions = drive_all(&mut brain, &o, 13);
    assert_eq!(
        actions[12],
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 300)
    );
    assert!(!actions.contains(&BotAction::Wait(4000)));
}

#[test]
fn decide_unknown_in_match_many_words_no_hint_still_taps() {
    // 最坏形态：标题词与跳过提示全被 OCR 漏读，只剩 13 个统计字（超 12 词上限），
    // streak 12。旧实现掉进 Wait(4000)；现按兜底（有字画面 = 过场）快按 A。
    // 前 3 拍是 UnknownProbeAStreak 的观察期（只等），第 4 拍起连点 A。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("控球率", 0.30, 0.30),
        w("射门次数", 0.62, 0.30),
        w("传球成功率", 0.30, 0.40),
        w("抢断", 0.62, 0.40),
        w("角球", 0.30, 0.50),
        w("犯规", 0.62, 0.50),
        w("越位", 0.30, 0.60),
        w("黄牌", 0.62, 0.60),
        w("FRA", 0.06, 0.055),
        w("ALB", 0.20, 0.055),
        w("Mbappe", 0.55, 0.72),
        w("Griezmann", 0.55, 0.80),
        w("教练", 0.30, 0.88),
    ]);
    let actions = drive_all(&mut brain, &o, 13);
    assert_eq!(actions[0], BotAction::Wait(4000));
    assert_eq!(actions[1], BotAction::Wait(4000));
    assert_eq!(actions[2], BotAction::Wait(4000));
    assert!(actions[3..]
        .iter()
        .all(|a| *a == BotAction::WaitAfter(Box::new(BotAction::Confirm), 600)));
    assert_eq!(
        actions[12],
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 600)
    );
}

#[test]
fn decide_unknown_in_match_many_words_no_hint_escapes_at_30() {
    // 同上形态推到逃生阈值（streak 30 + 同页墙钟 120s 双重门，B9）：
    // 墙钟未到时继续快按，墙钟一到改走 B 逃生。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("控球率", 0.30, 0.30),
        w("射门次数", 0.62, 0.30),
        w("传球成功率", 0.30, 0.40),
        w("抢断", 0.62, 0.40),
        w("角球", 0.30, 0.50),
        w("犯规", 0.62, 0.50),
        w("越位", 0.30, 0.60),
        w("黄牌", 0.62, 0.60),
        w("FRA", 0.06, 0.055),
        w("ALB", 0.20, 0.055),
        w("Mbappe", 0.55, 0.72),
        w("Griezmann", 0.55, 0.80),
        w("教练", 0.30, 0.88),
    ]);
    // 先推 1 拍建立同页 streak，再把墙钟拨过 120s，然后推满 30 轮。
    let mut actions = drive_all(&mut brain, &o, 1);
    brain.advance_streak_clock(Duration::from_secs(130));
    actions.extend(drive_all(&mut brain, &o, 30));
    assert_eq!(
        actions[30],
        BotAction::WaitAfter(Box::new(BotAction::Back), 2400)
    );
    assert_eq!(actions.iter().filter(|a| a.is_confirm()).count(), 27);
}

#[test]
fn decide_unknown_no_context_replay_frame_waits_then_probes() {
    // 没有比赛上下文时，回放标题帧不走快按：先等 3 拍，再按一次 A 试探，
    // 到逃生阈值（streak 6）改 B 逃生。
    let mut brain = MatchBrain::new();
    let o = obs(vec![w("精彩回放", 0.50, 0.12)]);
    let actions = drive_all(&mut brain, &o, 7);
    assert_eq!(
        actions,
        vec![
            BotAction::Wait(4000),
            BotAction::Wait(4000),
            BotAction::Wait(4000),
            BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000),
            BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000),
            BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000),
            BotAction::WaitAfter(Box::new(BotAction::Back), 2400),
        ]
    );
}

// ---------------- ③ InMatch / HasConfirm 补标题词判据 ----------------

#[test]
fn decide_in_match_replay_title_word_taps_fast() {
    // “今天的进球”走 HasConfirm 过场分支（600ms），“精彩回放/集锦”走 InMatch
    // 回放分支（350ms），“全场最佳”落 HasConfirm 弹窗阶梯（2000ms）。
    for (word, wait) in [
        ("今天的进球", 600),
        ("精彩回放", 350),
        ("集锦", 350),
        ("全场最佳", 1200),
    ] {
        let mut brain = brain_in_match();
        let o = obs(vec![w(word, 0.50, 0.12), w("Kylian Mbappe", 0.55, 0.62)]);
        assert_eq!(
            brain.decide(&o),
            BotAction::WaitAfter(Box::new(BotAction::Confirm), wait),
            "{word}"
        );
    }
}

#[test]
fn decide_has_confirm_replay_popup_many_words_keeps_tapping() {
    // 回放页 + 右下角“下一步”：快通道立刻点（C# 用例走 HasConfirm 回放分支，
    // Rust 里同一帧经 quickAdvance 得出同样的 Confirm）。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("全场最佳", 0.50, 0.12),
        w("Kylian Mbappe", 0.50, 0.30),
        w("评分 8.9", 0.50, 0.40),
        w("下一步", 0.86, 0.92),
    ]);
    assert_eq!(
        drive(&mut brain, &o, 4),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 1200)
    );
}

#[test]
fn decide_unknown_in_match_skip_overlay_taps_fast() {
    let mut brain = brain_in_match();
    let o = obs(vec![w("跳过", 0.50, 0.50)]);
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 350)
    );
}

// ---------------- ④ 安全边界 ----------------

#[test]
fn decide_unknown_in_match_zero_words_still_waits() {
    let mut brain = brain_in_match();
    assert_eq!(brain.decide(&obs(vec![])), BotAction::Wait(4000));
}

#[test]
fn decide_black_screen_waits() {
    let mut brain = brain_in_match();
    let black = Observation {
        words: vec![],
        mostly_black: true,
        ..Default::default()
    };
    assert_eq!(brain.classify(&black), PageKind::Black);
    assert_eq!(brain.decide(&black), BotAction::Wait(4000));
}

#[test]
fn decide_unknown_in_match_watermark_page_still_waits() {
    // 开赛加载水印页（只剩游戏名 + 版本号）：宽限期内只等，不按键。
    // 用含中文水印词的帧：C# 的精确夹具 ["eFootball", "11.1.0.1"] 在真实
    // Classify 管线里会先判 TitleScreen（见下个用例），不是 Unknown。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("eFootball", 0.50, 0.50),
        w("实况足球", 0.50, 0.55),
        w("11.1.0.1", 0.50, 0.60),
    ]);
    assert_eq!(brain.classify(&o), PageKind::Watermark);
    assert!(is_watermark_page(&o));
    assert_eq!(brain.decide(&o), BotAction::Wait(3000));
}

#[test]
fn classify_csharp_watermark_fixture_is_title_screen() {
    // C# ReplayCutsceneSkipTests 的水印用例是直接调 Decide(Unknown, ...)，
    // 绕过了 Classify；真实管线里这帧按 C# Classify 顺序应判 TitleScreen
    //（词 ≤5、全 ASCII、含 footbal），与 Rust classify 一致。
    // 标题画面的宽限（TitleGrace）属于引擎层，不在 MatchBrain 内。
    let brain = MatchBrain::new();
    let o = obs(vec![w("eFootball", 0.50, 0.50), w("11.1.0.1", 0.50, 0.55)]);
    assert_eq!(brain.classify(&o), PageKind::TitleScreen);
}

#[test]
fn decide_has_confirm_replay_with_two_buttons_not_blind_confirm() {
    // 多按钮弹窗（两枚 btn_confirm）里即使带标题词，也不能盲按快跳：
    // MatchBrain 返回 Nothing，交给 PopupBrain 处理。
    let mut brain = brain_in_match();
    let o = obs_d(
        vec![w("精彩回放", 0.50, 0.30)],
        vec![det(2, 0.9, 0.42, 0.72), det(2, 0.9, 0.58, 0.72)],
    );
    assert_eq!(brain.classify(&o), PageKind::HasConfirm);
    assert_eq!(brain.decide(&o), BotAction::Nothing);
    let probes = ScreenProbes { has_pixels: true, ..Default::default() };
    assert_eq!(brain.decide_with_probes(&o, &probes), BotAction::Nothing);
}

#[test]
fn decide_has_confirm_cancel_word_moves_up_first() {
    // 单按钮弹窗带取消类字眼：先上移再 A（C# 旧规则），不是直接 Confirm。
    let mut brain = brain_in_match();
    let o = obs_d(
        vec![
            w("精彩回放", 0.50, 0.30),
            w("取消", 0.42, 0.72),
            w("确认", 0.58, 0.72),
        ],
        vec![det(2, 0.9, 0.58, 0.72)],
    );
    assert_eq!(brain.classify(&o), PageKind::HasConfirm);
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250)
    );
    // 下一拍打出队列里的 Confirm（上移+A 序列）。
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), v2_bot::popup_brain::ORDINARY_CONFIRM_WAIT_MS)
    );
}

#[test]
fn decide_in_match_skip_banner_presses_pause() {
    // 「跳过比赛」横幅走暂停键链路，不能被标题词快按吃掉。
    // Rust 无帧像素，绿勾核验按 C# frame==null 分支走词证据。
    let mut brain = brain_in_match();
    let o = obs(vec![w("0:57", 0.20, 0.06), w("跳过比赛", 0.86, 0.055)]);
    assert_eq!(brain.classify(&o), PageKind::InMatch);
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Start), 3000)
    );
}

#[test]
fn decide_in_match_skip_banner_toast_does_not_press_pause() {
    // 同位置的挑战目标提示 toast（带“累计进球”）：不可跳，不按暂停，回挂机节奏。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("0:57", 0.20, 0.06),
        w("跳过比赛", 0.86, 0.055),
        w("累计进球0/3个或以上", 0.86, 0.15),
    ]);
    assert_eq!(brain.decide(&o), BotAction::IdleTap);
}

#[test]
fn decide_in_match_grass_does_not_block_quick_advance() {
    // 回放/球场帧右上角是一整片草绿：C# 旧版 skipReady 只做像素核验会被误置，
    // 把 200ms 快通道静默关掉。Rust 里 skipReady 必须有「跳过比赛」词前提，
    // 且 Observation 根本没有像素输入，草绿在结构上就不可能误拦。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("下一步", 0.86, 0.92),
        w("FRA", 0.06, 0.055),
        w("38:28", 0.27, 0.055),
    ]);
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 200)
    );
}

#[test]
fn decide_in_match_real_match_frame_keeps_idle_tap() {
    // 真在踢（有比分框时钟、无任何回放/推进证据）：保持挂机节奏，不连点 A。
    let mut brain = brain_in_match();
    assert_eq!(brain.decide(&clock_obs()), BotAction::IdleTap);
}

/// 带草地探针的比赛帧决策：满屏草地 → 分类进 InMatch，对应 C# 直接传
/// MatchScreen.InMatch。没草地探针这些帧会分类进 Unknown（Unknown 分支本来就快按，
/// 测不出 InMatch 分支的新规则）。
fn decide_pitch(brain: &mut MatchBrain, o: &Observation) -> BotAction {
    brain.decide_with_probes(
        o,
        &ScreenProbes {
            pitch_like: true,
            ..Default::default()
        },
    )
}

// ---------------- 「比赛中无时钟时刻」快跳（v1.2.4 6ff2f69） ----------------

#[test]
fn decide_in_match_no_clock_no_overlay_taps_fast() {
    // 2026-12-04 用户重新划分了口径：有比赛 HUD（时钟/比分框）才是真在踢，走 1~4s
    // 随机点；无 HUD = 过场（入场分镜/庆祝/镜头切换），按 A 快跳。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("REAL MADRID", 0.30, 0.40),
        w("BARCELONA", 0.60, 0.40),
    ]);
    assert_eq!(
        decide_pitch(&mut brain, &o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 600)
    );
}

#[test]
fn decide_in_match_clock_lost_taps_fast() {
    // 实机 2026-11-25 那一帧的 OCR 形态：只有球员名/教练名/小图例，没有时钟、没有
    // 覆盖层按钮。2026-12-04 重新定口径后，这一帧归到「过场」而不是「真在踢」。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("Victor San Bartolomé", 0.56, 0.075),
        w("Deco", 0.10, 0.885),
        w("20", 0.10, 0.86),
        w("14", 0.80, 0.885),
    ]);
    assert_eq!(
        decide_pitch(&mut brain, &o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 600)
    );
}

#[test]
fn decide_in_match_no_clock_no_hud_few_words_taps_fast() {
    // 进球庆祝 / 中场过渡 / 开球前的球场全景：满屏草地，左上比分框整块不在，
    // 也没有跳过提示、推进键、回放标题词可读。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("Ettifaq", 0.50, 0.46),
        w("Al Nassr", 0.50, 0.54),
        w("Wembley", 0.50, 0.86),
    ]);
    assert_eq!(
        decide_pitch(&mut brain, &o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 600)
    );
}

#[test]
fn decide_in_match_clock_lost_but_score_row_alive_keeps_idle_tap() {
    // 2026-11-25 事故的回归：时钟读丢（全角冒号 / 整条漏读），但队名 + 比分数字排还在。
    // HasSplitHudRow 成立 → 这一屏仍有比赛 HUD → 不许走「无时钟」快跳，保持挂机节奏。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("FRA", 0.06, 0.055),
        w("ALB", 0.20, 0.055),
        w("1", 0.10, 0.13),
        w("0", 0.16, 0.13),
    ]);
    assert_eq!(decide_pitch(&mut brain, &o), BotAction::IdleTap);
}

#[test]
fn decide_in_match_zero_words_does_not_take_no_clock_fast_tap() {
    // 0 词（黑屏 / 捕获退化）：新判据要求词数 > 0，绝不按键。
    let mut brain = brain_in_match();
    let o = obs(vec![]);
    assert_eq!(decide_pitch(&mut brain, &o), BotAction::IdleTap);
}

#[test]
fn decide_in_match_stats_page_many_words_does_not_take_no_clock_fast_tap() {
    // 中场数据页：词数远超 8，不走「无时钟过场」这条（交标题词与既有路径）。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("统计一", 0.20, 0.20),
        w("统计二", 0.60, 0.20),
        w("统计三", 0.20, 0.26),
        w("统计四", 0.60, 0.26),
        w("统计五", 0.20, 0.32),
        w("统计六", 0.60, 0.32),
        w("统计七", 0.20, 0.38),
        w("统计八", 0.60, 0.38),
        w("统计九", 0.20, 0.44),
        w("统计十", 0.60, 0.44),
    ]);
    assert_eq!(decide_pitch(&mut brain, &o), BotAction::IdleTap);
}

#[test]
fn decide_in_match_timeout_escapes() {
    // 远超一场比赛时长仍停在比赛画面才 B 逃生（墙钟 30 分钟，B9：
    // 旧轮数口径在 Rust 拍速下 1~2 分钟就 B）；B 逃生后按 10 秒节奏节流，
    // 不每拍都 B（B 在比赛中是铲球）。
    let mut brain = brain_in_match();
    let o = clock_obs();
    assert_eq!(brain.decide(&o), BotAction::IdleTap);
    brain.advance_streak_clock(Duration::from_secs(31 * 60));
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2400)
    );
    // 紧接着下一拍仍在节流内：不 B，回到 IdleTap。
    assert_eq!(brain.decide(&o), BotAction::IdleTap);
    brain.advance_streak_clock(Duration::from_secs(11));
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2400)
    );
}

// ---------------- 其它分支（分类 + 决策对照） ----------------

#[test]
fn decide_main_menu_navigation_sequence() {
    // 主菜单复合导航：下×4、左×6、A，一拍一个动作。
    let mut brain = MatchBrain::new();
    let o = obs_d(vec![], vec![det(3, 0.9, 0.5, 0.5)]);
    assert_eq!(brain.classify(&o), PageKind::MainMenu);
    let actions = drive_all(&mut brain, &o, 4);
    assert_eq!(
        actions,
        vec![
            BotAction::DpadDown,
            BotAction::DpadDown,
            BotAction::DpadDown,
            BotAction::DpadDown,
        ]
    );
    let mut bottom = o.clone();
    bottom.words = vec![
        w("我的球队", 0.10, 0.76),
        w("比赛", 0.34, 0.76),
        w("任务", 0.56, 0.76),
    ];
    assert_eq!(brain.decide(&bottom), BotAction::DpadLeft);
    assert_eq!(drive_all(&mut brain, &o, 5), vec![BotAction::DpadLeft; 5]);
    assert_eq!(brain.decide(&o), BotAction::DpadRight);
    assert_eq!(brain.decide(&o), BotAction::Confirm.with_wait(3000));
}

#[test]
fn decide_match_hub_focus_moves_right_or_confirms() {
    let mut brain = MatchBrain::new();
    let hub = obs(vec![w("比赛", 0.20, 0.10), w("锦标赛", 0.40, 0.40)]);
    assert_eq!(brain.classify(&hub), PageKind::MatchHub);
    assert_eq!(
        brain.decide(&hub),
        BotAction::WaitAfter(Box::new(BotAction::DpadRight), 1500)
    );
    // 焦点在目标卡（读到“我的联赛”）才按 A，绝不盲按试进当前卡。
    let mut brain2 = MatchBrain::new();
    let focused = obs(vec![
        w("比赛", 0.20, 0.10),
        w("锦标赛", 0.40, 0.40),
        w("我的联赛", 0.50, 0.50),
    ]);
    assert_eq!(
        brain2.decide(&focused),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2500)
    );
}

#[test]
fn decide_key_match_and_purchase_dialogs_move_up_first() {
    let mut brain = MatchBrain::new();
    let key = obs(vec![w("关键比赛", 0.50, 0.30), w("OK", 0.50, 0.70)]);
    assert_eq!(brain.classify(&key), PageKind::KeyMatchDialog);
    assert_eq!(brain.decide(&key), BotAction::Wait(220));
    assert_eq!(brain.decide(&key), BotAction::Wait(220));

    let mut brain2 = MatchBrain::new();
    let buy = obs(vec![w("使用物品", 0.50, 0.30), w("取消", 0.50, 0.70)]);
    assert_eq!(brain2.classify(&buy), PageKind::PurchaseDialog);
    assert_eq!(
        brain2.decide(&buy),
        BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250)
    );
}

#[test]
fn decide_match_pause_win_or_back() {
    let mut brain = MatchBrain::new();
    let winnable = obs(vec![
        w("跳过比赛", 0.14, 0.13),
        w("比赛回放", 0.14, 0.35),
        w("对局获胜", 0.30, 0.20),
    ]);
    assert_eq!(brain.classify(&winnable), PageKind::MatchPause);
    assert_eq!(
        brain.decide(&winnable),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2600)
    );

    let mut brain2 = MatchBrain::new();
    let no_win = obs(vec![w("跳过比赛", 0.14, 0.13), w("比赛回放", 0.14, 0.35)]);
    assert_eq!(
        brain2.decide(&no_win),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2600)
    );
}

#[test]
fn isolated_back_detection_does_not_turn_loading_or_overlay_into_league() {
    for words in [vec![], vec![w("FPS 120 CPU 88 GPU 76", 0.5, 0.05)]] {
        let frame = obs_d(words, vec![det(1, 0.95, 0.10, 0.93)]);
        assert_ne!(MatchBrain::new().classify(&frame), PageKind::LeaguePage);
    }
}

#[test]
fn decide_menu_pages() {
    // 联赛主页 → Confirm；抽取页和未被购买场景接管的付款确认 → Back。
    let mut brain = MatchBrain::new();
    let league = obs(vec![w("前往比赛", 0.50, 0.50)]);
    assert_eq!(brain.classify(&league), PageKind::LeaguePage);
    assert_eq!(
        brain.decide(&league),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 1500)
    );

    let mut brain2 = MatchBrain::new();
    let gacha = obs(vec![w("有限次数抽取", 0.50, 0.30)]);
    assert_eq!(brain2.classify(&gacha), PageKind::GachaPage);
    assert_eq!(
        brain2.decide(&gacha),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2600)
    );

    let mut brain3 = MatchBrain::new();
    let pay = obs(vec![w("付款确认", 0.50, 0.30), w("取消", 0.50, 0.70)]);
    assert_eq!(brain3.classify(&pay), PageKind::PaymentConfirmDialog);
    assert_eq!(
        brain3.decide(&pay),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2600)
    );
}

#[test]
fn decide_league_page_other_module_evidence_waits() {
    // 联赛主页判进来了却读到周活动证据（对阵AI）：不盲按 A，先等。
    let mut brain = MatchBrain::new();
    let o = obs_d(vec![w("对阵AI", 0.30, 0.30)], vec![det(1, 0.9, 0.10, 0.90)]);
    assert_eq!(brain.classify(&o), PageKind::LeaguePage);
    assert_eq!(brain.decide(&o), BotAction::Wait(2500));
}

#[test]
fn decide_boot_splash_and_not_logged_in_login_nav() {
    // 标题页 / 未登录页：下→右→A 登录序列，一拍一个动作。
    let mut brain = MatchBrain::new();
    let boot = obs(vec![w("法律及隐私政策", 0.50, 0.90)]);
    assert_eq!(brain.classify(&boot), PageKind::BootSplash);
    let actions = drive_all(&mut brain, &boot, 3);
    assert_eq!(
        actions,
        vec![
            BotAction::DpadDown,
            BotAction::DpadRight,
            BotAction::WaitAfter(Box::new(BotAction::Confirm), 7500),
        ]
    );

    let mut brain2 = MatchBrain::new();
    let offline = obs(vec![w("未登录", 0.50, 0.30)]);
    assert_eq!(brain2.classify(&offline), PageKind::NotLoggedIn);
    assert_eq!(brain2.decide(&offline), BotAction::DpadDown);
}

#[test]
fn decide_start_fulltime_campaign_and_squad_pages() {
    let mut brain = MatchBrain::new();
    let start = obs(vec![w("球场", 0.50, 0.50), w("下一步", 0.50, 0.90)]);
    assert_eq!(brain.classify(&start), PageKind::MatchStartPage);
    assert_eq!(
        brain.decide(&start),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 3000)
    );

    let mut brain2 = MatchBrain::new();
    let full = obs(vec![w("全场", 0.62, 0.074), w("下一步", 0.86, 0.92)]);
    assert_eq!(brain2.classify(&full), PageKind::FullTime);
    assert_eq!(
        brain2.decide(&full),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 1200)
    );

    let mut brain3 = MatchBrain::new();
    let campaign = obs(vec![
        w("New Playing Style Campaign", 0.50, 0.10),
        w("继续", 0.50, 0.90),
    ]);
    assert_eq!(brain3.classify(&campaign), PageKind::CampaignGridPage);
    assert_eq!(
        brain3.decide(&campaign),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200)
    );

    let mut brain4 = MatchBrain::new();
    let squad = obs(vec![w("替补球员", 0.20, 0.30), w("整体实力", 0.80, 0.30)]);
    assert_eq!(brain4.classify(&squad), PageKind::LeagueSquadPage);
    assert_eq!(
        brain4.decide(&squad),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2500)
    );
}

#[test]
fn decide_history_and_info_pages_wait_once_then_back() {
    // 说明页 / 历史页：连测 1 轮再退，防过渡帧误判后误按 B。
    let mut brain = MatchBrain::new();
    let history = obs(vec![w("比赛历史", 0.50, 0.10), w("返回", 0.50, 0.90)]);
    assert_eq!(brain.classify(&history), PageKind::MatchHistory);
    assert_eq!(brain.decide(&history), BotAction::Wait(1200));
    assert_eq!(
        brain.decide(&history),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2500)
    );

    let mut brain2 = MatchBrain::new();
    let info = obs(vec![
        w("我的联赛", 0.50, 0.10),
        w("前往比赛", 0.50, 0.30),
        w("说明", 0.50, 0.50),
        w("规则", 0.50, 0.60),
        w("奖励", 0.50, 0.70),
    ]);
    let probes = ScreenProbes {
        mostly_light_page: true,
        ..Default::default()
    };
    assert_eq!(
        brain2.classify_with_probes(&info, &probes),
        PageKind::LeagueInfoPage
    );
    assert_eq!(
        brain2.decide_with_probes(&info, &probes),
        BotAction::Wait(1200)
    );
    assert_eq!(
        brain2.decide_with_probes(&info, &probes),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2500)
    );
}

#[test]
fn has_confirm_on_weekly_page_escapes_with_back() {
    // 用户 2026-12-05 实机：停在周活动卡片页（对阵AI/对阵玩家 页签 + 卡上
    // 「巡回活动 / 结束倒数 / 继续」，卡角绿勾被 YOLO 检成确认键）→ 判
    // HasConfirm → 旧逻辑一路 Confirm(2000)，20 秒一步没动。
    let frame = obs_d(
        vec![
            w("对阵AI", 0.36, 0.12),
            w("对阵玩家", 0.62, 0.12),
            w("巡回活动", 0.10, 0.26),
            w("结束倒数:4天16小时", 0.08, 0.40),
            w("继续", 0.16, 0.80),
            w("奖励", 0.07, 0.62),
            w("返回", 0.06, 0.92),
        ],
        vec![det(2, 0.9, 0.32, 0.24)],
    );
    let mut brain = MatchBrain::new();
    assert_eq!(brain.classify(&frame), PageKind::HasConfirm);
    // 首轮即 B 退出，不能落在 A 上。
    assert!(brain.decide(&frame).is_back());
}

#[test]
fn real_confirm_popup_still_confirms() {
    // 有弹窗语法（确定 + 取消）时仍按 A 推进，别被上面的逃生误伤。
    let frame = obs_d(
        vec![
            w("要覆盖目前的物品吗？", 0.50, 0.42),
            w("确定", 0.40, 0.60),
            w("取消", 0.60, 0.60),
        ],
        vec![det(2, 0.9, 0.40, 0.60)],
    );
    let mut brain = MatchBrain::new();
    let a = brain.decide(&frame);
    assert!(!a.is_back(), "真弹窗不该 B：{a:?}");
}


#[test]
fn ordinary_popup_queue_does_not_confirm_a_different_popup_with_the_same_buttons() {
    let popup = |title| obs_d(
        vec![
            w(title, 0.50, 0.35),
            w("确定", 0.50, 0.60),
            w("取消", 0.50, 0.72),
        ],
        vec![det(2, 0.9, 0.50, 0.60)],
    );
    let a = popup("物品选项");
    let b = popup("网络设置");
    let mut brain = MatchBrain::new();
    assert_eq!(brain.classify(&a), PageKind::HasConfirm);
    assert_eq!(brain.classify(&b), PageKind::HasConfirm);
    assert_eq!(brain.decide(&a), BotAction::DpadUp.with_wait(250));
    // B is observed before another arbiter decides what to do with it.
    brain.observe_page(PageKind::HasConfirm, &b);
    assert_eq!(brain.decide(&a), BotAction::DpadUp.with_wait(250));
    assert_eq!(brain.decide(&b), BotAction::DpadUp.with_wait(250));

    // Ordinary changes in OCR order or box coordinates are not a new dialog.
    let mut same_dialog = b.clone();
    same_dialog.words.reverse();
    same_dialog.words[0].x += 0.01;
    assert!(brain.decide(&same_dialog).is_confirm());
}

#[test]
fn pending_skip_confirmation_does_not_confirm_another_pause_screen() {
    let mut brain = brain_in_match();
    let skip = obs(vec![
        w("跳过比赛", 0.14, 0.13),
        w("比赛回放", 0.14, 0.35),
        w("确认跳过", 0.50, 0.50),
    ]);
    let pause = obs(vec![w("跳过比赛", 0.14, 0.13), w("比赛回放", 0.14, 0.35)]);
    assert_eq!(brain.classify(&skip), PageKind::MatchPause);
    assert_eq!(brain.classify(&pause), PageKind::MatchPause);
    assert_eq!(brain.decide(&skip), BotAction::DpadUp.with_wait(250));
    assert_eq!(brain.decide(&pause), BotAction::Back.with_wait(2600));
}

#[test]
fn unclaimed_payment_dialog_uses_back_even_if_pay_is_highlighted() {
    use v2_bot::popup_brain::PopupBrain;
    let engine = |active_purchase| {
        struct PurchaseScenario;
        impl v2_bot::Scenario for PurchaseScenario {
            fn id(&self) -> &'static str { "purchase-fixture" }
            fn reset(&mut self) {}
            fn step(&mut self, _: &Observation, _: &v2_core::AppConfig) -> BotAction {
                BotAction::Confirm
            }
        }
        let mut engine = v2_bot::engine::BotEngine::new(v2_core::AppConfig::default());
        if active_purchase {
            engine.register(Box::new(PurchaseScenario));
        }
        engine
    };
    for focus in ["购买", "取消"] {
        let mut payment = obs(vec![
            w("付款确认", 0.50, 0.35),
            w("购买", 0.50, 0.60),
            w("取消", 0.50, 0.72),
        ]);
        payment.popup_buttons = PopupBrain::find_buttons(&payment);
        assert_eq!(payment.popup_buttons.len(), 2);
        for b in &mut payment.popup_buttons {
            b.luma = if b.label == focus { 245 } else { 50 };
        }
        assert_eq!(engine(false).tick(&payment), BotAction::Back.with_wait(2600));
        assert!(engine(true).tick(&payment).is_confirm());
    }
}
