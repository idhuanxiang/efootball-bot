//! Opt-in recovery only at completed-match boundaries. Never serialize actions.
use super::AppConfig;
#[cfg(windows)]
use super::BotEngine;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

#[cfg(any(windows, test))]
pub(super) fn keep_after(reason: super::StopReason, completed: bool, cancelled: bool) -> bool {
    use super::StopReason::*;
    !completed && !cancelled && matches!(reason, EngineStop | GameWindowGone | WindowUnavailable | WorkerPanic)
}

const FILE: &str = "match-resume.json";
const MAX_BYTES: u64 = 2048;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Checkpoint {
    pub scenario: String,
    pub completed: u32,
    pub key: u32,
    pub limits: (i32, i32),
    saved: i64,
    account: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Offer {
    pub scenario: String,
    pub completed: u32,
    pub key: u32,
    pub limits: (i32, i32),
}

pub(super) fn account() -> Option<u32> {
    #[cfg(windows)]
    return crate::steam_rotation::active_user()
        .ok()
        .flatten()
        .filter(|x| *x != 0);
    #[cfg(not(windows))]
    None
}

fn limits(cfg: &AppConfig, scenario: &str) -> Option<(i32, i32)> {
    if cfg.load_failed || cfg.dry_run || cfg.task_queue_enabled || cfg.steam_rotation_enabled {
        return None;
    }
    super::find_module(scenario)?.resume_limits(cfg)
}

impl Checkpoint {
    pub fn account_id(&self) -> u32 {
        self.account
    }

    pub fn offer(&self) -> Offer {
        Offer {
            scenario: self.scenario.clone(),
            completed: self.completed,
            key: self.key,
            limits: self.limits,
        }
    }

    fn eligible(&self, cfg: &AppConfig, scenario: &str, user: Option<u32>, now: i64) -> bool {
        self.scenario == scenario
            && self.account != 0
            && user == Some(self.account)
            && (0..=86400).contains(&now.saturating_sub(self.saved))
            && limits(cfg, scenario) == Some(self.limits)
            && (1..=10000).contains(&self.completed)
            && self.key <= self.completed
            && (self.limits.0 <= 0 || self.completed < self.limits.0 as u32)
            && (self.limits.1 <= 0 || self.key < self.limits.1 as u32)
    }

    pub fn valid(&self, cfg: &AppConfig, scenario: &str) -> bool {
        self.eligible(cfg, scenario, account(), chrono::Utc::now().timestamp())
    }

    pub fn load(dir: &Path, cfg: &AppConfig) -> Option<Self> {
        let value = Self::read(dir)?;
        value.valid(cfg, &value.scenario).then_some(value)
    }

    fn read(dir: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        let file = fs::File::open(dir.join(FILE)).ok()?;
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() > MAX_BYTES as usize {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    }

    #[cfg(any(windows, test))]
    fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join("match-resume.json.tmp");
        let data = serde_json::to_vec(self).map_err(io::Error::other)?;
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, dir.join(FILE))
    }
}

pub fn clear(dir: &Path) {
    if let Err(e) = fs::remove_file(dir.join(FILE)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            crate::file_log::write("warn", &format!("清理场次记录失败：{e}"));
        }
    }
}

#[cfg(windows)]
pub struct Recorder {
    user: Option<u32>,
    awaiting_account: bool,
    retry_at: Option<std::time::Instant>,
    previous: (String, u32, u32, Option<(i32, i32)>),
}

#[cfg(windows)]
impl Recorder {
    pub fn new(enabled: bool) -> Self {
        let user = enabled.then(account).flatten();
        Self {
            user,
            awaiting_account: enabled && user.is_none(),
            retry_at: None,
            previous: Default::default(),
        }
    }

    // Steam can still be signing in during automatic startup. Do not attach
    // a newly discovered account to a match that has already started.
    pub fn retry_initial_account(&mut self, started: bool, read: impl FnOnce() -> Option<u32>) {
        if !self.awaiting_account { return; }
        if started {
            self.awaiting_account = false;
            return;
        }
        if self.retry_at.is_some_and(|at| std::time::Instant::now() < at) { return; }
        self.user = read().filter(|id| *id != 0);
        self.awaiting_account = self.user.is_none();
        self.retry_at = self.awaiting_account.then(|| std::time::Instant::now() + std::time::Duration::from_secs(5));
    }

    pub fn waiting(&self) -> bool { self.awaiting_account }

