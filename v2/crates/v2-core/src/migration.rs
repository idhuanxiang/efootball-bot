//! V2 → V3 配置迁移、原字节备份与可验证回滚（v3.0.0）。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{AppConfig, CURRENT_SCHEMA_VERSION};
use crate::decode_json_bytes;

pub const CONFIG_SCHEMA_VERSION_V2: i32 = 2;
pub const CONFIG_SCHEMA_VERSION_V3: i32 = CURRENT_SCHEMA_VERSION;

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

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp = path.with_file_name(format!("{name}.tmp.{}", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("写入临时配置文件失败：{e}"))?;
    if let Err(rename_err) = fs::rename(&tmp, path) {
        if let Err(copy_err) = fs::copy(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "覆盖配置文件失败（rename: {rename_err}; copy: {copy_err}）"
            ));
        }
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

/// 迁移配置至 V3（带原字节备份与回读校验；任何写盘或校验失败均自动还原）。
pub fn migrate_config_with_backup(path: &Path) -> Result<MigrationReceipt, String> {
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
    atomic_write_bytes(&bak, &raw)?;

    if let Err(e) = cfg.save_to(path) {
        let _ = atomic_write_bytes(path, &raw);
        return Err(format!("写入迁移后配置失败，已自动恢复原文件：{e}"));
    }

    match AppConfig::load_from(path, false) {
        Ok(reloaded) if reloaded.schema_version >= CONFIG_SCHEMA_VERSION_V3 => Ok(MigrationReceipt {
            from_version,
            to_version: reloaded.schema_version,
            backup_path: Some(bak),
            migrated: true,
        }),
        Ok(reloaded) => {
            let _ = atomic_write_bytes(path, &raw);
            Err(format!(
                "迁移校验失败：回读 SchemaVersion={}，已自动恢复原文件",
                reloaded.schema_version
            ))
        }
        Err(e) => {
            let _ = atomic_write_bytes(path, &raw);
            Err(format!("迁移后回读校验失败，已自动恢复原文件：{e}"))
        }
    }
}

/// 从 `<path>.v2.bak` 校验并原子还原原始配置字节。
pub fn rollback_config_from_backup(path: &Path) -> Result<(), String> {
    let bak = backup_path_for(path);
    let bytes = fs::read(&bak).map_err(|e| format!("读取配置备份失败（{}）：{e}", bak.display()))?;
    let text = decode_json_bytes(&bytes);
    let _ = AppConfig::from_json(&text)
        .map_err(|e| format!("配置备份内容损坏，拒绝回滚：{e}"))?;
    atomic_write_bytes(path, &bytes)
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

        let _ = fs::remove_dir_all(path.parent().unwrap());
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
