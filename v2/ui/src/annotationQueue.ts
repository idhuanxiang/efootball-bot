import { useSyncExternalStore } from "react";
import type { PreviewFrameDto } from "./api";

/**
 * B6 应用内标注队列：会话内队列（内存态，不落盘）。
 *
 * 为什么是会话内：队列 = 本会话里从预览面板“抓帧入队”的帧；确认后
 * 的标注可导出为 JSON 文件。磁盘上的已存样本不走本队列——后端
 * `list_samples` 已落地，`AnnotationQueue` 下方的“磁盘样本”区直接
 * 读盘展示（元数据 + 定位文件），与本会话队列互不干扰。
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
