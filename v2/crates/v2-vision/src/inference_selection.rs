//! Compare both engines on one in-memory frame before enabling automatic input.
use super::{Bgra, Ep, Frame, Vision, VisionOptions};
use std::{path::Path, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};

pub fn parse(s: &str) -> (Ep, Option<i32>) {
    if let Some(id) = s.strip_prefix("dml:").and_then(|n| n.parse::<i32>().ok()).filter(|i| (0..32).contains(i)) {
        return (Ep::Dml, Some(id));
    }
    if s.eq_ignore_ascii_case("auto") { return (Ep::Cpu, None); }
    (Ep::from_name(s), None)
}

pub fn eligible_adapters() -> Vec<super::DmlAdapter> {
    let mut adapters = super::dml_adapters();
    adapters.retain(|a| !matches!(a.kind, "virtual" | "software"));
    adapters.sort_by_key(|a| (a.kind != "dedicated", a.index));
    adapters
}

fn measure<T: Eq>(stop: &AtomicBool, until: Instant, mut run: impl FnMut() -> Option<T>) -> Option<(T, f64)> {
    if stop.load(Ordering::Relaxed) || Instant::now() >= until { return None; }
    let expected = run()?;
    let mut costs = [0.; 3];
    for cost in &mut costs {
        if stop.load(Ordering::Relaxed) || Instant::now() >= until { return None; }
        let t = Instant::now();
        if run()? != expected { return None; }
        *cost = t.elapsed().as_secs_f64() * 1000.;
    }
    costs.sort_by(f64::total_cmp);
    Some((expected, costs[1]))
}

pub fn calibrate(dir: &Path, options: &VisionOptions, frame: &Frame, y: bool, o: bool, stop: &AtomicBool)
    -> (Option<i32>, Option<i32>, String)
{
    let sample: Bgra<'_> = frame.as_bgra();
    let until = Instant::now() + Duration::from_secs(5);
    let mut options = options.clone();
    options.yolo_device = None;
    options.ocr_device = None;
    options.ocr_ep = Ep::Cpu;
    let Ok(mut cpu) = Vision::from_models_dir(dir, Ep::Cpu, options.clone()) else {
        return (None, None, "[DirectML] CPU benchmark baseline unavailable".into());
    };
    let yolo = |v: &mut Vision| {
        let mut classes: Vec<_> = v.detect(&sample, 0.35, 0.45).ok()?.iter().map(|d| d.c).collect();
        classes.sort_unstable(); Some(classes)
    };
    let ocr = |v: &mut Vision| {
        let mut words: Vec<_> = v.recognize_frame(&sample, false).ok()?.into_iter().map(|w| w.text).collect();
        words.sort(); (!words.is_empty()).then_some(words)
    };
    let y_base = y.then(|| measure(stop, until, || yolo(&mut cpu))).flatten();
    let o_base = o.then(|| measure(stop, until, || ocr(&mut cpu))).flatten();
    drop(cpu);
    let mut y_best = y_base.as_ref().map(|x| x.1 * 0.9).unwrap_or(0.);
    let mut o_best = o_base.as_ref().map(|x| x.1 * 0.9).unwrap_or(0.);
    let (mut yp, mut op) = (None, None);
    let mut summary = format!("[DirectML] sample p50 ms: CPU YOLO={:?} OCR={:?}", y_base.as_ref().map(|x| x.1.round()), o_base.as_ref().map(|x| x.1.round()));
    for a in eligible_adapters().into_iter().take(3) {
        if (y_base.is_none() && o_base.is_none()) || stop.load(Ordering::Relaxed) || Instant::now() >= until { break; }
        options.yolo_device = Some(a.index);
        options.ocr_device = Some(a.index);
        options.ocr_ep = if o_base.is_some() { Ep::Dml } else { Ep::Cpu };
        let Ok(mut gpu) = Vision::from_models_dir(dir, if y_base.is_some() { Ep::Dml } else { Ep::Cpu }, options.clone()) else { continue; };
        if let Some(reason) = gpu.yolo.as_ref().and_then(|e|e.fallback_reason.as_ref()) { summary.push_str(&format!(" {} YOLO: {reason};", a.name)); }
        if let Some(reason) = &gpu.ocr_fallback_reason { summary.push_str(&format!(" {} OCR: {reason};", a.name)); }
        if let Some((expected, _)) = &y_base {
            if gpu.yolo_ep == Some(Ep::Dml) {
                if let Some((got, ms)) = measure(stop, until, || yolo(&mut gpu)) {
                    summary.push_str(&format!(" {} YOLO={ms:.0};", a.name));
                    if got == *expected && ms < y_best { y_best = ms; yp = Some(a.index); }
                }
            }
        }
        if let Some((expected, _)) = &o_base {
            if gpu.ocr_ep == Some(Ep::Dml) {
                if let Some((got, ms)) = measure(stop, until, || ocr(&mut gpu)) {
                    summary.push_str(&format!(" {} OCR={ms:.0};", a.name));
                    if got == *expected && ms < o_best { o_best = ms; op = Some(a.index); }
                }
            }
        }
    }
    summary.push_str(&format!(" winner YOLO={yp:?} OCR={op:?} (None=CPU)"));
    (yp, op, summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_pinned_adapter_independently_of_cpu_or_auto() {
        assert_eq!(parse("dml:2"), (Ep::Dml, Some(2)));
        assert_eq!(parse("dml:-1"), (Ep::Cpu, None));
        assert_eq!(parse("auto"), (Ep::Cpu, None));
    }
}
