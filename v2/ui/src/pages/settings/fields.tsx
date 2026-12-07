import { useEffect, useState } from "react";

export function Select({
  value,
  onChange,
  options,
  ariaLabel,
}: {
  value: number | string;
  onChange: (v: string) => void;
  options: { value: number | string; label: string }[];
  ariaLabel: string;
}) {
  return (
    <select
      value={value}
      aria-label={ariaLabel}
      onChange={(e) => onChange(e.target.value)}
      className="surface-field rounded-lg px-2 py-1.5 text-sm outline-none"
    >
      {options.map((o) => (
        <option key={String(o.value)} value={o.value}>
          {o.label}
        </option>
      ))}
    </select>
  );
}

export function TextInput({
  value,
  onChange,
  ariaLabel,
  placeholder,
  widthClass = "w-64",
}: {
  value: string;
  onChange: (v: string) => void;
  ariaLabel: string;
  placeholder?: string;
  widthClass?: string;
}) {
  return (
    <input
      value={value}
      onChange={(e) => onChange(e.target.value)}
      aria-label={ariaLabel}
      placeholder={placeholder}
      className={`surface-field ${widthClass} rounded-lg px-2 py-1.5 text-sm outline-none`}
    />
  );
}

/** 小数数字框（作息每日上限·小时，0.5 步进；失焦时 clamp，与 NumberField 同款不打架规则）。 */
export function DecimalField({
  value,
  onChange,
  min,
  max,
  suffix,
  ariaLabel,
}: {
  value: number;
  onChange: (next: number) => void;
  min?: number;
  max?: number;
  suffix?: string;
  ariaLabel: string;
}) {
  const [text, setText] = useState(String(value));
  useEffect(() => {
    setText((prev) => {
      const n = Number(prev);
      return prev !== "" && Number.isFinite(n) && n === value ? prev : String(value);
    });
  }, [value]);
  const commit = (raw: string) => {
    const n = Number(raw);
    if (raw.trim() === "" || !Number.isFinite(n)) {
      setText(String(value));
      return;
    }
    const clamped = Math.min(max ?? Infinity, Math.max(min ?? -Infinity, n));
    onChange(clamped);
    setText(String(clamped));
  };
  return (
    <span className="inline-flex items-center gap-1">
      <input
        type="number"
        step={0.5}
        value={text}
        min={min}
        max={max}
        aria-label={ariaLabel}
        onChange={(e) => {
          const raw = e.target.value;
          setText(raw);
          if (raw.trim() === "" || raw === "-" || raw.endsWith(".")) return;
          const n = Number(raw);
          if (Number.isFinite(n)) onChange(n);
        }}
        onBlur={(e) => commit(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit((e.target as HTMLInputElement).value);
        }}
        className="surface-field w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
      />
      {suffix ? <span className="text-mut text-sm">{suffix}</span> : null}
    </span>
  );
}
