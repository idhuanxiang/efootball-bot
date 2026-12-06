import { useEffect, useRef, useState } from "react";
import { friendlyInvokeError, getConfig, setConfig } from "../api";
import { applyAppearance } from "../appearance";
import { THEMES, THEME_ID_TO_NAME, useTheme } from "../theme";
import type { ThemeId } from "../theme";
import { AccentButton, GhostButton, cardStyle } from "./ui";

/**
 * 选择主题与外观风格弹窗（原版布局参考）。
 *
 * 注意：Liquid Glass 着色器实现用户 2026-12-03 已明确叫停（「算了」），
 * 本弹窗只做结构——6 张主题卡 + 外观风格两选 + 浓度滑杆 + 预览条，
 * 全部接到 v2 已有的主题世界（Appearance.World Glass/Fluent、
 * Backdrop Acrylic/Mica、GlassTint 0–100），不新造任何着色器。
 *
 * 点主题卡即预览（立即换肤）；外观风格与浓度只改草稿；
 * [保存应用] 才写回配置（Theme + Appearance），[取消] 恢复原样。
 */
export function ThemeDialog({ onClose }: { onClose: () => void }) {
  const { theme, setTheme } = useTheme();
  const [world, setWorld] = useState<"Glass" | "Fluent">("Glass");
  const [backdrop, setBackdrop] = useState("Acrylic");
  const [tint, setTint] = useState(50);
  const [msg, setMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const origRef = useRef({
    theme,
    world: "Glass" as "Glass" | "Fluent",
    backdrop: "Acrylic",
    tint: 50,
  });

  useEffect(() => {
    void getConfig()
      .then((cfg) => {
        const w = cfg.Appearance?.World === "Fluent" ? "Fluent" : "Glass";
        const b = cfg.Appearance?.Backdrop ?? "Acrylic";
        const t = cfg.Appearance?.GlassTint ?? 50;
        origRef.current = { theme, world: w, backdrop: b, tint: t };
        setWorld(w);
        setBackdrop(b);
        setTint(t);
      })
      .catch(() => {
        /* 配置读不到时用默认值，不阻塞弹窗 */
      });
    // 只在挂载时读一次初始值。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const onCancel = () => {
    // T13：取消只恢复内存（本地主题 + 外观世界/浓度），不写配置——
    // 原版 CancelThemeOverlay 同款；保存才由 onSave 写回。
    setTheme(origRef.current.theme, { persist: false });
    applyAppearance(origRef.current.world, origRef.current.tint);
    onClose();
  };

  // Glass：外观风格/浓度改动即实时预览（只改 <html> 属性与 --glass-tint，
  // 不写配置；保存才落盘，取消恢复原值）。
  useEffect(() => {
    applyAppearance(world, tint);
  }, [world, tint]);

  const onSave = async () => {
    setSaving(true);
    setMsg(null);
    try {
      const cfg = await getConfig();
      const next = structuredClone(cfg);
      // 任务 8：写配置只许用规范英文名（THEME_ID_TO_NAME）。之前这里写的是
      // 中文名（THEMES[].name，如“翡翠绿茵”），与设置页的英文写法并存，
      // 后端原样存串，前端读回时认不出中文名，主题会静默丢回默认。
      next.Theme = THEME_ID_TO_NAME[theme];
      next.Appearance = {
        ...(next.Appearance ?? {}),
        World: world,
        Backdrop: backdrop,
        GlassTint: tint,
      };
      await setConfig(next);
      // Glass：保存后按新外观应用（set_config 成功后后端也切窗口材质）。
      applyAppearance(world, tint);
      onClose();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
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
                onClick={() => setTheme(t.id as ThemeId, { persist: false })}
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
                  className="block h-20 rounded-xl p-2"
                  style={{ background: t.preview }}
                >
                  <span className="block h-2 w-8 rounded-full bg-white/25" />
                  <span className="mt-2 block h-2 w-3/4 rounded-full bg-white/20" />
                  <span className="mt-1.5 block h-2 w-1/2 rounded-full bg-white/20" />
                  <span
                    className="mt-2 block h-3 w-10 rounded-md"
                    style={{ background: t.swatch }}
                  />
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
            onClick={() => {
              setWorld("Glass");
              setBackdrop("Acrylic");
            }}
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
              深度通透磨砂 + 渐变质感卡片
            </span>
          </button>
          <button
            type="button"
            onClick={() => {
              setWorld("Fluent");
              setBackdrop("Mica");
            }}
            aria-pressed={styleFluent}
            className="rounded-2xl p-3 text-left outline-none"
            style={{
              background: "var(--side-left)",
              border: styleFluent
                ? "2px solid var(--accent)"
                : "2px solid var(--border)",
            }}
          >
            <span className="block text-sm font-semibold">Windows 11（云母）</span>
            <span
              className="mt-0.5 block text-xs"
              style={{ color: "var(--text-secondary)" }}
            >
              系统云母/亚克力 + 现代扁平卡片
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
            aria-label="液态玻璃浓度"
            onChange={(e) => setTint(Number(e.target.value))}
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
          <p className="mt-2 text-center text-sm" style={{ color: "var(--danger)" }}>
            {msg}
          </p>
        ) : null}

        <div className="mt-4 flex justify-center gap-2">
          <AccentButton onClick={() => void onSave()} disabled={saving}>
            {saving ? "保存中…" : "保存应用"}
          </AccentButton>
          <GhostButton onClick={onCancel}>取消</GhostButton>
        </div>
      </div>
    </div>
  );
}
