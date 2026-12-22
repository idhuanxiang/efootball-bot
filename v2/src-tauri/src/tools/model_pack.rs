use super::*;

// ---------------------------------------------------------------------------
// 更新 / 更新日志
// ---------------------------------------------------------------------------


/// 模型包第二阶段：下载文件的 SHA-256 钉死值（仓库实测，2026-12-04）。
/// - OCR fp32 / int8 / 字典：`src/EfootballBot/models/v6/` 实测；
/// - YOLO：`src/EfootballBot/models/yolo/` 实测；
/// - ORT dll：NuGet `Microsoft.ML.OnnxRuntime 1.31.0` 的
///   `runtimes/win-x64/native/onnxruntime.dll`（与仓库 `v2/vendor/` 内
///   vendored 的 dll 同一构建，SHA 一致）；PyPI wheel
///   `onnxruntime-1.31.0-cp312-cp312-win_amd64.whl` 内的 dll 是另一构建，
///   两个都钉，下载源不同时各验各的。
pub(super) const OCR_FP32_DET_SHA256: &str =
    "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f";
pub(super) const OCR_FP32_REC_SHA256: &str =
    "6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884";
pub(super) const OCR_INT8_DET_SHA256: &str =
    "ed7beba493ea19d5f2c1cdbc5c8fe282036245783ff71931b4c10411edfe7ed1";
pub(super) const OCR_INT8_REC_SHA256: &str =
    "f4c20460c54600b370f223a1284cd9313529cfe43af34fc749eb9556a86e5ac0";
pub(super) const OCR_DICT_SHA256: &str = "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d";
pub(super) const YOLO_ONNX_SHA256: &str = "d33feb5df7880c9412160d042ade0d22ec2aba95f178f587fbe02a1a74a68336";
pub(super) const YOLO_CLASSES_SHA256: &str =
    "1b88b2c4b4d39527edcd48d8b85816eaff8db32afe29612d2c3762b8661fa7de";
#[cfg(target_os = "windows")]
pub(super) const ORT_DLL_SHA256_NUGET: &str =
    "0c42dc4e278f0968fdf9ebf1b1e54a74c657a9942e70803e453c91993451cf4c";
#[cfg(target_os = "windows")]
pub(super) const ORT_DLL_SHA256_PYPI: &str =
    "aa7737cc5c987286f09f6f12304fa786ea697b11b4ca7ab59a027ff4ce343a9c";
#[cfg(target_os = "windows")]
pub(super) const ORT_WHEEL_SHA256: &str = "09d56445c1753e66e0912de69d3f0184016ad9a191dcd6925bf5dd570d2bfbe5";
#[cfg(target_os = "windows")]
pub(super) const ORT_NUPKG_SHA256: &str = "7e35fdb4f5adb62f01e60798e2e5ed05108f5fbbe1cca03fbcc37903cf7c5e3b";


