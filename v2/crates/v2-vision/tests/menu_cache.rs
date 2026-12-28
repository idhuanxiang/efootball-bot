//! A detector hit must never bypass a changed full-resolution text crop.
use std::{error::Error, path::Path};
use v2_core::config::OcrModelTier;
use v2_vision::{load_image_bgra, Bgra, Ep, Vision, VisionOptions};

#[test]
fn incremental_input_requires_pixel_checks_and_full_reads_invalidate_layout(
) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (mut pixels, w, h) =
        load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData/user_focus_go.png"))?;
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut v = Vision::from_models_dir(
            root.join("src/EfootballBot/models"),
            Ep::Cpu,
            VisionOptions {
                tier,
                ..Default::default()
            },
        )?;
        assert_eq!(v.ocr_tier(), tier);
        let image = Bgra {
            data: &pixels,
            w,
            h,
            stride: w * 4,
        };
        let baseline = format!("{:?}", v.recognize_frame(&image, false)?);
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), baseline);
        let first = v.ocr_timings().unwrap();
        assert!(first.lines > 0 && !first.detect.is_zero() && first.cached == 0);
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), baseline);
        let cached = v.ocr_timings().unwrap();
        assert!(cached.detect.is_zero());
        assert!(cached.cached > 0);
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), baseline);
        assert!(v.ocr_timings().unwrap().detect.is_zero());
        // A long run of full reads retires every menu crop and detector input.
        for _ in 0..16 {
            assert_eq!(format!("{:?}", v.recognize_frame(&image, false)?), baseline);
        }
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), baseline);
        let cold = v.ocr_timings().unwrap();
        assert!(!cold.detect.is_zero() && cold.cached == 0);
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), baseline);
        assert!(v.ocr_timings().unwrap().cached > 0);
        // Alpha is not fed to the RGB detector. Its tensor remains equal,
        // while the raw crop cache must miss on every line.
        let (bgra, _) = pixels.as_chunks_mut::<4>();
        for pixel in bgra {
            pixel[3] ^= 1;
        }
        let changed = Bgra {
            data: &pixels,
            w,
            h,
            stride: w * 4,
        };
        assert_eq!(
            format!("{:?}", v.recognize_frame(&changed, true)?),
            baseline
        );
        let reread = v.ocr_timings().unwrap();
        assert!(reread.detect.is_zero());
        assert_eq!(reread.cached, 0);
        assert_eq!(
            format!("{:?}", v.recognize_frame(&changed, false)?),
            baseline
        );
        assert_eq!(v.ocr_timings().unwrap().cached, 0);
        assert!(!v.ocr_timings().unwrap().detect.is_zero());
        assert_eq!(
            format!("{:?}", v.recognize_frame(&changed, true)?),
            baseline
        );
        assert!(!v.ocr_timings().unwrap().detect.is_zero());

        assert_eq!(format!("{:?}", v.recognize_frame(&changed, true)?), baseline);
        // A padded capture must invalidate the packed snapshot even when the
        // following packed frame is byte-identical to the earlier one.
        let stride = w * 4 + 16;
        let padded = vec![0; (stride * h) as usize];
        let black = Bgra { data: &padded, w, h, stride };
        assert!(v.recognize_frame(&black, true)?.is_empty());
        assert_eq!(format!("{:?}", v.recognize_frame(&changed, true)?), baseline);
        assert!(!v.ocr_timings().unwrap().detect.is_zero());

        // A frame with zero batches must not inherit any prior text. When
        // the menu returns, every slot must be rebuilt in reading order.
        let blank = vec![0; pixels.len()];
        let empty = Bgra { data: &blank, w, h, stride: w * 4 };
        assert!(v.recognize_frame(&empty, true)?.is_empty());
        assert_eq!(v.ocr_timings().unwrap().cached, 0);
        assert_eq!(format!("{:?}", v.recognize_frame(&changed, true)?), baseline);
        assert_eq!(v.ocr_timings().unwrap().cached, 0);
    }
    Ok(())
}

