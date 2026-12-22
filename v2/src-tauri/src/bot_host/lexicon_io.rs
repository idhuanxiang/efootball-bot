//! 外部词典覆盖文件与配置导入导出/合并辅助（从 `bot_host/mod.rs` 拆出，v2.9.0）。

use super::*;

pub(super) const LEXICON_SYNC_URLS: &[&str] = &[
    "https://raw.githubusercontent.com/idhuanxiang/efootball-bot/main/v2/lexicon-overrides.json",
    "https://cdn.jsdelivr.net/gh/idhuanxiang/efootball-bot@main/v2/lexicon-overrides.json",
];
const LEXICON_SYNC_MAX_BYTES: u64 = 256 * 1024;

/// 写回配置（先校验、备份旧文件为 `config.json.bak` 再写盘）。
pub(super) fn merge_config_fields(target: &mut serde_json::Value, patch: serde_json::Value) {
    match (target, patch) {
        (serde_json::Value::Object(target), serde_json::Value::Object(fields)) => {
            for (key, value) in fields {
                merge_config_fields(target.entry(key).or_insert(serde_json::Value::Null), value);
            }
        }
        (target, value) => *target = value,
    }
}

pub(crate) fn ensure_lexicon_override_template(data_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败：{e}"))?;
    let path = data_dir.join("lexicon-overrides.json");
    if !path.exists() {
        let template = "{\n  \"phrase_aliases\": {},\n  \"extra_lexicon\": [],\n  \"never_rewrite\": []\n}\n";
        std::fs::write(&path, template).map_err(|e| format!("创建词典模板失败：{e}"))?;
    }
    Ok(path)
}

pub(crate) fn lexicon_sync_urls() -> Vec<String> {
    if let Some(custom) = std::env::var("EFOOTBALL_LEXICON_SYNC_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return vec![custom];
    }
    LEXICON_SYNC_URLS.iter().map(|s| (*s).to_string()).collect()
}

pub(crate) fn sync_lexicon_overrides_from_urls(
    data_dir: &Path,
    urls: &[String],
) -> Result<(usize, String, bool), String> {
    let mut errs = Vec::new();
    for url in urls {
        match crate::http_client::http_get_capped(url, 8, LEXICON_SYNC_MAX_BYTES) {
            Ok(body) => match save_and_reload_lexicon_overrides_checked(data_dir, &body) {
                Ok((count, changed)) => return Ok((count, url.clone(), changed)),
                Err(e) => errs.push(format!("{url}: {e}")),
            },
            Err(e) => errs.push(format!("{url}: {e}")),
        }
    }
    Err(format!(
        "拉取在线词典补丁失败（已尝试 {} 个源）：{}",
        urls.len(),
        errs.join("；")
    ))
}

pub(crate) fn save_and_reload_lexicon_overrides_checked(
    data_dir: &Path,
    raw: &str,
) -> Result<(usize, bool), String> {
    let _ = v2_bot::ocr_norm::validate_lexicon_overrides_json(raw)?;
    std::fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败：{e}"))?;
    let dest = data_dir.join("lexicon-overrides.json");
    if let Ok(existing) = std::fs::read_to_string(&dest) {
        if existing.trim() == raw.trim() {
            let count = v2_bot::ocr_norm::load_lexicon_overrides(data_dir)?;
            return Ok((count, false));
        }
    }
    let tmp = data_dir.join("lexicon-overrides.json.tmp");
    std::fs::write(&tmp, raw).map_err(|e| format!("写入临时词典文件失败：{e}"))?;
    if let Err(rename_err) = std::fs::rename(&tmp, &dest) {
        if let Err(copy_err) = std::fs::copy(&tmp, &dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "替换词典覆盖文件失败（rename: {rename_err}; copy: {copy_err}）"
            ));
        }
        let _ = std::fs::remove_file(&tmp);
    }
    let count = v2_bot::ocr_norm::load_lexicon_overrides(data_dir)?;
    Ok((count, true))
}

#[cfg(test)]
pub(crate) fn save_and_reload_lexicon_overrides(data_dir: &Path, raw: &str) -> Result<usize, String> {
    save_and_reload_lexicon_overrides_checked(data_dir, raw).map(|(count, _)| count)
}

pub(crate) fn sanitize_config_json(raw: &str) -> Result<String, String> {
    let mut val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("解析配置 JSON 失败：{e}"))?;
    if let Some(notify) = val.get_mut("Notify").and_then(|v| v.as_object_mut()) {
        if notify.contains_key("WebhookUrl") {
            notify.insert("WebhookUrl".into(), serde_json::Value::String(String::new()));
        }
    }
    if let Some(monitor) = val.get_mut("Monitor").and_then(|v| v.as_object_mut()) {
        if monitor.contains_key("Token") {
            monitor.insert("Token".into(), serde_json::Value::String(String::new()));
        }
    }
    serde_json::to_string_pretty(&val).map_err(|e| format!("序列化脱敏配置失败：{e}"))
}

