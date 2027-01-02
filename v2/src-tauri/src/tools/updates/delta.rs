use super::*;

/// Try the canonical EBDP2 patch and verify the reconstructed executable.
/// On any missing or invalid patch, the caller downloads the verified full package.
pub(super) fn try_delta(
    info: &UpdateInfo,
    current_exe: &Path,
    data_dir: &Path,
    tmp_dir: &Path,
    emit: &impl Fn(&str, u64, Option<u64>),
) -> Option<PathBuf> {
    let expected_sha256 = info.expected_sha256.clone().filter(|s| !s.is_empty())?;
    if let Some(expected_size) = info.size {
        if expected_size >= 40 * 1024 * 1024 {
            let cur_size = fs::metadata(current_exe).map(|m| m.len()).unwrap_or(0);
            if cur_size > 0 && cur_size < expected_size / 2 {
                append_update_log(
                    data_dir,
                    &format!(
                        "当前为精简安装包程序（{}MB < 目标 {}MB 的一半），跳过便携版差量补丁，直接下载完整更新包",
                        cur_size / 1024 / 1024,
                        expected_size / 1024 / 1024
                    ),
                );
                return None;
            }
        }
    }
    let from = info.current_version.trim_start_matches('v').trim();
    let to = info.latest_version.trim_start_matches('v').trim();
    if from.is_empty() || to.is_empty() || from == to {
        return None;
    }
    if !info.download_url.to_lowercase().ends_with(".exe") {
        return None;
    }
    let slash = info.download_url.rfind('/')?;
    let dir = &info.download_url[..=slash];
    let patch_name = format!("patch-{from}-to-{to}.ebdp2");
    let url = format!("{dir}patches/{patch_name}");
    let patch_path = tmp_dir.join(&patch_name);
    let phase = "下载增量补丁（EBDP2）";
    emit(phase, 0, None);
    if let Err(e) = crate::http_client::http_download(&url, &patch_path, 60, |d, total| {
        emit(phase, d, total);
    }) {
        let _ = fs::remove_file(&patch_path);
        append_update_log(
            data_dir,
            &format!("未取到差分补丁 {url}：{e}，改走整包下载"),
        );
        return None;
    }
    append_update_log(data_dir, &format!("已下载差量补丁：{patch_name}"));
    let patch_size = fs::metadata(&patch_path).map(|m| m.len()).unwrap_or(0);
    if patch_size == 0 {
        append_update_log(data_dir, "差量补丁为空，改走整包下载");
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let out_exe = tmp_dir.join("delta_new.exe");
    emit("校验补丁并合成新版", 0, info.size);
    let started = std::time::Instant::now();
    if let Err(e) = crate::delta_patch::apply(current_exe, &patch_path, &out_exe) {
        append_update_log(data_dir, &format!("差量补丁应用失败，回退整包：{e}"));
        let _ = fs::remove_file(&out_exe);
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let new_size = fs::metadata(&out_exe).map(|m| m.len()).unwrap_or(0);
    match sha256_file(&out_exe) {
        Ok(actual) if actual.eq_ignore_ascii_case(&expected_sha256) => {}
        Ok(actual) => {
            append_update_log(
                data_dir,
                &format!(
                    "差量产物校验不符（{}…），回退整包",
                    &actual[..12.min(actual.len())]
                ),
            );
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
        Err(e) => {
            append_update_log(data_dir, &format!("差量产物校验失败，回退整包：{e}"));
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
    }
    if let Some(expected_size) = info.size {
        if new_size != expected_size {
            append_update_log(
                data_dir,
                &format!("差量产物大小不符（{new_size} != {expected_size}），回退整包"),
            );
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
    }
    append_update_log(
        data_dir,
        &format!(
            "差量补丁生效：{}，应用耗时 {}ms",
            crate::delta_patch::describe(patch_size, new_size),
            started.elapsed().as_millis()
        ),
    );
    let _ = fs::remove_file(&patch_path);
    Some(out_exe)
}
