//! Diagnostic export only. Do not apply these transformations to the live logs.
use regex::Regex;
use serde_json::Value;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const MASK: &str = "[已隐藏]";
const MAX_LOG_FILES: usize = 5;
const MAX_LOG_BYTES: u64 = 256 * 1024;

// Text logs can contain URLs from arbitrary services, not just known webhook hosts.
static URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https?:(?:\\?/){2}[^\s"'<>]+"#).unwrap());
static PRIVATE_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:\b(?:[a-z0-9_-]*(?:token|password|passwd|secret|api[-_]?key|access[-_]?key|webhook|credential)[a-z0-9_-]*|authorization|cookie|set-cookie)\b(?:\\?["'])?[ \t]*[:=]|[?&](?:t|key)=)[^\r\n]*"#,
    )
    .unwrap()
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:bearer|basic)[ \t]+[A-Za-z0-9._~+/=-]{6,}").unwrap());
static USER_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)([a-z]:(?:\\+|/)users(?:\\+|/)|/(?:home|users)/)[^\\/\r\n"':]+"#).unwrap()
});
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?-u:\b)[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}(?-u:\b)").unwrap()
});
static STEAMID64: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)7656119\d{10}(?-u:\b)").unwrap());

pub(super) struct Redactor {
    values: Vec<String>,
}

impl Redactor {
    pub(super) fn new(config: &Value) -> Self {
        let mut values = Vec::new();
        collect_config_values(config, false, &mut values);
        values.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        Self { values }
    }

    pub(super) fn text(&self, input: &str) -> String {
        // Remove the original and JSON-escaped forms; the YAML log escapes slashes,
        // quotes and backslashes in the same way for these characters.
        let mut text = URL.replace_all(input, MASK).into_owned();
        text = PRIVATE_FIELD.replace_all(&text, MASK).into_owned();
        text = BEARER.replace_all(&text, MASK).into_owned();
        text = USER_PATH.replace_all(&text, "${1}[已隐藏]").into_owned();
        text = EMAIL.replace_all(&text, MASK).into_owned();
        text = STEAMID64.replace_all(&text, MASK).into_owned();
        for value in &self.values {
            // Never replace arbitrary one-character values across a whole log.
            // A labeled short secret is already removed by the rules above.
            if value.len() < 3 {
                continue;
            }
            text = text.replace(value, MASK);
            if let Ok(encoded) = serde_json::to_string(value) {
                let escaped = &encoded[1..encoded.len() - 1];
                if escaped != value {
                    text = text.replace(escaped, MASK);
                }
            }
        }
        text
    }

    pub(super) fn config(&self, input: Value) -> Value {
        match input {
            Value::Object(fields) => Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| {
                        if is_private_key(&key) {
                            (key, Value::String(MASK.to_owned()))
                        } else {
                            (self.text(&key), self.config(value))
                        }
                    })
                    .collect(),
            ),
            Value::Array(items) => {
                Value::Array(items.into_iter().map(|value| self.config(value)).collect())
            }
            Value::String(text) => Value::String(self.text(&text)),
            other => other,
        }
    }
}

fn is_private_key(key: &str) -> bool {
    let key: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    [
        "token",
        "password",
        "passwd",
        "secret",
        "apikey",
        "accesskey",
        "webhook",
        "credential",
        "authorization",
        "cookie",
    ]
    .iter()
    .any(|pattern| key.contains(pattern))
        || matches!(
            key.as_str(),
            "endpoint" | "instancename" | "username" | "prompt"
        )
}

fn collect_config_values(value: &Value, private: bool, out: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                collect_config_values(value, private || is_private_key(key), out);
            }
        }
        Value::Array(items) => {
            for value in items {
                collect_config_values(value, private, out);
            }
        }
        Value::String(s) if private && !s.is_empty() => out.push(s.clone()),
        _ => {}
    }
}

fn recent_log_paths(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut logs: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            let name = entry.file_name().into_string().ok()?;
            let (stem, extension) = name.rsplit_once('.')?;
            // Export first-party log names only, with no user-provided archive names.
            let stamp = stem.strip_prefix("bot-")?;
            if !file_type.is_file()
                || !matches!(extension, "yml" | "log" | "txt")
                || stamp.is_empty()
                || !stamp
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b == b'-' || b == b'r')
            {
                return None;
            }
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, name, entry.path()))
        })
        .collect();
    logs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    logs.into_iter()
        .take(MAX_LOG_FILES)
        .map(|(_, name, path)| (name, path))
        .collect()
}

