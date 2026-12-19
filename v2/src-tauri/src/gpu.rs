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

/// 独显偏好注册表键（`HKCU\Software\Microsoft\DirectX\UserGpuPreferences`）。
#[cfg(target_os = "windows")]
const GPU_PREF_KEY: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";

/// 写独显偏好（注册表 API 直写，HKCU，无需管理员）。已设置过则返回 `Ok(false)`。
/// 旧实现调 `reg.exe` 查询 + 写入（两处 shell-out），启动期会被安全策略拦截；
/// 改直读/直写后行为不变：已是 `GpuPreference=2;` 就不动，否则写入并返回 `Ok(true)`。
#[cfg(target_os = "windows")]
fn ensure_high_performance_pref(exe_path: &str) -> Result<bool, String> {
    if read_gpu_pref(exe_path).is_some_and(|v| gpu_pref_is_high_performance(&v)) {
        return Ok(false);
    }
    write_gpu_pref(exe_path, "GpuPreference=2;")?;
    Ok(true)
}

/// 读独显偏好值（`HKCU\...\UserGpuPreferences` 下以 exe 路径为名的 `REG_SZ`）。
/// 键/值不存在、类型不是 `REG_SZ`、值为空时返回 `None`（调用方按“未设置”处理）。
#[cfg(target_os = "windows")]
fn read_gpu_pref(exe_path: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };
    let subkey = wide(GPU_PREF_KEY);
    let value_name = wide(exe_path);
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut size_bytes = (buf.len() * 2) as u32;
    let mut value_type = REG_SZ;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size_bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if status != ERROR_SUCCESS || value_type != REG_SZ {
        return None;
    }
    let n = ((size_bytes as usize) / 2).min(buf.len());
    let end = buf[..n].iter().position(|&c| c == 0).unwrap_or(n);
    let text = String::from_utf16_lossy(&buf[..end]);
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// 写独显偏好值（`REG_SZ`）。键不存在时建键（`RegCreateKeyExW`，与旧
/// `reg add` 自动建键的口径一致）；失败返回 `Err`（调用方只记 note，不挡
/// 启动；与旧 `reg add` 失败的口径一致）。
#[cfg(target_os = "windows")]
fn write_gpu_pref(exe_path: &str, value: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    let subkey = wide(GPU_PREF_KEY);
    let value_name = wide(exe_path);
    let data = utf16le_bytes(value);
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "打开独显偏好注册表项失败（Win32 错误码 {}）",
            status.0
        ));
    }
    let status = unsafe {
        RegSetValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            Some(0),
            REG_SZ,
            Some(data.as_slice()),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("写入独显偏好失败（Win32 错误码 {}）", status.0))
    }
}

/// `&str` → NUL 结尾的 UTF-16（注册表 API 入参用；与 `vigem.rs` 的 `wide` 同款）。
#[cfg(target_os = "windows")]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 已设独显偏好（`GpuPreference=2;`）即不动（纯函数，可单测；与旧
/// `reg query` 输出里找 `GpuPreference=2;` 的判断同口径）。
#[cfg(any(test, target_os = "windows"))]
fn gpu_pref_is_high_performance(value: &str) -> bool {
    value.contains("GpuPreference=2;")
}

/// `REG_SZ` 写盘字节：UTF-16LE + 末尾 NUL（纯函数，可单测）。
#[cfg(any(test, target_os = "windows"))]
fn utf16le_bytes(value: &str) -> Vec<u8> {
    value
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(|u| u.to_le_bytes())
        .collect()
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

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn gpu_pref_value_check() {
        assert!(gpu_pref_is_high_performance("GpuPreference=2;"));
        assert!(!gpu_pref_is_high_performance("GpuPreference=1;"));
        assert!(!gpu_pref_is_high_performance(""));
        assert!(!gpu_pref_is_high_performance("GpuPreference=2"));
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn reg_sz_bytes_are_utf16le_with_nul_terminator() {
        let bytes = utf16le_bytes("GpuPreference=2;");
        // 16 个字符 + 1 个 NUL，UTF-16LE 每个单元 2 字节。
        assert_eq!(bytes.len(), 17 * 2);
        assert_eq!(&bytes[bytes.len() - 2..], &[0, 0]);
        // 按 REG_SZ 口径解回原文（首个 NUL 截断，与 tools.rs 的
        // decode_reg_sz 同口径）。
        let (pairs, rest) = bytes.as_chunks::<2>();
        assert!(rest.is_empty());
        let units: Vec<u16> = pairs.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        assert_eq!(String::from_utf16_lossy(&units[..end]), "GpuPreference=2;");
        assert_eq!(utf16le_bytes(""), vec![0, 0]);
    }
}

#[tauri::command]
pub fn inference_adapters() -> Vec<v2_vision::DmlAdapter> {
    v2_vision::inference_selection::eligible_adapters()
}
