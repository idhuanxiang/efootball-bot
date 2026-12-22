import { singleFlight } from "../statusPolling";
import { call, callTimed, type OkMessage } from "./core";

/** G30 预览帧：帧环最新 1 帧 PNG base64（≤640 宽）；无帧时命令返回 Err。 */
export interface PreviewFrameDto {
  png_base64: string;
  width: number;
  height: number;
  black: boolean;
  at: string;
  /** 引擎最近一次分类出的游戏画面中文名（H5 预览芯片；未分类过为 null）。 */
  screen?: string | null;
}

/** 独立预览状态（`preview_status`）：面板按无帧原因分态显示的依据。 */
export interface PreviewStatusDto {
  /** 独立预览线程在跑，或挂机会话在跑（会话帧环同样喂预览）。 */
  running: boolean;
  /** 独立预览最近一次捕获错误（会话运行时为 null）。 */
  error: string | null;
  /** 帧环里是否有帧。 */
  has_frame: boolean;
  /** 最新帧是否基本全黑。 */
  black: boolean;
  /** 最新帧是否陈旧（>10s 无新帧）。 */
  stale: boolean;
}

/** G29 LAN 监控服务状态。 */
export interface LanStatus {
  running: boolean;
  url: string;
  port: number;
}

// --- 第四波前端补齐：预览 / 换人测试 / LAN / 手动采样 -----------------------

/**
 * 条件取帧：把上一次的时间戳带回去，帧没换时后端返回 null。
 * 预览 200ms 一拍但帧 500ms 才更新一次，这样能省掉重复 PNG 编码和
 * 100–300KB 的 IPC 传输（界面卡顿的主要来源之一）。
 */
export async function previewFrameIfNew(
  lastAt: string | null,
): Promise<PreviewFrameDto | null> {
  return call<PreviewFrameDto | null>("preview_frame_if_new", {
    last_at: lastAt,
  });
}

/**
 * 独立预览：开启（不依赖挂机会话，按游戏窗口取帧进同一帧环）。
 * 会话在跑时只回提示“会话运行中，预览复用会话帧环”，不另开线程。
 */
export async function previewStart(): Promise<string> {
  return call<string>("preview_start");
}

/** 独立预览：停止。 */
export async function previewStop(): Promise<void> {
  return call<void>("preview_stop");
}

/** 独立预览：状态（在跑/最近错误/有无帧/黑帧/陈旧）。 */
export const previewStatus = singleFlight(() => call<PreviewStatusDto>("preview_status"));

/**
 * 实时画面：DWM 零拷贝缩略图（对齐 C# `DwmLivePreview`）。
 * `x/y/w/h` 是预览框在窗口客户区的物理像素矩形（CSS 值 × devicePixelRatio）。
 * 成功返回一句状态文案；找不到游戏窗口 / DWM 拒绝注册时抛错，调用方回退帧流。
 */
export interface DwmSyncInfo {
  message: string;
  source_width: number;
  source_height: number;
}

export async function previewDwmSync(
  x: number,
  y: number,
  w: number,
  h: number,
): Promise<DwmSyncInfo> {
  return call<DwmSyncInfo>("preview_dwm_sync", { x, y, w, h });
}

/** 注销 DWM 缩略图（关预览 / 切页 / 卸载时调用）。 */
export async function previewDwmDetach(): Promise<void> {
  return call<void>("preview_dwm_detach");
}

/** DWM 那一路是否还健康（源窗口有合成表面）。 */
export async function previewDwmStatus(): Promise<boolean> {
  return call<boolean>("preview_dwm_status");
}

/** 临时隐藏/恢复 DWM 缩略图（拖动窗口或滚出可视区时防飘移）。 */
export async function previewDwmSetVisible(visible: boolean): Promise<void> {
  return call<void>("preview_dwm_set_visible", { visible });
}

/** G29：启动 LAN 监控服务；已在跑时返回当前地址。需 Monitor.Enabled 已保存开启。 */
export async function lanStart(): Promise<string> {
  return call<string>("lan_start");
}

/** G29：停止 LAN 监控服务。 */
export async function lanStop(): Promise<void> {
  return call<void>("lan_stop");
}

/** G29：LAN 监控服务状态（未启动时 running=false、url/port 为空/0）。 */
export async function lanStatus(): Promise<LanStatus> {
  return call<LanStatus>("lan_status");
}

/** G25：开始手动采样（按 FrameDump.IntervalMs 把帧环最新帧存到 data/captures/<日期>/）。 */
export async function manualSampleStart(): Promise<OkMessage> {
  return call<OkMessage>("manual_sample_start");
}

/** G25：停止手动采样，返回本次已存帧数。 */
export async function manualSampleStop(): Promise<OkMessage> {
  return call<OkMessage>("manual_sample_stop");
}

/** 抓拍当前游戏窗口的 1 帧原始分辨率 PNG（最高 2560 宽）。 */
export async function manualSampleSnap(): Promise<OkMessage> {
  return call<OkMessage>("manual_sample_snap");
}

export interface ManualSampleStatus {
  active: boolean;
  interval_ms: number;
  saved_today: number;
  pending: number;
  dropped_today: number;
}

/** G25：查询当前手动采样状态。 */
export async function manualSampleStatus(): Promise<ManualSampleStatus> {
  return call<ManualSampleStatus>("manual_sample_status");
}

export interface FlowCollectionStatus {
  running: boolean;
  message: string;
  output_dir: string | null;
  steps: Array<{
    id: string;
    name: string;
    result: string;
    detail: string;
    samples: number;
    training_samples: number;
    review_samples: number;
    matches: number;
    dropped: number;
  }>;
}

export function startFlowCollection() {
  return call<FlowCollectionStatus>("collection_start");
}

export function cancelFlowCollection() {
  return call<FlowCollectionStatus>("collection_cancel");
}

export function flowCollectionStatus() {
  return callTimed<FlowCollectionStatus>("collection_status", 5000);
}
