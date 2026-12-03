import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import type { ReactNode } from "react";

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
}

export const THEMES: readonly ThemeDef[] = [
  { id: "obsidian", name: "黑曜极夜", en: "Obsidian", swatch: "#f2f2f7" },
  { id: "silver", name: "霜银流光", en: "Silver", swatch: "#e4e4e7" },
  { id: "violet", name: "玄夜幻紫", en: "Violet", swatch: "#a855f7" },
  { id: "emerald", name: "翡翠绿茵", en: "Emerald", swatch: "#10b981" },
  { id: "crimson", name: "绯焰流火", en: "Crimson", swatch: "#e11d48" },
  { id: "sky", name: "天蓝晴空", en: "Sky", swatch: "#38bdf8" },
];

const STORAGE_KEY = "efootball-bot.theme";
const DEFAULT_THEME: ThemeId = "obsidian";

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
  setTheme: (id: ThemeId) => void;
}

const ThemeContext = createContext<ThemeContextValue>({
  theme: DEFAULT_THEME,
  setTheme: () => {},
});

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<ThemeId>(readStoredTheme);

  const setTheme = useCallback((id: ThemeId) => {
    setThemeState(id);
    document.documentElement.setAttribute("data-theme", id);
    try {
      localStorage.setItem(STORAGE_KEY, id);
    } catch {
      /* 持久化失败不影响当前会话 */
    }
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
