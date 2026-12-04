//! 启动警告检测（G35 `warnings`，C# `HdrStatus` + `GpuPreference` 同口径）。
//!
//! - HDR：DXGI `IDXGIOutput6::GetDesc1().ColorSpace == RGB_FULL_G2084_NONE_P2020`
//!   即该显示器开了 HDR；警告文案与 C# 一致（“★检测到显示器已开启 HDR：…”+ 建议关闭，
//!   因为 HDR 下画面偏亮/偏灰会拖垮 YOLO/OCR 识别）；
//! - 独显偏好：≥2 个不同名硬件适配器，且本 exe 未在
//!   `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` 里设独显偏好时，
//!   写 `GpuPreference=2;`（高性能），并记日志（C# `GpuPreference` 同款，
//!   写 HKCU 不需要管理员权限）；
//! - 检测不到（无 DXGI / 枚举失败 / Linux）→ 返回空数组并由调用方记一条日志，
//!   绝不编造警告。

/// 检测启动警告。`exe_path` 为当前 exe 完整路径（独显偏好注册表键名用）。
/// 返回 `(警告列表, 说明)`；`Ok` 里的说明为空串表示无事发生。
#[cfg(target_os = "windows")]
pub fn detect_warnings(exe_path: &str) -> (Vec<String>, String) {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};

    let mut warnings: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(e) => {
            return (
                warnings,
                format!("DXGI 工厂创建失败，跳过 HDR/独显检测：{e}"),
            );
        }
    };
    let mut adapter_names: Vec<String> = Vec::new();
    let mut i = 0u32;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(_) => break,
        };
        i += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        // 软件适配器（WARP）不计入独显判断。
        if desc.Flags & 0x2 != 0 {
            continue;
        }
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]);
        adapter_names.push(name);
        // 该适配器的每个输出口查 HDR。
        let mut j = 0u32;
        loop {
            let output = match unsafe { adapter.EnumOutputs(j) } {
                Ok(o) => o,
                Err(_) => break,
            };
            j += 1;
            let Ok(output6) = output.cast::<IDXGIOutput6>() else {
                continue;
            };
            let Ok(desc1) = (unsafe { output6.GetDesc1() }) else {
                continue;
            };
            if desc1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
                warnings.push(
                    "★检测到显示器已开启 HDR：HDR 下画面偏亮/偏灰会降低识别准确率，建议在 Windows 设置里关闭 HDR 后再挂机"
                        .to_string(),
                );
                break;
            }
        }
    }
    adapter_names.sort();
    adapter_names.dedup();
    if adapter_names.len() >= 2 && !exe_path.is_empty() {
        match ensure_high_performance_pref(exe_path) {
            Ok(true) => notes.push(format!(
                "检测到 {} 张显卡，已为本程序设置独显偏好（高性能）",
                adapter_names.len()
            )),
            Ok(false) => {}
            Err(e) => notes.push(format!("独显偏好设置失败（不影响挂机）：{e}")),
        }
    }
    (warnings, notes.join("；"))
}

/// 写独显偏好（`reg add`，HKCU，无需管理员）。已设置过则返回 `Ok(false)`。
#[cfg(target_os = "windows")]
fn ensure_high_performance_pref(exe_path: &str) -> Result<bool, String> {
    use std::process::Command;
    let key = r"HKCU\Software\Microsoft\DirectX\UserGpuPreferences";
    // 先读：已是 GpuPreference=2; 就不动。
    let query = Command::new("reg")
        .args(["query", key, "/v", exe_path])
        .output();
    if let Ok(out) = query {
        let text = String::from_utf8_lossy(&out.stdout);
        if text.contains("GpuPreference=2;") {
            return Ok(false);
        }
    }
    let out = Command::new("reg")
        .args([
            "add",
            key,
            "/v",
            exe_path,
            "/t",
            "REG_SZ",
            "/d",
            "GpuPreference=2;",
            "/f",
        ])
        .output()
        .map_err(|e| format!("reg 命令不可用：{e}"))?;
    if out.status.success() {
        Ok(true)
    } else {
        Err(format!(
            "reg add 失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(not(target_os = "windows"))]
pub fn detect_warnings(_exe_path: &str) -> (Vec<String>, String) {
    (
        Vec::new(),
        "HDR/独显检测仅支持 Windows（DXGI），Linux 上跳过".to_string(),
    )
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_os = "windows"))]
    use super::*;

    #[test]
    fn linux_detect_returns_empty_with_note() {
        #[cfg(not(target_os = "windows"))]
        {
            let (w, note) = detect_warnings("/tmp/efootball-bot");
            assert!(w.is_empty());
            assert!(note.contains("仅支持 Windows"));
        }
    }
}
