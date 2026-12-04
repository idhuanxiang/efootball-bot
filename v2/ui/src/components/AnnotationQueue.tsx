import { memo, useState } from "react";
import {
  friendlyInvokeError,
  manualSampleStart,
  manualSampleStop,
} from "../api";
import {
  PAGE_TYPES,
  clearDecided,
  removeItem,
  updateItem,
  useAnnotationQueue,
} from "../annotationQueue";
import type { AnnotationItem, PageType } from "../annotationQueue";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  SectionTitle,
} from "./ui";

/**
 * B6 应用内标注队列：把 C# 的“文件夹 + prompt.md + 人工翻图”流程
 * 搬进应用内点选——缩略图 + 页面类型 + OCR 原文并排展示，确认/驳回
 * 后导出 JSON。
 *
 * 诚实边界：
 * - 队列是本会话内的（从预览面板“抓帧入队”进来的帧），刷新即丢；
 *   磁盘上 data/captures/ 与 suspicious/ 里的已存样本前端读不到，
 *   需后端补 list_samples 命令才能展示。
 * - 帧本身不带 OCR 结果（preview_frame 只给图），OCR 原文栏由人工
 *   填写/纠正，不编造识别结果。
 * - 手动采样启停调后端 manual_sample_start/stop：采样中的帧按
 *   FrameDump.IntervalMs 落盘到 data/captures/<日期>/，与本队列无关。
 */
