//! Bounded, numeric-only feedback. No images, input content, or log traffic.
use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc, OnceLock};
use std::time::{Duration, Instant};

pub struct SessionPerformance {
    pub native_readbacks: Arc<AtomicU64>,
    started_at: Instant,
    provider: OnceLock<String>,
    elapsed_ms: AtomicU64,
    requests: AtomicU64,
    delivered: AtomicU64,
    observed: AtomicU64,
    capture_max_us: AtomicU64,
    ocr_max_us: AtomicU64,
    yolo_max_us: AtomicU64,
    ocr_runs: AtomicU64,
    yolo_runs: AtomicU64,
}

impl Default for SessionPerformance {
    fn default() -> Self {
        Self {
            native_readbacks: Arc::default(), started_at: Instant::now(), provider: OnceLock::new(),
            elapsed_ms: AtomicU64::new(0), requests: AtomicU64::new(0),
            delivered: AtomicU64::new(0), observed: AtomicU64::new(0),
            capture_max_us: AtomicU64::new(0), ocr_max_us: AtomicU64::new(0),
            yolo_max_us: AtomicU64::new(0), ocr_runs: AtomicU64::new(0),
            yolo_runs: AtomicU64::new(0),
        }
    }
}

impl SessionPerformance {
    pub(crate) fn set_provider_once(&self, info: impl FnOnce() -> String) {
        self.provider.get_or_init(info);
    }

    pub(crate) fn capture(&self, took: Duration, delivered: bool) {
        self.requests.fetch_add(1, Relaxed);
        if delivered { self.delivered.fetch_add(1, Relaxed); }
        self.elapsed_ms.fetch_max(self.started_at.elapsed().as_millis() as u64, Relaxed);
        self.capture_max_us.fetch_max(took.as_micros() as u64, Relaxed);
    }

    pub(crate) fn evaluated(&self, ocr: Option<Duration>, yolo: Option<Duration>) {
        self.observed.fetch_add(1, Relaxed);
        if let Some(t) = ocr {
            self.ocr_runs.fetch_add(1, Relaxed);
            self.ocr_max_us.fetch_max(t.as_micros() as u64, Relaxed);
        }
        if let Some(t) = yolo {
            self.yolo_runs.fetch_add(1, Relaxed);
            self.yolo_max_us.fetch_max(t.as_micros() as u64, Relaxed);
        }
    }

    pub fn render(&self) -> Option<String> {
        let requests = self.requests.load(Relaxed);
        if requests == 0 { return None; }
        let peak = |runs: u64, us: &AtomicU64| {
            if runs == 0 { "未采到".into() } else { format!("{:.2} ms", us.load(Relaxed) as f64 / 1000.0) }
        };
        let ocr_runs = self.ocr_runs.load(Relaxed);
        let yolo_runs = self.yolo_runs.load(Relaxed);
        Some(format!(
            "{}\n会话起点到最后一次取帧：{:.2} 秒\n取帧请求：{}\n已完成捕获：{}（包含未交给识别的原生读回；同步后端按返回帧计）\n取到的帧：{}\n完成识别流程的帧：{}\n取帧等待峰值：{}\nOCR 峰值：{}（{} 帧有识别计时）\nYOLO 峰值：{}（{} 帧有检测计时）\n不含显卡利用率、全系统负载或鼠标输入延迟。\n",
            self.provider.get().map(String::as_str).unwrap_or("推理后端：未采到"),
            self.elapsed_ms.load(Relaxed) as f64 / 1000.0, requests,
            self.native_readbacks.load(Relaxed), self.delivered.load(Relaxed),
            self.observed.load(Relaxed), peak(requests, &self.capture_max_us),
            peak(ocr_runs, &self.ocr_max_us), ocr_runs, peak(yolo_runs, &self.yolo_max_us), yolo_runs,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_distinguishes_readbacks_delivery_and_inference_and_keeps_peak() {
        let p = SessionPerformance::default();
        assert!(p.render().is_none());
        p.native_readbacks.store(3, Relaxed);
        p.capture(Duration::from_millis(11), true);
        p.capture(Duration::from_millis(30), false);
        p.evaluated(Some(Duration::from_millis(7)), None);
        let txt = p.render().unwrap();
        for phrase in ["已完成捕获：3", "取到的帧：1", "完成识别流程的帧：1", "30.00 ms", "7.00 ms", "YOLO 峰值：未采到"] {
            assert!(txt.contains(phrase), "{phrase}");
        }
    }
}
