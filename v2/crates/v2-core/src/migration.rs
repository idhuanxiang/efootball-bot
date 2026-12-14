//! V2 → V3 配置迁移、原字节备份与可验证回滚（v3.0.0 / R2 加固）。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::config::{AppConfig, CURRENT_SCHEMA_VERSION};
use crate::decode_json_bytes;

pub const CONFIG_SCHEMA_VERSION_V2: i32 = 2;
pub const CONFIG_SCHEMA_VERSION_V3: i32 = CURRENT_SCHEMA_VERSION;

static TMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// 配置迁移回执（记录源版本、目标版本、备份路径与是否实际改写）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReceipt {
    pub from_version: i32,
    pub to_version: i32,
    pub backup_path: Option<PathBuf>,
    pub migrated: bool,
}

/// 返回配置迁移前的原字节备份路径（`<path>.v2.bak`）。
#[must_use]
pub fn backup_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    path.with_file_name(format!("{name}.v2.bak"))
}

/// 原子写盘：同目录唯一临时文件写盘并落盘同步后 `rename` 替换，绝不用可能截断目标的 `fs::copy` 兜底。
fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{name}.tmp.{}.{nonce}", std::process::id()));
    let write_res = (|| -> Result<(), String> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("创建临时配置文件失败（{}）：{e}", tmp.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("写入临时配置文件失败（{}）：{e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("同步临时配置文件失败（{}）：{e}", tmp.display()))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(rename_err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "原子替换配置文件失败（{}）：{rename_err}",
            path.display()
        ));
    }
    Ok(())
}

/// 直接读取落盘后的原始文件并校验 `SchemaVersion` 与关键已存在字段（不走 `AppConfig::load_from` 默认值/副作用）。
fn verify_written_raw_config(path: &Path, source_obj: &Value) -> Result<i32, String> {
    let written_raw = fs::read(path)
        .map_err(|e| format!("回读迁移后原始文件失败（{}）：{e}", path.display()))?;
    let text = decode_json_bytes(&written_raw);
    let written_val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("迁移后配置文件 JSON 损坏：{e}"))?;
    let written_ver = written_val
        .get("SchemaVersion")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| "迁移后配置文件缺少有效 SchemaVersion".to_string())?;
    if written_ver < CONFIG_SCHEMA_VERSION_V3 {
        return Err(format!(
            "迁移校验失败：落盘 SchemaVersion={written_ver}，预期 >= {CONFIG_SCHEMA_VERSION_V3}"
        ));
    }
    if let Some(src_map) = source_obj.as_object() {
        let dst_map = written_val
            .as_object()
            .ok_or_else(|| "迁移后配置文件顶层不是 JSON 对象".to_string())?;
        for (k, v) in src_map {
            if k == "SchemaVersion" || v.is_null() {
                continue;
            }
            if !dst_map.contains_key(k) {
                return Err(format!("迁移后配置文件丢失已有字段：{k}"));
            }
        }
    }
    // 再确认结构体反序列化无错误（纯内存解析，不触盘）。
    AppConfig::from_json(&text)
        .map_err(|e| format!("迁移后配置结构校验失败：{e}"))?;
    Ok(written_ver)
}

fn format_rollback_failure(
    primary_err: &str,
    rollback_err: &str,
    bak: &Path,
) -> String {
    format!(
        "配置迁移失败（{primary_err}），且自动回滚失败（{rollback_err}）；原字节备份仍保留于 {}",
        bak.display()
    )
}

