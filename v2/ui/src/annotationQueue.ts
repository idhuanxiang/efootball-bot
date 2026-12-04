import { useSyncExternalStore } from "react";
import type { PreviewFrameDto } from "./api";

/**
 * B6 应用内标注队列：会话内队列（内存态，不落盘）。
 *
 * 为什么是会话内：后端 G25 只做了 `sampling::save_latest_frame`
 *（手动/可疑采样落盘到 data/captures/<日期>/ 与 suspicious/），
 *没有“列出已存样本”的命令，前端读不到磁盘上的样本文件。
 *所以队列 = 本会话里从预览面板“抓帧入队”的帧；确认后的标注可导出
 *为 JSON 文件。待后端补 `list_samples` 命令后，队列可改为直接读盘。
 */

export type PageType =
  | "未知页面"
  | "主菜单"
  | "我的联赛"
  | "周活动"
  | "AI天梯"
  | "种马购买"
  | "种马培训"
  | "比赛结算"
  | "弹窗"
  | "其他";

export const PAGE_TYPES: PageType[] = [
  "未知页面",
  "主菜单",
  "我的联赛",
  "周活动",
  "AI天梯",
  "种马购买",
  "种马培训",
  "比赛结算",
  "弹窗",
  "其他",
];

export interface AnnotationItem {
  id: string;
  pngBase64: string;
  width: number;
  height: number;
  at: string;
  source: string;
  pageType: PageType;
  ocrText: string;
  note: string;
  status: "pending" | "confirmed" | "rejected";
}

const MAX_ITEMS = 50;

let items: AnnotationItem[] = [];
const listeners = new Set<() => void>();
let seq = 1;

function emit() {
  listeners.forEach((l) => l());
}

function subscribe(onChange: () => void): () => void {
  listeners.add(onChange);
  return () => {
    listeners.delete(onChange);
  };
}

function getSnapshot(): AnnotationItem[] {
  return items;
}

export function enqueueFrame(
  frame: PreviewFrameDto,
  source: string,
): AnnotationItem {
  const item: AnnotationItem = {
    id: `q${Date.now()}-${seq++}`,
    pngBase64: frame.png_base64,
    width: frame.width,
    height: frame.height,
    at: frame.at,
    source,
    pageType: "未知页面",
    ocrText: "",
    note: "",
    status: "pending",
  };
  items = [item, ...items].slice(0, MAX_ITEMS);
  emit();
  return item;
}

export function updateItem(
  id: string,
  patch: Partial<AnnotationItem>,
): void {
  items = items.map((it) => (it.id === id ? { ...it, ...patch } : it));
  emit();
}

export function removeItem(id: string): void {
  items = items.filter((it) => it.id !== id);
  emit();
}

export function clearDecided(): void {
  items = items.filter((it) => it.status === "pending");
  emit();
}

export function useAnnotationQueue(): AnnotationItem[] {
  return useSyncExternalStore(subscribe, getSnapshot);
}