export const AnnotationQueue = memo(function AnnotationQueue() {
  const items = useAnnotationQueue();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [sampleMsg, setSampleMsg] = useState<string | null>(null);
  const [sampleBusy, setSampleBusy] = useState(false);
  const [sampling, setSampling] = useState(false);
  const [exportMsg, setExportMsg] = useState<string | null>(null);

  const selected =
    items.find((it) => it.id === selectedId) ?? items[0] ?? null;
  const pending = items.filter((it) => it.status === "pending").length;
  const confirmed = items.filter((it) => it.status === "confirmed").length;

  const onSampleToggle = async () => {
    setSampleBusy(true);
    setSampleMsg(null);
    try {
      if (sampling) {
        const r = await manualSampleStop();
        setSampleMsg(r.message || "手动采样已停止");
        setSampling(false);
      } else {
        const r = await manualSampleStart();
        setSampleMsg(r.message || "手动采样已开始");
        setSampling(true);
      }
    } catch (err) {
      setSampleMsg(friendlyInvokeError(err));
    } finally {
      setSampleBusy(false);
    }
  };

  const onExport = () => {
    const done = items.filter((it) => it.status === "confirmed");
    if (done.length === 0) {
      setExportMsg("暂无已确认的标注可导出");
      return;
    }
    const payload = done.map((it) => ({
      at: it.at,
      source: it.source,
      width: it.width,
      height: it.height,
      page_type: it.pageType,
      ocr_text: it.ocrText,
      note: it.note,
    }));
    const blob = new Blob([JSON.stringify(payload, null, 2)], {
      type: "application/json",
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `annotations-${new Date().toISOString().slice(0, 10)}.json`;
    a.click();
    URL.revokeObjectURL(url);
    setExportMsg(`已导出 ${done.length} 条已确认标注（JSON，不含图片数据）`);
  };

  return (
    <Card>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <SectionTitle>标注队列</SectionTitle>
          <Muted>
            待确认 {pending} 条 · 已确认 {confirmed} 条 · 队列只保存在本会话内
          </Muted>
        </div>
        <div className="flex flex-wrap gap-2">
          <GhostButton onClick={() => void onSampleToggle()} disabled={sampleBusy}>
            {sampleBusy
              ? "处理中…"
              : sampling
                ? "停止手动采样"
                : "开始手动采样"}
          </GhostButton>
          <GhostButton onClick={onExport}>导出已确认（JSON）</GhostButton>
          <GhostButton onClick={() => clearDecided()}>
            清空已处理
          </GhostButton>
        </div>
      </div>
      {sampleMsg ? (
        <p className="mt-2 text-sm" style={{ color: "var(--text-secondary)" }}>
          {sampleMsg}
        </p>
      ) : null}
      {exportMsg ? (
        <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
          {exportMsg}
        </p>
      ) : null}
      <p className="mt-2 text-xs" style={{ color: "var(--text-muted)" }}>
        手动采样：按设置里的采样间隔把帧环最新帧存到
        data/captures/&lt;日期&gt;/；“抓帧入队”在上方预览面板里，抓到的帧进本队列点选标注。
        磁盘已存样本需后端 list_samples 命令才能在此展示，暂无。
      </p>

      {items.length === 0 ? (
        <Muted>队列为空：先在预览面板点“抓帧入队”，或等可疑帧自动采样落盘。</Muted>
      ) : (
        <div className="mt-3 flex flex-col gap-3">
          <div className="flex gap-2 overflow-x-auto pb-1">
            {items.map((it) => (
              <button
                key={it.id}
                type="button"
                onClick={() => setSelectedId(it.id)}
                aria-pressed={selected?.id === it.id}
                className="shrink-0 overflow-hidden rounded-xl text-left outline-none"
                style={{
                  border: `2px solid ${selected?.id === it.id ? "var(--accent)" : "var(--border)"}`,
                  opacity: it.status === "rejected" ? 0.45 : 1,
                }}
                title={`${it.at} · ${it.source} · ${it.status === "pending" ? "待确认" : it.status === "confirmed" ? "已确认" : "已驳回"}`}
              >
                <img
                  src={`data:image/png;base64,${it.pngBase64}`}
                  alt={`采样帧 ${it.at}`}
                  className="block h-20 w-36 object-cover"
                />
              </button>
            ))}
          </div>
          {selected ? (
            <QueueDetail item={selected} />
          ) : null}
        </div>
      )}
    </Card>
  );
});

function QueueDetail({ item }: { item: AnnotationItem }) {
  return (
    <div className="flex flex-col gap-3 md:flex-row">
      <img
        src={`data:image/png;base64,${item.pngBase64}`}
        alt={`采样帧 ${item.at}`}
        className="w-full max-w-md rounded-xl"
        style={{ border: "1px solid var(--border)" }}
      />
      <div className="min-w-0 flex-1">
        <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
          {item.at} · {item.width}×{item.height} · 来源：{item.source}
        </p>
        <label className="mt-3 block text-sm font-medium">
          页面类型
          <select
            value={item.pageType}
            aria-label="页面类型"
            onChange={(e) =>
              updateItem(item.id, { pageType: e.target.value as PageType })
            }
            className="mt-1 w-full rounded-lg px-2 py-2 text-sm outline-none"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          >
            {PAGE_TYPES.map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </select>
        </label>
        <label className="mt-3 block text-sm font-medium">
          OCR 原文（人工填写/纠正；帧本身不带识别结果）
          <textarea
            value={item.ocrText}
            aria-label="OCR 原文"
            rows={3}
            placeholder="例如：跳过比赛 / 关键比赛"
            onChange={(e) => updateItem(item.id, { ocrText: e.target.value })}
            className="mt-1 w-full rounded-lg px-3 py-2 text-sm outline-none"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          />
        </label>
        <label className="mt-3 block text-sm font-medium">
          备注
          <input
            value={item.note}
            aria-label="备注"
            placeholder="补充说明（可选）"
            onChange={(e) => updateItem(item.id, { note: e.target.value })}
            className="mt-1 w-full rounded-lg px-3 py-2 text-sm outline-none"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          />
        </label>
        <div className="mt-3 flex flex-wrap gap-2">
          <AccentButton
            onClick={() =>
              updateItem(item.id, { status: "confirmed" })
            }
          >
            {item.status === "confirmed" ? "已确认 ✓" : "确认标注"}
          </AccentButton>
          <GhostButton
            onClick={() => updateItem(item.id, { status: "rejected" })}
          >
            {item.status === "rejected" ? "已驳回" : "驳回"}
          </GhostButton>
          <GhostButton onClick={() => removeItem(item.id)}>
            删除
          </GhostButton>
        </div>
      </div>
    </div>
  );
}
