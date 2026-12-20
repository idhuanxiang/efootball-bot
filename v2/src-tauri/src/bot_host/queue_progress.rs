//! Explicit resume at completed task and match boundaries. Never replay input or login state.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::{self, Read, Write}, path::Path};
use v2_core::config::AppConfig;

const NAME: &str = "queue-progress.json";
const MAX: u64 = 16384;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Progress {
    plan: [u8; 32],
    saved: i64,
    // One prefix length per account, indexed by sorted ID, never by login order.
    counts: Vec<usize>,
    #[serde(default)]
    details: Vec<Detail>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Detail {
    matches: (u32, u32),
    skipped: u8,
}

impl Detail {
    fn valid(&self, done: usize, total: usize) -> bool {
        let (games, key) = self.matches;
        done <= total && total <= 4 && self.skipped >> done == 0
            && games <= 10000 && key <= games && (games == 0 || done < total)
    }
}

impl Progress {
    pub(super) fn new(cfg: &AppConfig, ids: &[u32], tasks: &[String]) -> Self {
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        let key = serde_json::to_vec(&(1, &sorted, tasks, cfg.task_queue_enabled,
            cfg.steam_rotation_enabled, cfg.steam_rotation_manual_order, &cfg.steam_rotation_accounts,
            &cfg.my_league, &cfg.weekly, &cfg.ai_ladder, &cfg.stud_training)).expect("serializable plan");
        Self { plan: Sha256::digest(key).into(), saved: 0, counts: vec![0; ids.len()], details: vec![Detail::default(); ids.len()] }
    }

    fn read(dir: &Path) -> Option<Self> {
        let mut data = Vec::new();
        fs::File::open(dir.join(NAME)).ok()?.take(MAX + 1).read_to_end(&mut data).ok()?;
        if data.len() as u64 > MAX { return None; }
        let mut cp: Self = serde_json::from_slice(&data).ok()?;
        // v3.5.2 stored only the length of the processed prefix.
        if cp.details.is_empty() { cp.details.resize(cp.counts.len(), Detail::default()); }
        if cp.details.len() != cp.counts.len() { return None; }
        let age = chrono::Utc::now().timestamp().saturating_sub(cp.saved);
        (0..=86400).contains(&age).then_some(cp)
    }

    pub(super) fn offered(dir: &Path) -> usize {
        Self::read(dir).map_or(0, |p| p.counts.iter().zip(&p.details)
            .filter(|(k, d)| d.valid(**k, 4))
            .map(|(k, d)| *k + usize::from(d.matches.0 > 0)).sum())
    }

    pub(super) fn restore(&mut self, dir: &Path, total: usize) -> Result<(), String> {
        let saved = Self::read(dir).filter(|p| p.plan == self.plan
            && p.counts.len() == self.counts.len() && p.counts.iter().zip(&p.details).all(|(&k,d)| d.valid(k, total))
            && p.counts.iter().any(|&k| k < total) && (p.counts.iter().any(|&k| k > 0) || p.details.iter().any(|d| d.matches.0 > 0)))
            .ok_or("队列进度已过期或账号、任务、设置有变化。未启动，请检查后选择重新开始。")?;
        *self = saved;
        Ok(())
    }

    pub(super) fn completed(&self, ids: &[u32], target: u32) -> usize {
        self.counts[ids.iter().filter(|&&id| id < target).count()]
    }

    pub(super) fn partial(&self, ids: &[u32], target: u32) -> (u32, u32) {
        self.details[ids.iter().filter(|&&id| id < target).count()].matches
    }

    pub(super) fn skipped(&self, ids: &[u32], target: u32) -> u8 {
        self.details[ids.iter().filter(|&&id| id < target).count()].skipped
    }

    pub(super) fn save_matches(&mut self, dir: &Path, ids: &[u32], target: u32, matches: (u32,u32)) -> io::Result<()> {
        let i = ids.iter().filter(|&&id| id < target).count();
        let prev = self.details[i].matches;
        if matches == prev { return Ok(()); }
        if matches.0 <= prev.0 || matches.1 < prev.1 || matches.1 > matches.0 || matches.0 > 10000 {
            return Err(io::Error::other("场次计数异常"));
        }
        self.details[i].matches = matches;
        self.persist(dir)
    }

    pub(super) fn record(&mut self, dir: &Path, ids: &[u32], target: u32, done: usize, skipped: bool) -> io::Result<()> {
        let index = ids.iter().filter(|&&id| id < target).count();
        if skipped { self.details[index].skipped |= 1 << (done - 1); }
        self.details[index].matches = (0, 0);
        self.counts[index] = done;
        self.persist(dir)
    }

    fn persist(&mut self, dir: &Path) -> io::Result<()> {
        self.saved = chrono::Utc::now().timestamp();
        let temp = dir.join("queue-progress.json.tmp");
        let mut file = fs::File::create(&temp)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, dir.join(NAME))
    }

    pub(super) fn clear(dir: &Path) -> Result<(), String> {
        match fs::remove_file(dir.join(NAME)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("清理旧队列进度失败，{e}")),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_task_resume_and_legacy_prefix_are_distinct() {
        let dir = std::env::temp_dir().join(format!("efb-first-task-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 10;
        let tasks = vec!["intl".into(), "intlweekly".into()];
        let mut p = Progress::new(&cfg, &[42], &tasks);
        p.save_matches(&dir, &[42], 42, (6, 1)).unwrap();
        assert_eq!(Progress::offered(&dir), 1);
        let mut resumed = Progress::new(&cfg, &[42], &tasks);
        resumed.restore(&dir, 2).unwrap();
        assert_eq!(resumed.partial(&[42], 42), (6, 1));
        assert_eq!(resumed.completed(&[42], 42), 0);
        p.details[0].matches = (6, 7);
        p.persist(&dir).unwrap();
        assert!(resumed.restore(&dir, 2).is_err());
        let legacy = serde_json::json!({"plan":p.plan,"saved":p.saved,"counts":[1]});
        fs::write(dir.join(NAME), legacy.to_string()).unwrap();
        resumed.restore(&dir, 2).unwrap();
        assert_eq!(resumed.completed(&[42], 42), 1);
        assert_eq!(resumed.partial(&[42], 42), (0, 0));
        Progress::clear(&dir).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn resume_follows_identity_and_rejects_changed_plan_or_expiry() {
        let dir = std::env::temp_dir().join(format!("efb-queue-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut cfg = AppConfig::default();
        let tasks = vec!["intl".to_owned(), "intlweekly".to_owned()];
        let mut p = Progress::new(&cfg, &[41, 21], &tasks);
        p.record(&dir, &[41, 21], 41, 1, false).unwrap();
        assert_eq!(Progress::offered(&dir), 1);
        p.save_matches(&dir, &[41, 21], 21, (6, 2)).unwrap();
        assert_eq!(Progress::offered(&dir), 2);
        let mut q = Progress::new(&cfg, &[21, 41], &tasks);
        q.restore(&dir, 2).unwrap();
        assert_eq!(q.completed(&[21, 41], 41), 1);
        assert_eq!(q.completed(&[21, 41], 21), 0);
        assert_eq!(q.partial(&[21, 41], 21), (6, 2));
        assert_eq!(q.partial(&[21, 41], 41), (0, 0));
        assert!(q.save_matches(&dir, &[21, 41], 21, (5, 2)).is_err());
        q.record(&dir, &[21, 41], 21, 1, true).unwrap();
        q.restore(&dir, 2).unwrap();
        assert_eq!(q.skipped(&[21, 41], 21), 1);
        assert_eq!(q.partial(&[21, 41], 21), (0, 0));
        assert!(Progress::new(&cfg, &[41, 22], &tasks).restore(&dir, 2).is_err());
        cfg.my_league.stop_after_matches += 1;
        assert!(Progress::new(&cfg, &[41, 21], &tasks).restore(&dir, 2).is_err());
        p.saved -= 86401;
        fs::write(dir.join(NAME), serde_json::to_vec(&p).unwrap()).unwrap();
        assert!(q.restore(&dir, 2).is_err());
        Progress::clear(&dir).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