    // Snapshot under the engine lock, perform all filesystem work after unlocking.
    pub fn snapshot(&mut self, engine: &BotEngine) -> Option<Option<Checkpoint>> {
        let user = self.user?;
        let (completed, key) = engine.task_counts();
        let scenario = engine.active_scenario_id()?;
        let cfg = engine.config();
        let goals = limits(cfg, scenario);
        if self.previous.0 == scenario
            && self.previous.1 == completed
            && self.previous.2 == key
            && self.previous.3 == goals
            && self.retry_at.is_none_or(|at| std::time::Instant::now() < at)
        {
            return None;
        }
        self.retry_at = None;
        self.previous = (scenario.to_owned(), completed, key, goals);
        let now = chrono::Utc::now().timestamp();
        Some(goals.and_then(|limits| {
            let cp = Checkpoint {
                scenario: scenario.into(),
                completed,
                key,
                limits,
                saved: now,
                account: user,
            };
            cp.eligible(cfg, scenario, Some(user), now).then_some(cp)
        }))
    }

    // Retry using a new snapshot, never a cached record for a previous account.
    // A changed goal or match count bypasses the cooldown immediately.
    pub fn persist(&mut self, dir: &Path, update: Option<Checkpoint>) {
        self.persist_for(dir, update, account());
    }

