import { call, callTimed, type OkMessage } from "./core";

export interface Readiness {
  pad_ok: boolean;
  pad_label?: string;
  pad_detail?: string | null;
  capture_ok: boolean;
  ocr_ok: boolean;
  game_found: boolean;
  schedule_summary: string;
  note: string;
}

export interface GamePathResult {
  found: boolean;
  path: string | null;
  message: string;
}

export interface UpdateInfo {
  available: boolean;
  can_install: boolean;
  release_url: string | null;
  current_version: string;
  latest_version: string;
  notes: string;
  is_prerelease: boolean;
  channel: string;
  source: string;
  download_url: string;
  size: number | null;
  expected_sha256: string | null;
  /** B7：FastGithub 加速是否已应用（hosts 标记段非空即 true）。 */
  accelerated: boolean;
  /** B7：已加速的域名数（未加速时为 0）。 */
  accelerated_domains: number;
}

export interface UpdateProgress {
  phase: string;
  downloaded: number;
  total: number | null;
  version: string;
}

export interface Changelog {
  versions: string[];
  body: string;
}

export interface PadBackendStatus {
  backend: string;
  viiper_state?: "ready" | "on_demand" | "driver_missing" | "bundle_missing" | "service_error" | "unsupported" | null;
  proxy_installed: boolean;
  proxy_path: string | null;
  message: string;
  /** 与 C# `PadBackendInfo.DisplayName` 同款的下拉展示名（G1）。 */
  backend_display: string;
  /** 程序目录代理 DLL 状态文案（G1 第 2 行）。 */
  program_proxy: string;
  /** 游戏进程是否正在运行（G1 第 3 行）。 */
  game_running: boolean;
  /** 定位到的游戏 Binaries\Win64 目录（未定位到为 null，G1 第 4 行）。 */
  game_dir: string | null;
  /** 游戏目录中已投放的代理 DLL 是否旧于随包自带版本（或缺少 xinput1_4.dll）。 */
  proxy_outdated?: boolean;
  /** 旧版代理或缺失原因说明。 */
  proxy_outdated_reason?: string | null;
  /** 游戏进程当前是否已实际加载代理 DLL（仅游戏运行时探测）。 */
  proxy_loaded?: boolean | null;
  /** 当前游戏启动后确实修改过代理投放/配置。 */
  proxy_restart_required?: boolean;
  /** 游戏当前窗口模式与尺寸。 */
  game_window_mode?: string | null;
}

export interface ManualStopReport {
  summary?: string;
  /** Legacy field; new feedback packages keep the PNG inside the ZIP. */
  shot_path: string;
  has_screenshot?: boolean;
  zip_path: string;
  message: string;
}

export interface DiagReport {
  screenshot_count: number;
  screenshot_requested: boolean;
  summary?: string;
  zip_path: string;
  file_count: number;
}

export interface LogFileEntry {
  name: string;
  path: string;
  size: number;
  created_at: string;
}

// --- C 组工具命令（E 波 UI 迁移接线） ---------------------------------------

/**
 * 环境就绪检查。后端按「配置 + 游戏窗口」指纹缓存 15 秒，避免重复
 * 创建捕获器；用户手动点「重新检测」时传 force=true 立即重测。
 */
export async function getReadiness(force = false): Promise<Readiness> {
  return call<Readiness>("get_readiness", { force });
}

export async function launchGame(): Promise<OkMessage> {
  return call<OkMessage>("launch_game");
}

export async function openGameSettings(): Promise<OkMessage> {
  return call<OkMessage>("open_game_settings");
}

export async function openGameDir(): Promise<OkMessage> {
  return call<OkMessage>("open_game_dir");
}

export async function detectGamePath(): Promise<GamePathResult> {
  return call<GamePathResult>("detect_game_path");
}

export async function openPath(path: string, reveal: boolean): Promise<OkMessage> {
  return call<OkMessage>("open_path", { path, reveal });
}

export async function openSamplingDir(): Promise<OkMessage> {
  return call<OkMessage>("open_sampling_dir");
}

export async function clearTrainingSamples(): Promise<OkMessage> {
  return callTimed<OkMessage>("clear_training_samples", 60000);
}

export async function openUrl(url: string): Promise<OkMessage> {
  return call<OkMessage>("open_url", { url });
}

export async function rescueGameWindow(): Promise<OkMessage> {
  return call<OkMessage>("rescue_game_window");
}

