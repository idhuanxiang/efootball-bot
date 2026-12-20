//! Transfer event-time snapshots to a host-owned, best-effort writer. The
//! gameplay worker never waits for a slot, an encoder, or filesystem calls.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Local};

use super::{diagnostic_queue, lock, HostState};
use crate::frame_ring::{FrameRing, LatestFrame};
#[cfg(target_os = "windows")]
use crate::sampling::{self, DiagnosticReservation, SharedSampling};

struct FailureDump {
    at: DateTime<Local>,
    frame: Option<Arc<LatestFrame>>,
    history: Vec<Arc<LatestFrame>>,
    post_roll: Option<PostRoll>,
    // Snapshot just the strings we actually write, not future session logs.
    logs: Vec<(String, String, String)>,
    navigation: Vec<v2_bot::engine::NavigationEvent>,
    last_error: Option<String>,
    queue: Option<serde_json::Value>,
}

struct PostRoll {
    ring: FrameRing,
    generation: u64,
    at: SystemTime,
    until: Instant,
}

enum Job {
    Dump(FailureDump),
    #[cfg(target_os = "windows")]
    Unpaired {
        frame: Arc<LatestFrame>,
        detail: String,
        at: DateTime<Local>,
        reservation: DiagnosticReservation,
    },
}

pub(super) struct DiagnosticWriter {
    sender: Option<SyncSender<Job>>,
    dropped: AtomicU64,
}

impl DiagnosticWriter {
    pub(super) fn new(data_dir: PathBuf, state: &Arc<Mutex<HostState>>) -> Self {
        let weak_state = Arc::downgrade(state);
        let mut failed = 0_u64;
        let sender = diagnostic_queue::spawn(move |job: Job| {
            let (level, message) = match job.write(&data_dir) {
                Ok(entry) => entry,
                Err(err) => {
                    failed = failed.saturating_add(1);
                    // A full disk can affect every diagnostic. Log the first
                    // and powers of two while keeping the precise count.
                    if !failed.is_power_of_two() {
                        return;
                    }
                    ("warn", format!("诊断写盘失败（累计 {failed} 次）：{err}"))
                }
            };
            if let Some(state) = weak_state.upgrade() {
                lock(&state).push_log(level, message);
            } else {
                crate::file_log::write(level, &message);
            }
        })
        .ok();
        Self {
            sender,
            dropped: AtomicU64::new(0),
        }
    }

    fn submit(&self, job: Job, state: &Arc<Mutex<HostState>>) {
        let reason = match self.sender.as_ref() {
            Some(sender) => match sender.try_send(job) {
                Ok(()) => return,
                Err(TrySendError::Full(_)) => "队列已满",
                Err(TrySendError::Disconnected(_)) => "写盘线程已退出",
            },
            None => "写盘线程未启动",
        };
        let dropped = self
            .dropped
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if dropped.is_power_of_two() {
            lock(state).push_log("warn", format!("诊断已跳过（{reason}，累计 {dropped} 次）"));
        }
    }

    pub(super) fn dump(&self, ring: &FrameRing, state: &Arc<Mutex<HostState>>) {
        let at = Local::now();
        let (frame, history, post_roll) = ring.try_lock().ok().map(|buffer| {
            let replay = buffer.history_enabled.then(|| PostRoll {
                ring: Arc::clone(ring),
                generation: buffer.session_generation,
                at: SystemTime::now(),
                until: Instant::now() + Duration::from_millis(1000),
            });
            (buffer.latest.clone(), buffer.history(), replay)
        }).unwrap_or_default();
        let (logs, last_error, navigation, queue) = {
            let st = lock(state);
            let logs = st
                .logs
                .iter()
                .map(|l| (l.ts.clone(), l.level.clone(), l.message.clone()))
                .collect();
            let queue = st.rotation_owner.as_ref().map(|_| serde_json::json!({
                "task": st.rotation_view.task_id,
                "retries": st.rotation_view.retry_count,
                "completed_tasks": st.rotation_view.completed_tasks,
                "skipped_tasks": st.rotation_view.skipped_tasks,
                "matches": st.matches_done,
                "key_matches": st.key_matches,
                "last_action": st.last_action,
                "stop_reason": st.stop_reason,
            }));
            (logs, st.last_error.clone(), st.navigation.iter().cloned().collect(), queue)
        };
        self.submit(
            Job::Dump(FailureDump {
                at,
                frame,
                history,
                post_roll,
                logs,
                navigation,
                last_error,
                queue,
            }),
            state,
        );
    }

