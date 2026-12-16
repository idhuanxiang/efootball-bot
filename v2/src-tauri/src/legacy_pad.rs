//! Retire only the old generated launchers whose local executable is gone.
//! The old logon tasks may still run as administrator. Never redirect them
//! to a new binary or execute their contents. Leave an inert file for WSH.
use std::{fs, io::{self, Write}, path::{Path, PathBuf}};

const HEADER: &str = "' EfootballBot auto-generated launcher shim (stable target for scheduled tasks)";
const RETIRED: &[u8] = b"' EfootballBot: missing legacy launcher retired. Original saved alongside as .bak.\r\n";

fn target(bytes: &[u8], mode: &str) -> Option<PathBuf> {
    let text = if let Some(raw) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if raw.len() % 2 != 0 { return None; }
        let units: Vec<_> = raw.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        String::from_utf16(&units).ok()?
    } else {
        std::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}').to_owned()
    };
    let mut lines = text.lines();
    if lines.next()? != HEADER { return None; }
    let path = lines.next()?
        .strip_prefix("CreateObject(\"WScript.Shell\").Run \"\"\"")?
        .strip_suffix(&format!("\"\" --pad-config pad-{mode}\", 0, False"))?;
    if lines.next().is_some() || path.contains(['"', '%', '\0']) { return None; }
    let exe = PathBuf::from(path);
    if !exe.is_absolute() || !exe.file_name()?.to_str()?.eq_ignore_ascii_case("EfootballBot.exe") {
        return None;
    }
    #[cfg(windows)]
    if !matches!(exe.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_))) { return None; }
    Some(exe)
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

pub(crate) fn retire(dir: &Path, mode: &str) -> io::Result<bool> {
    if !matches!(mode, "hide" | "restore") || !dir.try_exists()? || linked(&dir.symlink_metadata()?) {
        return Ok(false);
    }
    let script = dir.join(format!("pad-pad-{mode}.vbs"));
    if !script.try_exists()? { return Ok(false); }
    let meta = script.symlink_metadata()?;
    if !meta.is_file() || linked(&meta) || meta.len() > 8192 { return Ok(false); }
    let bytes = fs::read(&script)?;
    let Some(exe) = target(&bytes, mode) else { return Ok(false); };
    // A disconnected drive or denied access is not evidence of removal.
    if !exe.ancestors().last().is_some_and(Path::is_dir) || exe.try_exists()? {
        return Ok(false);
    }
    let backup = script.with_extension("vbs.bak");
    if !backup.try_exists()? { write_new(&backup, &bytes)?; }
    let meta = backup.symlink_metadata()?;
    if linked(&meta) || !meta.is_file() || meta.len() != bytes.len() as u64 || fs::read(&backup)? != bytes {
        return Err(io::Error::other("旧脚本备份冲突，已保留原文件"));
    }
    let tmp = script.with_extension(format!("vbs.{}.tmp", std::process::id()));
    write_new(&tmp, RETIRED)?;
    let result = (|| {
        if linked(&script.symlink_metadata()?) || fs::read(&script)? != bytes || exe.try_exists()? {
            return Err(io::Error::other("检查期间文件发生变化，跳过处理"));
        }
        fs::rename(&tmp, &script)?;
        Ok(true)
    })();
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result
}

#[cfg(windows)]
pub(crate) fn on_startup() {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return; };
    let dir = PathBuf::from(local).join("EfootballBot");
    if !dir.is_absolute() { return; }
    let _ = std::thread::Builder::new().name("legacy-pad-check".into()).spawn(move || {
        for mode in ["hide", "restore"] {
            match retire(&dir, mode) {
                Ok(true) => crate::file_log::write("info", &format!("已备份并停用失效的旧版手柄脚本 pad-{mode}")),
                Ok(false) => {}
                Err(e) => crate::file_log::write("warn", &format!("旧版手柄脚本 pad-{mode} 检查未完成：{e}")),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orphaned_launchers_only_backup_preserve_and_repeat() {
        let dir = std::env::temp_dir().join(format!("legacy-pad-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("旧 版").join("EfootballBot.exe");
        fs::create_dir(exe.parent().unwrap()).unwrap();
        for mode in ["hide", "restore"] {
            let script = dir.join(format!("pad-pad-{mode}.vbs"));
            let body = format!("{HEADER}\r\nCreateObject(\"WScript.Shell\").Run \"\"\"{}\"\" --pad-config pad-{mode}\", 0, False\r\n", exe.display());
            assert!(target(body.as_bytes(), if mode == "hide" { "restore" } else { "hide" }).is_none());
            fs::write(&script, format!("{body}' edited")).unwrap();
            assert!(!retire(&dir, mode).unwrap());
            let bytes: Vec<_> = format!("\u{feff}{body}").encode_utf16().flat_map(u16::to_le_bytes).collect();
            fs::write(&script, &bytes).unwrap();
            fs::write(&exe, b"fixture").unwrap();
            assert!(!retire(&dir, mode).unwrap());
            fs::remove_file(&exe).unwrap();
            let backup = script.with_extension("vbs.bak");
            fs::write(&backup, b"existing").unwrap();
            assert!(retire(&dir, mode).is_err());
            assert_eq!(fs::read(&script).unwrap(), bytes);
            fs::remove_file(&backup).unwrap();
            assert!(retire(&dir, mode).unwrap());
            assert_eq!(fs::read(&script).unwrap(), RETIRED);
            assert_eq!(fs::read(&backup).unwrap(), bytes);
            assert!(!retire(&dir, mode).unwrap());
            fs::remove_file(backup).unwrap();
            fs::remove_file(script).unwrap();
        }
        fs::remove_dir(exe.parent().unwrap()).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