fn migrate_config_with_hooks<W, V, R>(
    path: &Path,
    mut write_migrated: W,
    mut verify_written: V,
    mut restore_original: R,
) -> Result<MigrationReceipt, String>
where
    W: FnMut(&Path, &[u8]) -> Result<(), String>,
    V: FnMut(&Path, &Value) -> Result<i32, String>,
    R: FnMut(&Path, &[u8]) -> Result<(), String>,
{
    let raw = fs::read(path).map_err(|e| format!("读取配置文件失败（{}）：{e}", path.display()))?;
    let text = decode_json_bytes(&raw);
    let raw_val: Value =
        serde_json::from_str(&text).map_err(|e| format!("配置文件 JSON 无效（未改动原文件）：{e}"))?;
    let from_version = raw_val
        .get("SchemaVersion")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(0);

    let cfg = AppConfig::from_json(&text)
        .map_err(|e| format!("解析配置字段失败（未改动原文件）：{e}"))?;

    if from_version >= CONFIG_SCHEMA_VERSION_V3 {
        return Ok(MigrationReceipt {
            from_version,
            to_version: from_version,
            backup_path: None,
            migrated: false,
        });
    }

    let bak = backup_path_for(path);
    if !bak.exists() {
        atomic_write_bytes(&bak, &raw)?;
    }

    let migrated_json = cfg
        .to_json_pretty()
        .map_err(|e| format!("序列化迁移配置失败：{e}"))?;

    if let Err(primary_err) = write_migrated(path, migrated_json.as_bytes()) {
        return match restore_and_verify(path, &raw, &mut restore_original) {
            Ok(()) => Err(format!(
                "写入迁移后配置失败，已验证还原原字节（备份：{}）：{primary_err}",
                bak.display()
            )),
            Err(rb_err) => Err(format_rollback_failure(&primary_err, &rb_err, &bak)),
        };
    }

    match verify_written(path, &raw_val) {
        Ok(written_ver) => Ok(MigrationReceipt {
            from_version,
            to_version: written_ver,
            backup_path: Some(bak),
            migrated: true,
        }),
        Err(primary_err) => match restore_and_verify(path, &raw, &mut restore_original) {
            Ok(()) => Err(format!(
                "{primary_err}，已验证还原原字节（备份：{}）",
                bak.display()
            )),
            Err(rb_err) => Err(format_rollback_failure(&primary_err, &rb_err, &bak)),
        },
    }
}

fn restore_and_verify<R>(path: &Path, raw: &[u8], restore_fn: &mut R) -> Result<(), String>
where
    R: FnMut(&Path, &[u8]) -> Result<(), String>,
{
    restore_fn(path, raw)?;
    let restored = fs::read(path)
        .map_err(|e| format!("回滚后回读校验失败（{}）：{e}", path.display()))?;
    if restored != raw {
        return Err("回滚后文件内容与原字节不一致".to_string());
    }
    Ok(())
}

/// 迁移配置至 V3（带首次原字节备份、原子替换、原始文件回读校验；任何失败均验证还原或保留双重错误）。
pub fn migrate_config_with_backup(path: &Path) -> Result<MigrationReceipt, String> {
    migrate_config_with_hooks(
        path,
        atomic_write_bytes,
        verify_written_raw_config,
        atomic_write_bytes,
    )
}

