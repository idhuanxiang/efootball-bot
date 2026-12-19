use std::time::{Duration, Instant};

#[derive(Default)]
struct Window {
    ms: [u64; 20],
    len: usize,
    retry: Option<Instant>,
    retried: bool,
}

#[derive(Default)]
pub(super) struct Adaptive {
    windows: [Window; 2],
    pub cpu: [bool; 2],
    pub disabled: bool,
}

impl Adaptive {
    pub fn observe(&mut self, now: Instant, costs: [Option<Duration>; 2], enabled: [bool; 2], idle: bool) -> Option<([bool; 2], String)> {
        if self.disabled { return None; }
        let mut next = self.cpu;
        let mut reasons = String::new();
        for (i, w) in self.windows.iter_mut().enumerate() {
            if !enabled[i] { continue; }
            let Some(cost) = costs[i] else { continue };
            w.ms[w.len % 20] = cost.as_millis() as u64;
            w.len += 1;
            if !idle || w.len < 20 { continue; }
            let mut sorted = w.ms;
            sorted.sort_unstable();
            let (median, tail) = (sorted[9], sorted[18]);
            let limit = [120, 200][i];
            if !self.cpu[i] && median >= limit {
                next[i] = true;
                if !w.retried { w.retry = Some(now + Duration::from_secs(120)); }
            } else if self.cpu[i] && tail < limit && w.retry.is_some_and(|t| now >= t) {
                next[i] = false;
                w.retried = true;
                w.retry = None;
            } else { continue; }
            w.len = 0;
            reasons.push_str(&format!(" {} P50={}ms P95={}ms → {}", ["YOLO","OCR"][i], median, tail, if next[i] {"CPU"} else {"GPU"}));
        }
        (next != self.cpu).then_some((next, reasons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_spikes_manual_devices_and_one_retry() {
        let mut a = Adaptive::default();
        let now = Instant::now();
        let fast = Some(Duration::from_millis(10));
        let slow = Some(Duration::from_millis(300));
        for _ in 0..19 { assert!(a.observe(now, [fast, slow], [true,false], true).is_none()); }
        assert!(a.observe(now, [slow,slow], [true,false], true).is_none());
        for _ in 0..20 { assert!(a.observe(now, [slow,None], [true,true], false).is_none()); }
        a.cpu = a.observe(now, [slow,None], [true,true], true).unwrap().0;
        assert_eq!(a.cpu, [true,false]);
        for _ in 0..20 { assert!(a.observe(now, [fast,None], [true,true], true).is_none()); }
        let later = now + Duration::from_secs(121);
        a.cpu = a.observe(later, [fast,None], [true,true], true).unwrap().0;
        assert_eq!(a.cpu, [false,false]);
        for _ in 0..19 { a.observe(later, [slow,None], [true,true], true); }
        a.cpu = a.observe(later, [slow,None], [true,true], true).unwrap().0;
        for _ in 0..30 { assert!(a.observe(later + Duration::from_secs(180), [fast,None], [true,true], true).is_none()); }
    }
}