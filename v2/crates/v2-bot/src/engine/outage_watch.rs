//! Detect sustained KONAMI maintenance or server-outage screens so unattended
//! runs stop cleanly with a clear reason (enabling notifications/power action)
//! instead of spinning all night. Pure and time-injectable.
use super::PageKind;
use crate::Observation;
use std::time::{Duration, Instant};

const MAINTENANCE_STOP_AFTER: Duration = Duration::from_secs(5 * 60);
const NETWORK_STOP_AFTER: Duration = Duration::from_secs(10 * 60);
const WARN_INTERVAL: Duration = Duration::from_secs(2 * 60);
const RECOVERY_GRACE: Duration = Duration::from_secs(30);

const MAINTENANCE_TOKENS: &[&str] = &[
    "维护中",
    "服务器维护中",
    "定期维护中",
    "正在维护",
    "正在进行维护",
    "undermaintenance",
    "servermaintenance",
];

const NETWORK_TOKENS: &[&str] = &[
    "无法连接到服务器",
    "与服务器通信失败",
    "网络连接错误",
    "连接服务器失败",
    "communicationerror",
    "unabletoconnecttotheserver",
    "code:c_vrns",
    "code:f_",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutageKind {
    Maintenance,
    NetworkError,
}

impl OutageKind {
    fn label(self) -> &'static str {
        match self {
            Self::Maintenance => "服务器维护",
            Self::NetworkError => "服务器连接/网络异常",
        }
    }

    fn stop_after(self) -> Duration {
        match self {
            Self::Maintenance => MAINTENANCE_STOP_AFTER,
            Self::NetworkError => NETWORK_STOP_AFTER,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OutageStatus {
    Clear,
    Watching,
    Warn(String),
    Stop(String),
}

#[derive(Default)]
pub(super) struct OutageWatch {
    active: Option<(OutageKind, Instant)>,
    healthy_since: Option<Instant>,
    last_warn: Option<Instant>,
}

impl OutageWatch {
    pub(super) fn reset(&mut self) {
        self.active = None;
        self.healthy_since = None;
        self.last_warn = None;
    }

    #[must_use]
    pub(super) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    #[must_use]
    pub(super) fn classify(page: PageKind, obs: &Observation) -> Option<OutageKind> {
        if obs.evidence_stale
            || obs.mostly_black
            || matches!(
                page,
                PageKind::InMatch
                    | PageKind::FullTime
                    | PageKind::MainMenu
                    | PageKind::AnnouncementPage
            )
        {
            return None;
        }
        let compact: String = obs
            .joined_text()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .replace('：', ":")
            .to_ascii_lowercase();
        if compact.is_empty() {
            return None;
        }
        if MAINTENANCE_TOKENS.iter().any(|t| compact.contains(t)) {
            return Some(OutageKind::Maintenance);
        }
        if NETWORK_TOKENS.iter().any(|t| compact.contains(t)) {
            return Some(OutageKind::NetworkError);
        }
        None
    }

    pub(super) fn observe(
        &mut self,
        page: PageKind,
        obs: &Observation,
        fresh_ocr: bool,
        now: Instant,
    ) -> OutageStatus {
        if !fresh_ocr || obs.evidence_stale || obs.mostly_black {
            self.healthy_since = None;
            return OutageStatus::Watching;
        }
        let Some(kind) = Self::classify(page, obs) else {
            let proven_healthy = matches!(
                page,
                PageKind::MainMenu
                    | PageKind::LeaguePage
                    | PageKind::MatchHub
                    | PageKind::InMatch
                    | PageKind::FullTime
            );
            if proven_healthy {
                self.reset();
                return OutageStatus::Clear;
            }
            if self.active.is_none() {
                return OutageStatus::Clear;
            }
            let since = *self.healthy_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= RECOVERY_GRACE {
                self.reset();
                return OutageStatus::Clear;
            }
            return OutageStatus::Watching;
        };
        self.healthy_since = None;
        let (active_kind, since) = match self.active {
            Some((k, s)) if k == kind => (k, s),
            _ => {
                self.active = Some((kind, now));
                self.last_warn = Some(now);
                let mins = kind.stop_after().as_secs() / 60;
                return OutageStatus::Warn(format!(
                    "[环境守卫] 检测到{}提示，将持续观察；若连续 {mins} 分钟未恢复将自动停止挂机",
                    kind.label()
                ));
            }
        };
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= active_kind.stop_after() {
            let mins = elapsed.as_secs() / 60;
            return OutageStatus::Stop(format!(
                "连续 {mins} 分钟检测到{}，已自动停止挂机避免无效空转；请待服务器恢复后再启动",
                active_kind.label()
            ));
        }
        if self
            .last_warn
            .is_none_or(|t| now.saturating_duration_since(t) >= WARN_INTERVAL)
        {
            self.last_warn = Some(now);
            let mins = elapsed.as_secs() / 60;
            return OutageStatus::Warn(format!(
                "[环境守卫] {}已持续约 {mins} 分钟，等待恢复中",
                active_kind.label()
            ));
        }
        OutageStatus::Watching
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2_vision::Word;

    fn obs_with(text: &str) -> Observation {
        Observation {
            words: vec![Word {
                text: text.to_owned(),
                x: 0.2,
                y: 0.4,
                w: 0.6,
                h: 0.08,
                score: 0.99,
            }],
            width: 1280,
            height: 720,
            ..Default::default()
        }
    }

    #[test]
    fn maintenance_warns_then_stops_after_five_minutes() {
        let mut watch = OutageWatch::default();
        let t0 = Instant::now();
        let obs = obs_with("服务器正在维护中，请稍后再试");
        assert!(matches!(
            watch.observe(PageKind::HasConfirm, &obs, true, t0),
            OutageStatus::Warn(_)
        ));
        assert_eq!(
            watch.observe(PageKind::HasConfirm, &obs, true, t0 + Duration::from_secs(60)),
            OutageStatus::Watching
        );
        assert!(matches!(
            watch.observe(PageKind::HasConfirm, &obs, true, t0 + Duration::from_secs(121)),
            OutageStatus::Warn(_)
        ));
        // Stale frame must not clear the timer.
        let mut stale = obs.clone();
        stale.evidence_stale = true;
        assert_eq!(
            watch.observe(PageKind::MainMenu, &stale, false, t0 + Duration::from_secs(200)),
            OutageStatus::Watching
        );
        match watch.observe(PageKind::HasConfirm, &obs, true, t0 + Duration::from_secs(301)) {
            OutageStatus::Stop(msg) => assert!(msg.contains("服务器维护")),
            other => panic!("expected Stop, got {other:?}"),
        }
    }

    #[test]
    fn network_error_resets_on_recovery_and_stops_after_ten_minutes() {
        let mut watch = OutageWatch::default();
        let t0 = Instant::now();
        let err = obs_with("无法连接到服务器 (CODE:C_VRNS_0010)");
        assert!(matches!(
            watch.observe(PageKind::Unknown, &err, true, t0),
            OutageStatus::Warn(_)
        ));
        // Brief loading/title flicker does not clear an active outage timer.
        assert_eq!(
            watch.observe(PageKind::Unknown, &obs_with("连接中"), true, t0 + Duration::from_secs(10)),
            OutageStatus::Watching
        );
        // Healthy menu frame clears active outage immediately.
        let healthy = obs_with("前往比赛");
        assert_eq!(
            watch.observe(PageKind::LeaguePage, &healthy, true, t0 + Duration::from_secs(120)),
            OutageStatus::Clear
        );
        // Restart outage clock cleanly.
        assert!(matches!(
            watch.observe(PageKind::Unknown, &err, true, t0 + Duration::from_secs(130)),
            OutageStatus::Warn(_)
        ));
        assert_eq!(
            watch.observe(PageKind::Unknown, &err, true, t0 + Duration::from_secs(190)),
            OutageStatus::Watching
        );
        assert!(matches!(
            watch.observe(PageKind::Unknown, &err, true, t0 + Duration::from_secs(450)),
            OutageStatus::Warn(_)
        ));
        match watch.observe(PageKind::Unknown, &err, true, t0 + Duration::from_secs(731)) {
            OutageStatus::Stop(msg) => assert!(msg.contains("网络异常")),
            other => panic!("expected Stop, got {other:?}"),
        }
    }

    #[test]
    fn stale_gap_does_not_reset_and_full_width_colon_matches() {
        let mut watch = OutageWatch::default();
        let t0 = Instant::now();
        let err = obs_with("无法连接到服务器 (CODE：C_VRNS_0010)");
        assert!(matches!(
            watch.observe(PageKind::Unknown, &err, true, t0),
            OutageStatus::Warn(_)
        ));
        // A 40s stale gap followed by one fresh Unknown frame must NOT wipe active outage.
        let mut stale = err.clone();
        stale.evidence_stale = true;
        assert_eq!(
            watch.observe(PageKind::Unknown, &stale, false, t0 + Duration::from_secs(40)),
            OutageStatus::Watching
        );
        assert_eq!(
            watch.observe(PageKind::Unknown, &obs_with("连接中"), true, t0 + Duration::from_secs(41)),
            OutageStatus::Watching
        );
        // 31s of continuous fresh non-outage Unknown frames clears the outage.
        assert_eq!(
            watch.observe(PageKind::Unknown, &obs_with("连接中"), true, t0 + Duration::from_secs(72)),
            OutageStatus::Clear
        );
    }

    #[test]
    fn is_active_tracks_outage_lifecycle() {
        let mut watch = OutageWatch::default();
        assert!(!watch.is_active());
        let t0 = Instant::now();
        let obs = obs_with("服务器正在维护中");
        assert!(matches!(
            watch.observe(PageKind::HasConfirm, &obs, true, t0),
            OutageStatus::Warn(_)
        ));
        assert!(watch.is_active());
        watch.reset();
        assert!(!watch.is_active());
    }

    #[test]
    fn excludes_live_match_menu_and_ordinary_popups() {
        let mut watch = OutageWatch::default();
        let t0 = Instant::now();
        for (page, text) in [
            (PageKind::InMatch, "服务器维护中"),
            (PageKind::FullTime, "无法连接到服务器"),
            (PageKind::MainMenu, "定期维护通知"),
            (PageKind::AnnouncementPage, "定期维护中"),
            (PageKind::HasConfirm, "定期维护将于本周四开始"),
            (PageKind::HasConfirm, "物品已送到收件箱 OK"),
            (PageKind::LeaguePage, "系统维护奖励 9000"),
        ] {
            assert_eq!(watch.observe(page, &obs_with(text), true, t0), OutageStatus::Clear);
        }
    }
}