export async function fixFullscreen(): Promise<OkMessage> {
  return call<OkMessage>("fix_fullscreen");
}

export async function checkUpdate(): Promise<UpdateInfo> {
  // 走网络（GitHub Releases API）：后端最坏 30 秒（R2 15s + GitHub 15s 串行），
  // 前端给 35 秒，20 秒会先超时、后端其实还在跑。
  return callTimed<UpdateInfo>("check_update", 35000);
}

/** 启动时自动检查更新的结果（`startup_update_check`）。 */
export interface StartupUpdateCheck {
  checked: boolean;
  available: boolean;
  can_install: boolean;
  latest_version: string;
  auto_download_install: boolean;
  message: string;
}

/**
 * 启动时自动检查更新：C# `AutoCheckUpdateOnStartupAsync` 同款——
 * `CheckOnStartup` 开时本次启动即检查；检查失败不抛错（静默，仅记日志）。
 * 发现新版且 `auto_download_install` 开时，调用方应立即调 `applyUpdate`
 * 安装并重启（本次启动即执行，不是“下次启动生效”）。
 */
export async function startupUpdateCheck(): Promise<StartupUpdateCheck> {
  return callTimed<StartupUpdateCheck>("startup_update_check", 35000);
}

/**
 * 应用更新：后端下载→SHA256 校验→安装→重启。成功时进程退出并拉起新
 * 实例，invoke 本身不会 resolve（webview 随进程一起没了）；失败时
 * reject，原因即后端返回的拒绝/失败文案。下载最长 300 秒，前端给
 * 330 秒超时；进度走 `update-progress` 事件（见 UpdatePage/HomePage）。
 */
export async function applyUpdate(): Promise<string> {
  return callTimed<string>("apply_update", 330000);
}

export async function getChangelog(version?: string): Promise<Changelog> {
  return callTimed<Changelog>("get_changelog", 20000, {
    version: version ?? null,
  });
}

export async function padBackendStatus(backend?: "Viiper" | "XInputProxy"): Promise<PadBackendStatus> {
  return call<PadBackendStatus>("pad_backend_status", backend ? { backend } : undefined);
}

/** 选目录（系统选目录框；用户取消返回错误）。 */
export interface PickDir {
  path: string;
}

export async function pickDir(initialDir?: string): Promise<PickDir> {
  return call<PickDir>(
    "pick_dir",
    initialDir ? { initial_dir: initialDir } : undefined,
  );
}

export async function proxyInstall(gameDir?: string, forceBackup = false): Promise<OkMessage> {
  return call<OkMessage>("proxy_install", {
    force_backup: forceBackup,
    game_dir: gameDir && gameDir.trim() ? gameDir.trim() : null,
  });
}

export async function proxyRemove(): Promise<OkMessage> {
  return call<OkMessage>("proxy_remove");
}

export async function notifyTest(
  webhookUrl: string,
  instanceName: string,
): Promise<OkMessage> {
  return call<OkMessage>("notify_test", {
    webhook_url: webhookUrl,
    instance_name: instanceName,
  });
}

/** 系统通知测试（B5）：按已保存的配置发送；开关未开启时后端直接拒绝。 */
export async function systemNotifyTest(): Promise<OkMessage> {
  return call<OkMessage>("system_notify_test");
}

export async function manualStopReport(note?: string, includeScreenshot = true): Promise<ManualStopReport> {
  return call<ManualStopReport>("manual_stop_report", {
    include_screenshot: includeScreenshot,
    note: note && note.trim() ? note.trim() : null,
  });
}

export async function generateDiagReport(note?: string, includeScreenshot = false): Promise<DiagReport> {
  return call<DiagReport>("generate_diag_report", {
    include_screenshot: includeScreenshot,
    note: note && note.trim() ? note.trim() : null,
  });
}

export async function listLogFiles(): Promise<LogFileEntry[]> {
  return callTimed<LogFileEntry[]>("list_log_files", 15000);
}

export async function readLogFile(path: string, limit?: number): Promise<string[]> {
  const r = await callTimed<{ lines: string[] }>("read_log_file", 15000, {
    path,
    limit: limit ?? null,
  });
  return r.lines;
}

export async function deleteLogFile(path: string): Promise<OkMessage> {
  return call<OkMessage>("delete_log_file", { path });
}