fn read_log_tail(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(MAX_LOG_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(MAX_LOG_BYTES).read_to_end(&mut bytes)?;
    // At the cut boundary a partial line may start in the middle of a credential.
    // Drop it, even when this means the whole tail is empty.
    let bytes = if start == 0 {
        bytes.as_slice()
    } else {
        bytes
            .iter()
            .position(|&b| b == b'\n')
            .map_or(&[][..], |index| &bytes[index + 1..])
    };
    if bytes.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "日志非文本",
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

pub(super) fn export_recent_logs_with_skipped(
    source: &Path,
    dest: &Path,
    redactor: &Redactor,
) -> (Vec<PathBuf>, Vec<String>) {
    let mut exported = Vec::new();
    let mut skipped = Vec::new();
    for (name, path) in recent_log_paths(source) {
        let text = match read_log_tail(&path) {
            Ok(text) => text,
            Err(err) => {
                skipped.push(format!("{name} ({:?})", err.kind()));
                continue;
            }
        };
        if text.is_empty() {
            continue;
        }
        let dest = dest.join(format!("logs_{name}"));
        match fs::write(&dest, redactor.text(&text)) {
            Ok(()) => exported.push(dest),
            Err(err) => skipped.push(format!("{name} (write {:?})", err.kind())),
        }
    }
    (exported, skipped)
}

/// Collect only allowlisted fields: no machine/user name, event message, path or dump.
#[cfg(target_os = "windows")]
pub(super) fn windows_summary() -> String {
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    const SCRIPT: &str = r#"
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
'[VC++ x64 system runtime files]'
foreach ($dll in 'MSVCP140.dll','MSVCP140_1.dll','VCRUNTIME140.dll','VCRUNTIME140_1.dll') {
  try {
    $path = Join-Path ([Environment]::SystemDirectory) $dll
    $v = (Get-Item -LiteralPath $path -ErrorAction Stop).VersionInfo
    '{0} {1}.{2}.{3}.{4}' -f $dll,$v.FileMajorPart,$v.FileMinorPart,$v.FileBuildPart,$v.FilePrivatePart
  } catch { "$dll unavailable" }
}
'[GPU/Driver]'
try {
  $gpus = @(Get-CimInstance Win32_VideoController -OperationTimeoutSec 4 -ErrorAction Stop |
    Select-Object -First 8 Name,DriverVersion,DriverDate)
  ConvertTo-Json -InputObject $gpus -Compress -Depth 2
} catch { '(unavailable)' }
'[Recent display errors: up to 10, last 7 days]'
$since = (Get-Date).AddDays(-7)
Get-WinEvent -FilterHashtable @{LogName='System'; Id=4101; StartTime=$since} -MaxEvents 10 -ErrorAction SilentlyContinue |
  ForEach-Object { '{0:o} EventID={1}' -f $_.TimeCreated,$_.Id }
'[Recent application crashes/hangs: up to 10, last 7 days]'
Get-WinEvent -FilterHashtable @{LogName='Application'; Id=1000,1001,1002; StartTime=$since} -MaxEvents 100 -ErrorAction SilentlyContinue |
  Where-Object {
    $_.ProviderName -in ('Application Error','Windows Error Reporting','Application Hang') -and
      @($_.Properties | Where-Object {
        [string]($_.Value) -match '(?i)(?:^|[\\/])(?:EfootballBot(?:-[A-Za-z0-9.-]+)?|efootball-bot|eFootball|SimdPaddleWorker)\.exe$'
      }).Count -gt 0
  } |
  Select-Object -First 10 |
  ForEach-Object { '{0:o} EventID={1} Provider={2}' -f $_.TimeCreated,$_.Id,$_.ProviderName }
"#;

    let mut cmd = Command::new("powershell.exe");
    v2_core::hide_console_window(&mut cmd);
    let Ok(mut child) = cmd
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            SCRIPT,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return "Windows 诊断不可用：无法启动 PowerShell。\n".into();
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return "Windows 诊断不可用：无法读取输出。\n".into();
    };
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(32 * 1024).read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(bytes) if !bytes.is_empty() => String::from_utf8_lossy(&bytes).into_owned(),
                    _ => "Windows 诊断不可用：没有收到结果。\n".into(),
                };
            }
            Ok(Some(_)) => return "Windows 诊断不可用：采集命令失败。\n".into(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                // Don't wait indefinitely on a hung OS operation.
                let _ = child.try_wait();
                return "Windows 诊断超时，已跳过。\n".into();
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub(super) fn windows_summary() -> String {
    "GPU 驱动和系统事件仅在 Windows 上采集。\n".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_config_and_logs_redact_common_secrets() {
        let raw = json!({
            "Notify": {"WebhookUrl": "https://custom.example/path/unlabeled", "OnStop": true},
            "Monitor": {"TOKEN": "custom-monitor", "Port": 18321},
            "extra": [
                {"API_key": "x4b\\\"quote", "ClientSecret": "extra-credential"},
                {"Credential": {"foo":"nested-credential"}},
                {"path": r"C:\Users\家里的 电脑\models"},
                {"custom": "https://name:pw@updates.example/pkg?key=secret"}
            ]
        });
        let redactor = Redactor::new(&raw);
        let log = redactor.text(
            r#"hello custom-monitor nested-credential x4b\\\"quote
配色正常 C:\Users\家里的 电脑\models
https://random.provider.invalid/payload
https:\/\/random.provider.invalid\/payload
launch note {"Password":"yaml-pwd"}
log \"Token\":\"yaml-token\"
Authorization: Bearer unlabeled-secret
open /monitor?t=another-secret
retry Bearer ABCDEFGHIJKLMN
        "#,
        );
        let config = redactor.config(raw);
        let cfg_text = config.to_string();
        for value in [
            "custom-monitor",
            "custom.example",
            "random.provider.invalid",
            "extra-credential",
            "nested-credential",
            "家里的 电脑",
            "name:pw",
            "yaml-pwd",
            "yaml-token",
            "x4b",
            "unlabeled-secret",
            "another-secret",
            "ABCDEFGHIJKLMN",
        ] {
            assert!(
                !cfg_text.contains(value) && !log.contains(value),
                "leaked {value}: {log}"
            );
        }
        assert!(log.contains("配色正常"));
        assert!(log.contains("models"));
        assert_eq!(config["Notify"]["OnStop"], true);
        assert_eq!(config["Monitor"]["Port"], 18321);
    }

    #[test]
    fn archived_logs_are_bounded_and_not_copied_raw() {
        let temp = std::env::temp_dir().join(format!(
            "v2-diag-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&temp);
        let from = temp.join("from");
        let to = temp.join("to");
        fs::create_dir_all(&from).unwrap();
        fs::create_dir_all(&to).unwrap();
        let log = from.join("bot-20261208-180000-1.yml");
        let tail = "cut-partial-secret\nruntime ready\nwebhook=https://private.invalid/token\n";
        let original = format!("{}{tail}", "x".repeat(MAX_LOG_BYTES as usize));
        fs::write(&log, &original).unwrap();
        fs::write(from.join("bot-20261208-180000-2.yml"), b"binary\0not text").unwrap();
        fs::write(from.join("bot-20261208-180001-1.dmp"), "dump").unwrap();
        fs::write(from.join("unrelated.log"), "personal").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&log, from.join("bot-20261208-180002-1.yml")).unwrap();

        let (exported, skipped) =
            export_recent_logs_with_skipped(&from, &to, &Redactor::new(&json!({})));
        assert_eq!(exported.len(), 1);
        assert!(skipped.iter().any(|s| s.contains("bot-20261208-180000-2.yml")), "{skipped:?}");
        let result = fs::read_to_string(&exported[0]).unwrap();
        assert!(result.len() < 100, "{result}");
        assert!(result.contains("runtime ready"));
        assert!(!result.contains("private.invalid"));
        assert!(!result.contains("cut-partial-secret"));
        assert_eq!(fs::read_to_string(log).unwrap(), original);
        let redactor = Redactor::new(&json!({}));
        let redacted = redactor.text("acct foo.bar@example.com id 76561198012345678 v5.0.2");
        assert!(!redacted.contains("example.com") && !redacted.contains("76561198012345678"));
        assert!(redacted.contains("v5.0.2"));
        let cjk = redactor.text("账号foo.bar@example.com异常 玩家76561198012345678掉线 编号176561198012345678正常 版本v5.0.2正常");
        assert!(!cjk.contains("example.com"), "{cjk}");
        assert!(!cjk.contains("玩家76561198012345678"), "{cjk}");
        assert!(cjk.contains("176561198012345678"), "18-digit number must not match SteamID64: {cjk}");
        assert!(cjk.contains("版本v5.0.2正常"), "{cjk}");
        fs::remove_dir_all(temp).unwrap();
    }
}
