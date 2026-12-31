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
// The release build and repair tool use the same pinned model manifest.
#[path = "../../model_integrity.rs"]
mod model_integrity;
use model_integrity::{YOLO_ONNX_SHA256, YOLO_CLASSES_SHA256};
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
        // A complete custom pair is allowed only if its class table matches the
        // formal 11-class runtime contract; graph dimensions are validated by Vision.
        let official = sha256_file(&yolo)?.eq_ignore_ascii_case(YOLO_ONNX_SHA256)
            && sha256_file(&yolo_classes)?.eq_ignore_ascii_case(YOLO_CLASSES_SHA256);
        notes.push(if official {
            "YOLO 正式模型对齐（模型及类别 SHA-256 已校验）".to_string()
        } else {
            let classes_text = fs::read_to_string(&yolo_classes).unwrap_or_default();
            match classify_local_yolo_classes(&classes_text) {
                Ok(()) => "YOLO 本地模型和类别文件均为 11 类（非正式哈希，维度兼容性由加载器校验）".to_string(),
                Err(reason) => format!(
                    "本地 YOLO 类别不符合正式 11 类契约（{reason}；生产已移除旧九类兼容，禁止混放九类文件），运行时将拒载 YOLO 并降级仅 OCR"
                ),
            }
        });
    } else {
        // Never combine half of a custom pair with an official download.
        check_yolo_repair_existing(&yolo, &yolo_classes)?;
        let mut local = None;
        for dir in bundled_yolo_dirs() {
            let model = dir.join("yolo26n.onnx");
            let classes = dir.join("classes.txt");
            // A bundle may be older, incomplete or even the selected target.
            // Only a complete, pinned pair is a recovery source.
            if validate_yolo_restore_sources(&model, &classes).is_ok() {
                local = Some(restore_verified_yolo_pair(&model, &classes, &yolo, &yolo_classes)?);
                break;
            }
        }
        if let Some(restored) = local {
            notes.push(format!("YOLO 已从本地正式资源恢复 {restored} 个文件"));
        } else {
            let base = update_base(&cfg);
            let urls = model_integrity::yolo_recovery_urls(&base, &update_repo(&cfg));
            // A successful HTTP response is not a validated model. In
            // particular R2 may still serve the previous version. Continue to
            // the alternate source only after rejecting a bad archive.
            let restored = restore_remote_yolo(&models_dir, &yolo, &yolo_classes, &urls, &app)?;
            notes.push(format!("YOLO 模型已下载并恢复 {restored} 个文件"));
        }
    }
    // 文件就位后核实实际加载，不能将缺少传递依赖误报为修复成功。
    #[cfg(target_os = "windows")]
    {
        let note = ensure_ort_dll(&app)?;
        v2_vision::check_runtime()?;
        notes.push(note);
    }
    Ok(OkMessage {
        ok: true,
        message: notes.join("；"),
    })
}

fn classify_local_yolo_classes(text: &str) -> Result<(), String> {
    let labels: Vec<&str> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if labels == v2_vision::YOLO_CLASSES_11 {
        Ok(())
    } else if labels.len() == 9 {
        Err("检测到 9 类标签".to_string())
    } else if labels.len() == 16 {
        Err("检测到 16 类候选标签".to_string())
    } else {
        Err(format!("实际 {} 类或顺序不匹配", labels.len()))
    }
}

fn bundled_yolo_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(root) = crate::embedded_assets::extracted_dir() {
        dirs.push(root.join("models/yolo"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(root) = exe.parent() {
            dirs.push(root.join("models/yolo"));
            dirs.push(root.join("resources/models/yolo"));
        }
    }
    dirs
}

fn validate_yolo_restore_sources(model: &Path, classes: &Path) -> Result<(), String> {
    verify_sha256(model, YOLO_ONNX_SHA256, "待恢复 YOLO 模型")?;
    verify_sha256(classes, YOLO_CLASSES_SHA256, "待恢复 YOLO 类别")
}

/// Private, same-filesystem scratch owned by this attempt; never reuse or
/// remove a pre-existing staging directory.
fn new_yolo_stage(parent: &Path) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(parent).map_err(|e| format!("创建模型目录失败：{e}"))?;
    loop {
        let name = format!(".yolo-repair-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let stage = parent.join(name);
        match fs::create_dir(&stage) {
            Ok(()) => return Ok(stage),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("创建 YOLO 暂存目录失败：{e}")),
        }
    }
}

