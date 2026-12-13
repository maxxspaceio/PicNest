/**
 * 外观主题（10d）：浅色 / 深色 / 跟随系统，localStorage 持久化。
 * 实际配色映射在 index.css 的 `.dark` 规则里（Apple 深色调色板），
 * 这里只管模式解析与应用到 documentElement。
 */
export type ThemeMode = "light" | "dark" | "system";

export const THEME_STORAGE_KEY = "picnest.theme";

export function parseThemeMode(raw: string | null | undefined): ThemeMode {
  return raw === "light" || raw === "dark" || raw === "system" ? raw : "system";
}

export function resolveDark(mode: ThemeMode, systemDark: boolean): boolean {
  return mode === "dark" || (mode === "system" && systemDark);
}

export function loadThemeMode(storage: Pick<Storage, "getItem"> = localStorage): ThemeMode {
  try {
    return parseThemeMode(storage.getItem(THEME_STORAGE_KEY));
  } catch {
    return "system";
  }
}

export function saveThemeMode(
  mode: ThemeMode,
  storage: Pick<Storage, "setItem"> = localStorage,
): void {
  try {
    storage.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // 存储不可用时仅本次会话生效
  }
}

/** 把解析结果应用到根元素：.dark 类 + color-scheme（滚动条/日期控件随之变深）。 */
export function applyTheme(dark: boolean, root: HTMLElement = document.documentElement): void {
  root.classList.toggle("dark", dark);
  root.style.colorScheme = dark ? "dark" : "light";
}

/** 首帧前应用已存主题，避免深色用户看到白闪（main.tsx 调用）。 */
export function initTheme(): ThemeMode {
  const mode = loadThemeMode();
  const systemDark =
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches;
  applyTheme(resolveDark(mode, systemDark));
  return mode;
}
