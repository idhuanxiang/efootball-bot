use super::bgra::*;
use super::league::*;
use super::weekly::*;
    use super::*;

    #[test]
    fn fused_central_fractions_match_independent_reference_on_odd_padded_frames() {
        let colors = [
            (240u8, 240u8, 240u8), (180, 240, 240), (20, 60, 20),
            (80, 100, 80), (80, 101, 80), (81, 100, 20), (20, 100, 81),
        ];
        for (w, h) in [(131usize, 107usize), (1280, 721)] {
            let stride = w * 4 + 12;
            let mut frame = Frame {
                w: w as u32, h: h as u32, stride: stride as u32,
                bgra: vec![0; stride * h], dbg: String::new(),
            };
            for y in 0..h {
                for x in 0..w {
                    let (b, g, r) = colors[(3 * x + 5 * y) % colors.len()];
                    let i = y * stride + x * 4;
                    frame.bgra[i..i + 4].copy_from_slice(&[b, g, r, 255]);
                }
            }

            let view = BgraView::from_frame(&frame).unwrap();
            let (x0, x1, y0, y1) = view.rect(0.15, 0.85, 0.15, 0.85);
            let (mut light, mut pitch, mut total) = (0u32, 0u32, 0u32);
            for y in (y0..y1).step_by(2) {
                for x in (x0..x1).step_by(2) {
                    let i = y * stride + x * 4;
                    let (b, g, r) = (
                        u16::from(frame.bgra[i]), u16::from(frame.bgra[i + 1]),
                        u16::from(frame.bgra[i + 2]),
                    );
                    light += u32::from(b.min(g).min(r) > 180);
                    // 1.25 = 5/4 exactly for all 8-bit operands, including ties.
                    pitch += u32::from(g > 60 && g * 4 > b * 5 && g * 4 > r * 5);
                    total += 1;
                }
            }
            let actual = central_light_and_pitch_shares(&view);
            assert_eq!(actual.0.to_bits(), (light as f32 / total as f32).to_bits());
            assert_eq!(actual.1.to_bits(), (pitch as f32 / total as f32).to_bits());
        }
    }

    fn solid_frame(w: u32, h: u32, b: u8, g: u8, r: u8) -> Frame {
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for px in bgra.as_chunks_mut::<4>().0 {
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = 255;
        }
        Frame {
            w,
            h,
            stride: w * 4,
            bgra,
            dbg: String::new(),
        }
    }

    // 单测辅助：8 参数是图元涂色最直接的写法，允许。
    #[allow(clippy::too_many_arguments)]
    fn paint_rect(frame: &mut Frame, x0: f64, x1: f64, y0: f64, y1: f64, b: u8, g: u8, r: u8) {
        let w = frame.w as usize;
        let h = frame.h as usize;
        let xa = (w as f64 * x0) as usize;
        let xb = (w as f64 * x1) as usize;
        let ya = (h as f64 * y0) as usize;
        let yb = (h as f64 * y1) as usize;
        for y in ya..yb.min(h) {
            for x in xa..xb.min(w) {
                let i = (y * w + x) * 4;
                frame.bgra[i] = b;
                frame.bgra[i + 1] = g;
                frame.bgra[i + 2] = r;
            }
        }
    }

    #[test]
    fn only_the_white_exchange_card_is_selected_even_without_its_ocr_label() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let word = |text: &str, x, y| Word { text: text.into(), x, y, w: 0.04, h: 0.03, score: 0.9 };
        let anchors = [word("前往比赛", 0.10, 0.23), word("赛程表", 0.08, 0.36),
            word("赛季纪录", 0.40, 0.555)];
        for (name, expected) in [
            ("user_focus_points.png", Some(LeaguePurchaseFocus::Points)),
            ("focus_state_4.png", Some(LeaguePurchaseFocus::Points)),
            ("user_focus_season.png", None),
            ("user_focus_schedule.png", None),
            ("user_focus_go.png", None),
        ] {
            let path = root.join("tests/EfootballBot.Tests/TestData").join(name);
            let (bgra, w, h) = v2_vision::load_image_bgra(&path).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let view = BgraView::from_frame(&frame).unwrap();
            assert_eq!(league_purchase_focus(&view, &anchors), expected, "{name}");
            assert_eq!(league_purchase_focus(&view, &anchors[..2]), None, "{name} without anchors");
        }
    }

    #[test]
    fn league_purchase_schedule_outline_tolerates_small_viewport_offsets() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let fixtures = repo.join("tests/EfootballBot.Tests/TestData");
        for (name, expected) in [
            ("user_focus_schedule.png", Some(LeaguePurchaseFocus::Schedule)),
            ("focus_state_3.png", Some(LeaguePurchaseFocus::Schedule)),
            ("user_focus_points.png", Some(LeaguePurchaseFocus::Points)),
            ("focus_state_4.png", Some(LeaguePurchaseFocus::Points)),
        ] {
            let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join(name)).unwrap();
            let stride = w * 4;
            let word = |text: &str, x, y| Word { text: text.into(), x, y, w: 0.04, h: 0.03, score: 0.9 };
            for shift in [-8_isize, 0, 8] {
                let mut shifted = vec![0; bgra.len()];
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let from_x = x as isize - shift;
                        if (0..w as isize).contains(&from_x) {
                            let (from, to) = (y * stride as usize + from_x as usize * 4, y * stride as usize + x * 4);
                            shifted[to..to + 4].copy_from_slice(&bgra[from..from + 4]);
                        }
                    }
                }
                let dx = shift as f32 / w as f32;
                let frame = Frame { bgra: shifted, w, h, stride, dbg: String::new() };
                let words = [
                    word("前往比赛", 0.10 + dx, 0.23),
                    word("赛程表", 0.08 + dx, 0.36),
                    word("兑换积分", 0.39 + dx, 0.37),
                ];
                assert_eq!(league_purchase_focus(&BgraView::from_frame(&frame).unwrap(), &words),
                    expected, "{name} offset {shift}");
            }
        }
    }

    #[test]
    fn league_info_icon_fallback_recovers_shift_without_confusing_other_tiles() {
        use LeaguePurchaseFocus::*;
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/EfootballBot.Tests/TestData");
        for (index, (suffix, expected)) in [
            ("go", Go), ("i", InfoIcon), ("schedule", Schedule), ("points", Points),
            ("season", Record), ("advice", Advice), ("info", Info),
        ].into_iter().enumerate() {
            for name in [format!("focus_state_{}.png", index + 1), format!("user_focus_{suffix}.png")] {
                let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join(&name)).unwrap();
                for dx in [-12_isize, -8, 0, 8, 12] {
                    let stride = w as usize * 4;
                    let mut shifted = vec![0; bgra.len()];
                    for y in 0..h as usize {
                        let (src, dst) = if dx >= 0 { (0, dx as usize * 4) } else { (dx.unsigned_abs() * 4, 0) };
                        let len = stride - dx.unsigned_abs() * 4;
                        shifted[y*stride+dst..y*stride+dst+len]
                            .copy_from_slice(&bgra[y*stride+src..y*stride+src+len]);
                    }
                    let x = dx as f32 / w as f32;
                    let word = |text: &str, wx, wy| Word {
                        text: text.into(), x: wx + x, y: wy, w: 0.04, h: 0.03, score: 0.9
                    };
                    let words = [word("前往比赛",0.10,0.23),word("赛程表",0.08,0.36),
                        word("兑换积分",0.39,0.37),word("赛季纪录",0.40,0.555),
                        word("建议",0.39,0.74),word("赛事信息",0.09,0.74)];
                    let frame = Frame { w, h, stride: w * 4, bgra: shifted, dbg: String::new() };
                    let v = BgraView::from_frame(&frame).unwrap();
                    assert_eq!(league_purchase_focus(&v, &words), Some(expected), "{name} offset {dx}");
                    if expected == InfoIcon {
                        assert_eq!(league_purchase_focus(&v, &words[..2]), None, "{name} missing OCR anchor");
                    }
                }
            }
        }
        // An isolated white patch is not the actual cyan i glyph.
        let words = [
            Word { text: "前往比赛".into(), x: 0.10, y: 0.23, w: 0.04, h: 0.03, score: 0.9 },
            Word { text: "赛程表".into(), x: 0.08, y: 0.36, w: 0.04, h: 0.03, score: 0.9 },
            Word { text: "兑换积分".into(), x: 0.39, y: 0.37, w: 0.04, h: 0.03, score: 0.9 },
        ];
        // Shift the patch away from the original sparse sample, so only
        // the fallback could claim it.
        let mut shifted = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut shifted, 0.252, 0.322, 0.185, 0.306, 255, 255, 255);
        assert_eq!(league_purchase_focus(&BgraView::from_frame(&shifted).unwrap(), &words), None);
    }

    #[test]
    fn league_points_highlight_is_relative_to_the_two_cards() {
        use LeaguePointsFocus::*;
        let w = |text: &str, x: f32, y: f32| Word {
            text: text.to_string(), x, y, w: 0.12, h: 0.04, score: 0.9
        };
        let words = [w("我的联赛积分",0.09,0.11),w("租借球员",0.09,0.42),
            w("我的联赛物品",0.40,0.42)];
        for (width,height) in [(1280,720),(640,360)] {
            let mut f=solid_frame(width,height,0,0,0);
            paint_rect(&mut f,0.07,0.35,0.27,0.88,250,250,250);
            paint_rect(&mut f,0.38,0.67,0.27,0.88,48,48,48);
            assert_eq!(league_points_focus(&BgraView::from_frame(&f).unwrap(),&words),Some(Loan));
            paint_rect(&mut f,0.07,0.35,0.27,0.88,48,48,48);
            paint_rect(&mut f,0.38,0.67,0.27,0.88,250,250,250);
            assert_eq!(league_points_focus(&BgraView::from_frame(&f).unwrap(),&words),Some(Items));
            let view = BgraView::from_frame(&f).unwrap();
            assert_eq!(league_points_focus(&view,&words[1..]),None);
            let partial = [words[0].clone(), w("我的联赛 物品",0.40,0.42)];
            assert_eq!(league_points_focus(&view, &partial),Some(Items));
            assert_eq!(league_points_focus(&view, &words[..2]), None);
            let duplicate = [words[0].clone(), words[1].clone(), words[1].clone(), words[2].clone()];
            assert_eq!(league_points_focus(&view, &duplicate), None);
            let mut narrow = solid_frame(width,height,48,48,48);
            paint_rect(&mut narrow,0.41,0.51,0.52,0.67,250,250,250);
            assert_eq!(league_points_focus(&BgraView::from_frame(&narrow).unwrap(), &partial), None);
            paint_rect(&mut f,0.07,0.35,0.27,0.88,245,245,245);
            assert_eq!(league_points_focus(&BgraView::from_frame(&f).unwrap(),&words),None);
        }
    }

    #[test]
    fn experience_dictionary_requires_one_explicit_multiplier() {
        for text in ["经验值×4", "经验值4×", "Exp.经验值：４Ｘ", "经验值4倍"] {
            assert_eq!(exp_row(text), Some(6), "{text}");
        }
        assert_eq!(exp_row("Exp.经验值3x有效场数5场"), Some(5));
        assert_eq!(exp_row("Exp.有效场数5场经验值4x"), Some(6));
        for text in ["经验值4x有效场数5场3x", "经验值4", "经验值4x3x", "经验值×40", "经验值", "9,000"] {
            assert_eq!(exp_row(text), None, "{text}");
        }
    }

    #[test]
    fn league_item_focus_distinguishes_label_from_highlight_and_checks_in_use() {
        let mut f=solid_frame(1280,720,0,0,0);
        let w=|text:&str,x:f32,y:f32|Word{text:text.into(),x,y,w:0.11,h:0.031,score:0.9};
        let mut words=vec![w("我的联赛物品",0.14,0.09),w("状态:普通+",0.22,0.26),
            w("Exp.",0.15,0.52),w("经验值:3X",0.22,0.52),
            w("Exp.",0.15,0.68),w("经验值:4x",0.22,0.68)];
        paint_rect(&mut f,0.12,0.87,0.49,0.62,254,254,254);
        assert_eq!(league_item_focus(&BgraView::from_frame(&f).unwrap(),&words),
            Some(LeagueItemFocus { row:5,in_use:false }));
        paint_rect(&mut f,0.12,0.87,0.49,0.62,48,48,48);
        paint_rect(&mut f,0.12,0.87,0.65,0.78,254,254,254);
        words.push(w("使用中",0.76,0.69));
        assert_eq!(league_item_focus(&BgraView::from_frame(&f).unwrap(),&words),
            Some(LeagueItemFocus { row:6,in_use:true }));
        paint_rect(&mut f,0.12,0.87,0.49,0.62,254,254,254);
        assert_eq!(league_item_focus(&BgraView::from_frame(&f).unwrap(),&words),None);
    }


    #[test]
    fn league_exp_reread_requires_a_unique_white_row_and_verified_state() {
        let mut frame = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut frame, 0.125, 0.875, 0.68, 0.84, 254, 254, 254);
        let check = |frame: &Frame, label: &str, state: &str| {
            let mut calls = 0;
            recover_league_exp_focus(frame, &[], |crop, review| {
                if review { return None; }
                calls += 1;
                assert!((22..55).contains(&crop.h));
                let text = if calls == 1 {
                    assert!((220..240).contains(&crop.w));
                    label
                } else {
                    assert!((130..145).contains(&crop.w));
                    state
                };
                Some(Word { text: text.into(), x: 0.0, y: 0.0, w: 1.0, h: 1.0, score: 0.0 })
            })
        };
        assert_eq!(check(&frame, "经验值：４ｘ", "9,000"), Some((6, Some(false))));
        assert_eq!(check(&frame, "经验值：2x", "3,000"), Some((4, Some(false))));
        assert_eq!(check(&frame, "经验值：4x", "使用中"), Some((6, Some(true))));
        assert_eq!(check(&frame, "经验值", "9,000"), None);
        assert_eq!(check(&frame, "经验值：4x", ""), Some((6, None)));
        let second_opinion = |first: &str, score| {
            recover_league_exp_focus(&frame, &[], |_, review| Some(Word {
                text: if review { "经验值4x" } else { first }.into(),
                x: 0., y: 0., w: 1., h: 1., score: if review { score } else { 0.82 },
            }))
        };
        assert_eq!(second_opinion("经验值3x", 0.99), None);
        assert_eq!(second_opinion("经验值", 0.90), None);
        assert_eq!(second_opinion("经验值", 0.99), Some((6, None)));
        paint_rect(&mut frame, 0.125, 0.875, 0.51, 0.67, 254, 254, 254);
        assert_eq!(check(&frame, "经验值：4x", "9,000"), None);
    }

    #[test]
    fn league_exp_reread_recovers_status_rows_for_direction_only() {
        let mut frame = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut frame, 0.125, 0.875, 0.68, 0.84, 254, 254, 254);
        for (label, row) in [("状态:普通+", 1), ("状态:好+", 2), ("状态:杰出", 3)] {
            let word = Word { text: label.into(), x: 0.23, y: 0.73, w: 0.10, h: 0.03, score: 0.98 };
            assert_eq!(recover_league_exp_focus(&frame, &[word], |_, _| None), Some((row, None)));
            assert_eq!(recover_league_exp_focus(&frame, &[], |_, _| Some(Word {
                text: label.into(), x: 0., y: 0., w: 1., h: 1., score: 0.98,
            })), Some((row, None)));
        }
        let ambiguous = Word { text: "状态:杰出经验值4x".into(), x: 0.23, y: 0.73, w: 0.10, h: 0.03, score: 0.98 };
        assert_eq!(recover_league_exp_focus(&frame, &[ambiguous], |_, _| None), None);
        paint_rect(&mut frame, 0.125, 0.875, 0.51, 0.67, 254, 254, 254);
        assert_eq!(recover_league_exp_focus(&frame, &[], |_, _| Some(Word {
            text: "状态:杰出".into(), x: 0., y: 0., w: 1., h: 1., score: 0.98,
        })), None);
    }

    #[test]
    fn green_pitch_frame_is_pitch_like_and_dark_field_fallback() {
        // 亮草地：G 120, R 40, B 40。
        let f = solid_frame(640, 360, 40, 120, 40);
        let p = compute_screen_probes(&f, &[]);
        assert!(p.pitch_like);
        assert!(p.pitch_share > 0.9);
        assert!(!p.mostly_light_page);
        // 暗场：RGB(18,21,11)——亮草判据全灭，暗场兜底认得出。
        let dark = solid_frame(640, 360, 11, 21, 18);
        let p2 = compute_screen_probes(&dark, &[]);
        assert!(p2.pitch_like);
        assert!(p2.dark_pitch_share > 0.9);
        // 深色菜单底：不认草地。
        let menu = solid_frame(640, 360, 20, 25, 30);
        let p3 = compute_screen_probes(&menu, &[]);
        assert!(!p3.pitch_like);
    }

    #[test]
    fn light_page_and_corner_and_blue_button() {
        let mut f = solid_frame(640, 360, 0, 0, 0);
        // 中央白底。
        paint_rect(&mut f, 0.2, 0.8, 0.2, 0.8, 240, 240, 240);
        // 右上角内容。
        paint_rect(&mut f, 0.85, 0.95, 0.08, 0.15, 100, 100, 100);
        // 右下蓝按钮 (B 200, G 100, R 30)。
        paint_rect(&mut f, 0.8, 0.95, 0.88, 0.95, 200, 100, 30);
        let p = compute_screen_probes(&f, &[]);
        assert!(p.mostly_light_page, "light={}", p.light_share);
        assert!(p.top_right_has_content, "corner={}", p.corner_content_share);
        assert!(p.blue_advance_button, "blue={}", p.blue_share);
        // 全黑帧：三项全否。
        let black = solid_frame(640, 360, 0, 0, 0);
        let pb = compute_screen_probes(&black, &[]);
        assert!(!pb.top_right_has_content);
        assert!(!pb.mostly_light_page);
        assert!(!pb.blue_advance_button);
        assert!(!pb.dialog_panel_on_black);
    }

    #[test]
    fn dialog_panel_on_black_matches_synthetic_panel() {
        // 黑底 + 居中浅灰面板（x 0.25~0.75, y 0.25~0.75，亮度 220）。
        let mut f = solid_frame(640, 360, 0, 0, 0);
        paint_rect(&mut f, 0.25, 0.75, 0.25, 0.75, 220, 220, 220);
        assert!(is_dialog_panel_on_black(&f));
        // 全亮页不是弹窗版式。
        let bright = solid_frame(640, 360, 220, 220, 220);
        assert!(!is_dialog_panel_on_black(&bright));
    }

    #[test]
    fn skip_banner_green_fixed_and_adaptive_windows() {
        // 固定窗绿勾：G 180, R 40, B 40。
        let mut f = solid_frame(640, 360, 40, 40, 40);
        paint_rect(&mut f, 0.94, 0.98, 0.03, 0.08, 40, 180, 40);
        assert!(skip_banner_has_check(&f, &[]));
        // 无绿：不通过。
        let plain = solid_frame(640, 360, 40, 120, 40);
        // 注意：整帧草绿时固定窗也绿——与 C# 一致（固定窗只看绿像素，
        // 词前提由调用方 skip_ready 保证）。
        assert!(skip_banner_has_check(&plain, &[]));
        let dark = solid_frame(640, 360, 10, 10, 10);
        assert!(!skip_banner_has_check(&dark, &[]));
    }

    #[test]
    fn region_counts_and_area_factor() {
        let mut f = solid_frame(640, 360, 40, 180, 40);
        // 640×360 相对 1280×720 面积比 4.0。
        assert!((area_factor(640, 360) - 4.0).abs() < 1e-9);
        assert_eq!(to_reference(10, 1280, 720), 10);
        assert_eq!(to_reference(10, 640, 360), 40);
        let g = count_green(&f, 0.0, 1.0, 0.0, 1.0);
        assert!(g > 0);
        assert_eq!(count_red(&f, 0.0, 1.0, 0.0, 1.0), 0);
        assert_eq!(median_luma(&f, 0.0, 1.0, 0.0, 1.0), 86);
        paint_rect(&mut f, 0.4, 0.6, 0.4, 0.6, 200, 30, 30);
        assert!(count_blue(&f, 0.4, 0.6, 0.4, 0.6) > 0);
    }

    #[test]
    fn band_luma_and_accent_share() {
        // 白底按钮词 vs 青蓝填充按钮词。
        let mut f = solid_frame(640, 360, 20, 20, 20);
        paint_rect(&mut f, 0.4, 0.6, 0.45, 0.55, 245, 245, 245);
        let w = Word {
            text: "确定".to_string(),
            x: 0.45,
            y: 0.47,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        };
        assert!(band_luma(&f, &w) > 200);
        assert!(accent_share(&f, &w) < 0.05);
        paint_rect(&mut f, 0.4, 0.6, 0.45, 0.55, 243, 150, 33);
        assert!(accent_share(&f, &w) > 0.5);
    }

    #[test]
    fn conflicting_border_cannot_override_the_recorded_weekly_geometry() {
        let (best, peak, gap) = hub_protrusion_candidate([0, 8, 0]);
        assert!(hub_focus_conflicts(best, peak, gap, Some(0)));
        assert!(!hub_focus_conflicts(best, peak, gap, Some(1)));
        assert!(!hub_focus_conflicts(0, 3, 3, Some(1)));
    }

    #[test]
    fn weekly_tab_needs_fill_not_scattered_title_strokes() {
        for (x, expected) in [(0.395, WeeklyListFocus::AiTab), (0.602, WeeklyListFocus::PlayersTab)] {
            let mut frame = solid_frame(1280, 720, 30, 30, 30);
            let focus = |f: &Frame| weekly_list_focus(&BgraView::from_frame(f).unwrap(), f);
            paint_rect(&mut frame, x - 0.05, x - 0.04, 0.095, 0.104, 255, 255, 255);
            paint_rect(&mut frame, x + 0.05, x + 0.06, 0.084, 0.104, 255, 255, 255);
            assert_eq!(focus(&frame), WeeklyListFocus::Unknown);
            paint_rect(&mut frame, x - 0.08, x + 0.08, 0.05, 0.11, 255, 255, 255);
            assert_eq!(focus(&frame), expected);
        }
    }

    #[test]
    fn weekly_tab_and_card_focus_are_distinct_on_repository_frames() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/EfootballBot.Tests/TestData/weekly");
        for (file, expected) in [
            ("weekly_events_list.png", WeeklyListFocus::AiTab),
            ("weekly_events_list_1029.png", WeeklyListFocus::AiCard),
            ("weekly_events_list_vsplayers.png", WeeklyListFocus::PlayersCard),
            ("weekly_list_greencheck.png", WeeklyListFocus::AiCard),
        ] {
            let (bgra, w, h) = v2_vision::load_image_bgra(&root.join(file)).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let v = BgraView::from_frame(&frame).unwrap();
            assert_eq!(weekly_list_focus(&v, &frame), expected, "{file}");
            if expected == WeeklyListFocus::AiCard {
                assert_eq!(weekly_list_card_edge(&v, &frame), Some(0), "{file}");
                let position = weekly_list_position(&v, &frame).unwrap();
                assert_eq!(position.column, 0, "{file}");
                assert_eq!(position.distance(position), 0);
                assert!(position.art.iter().any(|&value| value > 40), "{file}");
            }
        }
    }

    #[test]
    fn focused_slot_protrusion() {
        // 第 2 格上方横带亮（聚焦卡凸出），其余格黑。
        let mut f = solid_frame(640, 360, 0, 0, 0);
        paint_rect(&mut f, 0.40, 0.60, 0.15, 0.18, 200, 200, 200);
        assert_eq!(find_focused_slot(&f), Some(1));
        // 全黑：判不出。
        let black = solid_frame(640, 360, 0, 0, 0);
        assert_eq!(find_focused_slot(&black), None);
    }

    #[test]
    fn weekly_hub_dark_outline_beats_bright_poster_and_requires_both_edges() {
        let mut frame = solid_frame(640, 360, 0, 0, 0);
        // Bright poster detail is not the raised outline.
        paint_rect(&mut frame, 0.05, 0.065, 0.23, 0.70, 250, 250, 250);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (Some(0), false));
        // Dark, continuous upper and lower outlines mark the middle tile.
        paint_rect(&mut frame, 0.37, 0.63, 0.166, 0.171, 75, 75, 75);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (None, true));
        paint_rect(&mut frame, 0.37, 0.63, 0.875, 0.880, 75, 75, 75);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (Some(1), false));
        paint_rect(&mut frame, 0.67, 0.93, 0.166, 0.171, 75, 75, 75);
        paint_rect(&mut frame, 0.67, 0.93, 0.875, 0.880, 75, 75, 75);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (None, true));
    }

    #[test]
    fn hub_focus_rechecks_a_false_sampled_highlight() {
        let mut frame = solid_frame(640, 360, 0, 0, 0);
        // A sparse pattern exactly on the 2px sample grid reads 11% sampled,
        // but measures below the C# threshold when all pixels are included.
        for y in (50..68).step_by(2) {
            for x in (416..438).step_by(2) {
                let offset = y * frame.stride as usize + x * 4;
                frame.bgra[offset..offset + 3].fill(200);
            }
        }
        assert_eq!(hub_protrusion_bands(&frame, 2), [0, 0, 11]);
        let (slot, diag, retry) = inspect_hub_focus(&frame);
        assert_eq!(slot, None);
        assert!(retry && diag.contains("protrusion_exact"), "{diag}");
    }

    #[test]
    fn hub_focus_keeps_a_clear_focus_without_exact_scan() {
        let mut frame = solid_frame(640, 360, 0, 0, 0);
        paint_rect(&mut frame, 0.40, 0.60, 0.15, 0.18, 200, 200, 200);
        let (slot, diag, retry) = inspect_hub_focus(&frame);
        assert_eq!(slot, Some(1));
        assert!(!retry && !diag.contains("exact"));
    }

    #[test]
    fn swap_ability_badge_orange_ring() {
        // 橙圈 (B 30, G 150, R 230) 铺满徽标窗 → 有徽标。
        let mut f = solid_frame(1280, 720, 20, 20, 20);
        paint_rect(&mut f, 0.55, 0.66, 0.395, 0.475, 30, 150, 230);
        let p = compute_screen_probes(&f, &[]);
        assert!(p.swap.has_ability_point_badge);
        assert!(p.swap.ability_badge_pixels >= ABILITY_BADGE_MIN_PIXELS);
        // 只有 13×7 像素小橙块（91 < 150）→ 无徽标。
        let mut small = solid_frame(1280, 720, 20, 20, 20);
        paint_rect(&mut small, 0.58, 0.59, 0.42, 0.43, 30, 150, 230);
        let p2 = compute_screen_probes(&small, &[]);
        assert!(!p2.swap.has_ability_point_badge);
        // 白字 0（无橙圈）→ 无徽标。
        let plain = solid_frame(1280, 720, 20, 20, 20);
        assert!(
            !compute_screen_probes(&plain, &[])
                .swap
                .has_ability_point_badge
        );
    }

    #[test]
    fn swap_first_bright_card_index() {
        // 暗灰底（均值亮度 40 ≥ 8）：第 1 行第 2 张亮卡 → 下标 1。
        let mut f = solid_frame(1280, 720, 40, 40, 40);
        paint_rect(&mut f, 0.26, 0.32, 0.25, 0.34, 220, 220, 220);
        assert_eq!(first_bright_card(&f, &[]), 1);
        // 只亮第 3 行第 1 张 → 下标 10。
        let mut g = solid_frame(1280, 720, 40, 40, 40);
        paint_rect(&mut g, 0.14, 0.20, 0.57, 0.65, 220, 220, 220);
        assert_eq!(first_bright_card(&g, &[]), 10);
        // 全暗但帧不黑 → -1（等一帧重探）。
        let dark = solid_frame(1280, 720, 40, 40, 40);
        assert_eq!(first_bright_card(&dark, &[]), -1);
        // 全黑帧 → 0（探针不可用）。
        let black = solid_frame(1280, 720, 0, 0, 0);
        assert_eq!(first_bright_card(&black, &[]), 0);
    }

    #[test]
    fn swap_bench_columns_from_name_row() {
        // 名字行 5 个词 → 动态列心；第 3 列亮卡 → 下标 2。
        let names = ["Alpha", "Bravo", "Charlie", "Delta", "Echo"];
        let centers = [0.15, 0.27, 0.39, 0.51, 0.63];
        let words: Vec<Word> = names
            .iter()
            .zip(centers)
            .map(|(t, cx)| Word {
                text: (*t).to_string(),
                x: (cx - 0.03) as f32,
                y: 0.295,
                w: 0.06,
                h: 0.03,
                score: 0.9,
            })
            .collect();
        let got = bench_column_centers(&words);
        assert_eq!(got.len(), 5);
        for (a, b) in got.iter().zip(centers) {
            assert!((a - b).abs() < 1e-6);
        }
        let mut f = solid_frame(1280, 720, 40, 40, 40);
        paint_rect(&mut f, 0.36, 0.42, 0.25, 0.34, 220, 220, 220);
        assert_eq!(first_bright_card(&f, &words), 2);
        // 名字词不足 3 组 → 空，调用方退回固定列。
        assert!(bench_column_centers(&words[..2]).is_empty());
    }

    #[test]
    fn swap_overall_rating_blue_check() {
        let head = Word {
            text: "整体评价".to_string(),
            x: 0.5,
            y: 0.30,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        };
        let words = vec![head];
        // 行右端亮蓝 (B 243, G 155, R 33) → 已勾。
        let mut f = solid_frame(1280, 720, 20, 20, 20);
        paint_rect(&mut f, 0.93, 0.985, 0.30, 0.33, 243, 155, 33);
        assert!(overall_rating_checked(&f, &words));
        // 无蓝勾 → 未勾。
        let plain = solid_frame(1280, 720, 20, 20, 20);
        assert!(!overall_rating_checked(&plain, &words));
        // 无标签词 → 读不出。
        assert!(!overall_rating_checked(&f, &[]));
    }

    #[test]
    fn swap_sort_arrow_direction() {
        // 上半宽亮带 + 下半窄亮带 → ↑。
        let mut up = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut up, 0.93, 0.97, 0.05, 0.10, 200, 200, 200);
        paint_rect(&mut up, 0.945, 0.955, 0.15, 0.18, 200, 200, 200);
        assert_eq!(sort_arrow_up(&up), Some(true));
        // 反过来 → ↓。
        let mut down = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut down, 0.945, 0.955, 0.05, 0.08, 200, 200, 200);
        paint_rect(&mut down, 0.93, 0.97, 0.14, 0.19, 200, 200, 200);
        assert_eq!(sort_arrow_up(&down), Some(false));
        // 空帧 → 读不出。
        let black = solid_frame(1280, 720, 0, 0, 0);
        assert_eq!(sort_arrow_up(&black), None);
        let p = compute_screen_probes(&up, &[]);
        assert_eq!(p.swap.sort_arrow_up, Some(true));
        assert!(p.swap.sort_arrow_diag.2 >= SORT_ARROW_MIN_TOTAL);
    }

    /// 200ms 心跳预算：全量探针（`compute_screen_probes` + 焦点格 + 弹窗
    /// 亮度/青蓝）在 1280×720 帧上的耗时上界。2px 步进全量约 40 万次
    /// 像素访问，release 下实测约 0.6ms；断言 50ms 上界，留 80 倍以上余量，
    /// 探针加入后 tick 仍保持约 200ms 节拍、动作不被饿死。
    #[test]
    fn probe_cost_stays_within_heartbeat_budget() {
        use std::time::Instant;
        let mut f = solid_frame(1280, 720, 30, 120, 40);
        paint_rect(&mut f, 0.80, 1.00, 0.06, 0.18, 200, 200, 200);
        paint_rect(&mut f, 0.72, 1.00, 0.85, 0.965, 60, 120, 220);
        let words = vec![Word {
            text: "下一步".to_string(),
            x: 0.80,
            y: 0.85,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        }];
        // 预热一次（分配/缓存热身），再计时 5 次取最慢值。
        let _ = compute_screen_probes(&f, &words);
        let mut worst = std::time::Duration::ZERO;
        for _ in 0..5 {
            let t = Instant::now();
            let p = compute_screen_probes(&f, &words);
            let _ = find_focused_slot(&f);
            let _ = band_luma(&f, &words[0]);
            let _ = accent_share(&f, &words[0]);
            assert!(p.pitch_like);
            worst = worst.max(t.elapsed());
        }
        eprintln!("probe worst of 5 runs: {worst:?} (budget 50ms)");
        assert!(
            worst < std::time::Duration::from_millis(50),
            "探针单帧耗时 {worst:?} 超过 50ms 预算"
        );
    }

    #[test]
    fn weekly_green_check_probes_detect_card_and_main_reward_badges() {
        let mut list_frame = solid_frame(1280, 720, 20, 20, 20);
        // 槽位 0 与槽位 2 右上角绘绿色徽章（G>100 且比 R/B 高 40+）。
        paint_rect(&mut list_frame, 0.300, 0.340, 0.170, 0.240, 40, 210, 40);
        paint_rect(&mut list_frame, 0.890, 0.930, 0.170, 0.240, 40, 210, 40);
        let checks = weekly_card_green_checks(&list_frame);
        assert_eq!(checks, [true, false, true, false]);

        let mut home_frame = solid_frame(1280, 720, 20, 20, 20);
        assert!(!weekly_main_reward_green_check(&home_frame));
        paint_rect(&mut home_frame, 0.925, 0.960, 0.640, 0.700, 40, 210, 40);
        assert!(weekly_main_reward_green_check(&home_frame));

        let p_list = compute_screen_probes(&list_frame, &[]);
        assert_eq!(p_list.weekly_card_green_checks, [true, false, true, false]);
        let p_home = compute_screen_probes(&home_frame, &[]);
        assert!(p_home.weekly_main_reward_green_check);
    }

    #[test]
    fn stud_empty_skill_slot_scales_and_rejects_solid_blue_band() {
        // 720p normal blue "+" icon inside slot 0.
        let mut f720 = solid_frame(1280, 720, 20, 20, 20);
        paint_rect(&mut f720, 0.568, 0.580, 0.285, 0.315, 220, 150, 40);
        assert!(stud_has_empty_skill_slot_pixels(&f720));

        // 1080p equivalent blue "+" icon scales correctly to 720p reference.
        let mut f1080 = solid_frame(1920, 1080, 20, 20, 20);
        paint_rect(&mut f1080, 0.568, 0.580, 0.285, 0.315, 220, 150, 40);
        assert!(stud_has_empty_skill_slot_pixels(&f1080));

        // Solid blue banner filling the entire slot region must be rejected (> 2500 ref px).
        let mut solid_blue = solid_frame(1280, 720, 220, 150, 40);
        assert!(!stud_has_empty_skill_slot_pixels(&solid_blue));
        // Dark screen with no blue "+".
        paint_rect(&mut solid_blue, 0.0, 1.0, 0.0, 1.0, 20, 20, 20);
        assert!(!stud_has_empty_skill_slot_pixels(&solid_blue));
    }

    #[test]
    fn frame_luma_grid_and_motion_mad_detect_cutscene_movement() {
        let a = solid_frame(1280, 720, 30, 30, 30);
        let b = solid_frame(1280, 720, 30, 30, 30);
        let c = solid_frame(1280, 720, 60, 60, 60);
        let ga = frame_luma_grid(&a).expect("grid a");
        let gb = frame_luma_grid(&b).expect("grid b");
        let gc = frame_luma_grid(&c).expect("grid c");
        assert_eq!(frame_motion_mad(&ga, &gb), 0.0);
        assert!(frame_motion_mad(&ga, &gc) >= 8.0);
    }

    #[test]
    fn corner_loading_spinner_detects_compact_bright_icon_only() {
        // Pure black frame: no spinner.
        let black = solid_frame(1280, 720, 5, 5, 5);
        assert!(!corner_loading_spinner(&black, false, false));

        // Compact bright icon in dark bottom-right corner: hit.
        let mut spinner = solid_frame(1280, 720, 10, 10, 10);
        paint_rect(&mut spinner, 0.92, 0.935, 0.89, 0.915, 220, 220, 220);
        assert!(corner_loading_spinner(&spinner, false, false));
        // Suppressed when blue advance button occupies the right corner.
        assert!(!corner_loading_spinner(&spinner, true, false));

        // Bright light menu frame: rejected.
        let light = solid_frame(1280, 720, 200, 200, 200);
        assert!(!corner_loading_spinner(&light, false, false));
    }

    #[test]
    fn release_replay_loading_ring_separates_weak_decorations_and_real_spinner() {
        let mut decoration = solid_frame(1280, 720, 10, 10, 10);
        paint_rect(&mut decoration, 0.92, 0.935, 0.89, 0.915, 220, 220, 220);
        let probes = compute_screen_probes(&decoration, &[]);
        assert!(probes.corner_loading_spinner);
        assert!(!probes.corner_loading_verified);
        assert!(!verified_corner_loading_ring(&decoration));
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
            for side in [0.06_f32, 0.94] {
                for angle in [0.0_f32, 0.8, 1.6, 2.4] {
                    let mut f = solid_frame(w, h, 10, 10, 10);
                    let cx = (w as f32 * side) as i32;
                    let cy = (h as f32 * 0.894) as i32;
                    let r = 36.0 * h as f32 / 720.0;
                    let span = r.ceil() as i32;
                    for y in cy-span..=cy+span {
                        for x in cx-span..=cx+span {
                            let dx = (x-cx) as f32/r;
                            let dy = (y-cy) as f32/r;
                            let radius = dx*dx+dy*dy;
                            let phase = (dy.atan2(dx)+angle).rem_euclid(std::f32::consts::PI);
                            if (0.50..=1.0).contains(&radius) && phase < 2.42 {
                                let i = y as usize*f.stride as usize+x as usize*4;
                                f.bgra[i..i+3].fill(255);
                            }
                        }
                    }
                    let p = compute_screen_probes(&f, &[]);
                    assert!(p.corner_loading_verified, "{w}x{h} {side} {angle}");
                    assert!(corner_loading_spinner(&f,true,true));
                    assert!(verified_corner_loading_ring(&f));
                }
            }
        }
    }

#[test]
fn back_footer_requires_left_blue_without_right_action() {
    for (w, h) in [(640, 360), (1280, 720), (2560, 1440)] {
        let mut data = vec![0_u8; w * h * 4];
        let check = |data: &[u8]| back_only_footer(&BgraView { data, w, h, stride: w * 4 });
        assert!(!check(&data));
        for (start, expected) in [(3, true), (78, false)] {
            for y in h * 90 / 100..h * 97 / 100 {
                for x in w * start / 100..w * (start + 18) / 100 {
                    data[4 * (y * w + x)] = 150;
                }
            }
            assert_eq!(check(&data), expected);
        }
    }
}