/// 从 `<path>.v2.bak` 校验并原子还原原始配置字节。
pub fn rollback_config_from_backup(path: &Path) -> Result<(), String> {
    let bak = backup_path_for(path);
    let bytes = fs::read(&bak).map_err(|e| format!("读取配置备份失败（{}）：{e}", bak.display()))?;
    let text = decode_json_bytes(&bytes);
    let _ = AppConfig::from_json(&text)
        .map_err(|e| format!("配置备份内容损坏，拒绝回滚：{e}"))?;
    atomic_write_bytes(path, &bytes)?;
    let restored = fs::read(path)
        .map_err(|e| format!("回滚后回读校验失败（{}）：{e}", path.display()))?;
    if restored != bytes {
        return Err("回滚后文件内容与备份字节不一致".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("efootball-v3-mig-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("config.json")
    }

    #[test]
    fn v2_to_v3_migration_creates_backup_and_is_idempotent() {
        let path = temp_config_path("idem");
        let raw_v2 = r#"{"SchemaVersion":2,"Theme":"Dark","FileLogEnabled":false}"#;
        fs::write(&path, raw_v2).unwrap();

        let first = migrate_config_with_backup(&path).unwrap();
        assert!(first.migrated);
        assert_eq!(first.from_version, CONFIG_SCHEMA_VERSION_V2);
        assert_eq!(first.to_version, CONFIG_SCHEMA_VERSION_V3);
        let bak = first.backup_path.expect("backup path should be returned");
        assert_eq!(fs::read_to_string(&bak).unwrap(), raw_v2);

        let reloaded = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(reloaded.schema_version, CONFIG_SCHEMA_VERSION_V3);
        assert_eq!(reloaded.theme, "Dark");
        assert!(!reloaded.file_log_enabled);

        // Second migration must be a no-op with no extra backup overwrite.
        let second = migrate_config_with_backup(&path).unwrap();
        assert!(!second.migrated);
        assert!(second.backup_path.is_none());
        assert_eq!(fs::read_to_string(&bak).unwrap(), raw_v2);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn existing_backup_is_never_overwritten_and_future_version_is_untouched() {
        let path = temp_config_path("existing-bak-and-future");
        let original_bak = backup_path_for(&path);
        fs::write(&original_bak, r#"{"SchemaVersion":1,"Theme":"Gold"}"#).unwrap();
        let raw_v2 = r#"{"SchemaVersion":2,"Theme":"Dark"}"#;
        fs::write(&path, raw_v2).unwrap();

        let receipt = migrate_config_with_backup(&path).unwrap();
        assert!(receipt.migrated);
        // Must preserve the first backup rather than overwriting it.
        assert_eq!(
            fs::read_to_string(&original_bak).unwrap(),
            r#"{"SchemaVersion":1,"Theme":"Gold"}"#
        );

        // Unknown future SchemaVersion (99) must not be downgraded or backed up.
        let future_path = temp_config_path("future-ver");
        let raw_future = r#"{"SchemaVersion":99,"Theme":"Aurora"}"#;
        fs::write(&future_path, raw_future).unwrap();
        let future_res = migrate_config_with_backup(&future_path).unwrap();
        assert!(!future_res.migrated);
        assert_eq!(future_res.from_version, 99);
        assert_eq!(future_res.to_version, 99);
        assert!(!backup_path_for(&future_path).exists());
        assert_eq!(fs::read_to_string(&future_path).unwrap(), raw_future);

        let _ = fs::remove_dir_all(path.parent().unwrap());
        let _ = fs::remove_dir_all(future_path.parent().unwrap());
    }

    #[test]
    fn rollback_restores_exact_original_bytes() {
        let path = temp_config_path("rollback");
        let raw_v2 = "{\n  \"SchemaVersion\": 2,\n  \"Theme\": \"Fluent\"\n}\n";
        fs::write(&path, raw_v2).unwrap();

        let receipt = migrate_config_with_backup(&path).unwrap();
        assert!(receipt.migrated);
        assert_ne!(fs::read_to_string(&path).unwrap(), raw_v2);

        rollback_config_from_backup(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), raw_v2);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn write_failure_and_corrupt_readback_restore_exact_original_bytes() {
        let path = temp_config_path("write-fail");
        let raw_v2 = "{\n  \"SchemaVersion\": 2,\n  \"Theme\": \"Ocean\"\n}\n";
        fs::write(&path, raw_v2).unwrap();

        let err = migrate_config_with_hooks(
            &path,
            |_, _| Err("disk full".into()),
            verify_written_raw_config,
            atomic_write_bytes,
        )
        .unwrap_err();
        assert!(err.contains("disk full"));
        assert!(err.contains("已验证还原原字节"));
        assert_eq!(fs::read(&path).unwrap(), raw_v2.as_bytes());
        assert_eq!(fs::read(backup_path_for(&path)).unwrap(), raw_v2.as_bytes());

        // Corrupt readback after write must also restore exact original bytes.
        let err2 = migrate_config_with_hooks(
            &path,
            |p, _| atomic_write_bytes(p, b"{corrupt"),
            verify_written_raw_config,
            atomic_write_bytes,
        )
        .unwrap_err();
        assert!(err2.contains("JSON 损坏"));
        assert!(err2.contains("已验证还原原字节"));
        assert_eq!(fs::read(&path).unwrap(), raw_v2.as_bytes());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn dual_failure_reports_both_errors_and_preserves_backup_without_claiming_recovery() {
        let path = temp_config_path("dual-fail");
        let raw_v2 = r#"{"SchemaVersion":2,"Theme":"Dark"}"#;
        fs::write(&path, raw_v2).unwrap();

        let err = migrate_config_with_hooks(
            &path,
            |_, _| Err("primary write error".into()),
            verify_written_raw_config,
            |_, _| Err("rollback permission denied".into()),
        )
        .unwrap_err();
        assert!(err.contains("primary write error"), "err={err}");
        assert!(err.contains("rollback permission denied"), "err={err}");
        assert!(err.contains(".v2.bak"), "err={err}");
        assert!(!err.contains("已验证还原"), "must not claim recovery succeeded: {err}");
        assert_eq!(fs::read(backup_path_for(&path)).unwrap(), raw_v2.as_bytes());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn read_only_file_fails_cleanly_without_corrupting_contents() {
        let path = temp_config_path("readonly");
        let raw_v2 = r#"{"SchemaVersion":2,"Theme":"Dark"}"#;
        fs::write(&path, raw_v2).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&path, perms).unwrap();

        let res = migrate_config_with_backup(&path);
        assert!(res.is_err(), "read-only file should fail migration");
        assert_eq!(fs::read_to_string(&path).unwrap(), raw_v2);

        let mut rw = fs::metadata(&path).unwrap().permissions();
        rw.set_readonly(false);
        fs::set_permissions(&path, rw).unwrap();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_config_fails_migration_without_overwriting_file() {
        let path = temp_config_path("corrupt");
        let broken = "{not valid json";
        fs::write(&path, broken).unwrap();

        assert!(migrate_config_with_backup(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
        assert!(!backup_path_for(&path).exists());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
