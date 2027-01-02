import { memo } from "react";
import type { TargetDto } from "../../api";
import { GhostButton, Toggle } from "../../components/ui";
import { ms } from "./networkFormat";

/**
 * 目标行（memo）：net_status 每秒轮询引起父级重渲染时，只要 targets
 * 数组里的对象引用没变（测速/增删才换），155 行都不重渲染。
 */
export const TargetRow = memo(function TargetRow({
  t,
  disabled,
  onSetMonitor,
  onRemoveTarget,
}: {
  t: TargetDto;
  disabled: boolean;
  onSetMonitor: (t: TargetDto, on: boolean) => void;
  onRemoveTarget: (t: TargetDto) => void;
}) {
  return (
    <div
      className="flex flex-wrap items-center gap-3 rounded-xl px-3 py-2.5 text-sm"
      style={{
        background: "var(--side-left)",
        border: "1px solid var(--border)",
      }}
    >
      <div className="min-w-0 flex-1">
        <div className="font-medium">{t.label || t.ip}</div>
        <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
          {t.ip}:{t.port} · {t.kind}
          {t.country || t.region
            ? ` · ${[t.country, t.region].filter(Boolean).join(" ")}`
            : ""}
          {t.use_icmp ? " · ICMP" : ""}
        </div>
      </div>
      <span className="w-16 shrink-0 text-right font-semibold" style={{ fontVariantNumeric: "tabular-nums" }}>{ms(t.last_ms)}</span>
      <span className="flex items-center gap-2 text-xs" style={{ color: "var(--text-secondary)" }}>
        监控
        <Toggle
          checked={t.monitor}
          label={`监控目标 ${t.label || t.ip}`}
          onChange={(next) => void onSetMonitor(t, next)}
        />
      </span>
      <GhostButton
        onClick={() => onRemoveTarget(t)}
        disabled={disabled}
      >
        删除
      </GhostButton>
    </div>
  );
});
