import { useEffect, useRef, useState } from "react";
import { friendlyInvokeError, patchConfig } from "../api";
import { applyAppearance, getThemeDialogConfig } from "../appearance";
import { THEMES, THEME_ID_TO_NAME, rememberTheme, useTheme } from "../theme";
import type { ThemeId } from "../theme";
import { useToast } from "./toast";
import { AccentButton, GhostButton, InlineNotice, cardStyle } from "./ui";

/**
 * 选择主题与外观风格弹窗（原版布局参考）。
 *
 * 注意：Liquid Glass 着色器实现用户 2026-12-03 已明确叫停（「算了」），
 * 本弹窗只做结构——6 张主题卡 + 外观风格两选 + 浓度滑杆 + 预览条，
 * 全部接到 v2 已有的主题世界（Appearance.World Glass/Fluent、
 * Backdrop Acrylic/Mica、GlassTint 0–100），不新造任何着色器。
 *
 * 点主题卡、外观风格与浓度均即时预览，不写配置；
 * [保存应用] 才写回配置（Theme + Appearance），[取消] 恢复原样。
 */
export function ThemeDialog({ onClose }: { onClose: () => void }) {
  const { theme, setTheme } = useTheme();
  const { pushToast } = useToast();
  const originalTheme = useRef(theme);
  const originalAppearance = useRef<{ world: string | undefined; tint: string } | null>(null);
  const themeEdited = useRef(false);
  const closed = useRef(false);
  const [draft, setDraft] = useState<{
    world: "Glass" | "Fluent";
    backdrop: string;
    tint: number;
  } | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const { world, backdrop, tint } = draft ?? {
    world: document.documentElement.dataset.world === "fluent" ? "Fluent" : "Glass",
    backdrop: "Acrylic",
    tint: Number(document.documentElement.style.getPropertyValue("--glass-tint") || 50),
  };

  useEffect(() => {
    let active = true;
    void getThemeDialogConfig()
      .then((cfg) => {
        if (!active || closed.current) return;
        setDraft({
          world: cfg.Appearance?.World === "Fluent" ? "Fluent" : "Glass",
          backdrop: cfg.Appearance?.Backdrop ?? "Acrylic",
          tint: cfg.Appearance?.GlassTint ?? 50,
        });
      })
      .catch((err) => {
        if (active && !closed.current) setMsg(friendlyInvokeError(err));
      });
    return () => { active = false; };
  }, []);

  const onCancel = () => {
    if (savingRef.current || closed.current) return;
    closed.current = true;
    if (themeEdited.current) setTheme(originalTheme.current, { persist: false });
    if (originalAppearance.current) {
      const root = document.documentElement;
      const previous = originalAppearance.current;
      if (previous.world === undefined) delete root.dataset.world;
      else root.dataset.world = previous.world;
      if (previous.tint) root.style.setProperty("--glass-tint", previous.tint);
      else root.style.removeProperty("--glass-tint");
    }
    onClose();
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const previewAppearance = (next: NonNullable<typeof draft>) => {
    if (!draft || savingRef.current || closed.current) return;
    if (!originalAppearance.current) {
      const root = document.documentElement;
      originalAppearance.current = {
        world: root.dataset.world,
        tint: root.style.getPropertyValue("--glass-tint"),
      };
    }
    setDraft(next);
    applyAppearance(next.world, next.tint);
  };

  const onSave = async () => {
    if (!draft || savingRef.current || closed.current) return;
    savingRef.current = true;
    setSaving(true);
    setMsg(null);
    try {
      await patchConfig({
        Theme: THEME_ID_TO_NAME[theme],
        Appearance: { World: world, Backdrop: backdrop, GlassTint: tint },
      });
      rememberTheme(theme);
      // Glass：保存后按新外观应用（set_config 成功后后端也切窗口材质）。
      applyAppearance(world, tint);
      pushToast({ level: "success", title: "主题与外观已保存" });
      onClose();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const styleGlass = world === "Glass";
  const styleFluent = world === "Fluent";

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0, 0, 0, 0.55)" }}
      onClick={onCancel}
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="选择主题与外观风格"
        className="max-h-[90vh] w-full max-w-2xl overflow-y-auto p-5"
        style={{
          ...cardStyle(),
          background: "var(--surface-elevated)",
          backdropFilter: "blur(18px)",
          WebkitBackdropFilter: "blur(18px)",
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <h2 className="text-center text-lg font-bold">选择主题与外观风格</h2>
        <p
          className="mt-1 text-center text-sm"
          style={{ color: "var(--text-secondary)" }}
        >
          背景色调随主题切换，点击卡片即时预览
        </p>

        <div className="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-3">
          {THEMES.map((t) => {
            const active = t.id === theme;
            return (
              <button
                key={t.id}
                type="button"
                // T13：点卡只改草稿预览（persist: false），保存时才写配置——
                // 原版 BtnThemeConfirm_Click 只在保存时写（已核对原版）。
                disabled={!draft || saving}
                onClick={() => {
                  themeEdited.current = true;
                  setTheme(t.id as ThemeId, { persist: false });
                }}
                aria-pressed={active}
                className="rounded-2xl p-2 text-left outline-none"
                style={{
                  background: "var(--side-left)",
                  border: active
                    ? "2px solid var(--accent)"
                    : "2px solid var(--border)",
                }}
              >
                <span
                  className="flex h-20 flex-col gap-1.5 overflow-hidden rounded-xl p-2"
                  style={{
                    background: t.preview,
                    border: "1px solid rgba(255,255,255,0.08)",
                  }}
                >
                  {/* 迷你标题栏：左点 + 居中胶囊 */}
                  <span className="flex items-center justify-between">
                    <span className="flex items-center gap-1">
                      <span
                        className="block h-1.5 w-1.5 rounded-full"
                        style={{ background: t.swatch }}
                      />
                      <span className="block h-1 w-6 rounded-full bg-white/30" />
                    </span>
                    <span className="block h-2 w-10 rounded-full bg-white/15" />
                  </span>
                  {/* 迷你侧栏 + 主卡内容区 */}
                  <span className="flex min-h-0 flex-1 gap-1.5">
                    <span className="flex w-7 shrink-0 flex-col gap-1 rounded-md bg-black/25 p-1">
                      <span
                        className="block h-1.5 w-full rounded-sm opacity-80"
                        style={{ background: t.swatch }}
                      />
                      <span className="block h-1 w-4/5 rounded-sm bg-white/20" />
                      <span className="block h-1 w-3/4 rounded-sm bg-white/15" />
                    </span>
                    <span className="flex flex-1 flex-col justify-between rounded-md bg-white/[0.08] p-1.5">
                      <span className="space-y-1">
                        <span className="block h-1.5 w-3/4 rounded-full bg-white/25" />
                        <span className="block h-1 w-1/2 rounded-full bg-white/15" />
                      </span>
                      <span className="flex items-center justify-between">
                        <span
                          className="block h-2.5 w-8 rounded"
                          style={{ background: t.swatch }}
                        />
                        <span
                          className="block h-2 w-2 rounded-full"
                          style={{ background: t.swatch, opacity: 0.85 }}
                        />
                      </span>
                    </span>
                  </span>
                </span>
                <span className="mt-2 flex items-center gap-1.5 text-sm font-semibold">
                  <span
                    className="block h-2 w-2 rounded-full"
                    style={{ background: t.swatch }}
                  />
                  {t.name}
                </span>
                <span
                  className="block text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {t.en}
                </span>
              </button>
            );
          })}
        </div>

        <h3 className="mt-5 text-center text-sm font-semibold">外观风格</h3>
        <div className="mt-2 grid grid-cols-2 gap-3">
          <button
            type="button"
            disabled={!draft || saving}
            onClick={() => previewAppearance({ world: "Glass", backdrop: "Acrylic", tint })}
            aria-pressed={styleGlass}
            className="rounded-2xl p-3 text-left outline-none"
            style={{
              background: "var(--side-left)",
              border: styleGlass
                ? "2px solid var(--accent)"
                : "2px solid var(--border)",
            }}
          >
            <span className="block text-sm font-semibold">Liquid Glass</span>
            <span
              className="mt-0.5 block text-xs"
              style={{ color: "var(--text-secondary)" }}
            >
              通透毛玻璃 + 柔光渐变卡片
            </span>
            <span
              className="mt-2 flex h-9 items-center gap-2 rounded-xl px-2.5"
              style={{
                background:
                  "linear-gradient(135deg, rgba(255,255,255,0.16), rgba(255,255,255,0.04))",
                border: "1px solid rgba(255,255,255,0.22)",
                opacity: 0.45 + (tint / 100) * 0.55,
              }}
            >
              <span
                className="h-3 w-3 rounded-full"
                style={{ background: "var(--accent)" }}
              />
              <span className="h-2 flex-1 rounded-full bg-white/25" />
            </span>
          </button>
          <button
            type="button"
            disabled={!draft || saving}
            onClick={() => previewAppearance({ world: "Fluent", backdrop: "Mica", tint })}
            aria-pressed={styleFluent}
            className="rounded-2xl p-3 text-left outline-none"
            style={{
              background: "var(--side-left)",
              border: styleFluent
                ? "2px solid var(--accent)"
                : "2px solid var(--border)",
            }}
          >
            <span className="block text-sm font-semibold">Fluent Mica</span>
            <span
              className="mt-0.5 block text-xs"
              style={{ color: "var(--text-secondary)" }}
            >
              沉稳实底质感 + 现代扁平卡片
            </span>
            <span
              className="mt-2 flex h-9 items-center gap-2 rounded-xl px-2.5"
              style={{
                background: "color-mix(in srgb, var(--bg) 90%, white)",
                border: "1px solid var(--border)",
              }}
            >
              <span
                className="h-3 w-3 rounded-full"
                style={{ background: "var(--accent)" }}
              />
              <span className="h-2 flex-1 rounded-full bg-white/20" />
            </span>
          </button>
        </div>

        <div className="mt-4 text-center text-sm font-semibold">
          液态玻璃 {tint}%
        </div>
        <div
          className="mx-auto mt-2 flex h-16 max-w-md items-center justify-center gap-3 rounded-2xl px-4"
          style={{
            background:
              "linear-gradient(135deg, var(--brand-from), var(--brand-to))",
            opacity: 0.35 + (tint / 100) * 0.65,
          }}
        >
          <span
            className="flex h-9 w-9 items-center justify-center rounded-full text-sm font-bold"
            style={{ background: "rgba(255,255,255,0.25)", color: "#fff" }}
          >
            ☰
          </span>
          <span
            className="flex h-9 flex-1 items-center justify-center rounded-full text-sm font-medium"
            style={{ background: "rgba(255,255,255,0.25)", color: "#fff" }}
          >
            ⌕ 搜索
          </span>
        </div>
        <div className="mx-auto mt-2 flex max-w-md items-center gap-2 text-xs">
          <span style={{ color: "var(--text-secondary)" }}>透明</span>
          <input
            type="range"
            min={0}
            max={100}
            value={tint}
            aria-label="液态玻璃透明度"
            disabled={!draft || saving}
            onChange={(e) => previewAppearance({ world, backdrop, tint: Number(e.target.value) })}
            className="glass-tint-slider flex-1"
          />
          <span style={{ color: "var(--text-secondary)" }}>色调</span>
        </div>
        <p
          className="mt-1 text-center text-xs"
          style={{ color: "var(--text-muted)" }}
        >
          「透明」更通透；「色调」增加不透明度，提升内容与控件的对比度。
        </p>
        {msg ? (
          <InlineNotice level="error" className="mt-2">
            {msg}
          </InlineNotice>
        ) : null}

        <div className="mx-auto mt-4 grid w-full max-w-[12.5rem] grid-cols-2 gap-2">
          <AccentButton onClick={() => void onSave()} disabled={!draft || saving}>
            {saving ? "保存中…" : "保存应用"}
          </AccentButton>
          <GhostButton onClick={onCancel}>取消</GhostButton>
        </div>
      </div>
    </div>
  );
}
