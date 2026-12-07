import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import type { ReactNode } from "react";
import { getConfig, setConfig } from "./api";

export type ThemeId =
  | "obsidian"
  | "silver"
  | "violet"
  | "emerald"
  | "crimson"
  | "sky";

export interface ThemeDef {
  id: ThemeId;
  /** 中文名 */
  name: string;
  /** 英文名 */
  en: string;
  /** 色块按钮用的主色 */
  swatch: string;
  /** T4：主题卡预览底色 = 各主题实际背景色（原版预览色），不得再用 accent 色当底。 */
  preview: string;
}

export const THEMES: readonly ThemeDef[] = [
  { id: "obsidian", name: "黑曜极夜", en: "Obsidian", swatch: "#cbd3dd", preview: "#10151c" },
  { id: "silver", name: "霜银流光", en: "Silver", swatch: "#cbc2b8", preview: "#25242a" },
  { id: "violet", name: "玄夜幻紫", en: "Violet", swatch: "#c3aed5", preview: "#1d1525" },
  { id: "emerald", name: "翡翠绿茵", en: "Emerald", swatch: "#94bba8", preview: "#152621" },
  { id: "crimson", name: "绯焰流火", en: "Crimson", swatch: "#cfa4ad", preview: "#281c23" },
  { id: "sky", name: "天蓝晴空", en: "Sky", swatch: "#91aebe", preview: "#14212b" },
];

const STORAGE_KEY = "efootball-bot.theme";
const DEFAULT_THEME: ThemeId = "obsidian";

/** 主题 id → 后端配置 Theme 的规范英文名（SettingsPage / ThemeDialog 复用）。
 * 规范写法就是这份英文 PascalCase（Obsidian / Silver / Violet / Emerald /
 * Crimson / Sky，与 C# 默认配置一致；后端 `AppConfig::from_json` 读入时也
 * 按此归一化）。写配置只许用这张表，不许直接写中文名。 */
export const THEME_ID_TO_NAME: Record<ThemeId, string> = {
  obsidian: "Obsidian",
  silver: "Silver",
  violet: "Violet",
  emerald: "Emerald",
  crimson: "Crimson",
  sky: "Sky",
};

/** 配置 Theme 名 → 主题 id（读入用，兼容两种写法）。
 * 旧版本主题弹窗保存时写的是中文名（翡翠绿茵等），已写入的旧配置文件
 * 仍能读回来；规范写法是上面的英文名，新写入只走英文。 */
export const THEME_NAME_TO_ID: Record<string, ThemeId> = {
  Obsidian: "obsidian",
  Silver: "silver",
  Violet: "violet",
  Emerald: "emerald",
  Crimson: "crimson",
  Sky: "sky",
  黑曜极夜: "obsidian",
  霜银流光: "silver",
  玄夜幻紫: "violet",
  翡翠绿茵: "emerald",
  绯焰流火: "crimson",
  天蓝晴空: "sky",
};

function readStoredTheme(): ThemeId {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw && THEMES.some((t) => t.id === raw)) return raw as ThemeId;
  } catch {
    /* localStorage 不可用时用默认主题 */
  }
  return DEFAULT_THEME;
}

interface ThemeContextValue {
  theme: ThemeId;
  /**
   * 切主题。默认 `persist: true`：立即写回后端配置（F6；设置页 ThemePicker
   * 与 SettingsPage 的配置→本地同步走这条，下次启动不再静默回到旧主题）。
   * 主题弹窗点卡只改草稿预览，传 `{ persist: false }`——原版
   * `BtnThemeConfirm_Click` 只在保存时写配置（`MainWindow.Navigation.cs:629`），
   * `CancelThemeOverlay`（:513）只恢复内存、不写配置（T13 已核对原版）。
   */
  setTheme: (id: ThemeId, opts?: { persist?: boolean }) => void;
}

const ThemeContext = createContext<ThemeContextValue>({
  theme: DEFAULT_THEME,
  setTheme: () => {},
});

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<ThemeId>(readStoredTheme);

  const setTheme = useCallback((id: ThemeId, opts?: { persist?: boolean }) => {
    setThemeState(id);
    document.documentElement.setAttribute("data-theme", id);
    try {
      localStorage.setItem(STORAGE_KEY, id);
    } catch {
      /* 持久化失败不影响当前会话 */
    }
    // F6：默认立即写回后端配置（不经过“保存设置”按钮），下次启动
    // 不再静默回到配置里的旧主题。直达切换本身无动画，与之不冲突。
    // 后端未接入/纯浏览器时静默失败，本地主题照常用。
    // T13：主题弹窗点卡只预览（persist: false），保存时由弹窗的 onSave
    // 一次写回 Theme + Appearance；取消不写配置。
    if (opts?.persist === false) return;
    void (async () => {
      try {
        const cfg = await getConfig();
        const name = THEME_ID_TO_NAME[id];
        if (!cfg || cfg.Theme === name) return;
        await setConfig({ ...cfg, Theme: name });
      } catch {
        /* 忽略：配置写回失败不影响当前主题 */
      }
    })();
  }, []);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const value = useMemo(() => ({ theme, setTheme }), [theme, setTheme]);
  return (
    <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>
  );
}

export function useTheme(): ThemeContextValue {
  return useContext(ThemeContext);
}
