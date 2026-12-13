import { describe, expect, it } from "vitest";
import {
  isPositionVisible,
  parseSidebarWidth,
  parseWindowState,
} from "./windowState";

describe("parseWindowState", () => {
  it("正常解析并钳制最小尺寸（与 tauri.conf minWidth/minHeight 一致）", () => {
    expect(
      parseWindowState(JSON.stringify({ width: 1400, height: 900, x: 100, y: 50, maximized: true })),
    ).toEqual({ width: 1400, height: 900, x: 100, y: 50, maximized: true });
    expect(
      parseWindowState(JSON.stringify({ width: 100, height: 100, x: -1920, y: 0 })),
    ).toMatchObject({ width: 900, height: 600, x: -1920, maximized: false });
  });
  it("损坏/缺字段返回 null（用默认窗口）", () => {
    expect(parseWindowState(null)).toBeNull();
    expect(parseWindowState("not json")).toBeNull();
    expect(parseWindowState(JSON.stringify({ width: 1200 }))).toBeNull();
    expect(parseWindowState(JSON.stringify({ width: "x", height: 1, x: 0, y: 0 }))).toBeNull();
  });
});

describe("parseSidebarWidth", () => {
  it("默认 240，钳制 200~360", () => {
    expect(parseSidebarWidth(null)).toBe(240);
    expect(parseSidebarWidth("abc")).toBe(240);
    expect(parseSidebarWidth("280")).toBe(280);
    expect(parseSidebarWidth("100")).toBe(200);
    expect(parseSidebarWidth("999")).toBe(360);
  });
});

describe("isPositionVisible", () => {
  const monitors = [{ x: 0, y: 0, width: 1920, height: 1080 }];
  it("屏内可见，屏外不可见，无显示器信息时放行", () => {
    expect(isPositionVisible(100, 100, monitors)).toBe(true);
    expect(isPositionVisible(3000, 100, monitors)).toBe(false);
    expect(isPositionVisible(100, 2000, monitors)).toBe(false);
    expect(isPositionVisible(-5000, -5000, [])).toBe(true);
  });
  it("副屏负坐标可见", () => {
    const dual = [...monitors, { x: -1920, y: 0, width: 1920, height: 1080 }];
    expect(isPositionVisible(-1800, 100, dual)).toBe(true);
  });
});