    #[cfg(target_os = "windows")]
    pub(super) fn unpaired(
        &self,
        ring: &FrameRing,
        state: &Arc<Mutex<HostState>>,
        samples: &SharedSampling,
        detail: &str,
        throttle_secs: u64,
        per_day: u32,
    ) {
        let Some(frame) = ring.try_lock().ok().and_then(|g| g.latest.clone()) else {
            return;
        };
        let at = Local::now();
        if let Some(reservation) =
            sampling::reserve_diagnostic(samples, &at, Instant::now(), throttle_secs, per_day)
        {
            self.submit(
                Job::Unpaired {
                    frame,
                    detail: detail.into(),
                    at,
                    reservation,
                },
                state,
            );
        }
    }
}

impl Job {
    fn write(self, data_dir: &Path) -> io::Result<(&'static str, String)> {
        match self {
            Self::Dump(dump) => dump
                .write(data_dir)
                .map(|dir| ("warn", format!("异常转储已保存：{}", dir.display()))),
            #[cfg(target_os = "windows")]
            Self::Unpaired {
                frame,
                detail,
                at,
                reservation,
            } => {
                let result = sampling::save_unpaired_frame_at(data_dir, &frame, &detail, at);
                if let Some(path) = result {
                    reservation.saved();
                    Ok((
                        "info",
                        format!("识别失败截图（仅诊断，不用于训练）：{}", path.display()),
                    ))
                } else {
                    Err(io::Error::other("识别失败截图未保存"))
                }
            }
        }
    }
}