/// Copy and revalidate the complete source pair before publishing missing
/// files. Existing files are checked, never overwritten, and already restored
/// valid files survive a concurrent publication error for the next retry.
fn restore_verified_yolo_pair(
    source: &Path, source_classes: &Path, model: &Path, classes: &Path,
) -> Result<usize, String> {
    validate_yolo_restore_sources(source, source_classes)?;
    check_yolo_repair_existing(model, classes)?;
    let target_dir = model.parent().ok_or("YOLO 目标路径无父目录")?;
    if classes.parent() != Some(target_dir) {
        return Err("YOLO 模型及类别必须在同一目录".into());
    }
    let stage = new_yolo_stage(target_dir)?;
    let result = (|| {
        let staged_model = stage.join("yolo26n.onnx");
        let staged_classes = stage.join("classes.txt");
        fs::copy(source, &staged_model).map_err(|e| format!("暂存 YOLO 模型失败：{e}"))?;
        fs::copy(source_classes, &staged_classes).map_err(|e| format!("暂存 YOLO 类别失败：{e}"))?;
        validate_yolo_restore_sources(&staged_model, &staged_classes)?;
        check_yolo_repair_existing(model, classes)?;
        let mut restored = 0;
        for (from, to) in [(&staged_model, model), (&staged_classes, classes)] {
            if to.is_file() {
                continue;
            }
            publish_yolo_member(from, to)
                .map_err(|e| format!("发布已验证 YOLO 文件失败：{e}，已恢复的正式文件可保留并重试"))?;
            restored += 1;
        }
        Ok(restored)
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

fn restore_remote_yolo(
    models_dir: &Path, model: &Path, classes: &Path, urls: &[String], app: &AppHandle,
) -> Result<usize, String> {
    let mut failures = Vec::new();
    for url in urls {
        let stage = new_yolo_stage(models_dir)?;
        let zip = stage.join("yolo.zip");
        let unpacked = stage.join("unpacked");
        let prepared = (|| -> Result<(PathBuf, PathBuf), String> {
            download_zip(std::slice::from_ref(url), &zip, app, "yolo.zip")?;
            fs::create_dir(&unpacked).map_err(|e| format!("创建解包目录失败：{e}"))?;
            extract_zip(&zip, &unpacked)?;
            let find = |name: &str| -> Option<PathBuf> {
                let direct = unpacked.join(name);
                if direct.is_file() { return Some(direct); }
                fs::read_dir(&unpacked).ok()?.flatten()
                    .map(|entry| entry.path().join(name)).find(|path| path.is_file())
            };
            let source = find("yolo26n.onnx").ok_or("yolo.zip 缺少模型")?;
            let source_classes = find("classes.txt").ok_or("yolo.zip 缺少类别")?;
            validate_yolo_restore_sources(&source, &source_classes)?;
            Ok((source, source_classes))
        })();
        match prepared {
            Ok((source, source_classes)) => {
                let restored = restore_verified_yolo_pair(&source, &source_classes, model, classes);
                let _ = fs::remove_dir_all(&stage);
                return restored;
            }
            Err(e) => {
                failures.push(e);
                let _ = fs::remove_dir_all(&stage);
            }
        }
    }
    Err(format!("YOLO 模型恢复失败：所有下载源均不可达或未通过本版本 SHA-256；{}。请使用与当前版本匹配的正式模型包。", failures.join("；")))
}

// The archive staging and model destination are on the same filesystem.
#[cfg(windows)]
fn publish_yolo_member(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let wide = |path: &Path| {
        path.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>()
    };
    let parent = to.parent().ok_or(std::io::ErrorKind::InvalidInput)?.canonicalize()?;
    let name = to.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let src = wide(&from.canonicalize()?);
    let dst = wide(&parent.join(name));
    // MoveFileW refuses to replace an existing destination. Both buffers are
    // terminated UTF-16 paths valid for this synchronous call.
    if unsafe { MoveFileW(src.as_ptr(), dst.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_yolo_member(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::hard_link(from, to)
}

/// Partial automatic recovery is only for the official model pair.
fn check_yolo_repair_existing(model: &Path, classes: &Path) -> Result<(), String> {
    if model.is_file() && !sha256_file(model)?.eq_ignore_ascii_case(YOLO_ONNX_SHA256) {
        return Err("现有 YOLO 模型不是本版本正式模型，禁止混合恢复；请提供与之配套的类别文件".into());
    }
    if classes.is_file() {
        let text = fs::read_to_string(classes).map_err(|e| format!("读取 YOLO 类别文件失败：{e}"))?;
        let names = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|s| !s.is_empty());
        if !names.eq(v2_vision::YOLO_CLASSES_11) {
            return Err("现有 YOLO 类别顺序并非正式十一类，禁止混合恢复；请提供与之配套的模型".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod yolo_repair_tests {
    use super::*;

    #[test]
    fn restore_only_pinned_complete_official_pair() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("efb-model-pair-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let model = root.join("yolo26n.onnx");
        let classes = root.join("classes.txt");
        let official = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../src/EfootballBot/models/yolo");
        let old_or_bad = root.join("stale.onnx");
        fs::write(&old_or_bad, b"stale model package").unwrap();
        assert!(restore_verified_yolo_pair(&old_or_bad, &official.join("classes.txt"), &model, &classes).is_err());
        assert!(!model.exists() && !classes.exists());
        assert_eq!(restore_verified_yolo_pair(&official.join("yolo26n.onnx"), &official.join("classes.txt"), &model, &classes).unwrap(), 2);
        assert!(validate_yolo_restore_sources(&model, &classes).is_ok());
        assert_eq!(restore_verified_yolo_pair(&official.join("yolo26n.onnx"), &official.join("classes.txt"), &model, &classes).unwrap(), 0);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn incomplete_yolo_pair_rejects_custom_model_or_wrong_classes() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("efb-model-repair-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let model = root.join("yolo26n.onnx");
        let classes = root.join("classes.txt");
        assert!(!model.exists());
        assert!(!classes.exists());
        assert!(check_yolo_repair_existing(&model, &classes).is_ok());
        fs::write(&model, b"custom model bytes").unwrap();
        assert!(check_yolo_repair_existing(&model, &classes).is_err());
        fs::remove_file(&model).unwrap();
        fs::write(&classes, "button_focused\n").unwrap();
        assert!(check_yolo_repair_existing(&model, &classes).is_err());
        fs::write(&classes, v2_vision::YOLO_CLASSES_11.join("\r\n")).unwrap();
        assert!(check_yolo_repair_existing(&model, &classes).is_ok());
        fs::remove_file(&classes).unwrap();
        let stage = root.join("staged");
        fs::write(&stage, b"verified contents").unwrap();
        fs::write(&model, b"concurrent contents").unwrap();
        assert!(publish_yolo_member(&stage, &model).is_err());
        assert_eq!(fs::read(&model).unwrap(), b"concurrent contents");
        assert_eq!(fs::read(&stage).unwrap(), b"verified contents");
        fs::remove_file(&model).unwrap();
        publish_yolo_member(&stage, &model).unwrap();
        assert_eq!(fs::read(&model).unwrap(), b"verified contents");
        if stage.exists() { fs::remove_file(&stage).unwrap(); }
        fs::remove_file(&model).unwrap();
        fs::remove_dir(&root).unwrap();
    }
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
    match crate::bot_host::setup_ort_dylib() {
        crate::bot_host::OrtSource::Bundled => {
            return Ok("ORT 动态库已就位（随包 onnxruntime.dll）".to_string());
        }
        crate::bot_host::OrtSource::Custom => {
            return Ok("ORT 动态库已就位（ORT_DYLIB_PATH）".to_string());
        }
        crate::bot_host::OrtSource::System | crate::bot_host::OrtSource::Missing => {}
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

#[cfg(test)]
mod yolo_class_guard_tests {
    use super::classify_local_yolo_classes;

    #[test]
    fn accepts_only_exact_formal_11_classes() {
        let formal = v2_vision::YOLO_CLASSES_11.join("\n");
        assert!(classify_local_yolo_classes(&formal).is_ok());
        assert!(classify_local_yolo_classes(&format!("\u{feff}{formal}\r\n")).is_ok());

        let mut swapped = v2_vision::YOLO_CLASSES_11;
        swapped.swap(0, 1);
        assert!(classify_local_yolo_classes(&swapped.join("\n")).is_err());

        let legacy9 = [
            "player_card", "btn_back", "btn_confirm", "coin_bar", "main_menu",
            "item_row", "skill_slot_empty", "sort_arrow_up", "sort_arrow_down",
        ].join("\n");
        let err9 = classify_local_yolo_classes(&legacy9).unwrap_err();
        assert!(err9.contains("9 类"), "{err9}");

        let cand16 = (0..16).map(|i| format!("c{i}")).collect::<Vec<_>>().join("\n");
        let err16 = classify_local_yolo_classes(&cand16).unwrap_err();
        assert!(err16.contains("16 类"), "{err16}");

        assert!(classify_local_yolo_classes("").is_err());
    }
}