// Only files explicitly selected in a native dialog reach these helpers.
const MAX_CONFIG_TRANSFER_BYTES: u64 = 16 * 1024 * 1024;

pub(super) fn read_config_transfer_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let file = fs::File::open(path).map_err(|e| format!("打开配置文件失败：{e}"))?;
    let meta = file.metadata().map_err(|e| format!("读取配置文件失败：{e}"))?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_TRANSFER_BYTES {
        return Err("请选择不超过 16 MiB 的 JSON 配置文件。".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_TRANSFER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("读取配置文件失败：{e}"))?;
    if bytes.len() as u64 > MAX_CONFIG_TRANSFER_BYTES {
        return Err("配置文件超过 16 MiB。".into());
    }
    String::from_utf8(bytes).map_err(|e| format!("配置文件不是有效的 UTF-8：{e}"))
}

pub(super) fn write_config_export(data_dir: &Path, path: &Path, raw: &str) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    let parent = path.parent().ok_or("无效的导出路径。")?;
    let parent = parent.canonicalize().map_err(|e| format!("无法访问导出目录：{e}"))?;
    let name = path.file_name().ok_or("无效的导出文件名。")?;
    let target = parent.join(name);
    let config = config_path(data_dir);
    // Do not overwrite the live config or its backup, including aliases.
    for protected in [config.clone(), config.with_extension("json.bak")] {
        let protected_name = protected.file_name().unwrap_or_default().to_string_lossy();
        let same_name = name.to_string_lossy().eq_ignore_ascii_case(&protected_name);
        if (same_name && protected.parent().and_then(|p| p.canonicalize().ok()) == Some(parent.clone()))
            || matches!((target.canonicalize(), protected.canonicalize()), (Ok(a), Ok(b)) if a == b)
        {
            return Err("不能将脱敏配置覆盖当前配置或其备份，请选择其他文件。".into());
        }
    }
    let sanitized = sanitize_config_json(raw)?;
    let tmp = parent.join(format!(
        ".efootball-config-export-{}-{}.tmp",
        std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::File::options().write(true).create_new(true).open(&tmp)
        .map_err(|e| format!("创建导出文件失败：{e}"))?;
    let result = file.write_all(sanitized.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&tmp, &target));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("保存配置文件失败：{e}"))
}

pub(crate) fn import_config_json(data_dir: &Path, raw: &str) -> Result<String, String> {
    // 普通启动允许空配置和未知扩展字段。手动导入还需防止误选其他 JSON。
    let source: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("配置文件格式无效：{e}"))?;
    let schema = serde_json::to_value(AppConfig::default()).map_err(|e| e.to_string())?;
    if !source.as_object().is_some_and(|fields| {
        fields.keys().any(|key| key != "SchemaVersion" && schema.get(key).is_some())
    }) {
        return Err("未找到可导入的设置，请选择助手导出的配置文件。".into());
    }
    let mut next = AppConfig::from_json(raw).map_err(|e| format!("配置文件格式无效：{e}"))?;
    if next.schema_version > v2_core::config::CURRENT_SCHEMA_VERSION {
        return Err("配置来自更高版本，请先更新助手。".into());
    }
    let path = config_path(data_dir);
    let prev = match std::fs::read_to_string(&path) {
        Ok(text) => {
            let prev = AppConfig::from_json(&text)
                .map_err(|e| format!("无法读取本机设置，已取消导入：{e}"))?;
            // 先完整写入临时文件，再替换备份，避免写入失败损坏上次备份。
            let backup = path.with_extension("json.bak");
            let tmp = path.with_extension(format!("json.bak.{}.tmp", std::process::id()));
            let stage = || -> std::io::Result<()> {
                use std::io::Write;
                let mut file = std::fs::File::create_new(&tmp)?;
                let result = file.write_all(text.as_bytes()).and_then(|_| file.sync_all());
                drop(file);
                let result = result.and_then(|_| std::fs::rename(&tmp, &backup));
                if result.is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                result
            };
            stage().map_err(|e| format!("无法备份本机配置，已取消导入：{e}"))?;
            prev
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AppConfig::default(),
        Err(e) => return Err(format!("无法读取本机配置，已取消导入：{e}")),
    };
    next.notify.webhook_url = prev.notify.webhook_url;
    next.monitor.token = prev.monitor.token;
    next.save_to(&path).map_err(|e| format!("保存导入配置失败：{e}"))?;
    Ok("配置已导入。本机通知地址和监控令牌已保留，部分设置将在下次挂机时生效。".to_string())
}
