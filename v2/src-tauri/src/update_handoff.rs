//! A portable update keeps the old process alive as a watchdog. The verified
//! replacement is the only process allowed to overlap the quiesced old instance.
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Child,
    sync::OnceLock,
    time::{Duration, Instant},
};

pub(crate) const ARG: &str = "--update-handoff";
pub(crate) const STARTUP_TIMEOUT: Duration = Duration::from_secs(40);
const POLL: Duration = Duration::from_millis(50);

/// Use the same volume as the executable. A per-attempt nonce and the compiled
/// version prevent stale readiness markers from acknowledging another update.
pub(crate) struct Handoff {
    pending: PathBuf,
    claimed: PathBuf,
    ready: PathBuf,
    version: String,
    owner: bool,
}

impl Handoff {
    fn paths(exe: &Path, nonce: &str, version: &str, owner: bool) -> io::Result<Self> {
        let valid_nonce = nonce.len() <= 64
            && nonce.split_once('-').is_some_and(|(a, b)| {
                !a.is_empty()
                    && !b.is_empty()
                    && a.bytes().all(|c| c.is_ascii_digit())
                    && b.bytes().all(|c| c.is_ascii_digit())
            });
        if !valid_nonce {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid update nonce",
            ));
        }
        let marker = |kind| exe.with_extension(format!("update-{nonce}.{kind}"));
        Ok(Self {
            pending: marker("pending"),
            claimed: marker("claimed"),
            ready: marker("ready"),
            version: version.into(),
            owner,
        })
    }

    pub(crate) fn create(exe: &Path, nonce: &str, version: &str) -> io::Result<Self> {
        use io::Write;
        let mut handoff = Self::paths(exe, nonce, version, false)?;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&handoff.pending)?;
        handoff.owner = true;
        file.write_all(version.as_bytes())?;
        Ok(handoff)
    }

    fn claim(exe: &Path, nonce: &str, version: &str) -> io::Result<Self> {
        let handoff = Self::paths(exe, nonce, version, false)?;
        if fs::read(&handoff.pending)? != version.as_bytes() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected update version",
            ));
        }
        // Consume the ticket so a second accidental invocation cannot overlap.
        fs::rename(&handoff.pending, &handoff.claimed)?;
        Ok(handoff)
    }

    fn ready(&self) -> io::Result<()> {
        use io::Write;
        if fs::read(&self.claimed)? != self.version.as_bytes() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "update claim missing",
            ));
        }
        // Only an exact marker counts; an empty or partly written file is ignored.
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&self.ready)?;
        file.write_all(self.version.as_bytes())
    }

    pub(crate) fn wait_ready(&self, child: &mut Child, timeout: Duration) -> io::Result<()> {
        let start = Instant::now();
        loop {
            if let Some(exit) = child.try_wait()? {
                return Err(io::Error::other(format!("新进程在就绪前已退出：{exit}")));
            }
            if fs::read(&self.ready).is_ok_and(|data| data == self.version.as_bytes()) {
                return Ok(());
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "新版本未在时限内完成初始化",
                ));
            }
            std::thread::sleep(remaining.min(POLL));
        }
    }
}

impl Drop for Handoff {
    fn drop(&mut self) {
        if self.owner {
            for path in [&self.pending, &self.claimed, &self.ready] {
                let _ = fs::remove_file(path);
            }
        }
    }
}

static STARTUP: OnceLock<Handoff> = OnceLock::new();

pub(crate) fn claim_startup(nonce: &str, version: &str) -> io::Result<()> {
    if STARTUP.get().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "update already claimed",
        ));
    }
    let exe = std::env::current_exe()?;
    STARTUP
        .set(Handoff::claim(&exe, nonce, version)?)
        .map_err(|_| io::Error::new(io::ErrorKind::AlreadyExists, "update already claimed"))
}

pub(crate) fn startup_pending() -> bool {
    STARTUP.get().is_some_and(|s| s.claimed.is_file())
}

/// Called when the main React shell invokes its startup IPC, after native setup.
pub(crate) fn acknowledge_startup() -> io::Result<()> {
    let Some(startup) = STARTUP.get() else {
        return Ok(());
    };
    if !startup.claimed.is_file() {
        return Ok(());
    }
    match startup.ready() {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixture() -> (PathBuf, PathBuf) {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "v2-handoff-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Bot.exe");
        (dir, exe)
    }

    fn start(mode: &str) -> Child {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "update_handoff::tests::child_fixture"])
            .env("EB_HANDOFF_TEST", mode)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn child_fixture() {
        match std::env::var("EB_HANDOFF_TEST").as_deref() {
            Ok("ready") => {
                let exe = PathBuf::from(std::env::var_os("EB_HANDOFF_EXE").unwrap());
                let child = Handoff::claim(&exe, "123-456", "2.0.3").unwrap();
                child.ready().unwrap();
                std::thread::sleep(Duration::from_secs(15));
            }
            Ok("hang") => std::thread::sleep(Duration::from_secs(15)),
            _ => {}
        }
    }

    #[test]
    fn requires_matching_version_and_single_use_claim() {
        let (dir, exe) = fixture();
        assert!(Handoff::create(&exe, "../outside", "2.0.3").is_err());
        let parent = Handoff::create(&exe, "123-456", "2.0.3").unwrap();
        assert!(Handoff::claim(&exe, "123-456", "2.0.2").is_err());
        let child = Handoff::claim(&exe, "123-456", "2.0.3").unwrap();
        assert!(Handoff::claim(&exe, "123-456", "2.0.3").is_err());
        let mut process = start("hang");
        child.ready().unwrap();
        assert!(parent
            .wait_ready(&mut process, Duration::from_secs(1))
            .is_ok());
        process.kill().unwrap();
        process.wait().unwrap();
        drop(parent);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn readiness_crosses_actual_process_boundary() {
        let (dir, exe) = fixture();
        let parent = Handoff::create(&exe, "123-456", "2.0.3").unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "update_handoff::tests::child_fixture"])
            .env("EB_HANDOFF_TEST", "ready")
            .env("EB_HANDOFF_EXE", &exe)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(parent
            .wait_ready(&mut child, Duration::from_secs(3))
            .is_ok());
        child.kill().unwrap();
        child.wait().unwrap();
        drop(parent);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn detects_early_exit_and_timed_out_live_child() {
        let (dir, exe) = fixture();
        let handoff = Handoff::create(&exe, "123-456", "2.0.3").unwrap();
        let mut early = start("exit");
        assert_ne!(
            handoff
                .wait_ready(&mut early, Duration::from_secs(2))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        let mut hung = start("hang");
        assert_eq!(
            handoff
                .wait_ready(&mut hung, Duration::from_millis(150))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        hung.kill().unwrap();
        hung.wait().unwrap();
        drop(handoff);
        fs::remove_dir_all(dir).unwrap();
    }
}