impl FailureDump {
    fn write(self, data_dir: &Path) -> io::Result<PathBuf> {
        let root = data_dir.join("dumps");
        fs::create_dir_all(&root)?;
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let stamp = self.at.format("%Y%m%d-%H%M%S%9f");
        let dir = loop {
            let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let dir = root.join(format!("{stamp}-{}-{seq:016x}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let status = serde_json::json!({
            "at": self.at.format("%Y-%m-%d %H:%M:%S").to_string(),
            "last_error": self.last_error,
            "queue": self.queue,
        });
        let logs = self
            .logs
            .into_iter()
            .map(|(ts, level, text)| format!("[{ts}] [{level}] {text}"))
            .collect::<Vec<_>>()
            .join("\n");
        // Write reports independently; a failed PNG must not discard useful logs.
        let status_result = fs::write(dir.join("status.json"), status.to_string());
        let log_result = fs::write(dir.join("logs.txt"), logs);
        let navigation_result = serde_json::to_vec_pretty(&self.navigation)
            .map_err(io::Error::other)
            .and_then(|json| fs::write(dir.join("navigation.json"), json));
        let image_result = self.frame.map_or(Ok(()), |frame| {
            frame
                .png()
                .ok_or_else(|| io::Error::other("PNG 编码失败"))
                .and_then(|png| fs::write(dir.join("frame.png"), png))
        });
        let replay_result = write_replay_frames(&dir, self.history, self.post_roll);
        status_result
            .and(log_result)
            .and(navigation_result)
            .and(image_result)
            .and(replay_result)
            .map_err(|e| io::Error::new(e.kind(), format!("{}：{e}", dir.display())))?;
        Ok(dir)
    }
}

fn write_replay_frames(
    dir: &Path, mut frames: Vec<Arc<LatestFrame>>, post: Option<PostRoll>,
) -> io::Result<()> {
    if let Some(post) = post {
        std::thread::sleep(post.until.saturating_duration_since(Instant::now()));
        if let Ok(buffer) = post.ring.try_lock() {
            if buffer.session_generation == post.generation {
                frames.extend(buffer.history().into_iter().filter(|frame| {
                    frame.at.duration_since(post.at).is_ok_and(|age| age > Duration::ZERO
                        && age <= Duration::from_secs(1))
                }));
            }
        }
    }
    if frames.is_empty() {
        return Ok(());
    }
    let mut index = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        if let Some(png) = frame.png() {
            let name = format!("replay-{i:02}.png");
            fs::write(dir.join(&name), png)?;
            index.push(serde_json::json!({
                "file": name,
                "at": DateTime::<chrono::Utc>::from(frame.at).to_rfc3339(),
                "black": frame.black,
            }));
        }
    }
    fs::write(dir.join("replay.json"), serde_json::to_vec_pretty(&index).map_err(io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(at: DateTime<Local>, message: &str) -> FailureDump {
        FailureDump {
            at,
            frame: None,
            history: Vec::new(),
            post_roll: None,
            logs: vec![("time".into(), "warn".into(), message.into())],
            navigation: Vec::new(),
            last_error: Some(message.into()),
            queue: None,
        }
    }

    fn wait_for_log(state: &Arc<Mutex<HostState>>, prefix: &str) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if lock(state)
                .logs
                .iter()
                .any(|entry| entry.message.starts_with(prefix))
            {
                return;
            }
            assert!(std::time::Instant::now() < until, "missing log: {prefix}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn background_writer_reports_disk_failure_and_writes_later_snapshot() {
        let path = std::env::temp_dir().join(format!(
            "bot-diag-writer-test-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap(),
        ));
        fs::write(&path, b"not a directory").unwrap();
        let state = Arc::new(Mutex::new(HostState::default()));
        let writer = DiagnosticWriter::new(path.clone(), &state);
        let ring = crate::frame_ring::new_frame_ring();
        writer.dump(&ring, &state);
        wait_for_log(&state, "诊断写盘失败（累计 1 次）");
        fs::remove_file(&path).unwrap();

        lock(&ring).latest = Some(Arc::new(LatestFrame::new(
            vec![20, 10, 10],
            1,
            1,
            false,
            std::time::SystemTime::now(),
        )));
        {
            let mut st = lock(&state);
            st.last_error = Some("发起时的错误".into());
            st.rotation_owner = Some(Arc::new(std::sync::atomic::AtomicBool::new(false)));
            st.rotation_view.task_id = Some("intl".into());
            st.rotation_view.account_id = Some("private-account".into());
            st.rotation_view.retry_count = 2;
        }
        writer.dump(&ring, &state);
        lock(&state).last_error = Some("下一轮错误".into());
        wait_for_log(&state, "异常转储已保存：");

        let dump = fs::read_dir(path.join("dumps"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let status = fs::read_to_string(dump.join("status.json")).unwrap();
        assert!(status.contains("发起时的错误") && !status.contains("下一轮错误"));
        let parsed: serde_json::Value = serde_json::from_str(&status).unwrap();
        assert_eq!(parsed["queue"]["task"], "intl");
        assert_eq!(parsed["queue"]["retries"], 2);
        assert!(!status.contains("private-account"));
        assert_eq!(
            &fs::read(dump.join("frame.png")).unwrap()[..8],
            b"\x89PNG\r\n\x1a\n"
        );
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn replay_is_bounded_and_does_not_cross_sessions() {
        let ring = crate::frame_ring::new_frame_ring();
        let now = SystemTime::now();
        let frame = |at| Arc::new(LatestFrame::new(vec![5, 10, 20], 1, 1, false, at));
        let history = {
            let mut buffer = lock(&ring);
            buffer.begin_session(10, true);
            for i in 0..10 {
                buffer.record(frame(now - Duration::from_millis(10 - i)));
            }
            let history = buffer.history();
            assert_eq!(history.len(), 8);
            buffer.begin_session(11, true);
            buffer.record(frame(now + Duration::from_millis(5)));
            history
        };
        let dir = std::env::temp_dir().join(format!(
            "v2-replay-{}-{}", std::process::id(), Local::now().timestamp_nanos_opt().unwrap(),
        ));
        fs::create_dir(&dir).unwrap();
        write_replay_frames(&dir, history, Some(PostRoll {
            ring, generation: 10, at: now, until: Instant::now(),
        })).unwrap();
        let index: Vec<serde_json::Value> =
            serde_json::from_slice(&fs::read(dir.join("replay.json")).unwrap()).unwrap();
        assert_eq!(index.len(), 8);
        assert!(dir.join("replay-07.png").is_file());
        assert!(!dir.join("replay-08.png").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn persists_event_snapshot_and_reports_unwritable_path_without_reuse() {
        let at = Local::now();
        let base_path = std::env::temp_dir().join(format!(
            "bot-diag-test-{}-{}",
            std::process::id(),
            at.timestamp_nanos_opt().unwrap()
        ));
        fs::write(&base_path, b"not a directory").unwrap();
        assert!(dump(at, "failure").write(&base_path).is_err());
        fs::remove_file(&base_path).unwrap();
        let a = dump(at, "one").write(&base_path).unwrap();
        let b = dump(at, "two").write(&base_path).unwrap();
        assert_ne!(a, b);
        assert_eq!(
            fs::read_to_string(a.join("logs.txt")).unwrap(),
            "[time] [warn] one"
        );
        assert_eq!(
            fs::read_to_string(b.join("logs.txt")).unwrap(),
            "[time] [warn] two"
        );
        fs::remove_dir_all(base_path).unwrap();
    }
}
