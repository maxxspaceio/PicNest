import { describe, expect, it } from "vitest";
import {
  applyTheme,
  loadThemeMode,
  parseThemeMode,
  resolveDark,
  saveThemeMode,
  THEME_STORAGE_KEY,
} from "./theme";

describe("parseThemeMode/resolveDark", () => {
  it("非法/缺失值回退跟随系统", () => {
    expect(parseThemeMode(null)).toBe("system");
    expect(parseThemeMode("sepia")).toBe("system");
    expect(parseThemeMode("dark")).toBe("dark");
  });
  it("手动模式不随系统，system 模式随系统", () => {
    expect(resolveDark("light", true)).toBe(false);
    expect(resolveDark("dark", false)).toBe(true);
    expect(resolveDark("system", true)).toBe(true);
    expect(resolveDark("system", false)).toBe(false);
  });
});

describe("持久化与应用", () => {
  it("save/load 往返，存储异常不抛", () => {
    const store = new Map<string, string>();
    const fake = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
    };
    saveThemeMode("dark", fake);
    expect(store.get(THEME_STORAGE_KEY)).toBe("dark");
    expect(loadThemeMode(fake)).toBe("dark");
    const broken = {
      getItem: () => { throw new Error("denied"); },
      setItem: () => { throw new Error("denied"); },
    };
    expect(loadThemeMode(broken)).toBe("system");
    expect(() => saveThemeMode("light", broken)).not.toThrow();
  });

  it("applyTheme 切换 .dark 类与 color-scheme", () => {
    const classes = new Set<string>();
    const root = {
      classList: {
        toggle: (name: string, force?: boolean) => {
          if (force) classes.add(name);
          else classes.delete(name);
          return !!force;
        },
      },
      style: { colorScheme: "" },
    } as unknown as HTMLElement;
    applyTheme(true, root);
    expect(classes.has("dark")).toBe(true);
    expect(root.style.colorScheme).toBe("dark");
    applyTheme(false, root);
    expect(classes.has("dark")).toBe(false);
    expect(root.style.colorScheme).toBe("light");
  });
});