pub(super) fn ensure_model_pack_inner(app: AppHandle, host: &BotHost) -> Result<OkMessage, String> {
    let cfg = host.load_config();
    // 与工作循环同一套解析（exe 旁 / resources / 开发布局依次找）；
    // 旧版只认 `data_dir` 同级 `models`，数据目录兜底到 `%APPDATA%` 后
    // 会指到一个根本不存在的模型目录，误报缺模型。
    // Linux 上没有 `resolve_models_dir`（Windows-only），保留旧口径。
    #[cfg(target_os = "windows")]
    let models_dir =
        crate::bot_host::resolve_models_dir(&cfg.vision_runtime.models_dir, host.data_dir());
    #[cfg(not(target_os = "windows"))]
    let models_dir = if cfg.vision_runtime.models_dir.trim().is_empty() {
        host.data_dir()
            .parent()
            .map(|p| p.join("models"))
            .unwrap_or_else(|| host.data_dir().join("models"))
    } else {
        PathBuf::from(&cfg.vision_runtime.models_dir)
    };
    let yolo = models_dir.join("yolo").join("yolo26n.onnx");
    let yolo_classes = models_dir.join("yolo").join("classes.txt");
    // OCR 完整性：字典 + det/rec 任一一对完整即合格（int8 优先，fp32 兜底；
    // 与 v2-vision `select_ocr_model_paths` 的选型一致）。
    let dict = models_dir.join("v6").join("ppocrv6_small_dict.txt");
    let fp32_det = models_dir.join("v6").join("PP-OCRv6_det_small.onnx");
    let fp32_rec = models_dir.join("v6").join("PP-OCRv6_rec_small.onnx");
    let int8_det = models_dir
        .join("v6")
        .join("int8")
        .join("PP-OCRv6_det_small_int8.onnx");
    let int8_rec = models_dir
        .join("v6")
        .join("int8")
        .join("PP-OCRv6_rec_small_int8.onnx");
    let ocr_complete = dict.is_file()
        && ((int8_det.is_file() && int8_rec.is_file())
            || (fp32_det.is_file() && fp32_rec.is_file()));
    let mut notes: Vec<String> = Vec::new();
    if ocr_complete {
        let flavor = if int8_det.is_file() && int8_rec.is_file() {
            "int8"
        } else {
            "fp32"
        };
        notes.push(format!("OCR 模型包完整（det/rec/字典齐全，{flavor}）"));
    } else {
        // 下载 ppocr-v6.zip（R2 → GitHub 同版本 Release 资产），带进度事件。
        let base = update_base(&cfg);
        let tmp_zip = models_dir.join("ppocr-v6.zip.tmp");
        let _ = fs::create_dir_all(&models_dir);
        download_zip(
            &[
                format!("{base}/models/ppocr-v6.zip"),
                format!(
                    "https://github.com/{}/releases/download/v{}/ppocr-v6.zip",
                    update_repo(&cfg),
                    current_version()
                ),
            ],
            &tmp_zip,
            &app,
            "ppocr-v6.zip",
        )
        .map_err(|e| {
            format!("OCR 模型包下载失败（R2 与 GitHub 均不可达：{e}）；缺失 det/rec/字典")
        })?;
        // 解到临时目录 → 校验必需文件 → 覆盖写入。
        let stage = models_dir.join("ppocr-v6.stage");
        let _ = fs::remove_dir_all(&stage);
        fs::create_dir_all(&stage).map_err(|e| format!("创建暂存目录失败：{e}"))?;
        let extract = extract_zip(&tmp_zip, &stage);
        let _ = fs::remove_file(&tmp_zip);
        extract?;
        let staged = |name: &str| -> Option<PathBuf> {
            let direct = stage.join(name);
            if direct.is_file() {
                return Some(direct);
            }
            // zip 里可能多一层目录：找一层。
            if let Ok(entries) = fs::read_dir(&stage) {
                for entry in entries.flatten() {
                    let p = entry.path().join(name);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            None
        };
        // 恢复缺失文件：zip 里只有 fp32（ppocr-v6.zip 是 C# 侧的包），int8
        // 缺失时靠 fp32 补齐——选型是逐文件回退（int8 在用 int8，不在用 fp32），
        // 所以 fp32 补齐后即合格；将来 zip 里若带 int8 也会优先恢复 int8。
        let mut restored = 0;
        for (want, name, want_sha) in [
            (
                &int8_det,
                "PP-OCRv6_det_small_int8.onnx",
                OCR_INT8_DET_SHA256,
            ),
            (
                &int8_rec,
                "PP-OCRv6_rec_small_int8.onnx",
                OCR_INT8_REC_SHA256,
            ),
            (&fp32_det, "PP-OCRv6_det_small.onnx", OCR_FP32_DET_SHA256),
            (&fp32_rec, "PP-OCRv6_rec_small.onnx", OCR_FP32_REC_SHA256),
            (&dict, "ppocrv6_small_dict.txt", OCR_DICT_SHA256),
        ] {
            if want.is_file() {
                continue;
            }
            let Some(src) = staged(name) else {
                continue;
            };
            // 先验包内文件，校验通过才写入目标位置。
            if let Err(e) = verify_sha256(&src, want_sha, name) {
                let _ = fs::remove_dir_all(&stage);
                return Err(e);
            }
            if let Some(parent) = want.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::copy(&src, want).map_err(|e| format!("写入 {name} 失败：{e}"))?;
            restored += 1;
        }
        let _ = fs::remove_dir_all(&stage);
        let ocr_complete_now = dict.is_file()
            && ((int8_det.is_file() && int8_rec.is_file())
                || (fp32_det.is_file() && fp32_rec.is_file()));
        if !ocr_complete_now {
            return Err("OCR 模型包解压后仍不完整（det/rec/字典缺失），未达可用状态".to_string());
        }
        notes.push(format!("OCR 模型包已下载并恢复 {restored} 个文件"));
    }
    if yolo.is_file() && yolo_classes.is_file() {
        notes.push("YOLO 模型完整（yolo26n.onnx + classes.txt）".to_string());
    } else {
        // YOLO 是训练产物：R2 `{base}/models/yolo.zip` → GitHub 同版本资产。
        // 注意：截至 2026-12-04 没有任何 Release 含 yolo.zip 资产，R2 上也未见，
        // 所以当前这一步一定下不到——先按惯例拼 URL，资产上传后自动生效；
        // 下不到时返回明确错误，不冒充“已恢复”。
        let base = update_base(&cfg);
        let tmp_zip = models_dir.join("yolo.zip.tmp");
        let _ = fs::create_dir_all(&models_dir);
        download_zip(
            &[
                format!("{base}/models/yolo.zip"),
                format!(
                    "https://github.com/{}/releases/download/v{}/yolo.zip",
                    update_repo(&cfg),
                    current_version()
                ),
            ],
            &tmp_zip,
            &app,
            "yolo.zip",
        )
        .map_err(|e| {
            format!(
                "YOLO 模型下载失败（R2 与 GitHub 均不可达：{e}）；\
                 yolo.zip 资产尚未上传到 R2/Release 时会一直失败，\
                 可先从仓库 src/EfootballBot/models/yolo/ 手动复制"
            )
        })?;
        let stage = models_dir.join("yolo.stage");
        let _ = fs::remove_dir_all(&stage);
        fs::create_dir_all(&stage).map_err(|e| format!("创建暂存目录失败：{e}"))?;
        let extract = extract_zip(&tmp_zip, &stage);
        let _ = fs::remove_file(&tmp_zip);
        extract?;
        let staged_yolo = |name: &str| -> Option<PathBuf> {
            let direct = stage.join(name);
            if direct.is_file() {
                return Some(direct);
            }
            if let Ok(entries) = fs::read_dir(&stage) {
                for entry in entries.flatten() {
                    let p = entry.path().join(name);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            None
        };
        let mut restored = 0;
        for (want, name, want_sha) in [
            (&yolo, "yolo26n.onnx", YOLO_ONNX_SHA256),
            (&yolo_classes, "classes.txt", YOLO_CLASSES_SHA256),
        ] {
            if want.is_file() {
                continue;
            }
            let Some(src) = staged_yolo(name) else {
                let _ = fs::remove_dir_all(&stage);
                return Err(format!("yolo.zip 解压后缺少 {name}（包不完整），未写入"));
            };
            if let Err(e) = verify_sha256(&src, want_sha, name) {
                let _ = fs::remove_dir_all(&stage);
                return Err(e);
            }
            if let Some(parent) = want.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::copy(&src, want).map_err(|e| format!("写入 {name} 失败：{e}"))?;
            restored += 1;
        }
        let _ = fs::remove_dir_all(&stage);
        notes.push(format!("YOLO 模型已下载并恢复 {restored} 个文件"));
    }
    // ORT 动态库（仅 Windows）：第二阶段起不再随安装包带 dll，缺失时下载恢复。
    // Linux 用系统/ORT_DYLIB_PATH 的 .so，不走这条。
    #[cfg(target_os = "windows")]
    notes.push(ensure_ort_dll(&app)?);
    Ok(OkMessage {
        ok: true,
        message: notes.join("；"),
    })
}

/// 解压 zip 到目录（Linux 用 `unzip -o`，Windows 用 PowerShell `Expand-Archive`）。
pub(super) fn extract_zip(zip: &Path, dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Expand-Archive -Path '{}' -DestinationPath '{}' -Force",
            zip.to_string_lossy().replace('\'', "''"),
            dir.to_string_lossy().replace('\'', "''")
        );
        let mut cmd = Command::new("powershell");
        // powershell.exe 是控制台程序：不加 CREATE_NO_WINDOW 会闪一个黑窗口。
        v2_core::hide_console_window(&mut cmd);
        let status = cmd
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .map_err(|e| format!("PowerShell 不可用：{e}"))?;
        if !status.success() {
            return Err("Expand-Archive 解压失败".to_string());
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let status = Command::new("unzip")
            .args(["-o", "-q"])
            .arg(zip)
            .arg("-d")
            .arg(dir)
            .status()
            .map_err(|e| format!("unzip 命令不可用：{e}"))?;
        if !status.success() {
            return Err("unzip 解压失败".to_string());
        }
        Ok(())
    }
}

/// 模型包下载进度事件（`model-pack-progress`，前端监听后可显示进度条；
/// v2/ui 暂未接监听，事件契约先行）。`total` 为 None 时总大小未知，
/// 前端应显示不定进度。
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "snake_case")]
pub struct ModelPackProgress {
    pub file: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub done: bool,
    pub message: String,
}

pub(super) fn emit_progress(app: &AppHandle, p: ModelPackProgress) {
    let _ = app.emit("model-pack-progress", p);
}

/// 带进度下载（进程内 ureq 流式读 + 每 250ms 发 `model-pack-progress`；
/// 总大小未知时 `total=None`）。失败时删掉临时文件，不留半截文件冒充成功。
/// 旧实现是 curl 子进程（`curl -L --max-time 300`）+ 轮询文件大小：
/// Windows 上弹空白控制台窗口且下载期间常驻；总大小还要另发一次
/// `curl -sI` HEAD 请求。现在总大小直接取 GET 响应的 Content-Length，
/// 少一次请求。超时口径不变（整个下载 300s）。
pub(super) fn download_with_progress(
    url: &str,
    dst: &Path,
    app: &AppHandle,
    file_label: &str,
) -> Result<(), String> {
    emit_progress(
        app,
        ModelPackProgress {
            file: file_label.to_string(),
            downloaded: 0,
            total: None,
            done: false,
            message: format!("开始下载 {file_label}"),
        },
    );
    let total_seen = std::cell::Cell::new(None);
    let result = crate::http_client::http_download(url, dst, 300, |downloaded, total| {
        if total.is_some() {
            total_seen.set(total);
        }
        emit_progress(
            app,
            ModelPackProgress {
                file: file_label.to_string(),
                downloaded,
                total,
                done: false,
                message: format!("正在下载 {file_label}"),
            },
        );
    });
    match result {
        Ok(()) => {
            let downloaded = fs::metadata(dst).map(|m| m.len()).unwrap_or(0);
            emit_progress(
                app,
                ModelPackProgress {
                    file: file_label.to_string(),
                    downloaded,
                    total: total_seen.get(),
                    done: true,
                    message: format!("{file_label} 下载完成"),
                },
            );
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(dst);
            Err(e)
        }
    }
}

/// 依次试多个 URL 下载同一个文件（R2 → GitHub），返回最后一次错误。
pub(super) fn download_zip(urls: &[String], tmp: &Path, app: &AppHandle, label: &str) -> Result<(), String> {
    let mut last_err = String::new();
    for url in urls {
        match download_with_progress(url, tmp, app, label) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 文件的 SHA-256（小写 hex）。
pub(super) fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = fs::File::open(path).map_err(|e| format!("打开 {} 失败：{e}", path.display()))?;
    let mut h = sha2::Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// 校验文件 SHA-256；不符返回 Err（调用方负责丢弃该文件）。
pub(super) fn verify_sha256(path: &Path, want: &str, what: &str) -> Result<(), String> {
    let got = sha256_file(path)?;
    if got.eq_ignore_ascii_case(want) {
        Ok(())
    } else {
        Err(format!(
            "{what} SHA-256 不符（期望 {want}，实际 {got}）：可能下载损坏或源被替换，已丢弃"
        ))
    }
}

/// 从 zip 里只解一个成员到 `dst`（ORT 下载用：wheel/nupkg 很大，不整包解；
/// 仅 Windows 调用——ORT 下载是 Windows-only）。
/// Linux 用 `unzip -p`；Windows 用 .NET `ZipFile` 单条目提取（PS 5.1+ 自带）。
#[cfg(target_os = "windows")]
pub(super) fn extract_zip_member(zip: &Path, member: &str, dst: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Add-Type -AssemblyName System.IO.Compression.FileSystem; \
             $z=[System.IO.Compression.ZipFile]::OpenRead('{0}'); \
             $e=$z.Entries | Where-Object {{ $_.FullName -eq '{1}' }} | Select-Object -First 1; \
             if (-not $e) {{ throw 'zip 内没有成员 {1}' }}; \
             [System.IO.Compression.ZipFileExtensions]::ExtractToFile($e, '{2}', $true); \
             $z.Dispose()",
            zip.to_string_lossy().replace('\'', "''"),
            member.replace('\'', "''"),
            dst.to_string_lossy().replace('\'', "''"),
        );
        let mut cmd = Command::new("powershell");
        // powershell.exe 是控制台程序：不加 CREATE_NO_WINDOW 会闪一个黑窗口。
        v2_core::hide_console_window(&mut cmd);
        let status = cmd
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .map_err(|e| format!("PowerShell 不可用：{e}"))?;
        if !status.success() {
            return Err(format!("zip 成员 {member} 解压失败"));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = Command::new("unzip")
            .args(["-p"])
            .arg(zip)
            .arg(member)
            .output()
            .map_err(|e| format!("unzip 命令不可用：{e}"))?;
        if !out.status.success() {
            return Err(format!("zip 成员 {member} 解压失败"));
        }
        fs::write(dst, out.stdout).map_err(|e| format!("写入 {member} 失败：{e}"))
    }
}

/// ORT 动态库自检/下载（仅 Windows，第二阶段）：
/// 已就位（`ORT_DYLIB_PATH` 指向存在的文件，或 exe 旁 / resources/ 下有
/// `onnxruntime.dll`）即返回说明，不下载；
/// 否则先下 PyPI wheel（14.9MB，验 wheel SHA 再验 dll SHA），失败再下
/// NuGet nupkg（159MB，验 nupkg SHA 再验 dll SHA），解出 dll 写到 exe 旁
/// （`setup_ort_dylib` 的第一候选），并立即把 `ORT_DYLIB_PATH` 指过去，
/// 让本次会话后续建 ort 会话直接用上。
/// exe 目录不可写时返回明确错误（请用管理员身份运行或手动复制 dll）。
#[cfg(target_os = "windows")]
pub(super) fn ensure_ort_dll(app: &AppHandle) -> Result<String, String> {
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH") {
        if Path::new(&p).exists() {
            return Ok("ORT 动态库已就位（ORT_DYLIB_PATH）".to_string());
        }
    }
    let Some(exe) = exe_dir() else {
        return Err("无法定位 exe 目录，ORT 动态库下载无处可放".to_string());
    };
    if exe.join("onnxruntime.dll").is_file()
        || exe.join("resources").join("onnxruntime.dll").is_file()
        || crate::embedded_assets::extracted_dir()
            .is_some_and(|d| d.join("onnxruntime.dll").is_file())
    {
        return Ok("ORT 动态库已就位（onnxruntime.dll）".to_string());
    }
    let dl_dir = std::env::temp_dir().join("efootball-bot-model-pack");
    let _ = fs::create_dir_all(&dl_dir);
    let target = exe.join("onnxruntime.dll");
    // ① PyPI wheel（小）：验 wheel → 解 dll → 验 dll。
    let wheel = dl_dir.join("onnxruntime-1.31.0-cp312-cp312-win_amd64.whl");
    let wheel_url = "https://files.pythonhosted.org/packages/be/ed/b12cea136ccd7b03d924f46b8393faf7ceac21115c0c50e729faa248cf23/onnxruntime-1.31.0-cp312-cp312-win_amd64.whl";
    let wheel_ok = download_with_progress(
        wheel_url,
        &wheel,
        app,
        "onnxruntime-1.31.0-cp312-cp312-win_amd64.whl",
    )
    .and_then(|()| verify_sha256(&wheel, ORT_WHEEL_SHA256, "PyPI wheel"))
    .and_then(|()| {
        let staged = dl_dir.join("onnxruntime.dll.pypi");
        extract_zip_member(&wheel, "onnxruntime/capi/onnxruntime.dll", &staged)
            .and_then(|()| verify_sha256(&staged, ORT_DLL_SHA256_PYPI, "onnxruntime.dll（PyPI）"))
            .and_then(|()| {
                fs::copy(&staged, &target).map_err(|e| {
                    format!("写入 exe 旁 onnxruntime.dll 失败：{e}（安装目录不可写时请用管理员身份运行）")
                })?;
                let _ = fs::remove_file(&staged);
                Ok(())
            })
    });
    match wheel_ok {
        Ok(()) => {
            let _ = fs::remove_file(&wheel);
            std::env::set_var("ORT_DYLIB_PATH", &target);
            Ok("ORT 动态库已下载恢复（onnxruntime.dll 1.31.0，PyPI，SHA-256 已校验）".to_string())
        }
        Err(e) => {
            // ② NuGet nupkg（大，官方源兜底）：验 nupkg → 解 dll → 验 dll。
            let nupkg = dl_dir.join("microsoft.ml.onnxruntime.1.31.0.nupkg");
            let nupkg_url = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.31.0/microsoft.ml.onnxruntime.1.31.0.nupkg";
            let nupkg_ok = download_with_progress(
                nupkg_url,
                &nupkg,
                app,
                "microsoft.ml.onnxruntime.1.31.0.nupkg",
            )
            .and_then(|()| verify_sha256(&nupkg, ORT_NUPKG_SHA256, "NuGet nupkg"))
            .and_then(|()| {
                let staged = dl_dir.join("onnxruntime.dll.nuget");
                extract_zip_member(&nupkg, "runtimes/win-x64/native/onnxruntime.dll", &staged)
                    .and_then(|()| {
                        verify_sha256(&staged, ORT_DLL_SHA256_NUGET, "onnxruntime.dll（NuGet）")
                    })
                    .and_then(|()| {
                        fs::copy(&staged, &target).map_err(|e| {
                            format!("写入 exe 旁 onnxruntime.dll 失败：{e}（安装目录不可写时请用管理员身份运行）")
                        })?;
                        let _ = fs::remove_file(&staged);
                        Ok(())
                    })
            });
            match nupkg_ok {
                Ok(()) => {
                    let _ = fs::remove_file(&nupkg);
                    std::env::set_var("ORT_DYLIB_PATH", &target);
                    Ok(
                        "ORT 动态库已下载恢复（onnxruntime.dll 1.31.0，NuGet，SHA-256 已校验）"
                            .to_string(),
                    )
                }
                Err(e2) => Err(format!("ORT 动态库下载失败（PyPI：{e}；NuGet：{e2}）")),
            }
        }
    }
}

