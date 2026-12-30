//! Explicit resume at completed task and match boundaries. Never replay input or login state.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::{self, Read, Write}, path::Path};
use v2_core::config::AppConfig;

const NAME: &str = "queue-progress.json";
const MAX: u64 = 16384;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Progress {
    plan: [u8; 32],
    // Only the plan digest is persisted. Keep the actual account set in memory.
    #[serde(skip)]
    accounts: Vec<u32>,
    #[serde(skip)]
    task_count: usize,
    saved: i64,
    // One prefix length per account, indexed by sorted ID, never by login order.
    counts: Vec<usize>,
    #[serde(default, deserialize_with = "read_details")]
    details: Vec<Detail>,
}

// Only the legacy format omitted this field. An explicitly empty array is
// damaged progress, not permission to replay a partially completed task.
fn read_details<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Detail>, D::Error> {
    let details = Vec::<Detail>::deserialize(d)?;
    if details.is_empty() {
        return Err(serde::de::Error::custom("队列场次明细为空"));
    }
    Ok(details)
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

#[derive(Clone, Serialize, Debug)]
pub(crate) struct Preview {
    account: usize,
    task: String,
    played: u32,
    key: u32,
    games: i32,
    keys: i32,
    settled: bool,
    next_account: Option<usize>,
    next_task: Option<String>,
    skipped_count: u32,
}

pub(super) fn reached((played, key): (u32, u32), (games, keys): (i32, i32)) -> Result<bool, String> {
    if (games > 0 && played > games as u32) || (keys > 0 && key > keys as u32) {
        return Err("断点场次超出任务目标，请检查后重新开始。".into());
    }
    Ok((games > 0 && played == games as u32) || (keys > 0 && key == keys as u32))
}

impl Progress {
    // A trusted end-of-match can precede the worker's final cleanup. On explicit
    // resume consume this boundary without replaying the last match or its inputs.
    pub(super) fn validate_resume(&mut self, cfg: &AppConfig, ids: &[u32], tasks: &[String]) -> Result<Preview, String> {
        if !self.same_accounts(ids) || self.details.len() != ids.len()
            || self.counts.len() != ids.len() || tasks.is_empty()
            || self.details.iter().zip(&self.counts).any(|(d,&done)| !d.valid(done, self.task_count))
            || tasks.len() != self.task_count || self.plan != Self::new(cfg, ids, tasks).plan {
            return Err("账号列表无效或重复，请重新核对队列。".into());
        }
        let mut preview = None;
        let mut boundaries = Vec::new();
        for (idx, &id) in ids.iter().enumerate() {
            let done = self.completed(ids, id);
            let Some(task) = tasks.get(done) else { continue };
            let (played, key) = self.partial(ids, id);
            let limits = super::find_module(task).and_then(|m| m.resume_limits(cfg));
            if played > 0 && limits.is_none() { return Err("当前任务不支持恢复场次".into()); }
            let (games, keys) = limits.unwrap_or_default();
            let settled = reached((played, key), (games, keys))?;
            preview.get_or_insert_with(|| Preview {
                account: idx + 1, task: task.clone(), played, key, games, keys, settled,
                next_account: None, next_task: None, skipped_count: 0,
            });
            if settled {
                let i = ids.iter().filter(|&&n| n < id).count();
                boundaries.push(i);
            }
        }
        // Apply settled accounts only after every account passed validation.
        for i in boundaries {
            self.counts[i] += 1;
            self.details[i].matches = (0, 0);
        }
        let mut p = preview.ok_or("队列已全部完成")?;
        // Resolve only after all completed boundaries are consumed. Account
        // order can differ from the sorted checkpoint slots.
        for (idx, &id) in ids.iter().enumerate() {
            p.skipped_count += self.skipped(ids,id).count_ones();
            if p.next_task.is_none() {
                if let Some(task) = tasks.get(self.completed(ids,id)) {
                    p.next_task = Some(task.clone());
                    p.next_account = Some(idx+1);
                }
            }
        }
        Ok(p)
    }

    pub(super) fn new(cfg: &AppConfig, ids: &[u32], tasks: &[String]) -> Self {
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        let key = serde_json::to_vec(&(1, &sorted, tasks, cfg.task_queue_enabled,
            cfg.steam_rotation_enabled, cfg.steam_rotation_manual_order, &cfg.steam_rotation_accounts,
            &cfg.my_league, &cfg.weekly, &cfg.ai_ladder, &cfg.stud_training)).expect("serializable plan");
        Self { task_count: tasks.len(), accounts: sorted, plan: Sha256::digest(key).into(), saved: 0, counts: vec![0; ids.len()], details: vec![Detail::default(); ids.len()] }
    }

    fn read(dir: &Path) -> Option<Self> {
        let mut data = Vec::new();
        fs::File::open(dir.join(NAME)).ok()?.take(MAX + 1).read_to_end(&mut data).ok()?;
        if data.len() as u64 > MAX { return None; }
        let mut cp: Self = serde_json::from_slice(&data).ok()?;
        // v3.5.2 stored only the length of the processed prefix.
        if cp.details.is_empty() { cp.details.resize(cp.counts.len(), Detail::default()); }
        // The preview must not advertise a partial resume if another account is corrupt.
        if cp.details.len() != cp.counts.len()
            || !cp.counts.iter().zip(&cp.details).all(|(&k,d)| d.valid(k, 4))
        { return None; }
        let age = chrono::Utc::now().timestamp().saturating_sub(cp.saved);
        (0..=86400).contains(&age).then_some(cp)
    }

    pub(super) fn offered(dir: &Path) -> usize {
        Self::read(dir).map_or(0, |p| p.counts.iter().zip(&p.details)
            .map(|(k, d)| *k + usize::from(d.matches.0 > 0)).sum())
    }

    pub(super) fn restore(&mut self, dir: &Path, total: usize) -> Result<(), String> {
        let saved = Self::read(dir).filter(|p| total == self.task_count && p.plan == self.plan
            && p.counts.len() == self.counts.len() && p.counts.iter().zip(&p.details).all(|(&k,d)| d.valid(k, total))
            && p.counts.iter().any(|&k| k < total) && (p.counts.iter().any(|&k| k > 0) || p.details.iter().any(|d| d.matches.0 > 0)))
            .ok_or("队列进度已过期或账号、任务、设置有变化。未启动，请检查后选择重新开始。")?;
        *self = Self { task_count: total, accounts: std::mem::take(&mut self.accounts), ..saved };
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

    fn same_accounts(&self, ids: &[u32]) -> bool {
        !ids.is_empty() && ids.len() == self.accounts.len()
            && ids.iter().enumerate().all(|(i, id)| *id != 0
                && !ids[..i].contains(id) && self.accounts.binary_search(id).is_ok())
    }

    fn write_index(&self, ids: &[u32], target: u32) -> io::Result<usize> {
        if !self.same_accounts(ids) || !ids.contains(&target) {
            return Err(io::Error::other("账号与队列不匹配，保留原断点"));
        }
        Ok(ids.iter().filter(|&&id| id < target).count())
    }

    pub(super) fn save_matches(&mut self, dir: &Path, ids: &[u32], target: u32, task_idx: usize, matches: (u32,u32)) -> io::Result<()> {
        let i = self.write_index(ids, target)?;
        if self.counts[i] >= self.task_count { return Err(io::Error::other("队列已完成，拒绝迟到的场次记录")); }
        if self.counts[i] != task_idx { return Err(io::Error::other("任务已切换，拒绝迟到的场次记录")); }
        let prev = self.details[i].matches;
        if matches == prev { return Ok(()); }
        if matches.0 <= prev.0 || matches.1 < prev.1 || matches.1 > matches.0 || matches.0 > 10000
            || matches.1 - prev.1 > matches.0 - prev.0 {
            return Err(io::Error::other("场次计数异常"));
        }
        let mut next = self.clone();
        next.details[i].matches = matches;
        self.commit(dir, next)
    }

    pub(super) fn record(&mut self, dir: &Path, ids: &[u32], target: u32, done: usize, skipped: bool) -> io::Result<()> {
        let index = self.write_index(ids, target)?;
        if done > self.task_count || !(1..=4).contains(&done) || done != self.counts[index] + 1 {
            return Err(io::Error::other("任务进度重复或越界，保留原断点"));
        }
        let mut next = self.clone();
        if skipped { next.details[index].skipped |= 1 << (done - 1); }
        next.details[index].matches = (0, 0);
        next.counts[index] = done;
        self.commit(dir, next)
    }

    /// Persist the queue boundary before acknowledging any separately durable
    /// business ledger. A failed checkpoint must leave that ledger intact;
    /// an acknowledgement failure leaves the new checkpoint intact as well.
    pub(super) fn record_then_ack(
        &mut self, dir: &Path, ids: &[u32], target: u32, done: usize,
        skipped: bool, ack: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        self.record(dir, ids, target, done, skipped)
            .map_err(|e| format!("写入队列进度失败，已停止：{e}"))?;
        if !skipped {
            ack().map_err(|e| format!("队列断点已保存，但工坊账本清理未核实，已保留记录：{e}"))?;
        }
        Ok(())
    }

    fn commit(&mut self, dir: &Path, mut next: Self) -> io::Result<()> {
        next.persist(dir)?;
        *self = next;
        Ok(())
    }

    fn persist(&mut self, dir: &Path) -> io::Result<()> {
        self.saved = chrono::Utc::now().timestamp();
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 > MAX {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "队列进度超过可读取大小，保留原断点"));
        }
        let temp = dir.join("queue-progress.json.tmp");
        let mut file = fs::File::create(&temp)?;
        file.write_all(&bytes)?;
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
    fn corrupt_details_cannot_fall_back_to_legacy_or_erase_another_account() {
        let dir = std::env::temp_dir().join(format!("efb-queue-details-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 5;
        let tasks = ["intl".into(), "intlweekly".into()];
        for ids in [&[7u32][..], &[9, 7][..]] {
            let mut p = Progress::new(&cfg, ids, &tasks);
            p.save_matches(&dir, ids, 7, 0, (4, 2)).unwrap();
            let mut bad = serde_json::to_value(&p).unwrap();
            bad["counts"][0] = 1.into();
            bad["details"] = serde_json::json!([]);
            fs::write(dir.join(NAME), bad.to_string()).unwrap();
            assert_eq!(Progress::offered(&dir), 0);
            assert!(p.restore(&dir, 2).is_err());
            assert_eq!(p.partial(ids, 7), (4, 2));
            assert_eq!(p.completed(ids, 7), 0);
            bad.as_object_mut().unwrap().remove("details");
            fs::write(dir.join(NAME), bad.to_string()).unwrap();
            p.restore(&dir, 2).unwrap();
            assert_eq!(p.completed(ids, 7), 1);
            assert_eq!(p.partial(ids, 7), (0, 0));
        }
        Progress::clear(&dir).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn oversized_checkpoint_preserves_the_last_readable_file() {
        let dir = std::env::temp_dir().join(format!("efb-queue-size-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cfg = AppConfig::default();
        let tasks = ["intl".into(), "intlweekly".into()];
        let mut p = Progress::new(&cfg, &[7], &tasks);
        p.record(&dir, &[7], 7, 1, false).unwrap();
        let ids: Vec<_> = (1..=1000).collect();
        let mut big = Progress::new(&cfg, &ids, &tasks);
        assert_eq!(big.record(&dir, &ids, 7, 1, false).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(big.completed(&ids, 7), 0);
        p.restore(&dir, 2).unwrap();
        assert_eq!(p.completed(&[7], 7), 1);
        Progress::clear(&dir).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn stale_task_and_corrupt_terminal_state_cannot_replace_resume() {
        let cfg = AppConfig::default();
        let tasks = ["intl".into(), "intlweekly".into()];
        let mut p = Progress::new(&cfg, &[7], &tasks);
        p.counts[0] = 1;
        let error = p.save_matches(Path::new(file!()), &[7], 7, 0, (5, 0)).unwrap_err();
        assert!(error.to_string().contains("任务已切换"));
        assert_eq!(p.partial(&[7], 7), (0, 0));
        p.counts[0] = 2;
        p.details[0].matches = (1, 0);
        assert!(p.validate_resume(&cfg, &[7], &tasks).is_err());
        p.counts.clear();
        assert!(p.validate_resume(&cfg, &[7], &tasks).is_err());
    }

    #[test]
    fn finished_queue_rejects_late_events_and_changed_tasks() {
        let cfg = AppConfig::default();
        let mut p = Progress::new(&cfg, &[7], &["intl".into()]);
        assert!(p.validate_resume(&cfg, &[7], &["intlweekly".into()]).is_err());
        p.counts[0] = 1;
        let path = Path::new(file!());
        assert!(p.save_matches(path, &[7], 7, 0, (1,0)).unwrap_err().to_string().contains("队列已完成"));
        assert!(p.record(path, &[7], 7, 2, false).unwrap_err().to_string().contains("越界"));
        assert_eq!(p.completed(&[7], 7), 1);
    }

    #[test]
    fn stud_queue_ack_only_after_durable_checkpoint() {
        let dir = std::env::temp_dir().join(format!("efb-stud-queue-ack-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ids = [7];
        let tasks = ["intlstudtrain".to_owned(), "intlweekly".to_owned()];
        let cfg = AppConfig::default();
        let mut p = Progress::new(&cfg, &ids, &tasks);
        let missing = dir.join("missing-parent");
        let calls = std::cell::Cell::new(0);
        assert!(p.record_then_ack(&missing, &ids, 7, 1, false, || {
            calls.set(calls.get() + 1); Ok(())
        }).is_err());
        assert_eq!(calls.get(), 0);
        assert_eq!(p.completed(&ids, 7), 0);

        // Crash/failure in the acknowledgement may leave the completed
        // workshop ledger. The already-durable queue must not replay it.
        assert!(p.record_then_ack(&dir, &ids, 7, 1, false, || {
            calls.set(calls.get() + 1);
            assert_eq!(Progress::read(&dir).unwrap().counts, vec![1]);
            Err("fixture cleanup interruption".into())
        }).is_err());
        assert_eq!(calls.get(), 1);
        assert_eq!(p.completed(&ids, 7), 1);
        let mut reopened = Progress::new(&cfg, &ids, &tasks);
        reopened.restore(&dir, 2).unwrap();
        assert_eq!(reopened.completed(&ids, 7), 1);

        // Skipped/non-successful tasks must never acknowledge business success.
        reopened.record_then_ack(&dir, &ids, 7, 2, true, || {
            calls.set(calls.get() + 1); Ok(())
        }).unwrap();
        assert_eq!(calls.get(), 1);
        Progress::clear(&dir).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn failed_checkpoint_cannot_advance_or_skip_tasks() {
        let tasks = vec!["intl".into(), "intlweekly".into()];
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 3;
        let ids = &[7, 9];
        let mut p = Progress::new(&cfg, ids, &tasks);
        let missing = Path::new(file!()).join("not-a-directory");
        assert!(p.save_matches(&missing, ids, 7, 0, (1, 0)).is_err());
        assert_eq!(p.partial(ids, 7), (0, 0));
        assert!(p.record(&missing, ids, 7, 1, true).is_err());
        assert_eq!((p.completed(ids, 7), p.skipped(ids, 7)), (0, 0));
        assert!(p.record(&missing, ids, 7, 2, false).unwrap_err().to_string().contains("越界"));
        p.details[0].matches = (3, 0);
        p.details[1].matches = (4, 0);
        assert!(p.validate_resume(&cfg, ids, &tasks).is_err());
        assert_eq!(p.completed(ids, 7), 0);
        assert_eq!(p.partial(ids, 7), (3, 0));
    }

    #[test]
    fn invalid_writer_cannot_overwrite_another_account() {
        let mut p = Progress::new(&AppConfig::default(), &[4, 17], &["intl".into()]);
        p.details[0].matches = (5, 1);
        assert!(p.save_matches(Path::new("."), &[4, 17], 4, 0, (6, 3)).is_err());
        assert_eq!(p.details[0].matches, (5, 1));
        assert!(p.write_index(&[4, 17], 9).is_err());
        assert!(p.write_index(&[4, 9], 9).is_err());
        assert!(p.write_index(&[4, 4], 4).is_err());
        assert_eq!(p.write_index(&[17, 4], 17).unwrap(), 1);
        assert!(p.record(Path::new("."), &[4, 17], 4, 0, true).is_err());
    }

    #[test]
    fn reached_boundary_is_consumed_once_and_never_replayed() {
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 10;
        cfg.my_league.stop_after_key_matches = 2;
        let tasks = vec!["intl".into(),"intlweekly".into()];
        for (counts, settled) in [((9,1),false), ((10,1),true), ((6,2),true)] {
            let mut p = Progress::new(&cfg, &[42], &tasks);
            p.details[0].matches = counts;
            let info = p.validate_resume(&cfg, &[42], &tasks).unwrap();
            assert_eq!(info.settled, settled);
            assert_eq!(p.completed(&[42], 42), usize::from(settled));
            let next = p.validate_resume(&cfg, &[42], &tasks).unwrap();
            assert_eq!(next.task, if settled { "intlweekly" } else { "intl" });
        }
        assert!(reached((11, 1), (10, 2)).is_err());
    }

    #[test]
    fn resume_preview_uses_first_unfinished_task_after_all_boundaries() {
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 2;
        let tasks = vec!["intl".into()];
        let ids = [51, 21, 42];
        let mut p = Progress::new(&cfg,&ids,&tasks);
        p.details[2].matches = (2,0);
        p.details[0].skipped = 1;
        p.counts[0] = 1;
        let view = p.validate_resume(&cfg,&ids,&tasks).unwrap();
        assert_eq!((view.next_account, view.next_task.as_deref(),view.skipped_count),(Some(3),Some("intl"),1));
        p.details[1].matches = (2,0);
        assert!(p.validate_resume(&cfg,&ids,&tasks).unwrap().next_task.is_none());
    }

    #[test]
    fn persisted_final_match_survives_restart_and_account_reordering() {
        let dir = std::env::temp_dir().join(format!("efb-boundary-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 3;
        let tasks = vec!["intl".into()];
        let mut p = Progress::new(&cfg, &[17, 4], &tasks);
        p.save_matches(&dir, &[17, 4], 17, 0, (3, 1)).unwrap();
        let mut loaded = Progress::new(&cfg, &[4, 17], &tasks);
        loaded.restore(&dir, 1).unwrap();
        let first = loaded.validate_resume(&cfg, &[4, 17], &tasks).unwrap();
        assert_eq!(first.account, 1);
        assert!(!first.settled);
        assert_eq!(loaded.completed(&[4, 17], 17), 1);
        assert_eq!(loaded.partial(&[4, 17], 17), (0, 0));
        assert_eq!(loaded.completed(&[4, 17], 4), 0);
        Progress::clear(&dir).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn first_task_resume_and_legacy_prefix_are_distinct() {
        let dir = std::env::temp_dir().join(format!("efb-first-task-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 10;
        let tasks = vec!["intl".into(), "intlweekly".into()];
        let mut p = Progress::new(&cfg, &[42], &tasks);
        p.save_matches(&dir, &[42], 42, 0, (6, 1)).unwrap();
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
        p.save_matches(&dir, &[41, 21], 21, 0, (6, 2)).unwrap();
        assert_eq!(Progress::offered(&dir), 2);
        let mut q = Progress::new(&cfg, &[21, 41], &tasks);
        q.restore(&dir, 2).unwrap();
        assert_eq!(q.completed(&[21, 41], 41), 1);
        assert_eq!(q.completed(&[21, 41], 21), 0);
        assert_eq!(q.partial(&[21, 41], 21), (6, 2));
        assert_eq!(q.partial(&[21, 41], 41), (0, 0));
        assert!(q.save_matches(&dir, &[21, 41], 21, 0, (5, 2)).is_err());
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
