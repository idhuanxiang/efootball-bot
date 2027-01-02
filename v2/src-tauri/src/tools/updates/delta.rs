use super::*;

/// 差量更新（C# `UpdateApplier.TryDeltaAsync` 同款，最小可用版：只支持
/// 「上一版 → 新版」一跳）。
///
/// 从同一发布源优先取 `patch-<当前版本>-to-<新版本>.ebdp2`（EBDP2），
/// 不可用时回退旧式 `patch-<当前版本>-to-<新版本>.bin`（EBDP1；两种发布约定都试：
/// ① R2 桶目录 `<dir>/patches/patch-xxx.bin`；
/// ② 与 exe 同目录的旧式资产 `<dir>/patch-xxx.bin`），对当前 exe 应用补丁，
/// 产出的文件必须与整包 SHA256 完全一致才返回。
///
/// 返回 `None` 表示「没有差量可用」——没配 SHA256、下载地址不是 exe、
/// 没有补丁、补丁下载/应用/校验任一失败。调用方在这种情况直接走整包，
/// 用户无感。差量只加速，不承担正确性。
/// R2 的标准路径先试；两个候选均无可用补丁时回落整包。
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
    let patch_v2 = format!("patch-{from}-to-{to}.ebdp2");
    let patch_v1 = format!("patch-{from}-to-{to}.bin");
    let candidates = [
        (format!("{dir}patches/{patch_v2}"), patch_v2.as_str()),
        (format!("{dir}patches/{patch_v1}"), patch_v1.as_str()),
        (format!("{dir}{patch_v1}"), patch_v1.as_str()),
    ];
    let mut patch_path = tmp_dir.join(&patch_v2);
    let mut selected_name = patch_v2.as_str();
    let mut downloaded = false;
    for (url, name) in &candidates {
        let dest = tmp_dir.join(name);
        let phase = if name.ends_with(".ebdp2") {
            "下载增量补丁（EBDP2）"
        } else {
            "下载增量补丁"
        };
        emit(phase, 0, None);
        match crate::http_client::http_download(url, &dest, 60, |d, total| {
            emit(phase, d, total);
        }) {
            Ok(()) => {
                patch_path = dest;
                selected_name = name;
                downloaded = true;
                break;
            }
            Err(e) => {
                let _ = fs::remove_file(&dest);
                append_update_log(data_dir, &format!("差量候选 {url} 取不到：{e}"));
            }
        }
    }
    if !downloaded {
        append_update_log(
            data_dir,
            &format!("未取到差量补丁（{patch_v2} / {patch_v1}），改走整包下载"),
        );
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    append_update_log(data_dir, &format!("已下载差量补丁：{selected_name}"));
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