#[test]
fn tiny_focus_transitions_preserve_fresh_words_including_reverse_order() -> Result<(), Box<dyn Error>> {
    check_focus(OcrModelTier::Tiny)
}

#[test]
fn small_focus_transitions_preserve_fresh_words_including_reverse_order() -> Result<(), Box<dyn Error>> {
    check_focus(OcrModelTier::Small)
}

fn check_focus(tier: OcrModelTier) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = root.join("src/EfootballBot/models");
    let options = VisionOptions { tier, ..Default::default() };
    let mut vision = if tier == OcrModelTier::Small {
        Vision::from_models_dir_with_threads(models, Ep::Cpu, options, 8)?
    } else {
        Vision::from_models_dir(models, Ep::Cpu, options)?
    };
    assert_eq!(vision.ocr_tier(), tier);
    let mut frames = Vec::new();
    for name in ["go", "points", "schedule", "season", "info", "advice", "i"] {
        let path = root.join("tests/EfootballBot.Tests/TestData")
            .join(format!("user_focus_{name}.png"));
        let (data, w, h) = load_image_bgra(&path)?;
        let img = Bgra { data: &data, w, h, stride: w * 4 };
        let expected = format!("{:?}", vision.recognize_frame(&img, false)?);
        frames.push((data, w, h, expected));
    }
    for (data, w, h, expected) in frames.iter().chain(frames.iter().rev()) {
        let img = Bgra { data, w: *w, h: *h, stride: *w * 4 };
        let result = vision.recognize_frame(&img, true)?;
        assert_eq!(&format!("{result:?}"), expected);
    }
    Ok(())
}

#[test]
fn exact_menu_reuses_successful_weekly_line_only_until_frame_or_mode_changes() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut v = Vision::from_models_dir_with_threads(
        root.join("src/EfootballBot/models"), Ep::Cpu,
        VisionOptions { tier: OcrModelTier::Tiny, ..Default::default() }, 4,
    )?;
    assert_eq!(v.ocr_tier(), OcrModelTier::Tiny);
    for (fixture, required) in [
        ("weekly_home_titani_done", "获得的主要奖励"),
        ("weekly_intro_vsai_body", "对阵AI"),
    ] {
        let (mut pixels, w, h) = load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData/weekly")
            .join(format!("{fixture}.png")))?;
        let image = Bgra { data: &pixels, w, h, stride: w*4 };
        let reference = v.recognize_frame(&image, false)?;
        assert!(reference.iter().any(|w| w.text.contains(required)));
        let expected = format!("{reference:?}");
        let before = v.ocr_cache_stats().unwrap().reread_hits;
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), expected);
        assert_eq!(v.ocr_cache_stats().unwrap().reread_hits, before);
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), expected);
        let hit = v.ocr_cache_stats().unwrap().reread_hits;
        assert!(hit > before, "fixture must exercise a real cached OCR reread");
        assert_eq!(format!("{:?}", v.recognize_frame(&image, false)?), expected);
        assert_eq!(v.ocr_cache_stats().unwrap().reread_hits, hit);
        assert_eq!(format!("{:?}", v.recognize_frame(&image, true)?), expected);
        assert_eq!(v.ocr_cache_stats().unwrap().reread_hits, hit);
        // A changed pixel invisible to the RGB model must still invalidate
        // the full-resolution snapshot and cannot reuse the previous reread.
        pixels[3] ^= 1;
        let changed = Bgra { data: &pixels, w, h, stride: w*4 };
        assert_eq!(format!("{:?}", v.recognize_frame(&changed, true)?), expected);
        assert_eq!(v.ocr_cache_stats().unwrap().reread_hits, hit);
        assert_eq!(format!("{:?}", v.recognize_frame(&changed, true)?), expected);
        assert!(v.ocr_cache_stats().unwrap().reread_hits > hit);
        // The blank/control frame must not inherit completed-reward or AI text.
        let blank = vec![0u8; pixels.len()];
        let empty = Bgra { data: &blank, w, h, stride: w*4 };
        assert!(v.recognize_frame(&empty, false)?.is_empty());
    }
    Ok(())
}