    fn persist_for(&mut self, dir: &Path, update: Option<Checkpoint>, current: Option<u32>) {
        self.retry_at = None;
        let Some(cp) = update else { return clear(dir); };
        if current.is_none() {
            // Never offer old progress while identity is unknown. Retry with
            // a new engine snapshot, even if no new match has finished.
            clear(dir);
            self.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
            crate::file_log::write("warn", "暂时无法确认 Steam 账号，30 秒后重新核对场次断点");
            return;
        }
        if current != self.user || current != Some(cp.account) {
            // A verified account switch invalidates this session's tally.
            self.user = None;
            return clear(dir);
        }
        if let Err(e) = cp.save(dir) {
            clear(dir);
            self.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
            crate::file_log::write("warn", &format!("保存场次记录失败，30 秒后重新核对进度：{e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn delayed_login_may_only_bind_before_the_first_match() {
        let mut r = super::Recorder::new(false);
        r.retry_initial_account(false, || panic!("queues must not probe"));
        r.awaiting_account = true;
        r.retry_initial_account(false, || None);
        r.retry_initial_account(false, || panic!("rate limited"));
        r.retry_at = None;
        r.retry_initial_account(false, || Some(17));
        assert_eq!(r.user, Some(17));
        r.retry_initial_account(false, || panic!("never change identity"));

        let mut late = super::Recorder::new(false);
        late.awaiting_account = true;
        late.retry_initial_account(true, || panic!("match already started"));
        late.retry_initial_account(false, || panic!("cannot attach later"));
        assert!(late.user.is_none());
    }

    #[test]
    fn offer_only_after_unplanned_interruption() {
        use super::super::StopReason::*;
        for reason in [EngineStop, GameWindowGone, WorkerPanic] {
            assert!(super::keep_after(reason, false, false));
            assert!(!super::keep_after(reason, true, false));
            assert!(!super::keep_after(reason, false, true));
        }
        for reason in [UserStop, AppExit, PadBindFailed, WorkerStartFailed] {
            assert!(!super::keep_after(reason, false, false));
        }
    }

    use super::*;
    #[test]
    #[cfg(windows)]
    fn records_only_changed_progress_and_drops_completed_targets() {
        let mut cfg = AppConfig {
            dry_run: false,
            ..Default::default()
        };
        cfg.weekly.stop_after_matches = 2;
        let mut engine = BotEngine::new(cfg);
        for s in super::super::all_scenarios() {
            engine.register(s);
        }
        assert!(engine.set_active("intlweekly"));
        let mut recorder = Recorder {
            user: Some(1),
            awaiting_account: false,
            retry_at: None,
            previous: Default::default(),
        };
        assert!(recorder.snapshot(&engine).unwrap().is_none());
        engine.note_match_done(false);
        let cp = recorder.snapshot(&engine).unwrap().unwrap();
        assert_eq!(cp.completed, 1);
        assert!(recorder.snapshot(&engine).is_none());
        let root = std::env::temp_dir().join(format!("resume-retry-{}-{}",
            std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap()));
        fs::create_dir(&root).unwrap();
        let blocked = root.join("file");
        fs::write(&blocked, b"occupied").unwrap();
        recorder.persist_for(&blocked, Some(cp), Some(1));
        assert!(recorder.retry_at.is_some());
        assert!(recorder.snapshot(&engine).is_none());
        recorder.retry_at = Some(std::time::Instant::now());
        let retry = recorder.snapshot(&engine).unwrap();
        recorder.persist_for(&root, retry, Some(1));
        assert_eq!(Checkpoint::read(&root).unwrap().completed, 1);
        assert!(recorder.retry_at.is_none());
        recorder.persist_for(&root, Checkpoint::read(&root), None);
        assert!(Checkpoint::read(&root).is_none());
        assert!(recorder.retry_at.is_some() && recorder.snapshot(&engine).is_none());
        recorder.retry_at = Some(std::time::Instant::now());
        let retry = recorder.snapshot(&engine).unwrap();
        recorder.persist_for(&root, retry, Some(1));
        assert_eq!(Checkpoint::read(&root).unwrap().completed, 1);
        engine.note_match_done(false);
        assert!(recorder.snapshot(&engine).unwrap().is_none());
        recorder.persist_for(&root, Checkpoint::read(&root), Some(2));
        assert_eq!(recorder.user, None);
        assert!(Checkpoint::read(&root).is_none());
        fs::remove_dir_all(root).unwrap();
        assert!(recorder.snapshot(&engine).is_none());
    }

    #[test]
    fn checkpoint_round_trip_rejects_partial_or_oversized_records() {
        let dir = std::env::temp_dir().join(format!(
            "v2-cp-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let mut cp = Checkpoint {
            scenario: "intl".into(),
            completed: 2,
            key: 1,
            limits: (4, 3),
            account: 77,
            saved: 5,
        };
        cp.save(&dir).unwrap();
        cp.completed = 3;
        cp.save(&dir).unwrap();
        let read = Checkpoint::read(&dir).unwrap();
        assert_eq!((read.completed, read.key, read.account_id()), (3, 1, 77));
        let mut raw = serde_json::to_vec(&cp).unwrap();
        raw.resize(MAX_BYTES as usize + 1, b' ');
        fs::write(dir.join(FILE), raw).unwrap();
        assert!(Checkpoint::read(&dir).is_none());
        fs::write(dir.join(FILE), b"{").unwrap();
        assert!(Checkpoint::read(&dir).is_none());
        clear(&dir);
        assert!(!dir.join(FILE).exists());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn key_match_limit_is_independent_and_purchase_is_never_eligible() {
        let mut cfg = AppConfig {
            dry_run: false,
            ..Default::default()
        };
        cfg.my_league.stop_after_matches = 0;
        cfg.my_league.stop_after_key_matches = 3;
        let mut cp = Checkpoint {
            scenario: "intl".into(),
            completed: 9,
            key: 2,
            limits: (0, 3),
            account: 12,
            saved: 35,
        };
        assert!(cp.eligible(&cfg, "intl", Some(12), 36));
        cp.key = 3;
        assert!(!cp.eligible(&cfg, "intl", Some(12), 36));
        for task in [
            "intlstudbuy",
            "intlstudtrain",
            "intlswaptest",
            "intlmanualsample",
            "unknown",
        ] {
            assert!(limits(&cfg, task).is_none());
        }
    }

    #[test]
    fn requires_same_account_goals_and_unfinished_match_task() {
        let mut cfg = AppConfig {
            dry_run: false,
            ..Default::default()
        };
        cfg.weekly.stop_after_matches = 5;
        let mut cp = Checkpoint {
            scenario: "intlweekly".into(),
            completed: 2,
            key: 0,
            limits: (5, 0),
            saved: 100,
            account: 1,
        };
        let ok = |cp: &Checkpoint, cfg: &AppConfig| cp.eligible(cfg, "intlweekly", Some(1), 101);
        assert!(ok(&cp, &cfg));
        assert!(!cp.eligible(&cfg, "intlweekly", Some(2), 101));
        assert!(!cp.eligible(&cfg, "intlweekly", Some(1), 86501));
        assert!(!cp.eligible(&cfg, "intlstudtrain", Some(1), 101));
        assert!(!serde_json::to_string(&cp.offer())
            .unwrap()
            .contains("account"));
        cfg.weekly.stop_after_matches = 6;
        assert!(!ok(&cp, &cfg));
        cfg.weekly.stop_after_matches = 5;
        cfg.task_queue_enabled = true;
        assert!(!ok(&cp, &cfg));
        cfg.task_queue_enabled = false;
        cp.completed = 5;
        assert!(!ok(&cp, &cfg));
    }
}
