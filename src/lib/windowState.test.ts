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

import { centerInWorkArea, clampToWorkArea, pickWorkArea } from "./windowState";

describe("clampToWorkArea / centerInWorkArea（工作区钳制，防任务栏遮挡）", () => {
  // 1920x1080 @125%：逻辑 1536x864，任务栏约 48 逻辑高 → 工作区高 816
  const wa125 = { x: 0, y: 0, width: 1536, height: 816 };
  // 1920x1080 @150%：逻辑 1280x720，工作区高 672
  const wa150 = { x: 0, y: 0, width: 1280, height: 672 };

  it("正常情况不变", () => {
    expect(clampToWorkArea({ x: 100, y: 50, width: 1280, height: 700 }, wa125))
      .toEqual({ x: 100, y: 50, width: 1280, height: 700 });
  });

  it("125%：默认 1280x800 居中后底边不进任务栏", () => {
    const r = centerInWorkArea(1280, 800, wa125);
    expect(r).toEqual({ x: 128, y: 8, width: 1280, height: 800 });
    expect(r.y + r.height).toBeLessThanOrEqual(wa125.height);
  });

  it("150%：默认尺寸超过工作区时缩到工作区并居中", () => {
    const r = centerInWorkArea(1280, 800, wa150);
    expect(r).toEqual({ x: 0, y: 0, width: 1280, height: 672 });
  });

  it("保存位置底部压进任务栏时上移完整露出", () => {
    // 800 高窗口 y=100，底边 900 > 工作区 816
    expect(clampToWorkArea({ x: 100, y: 100, width: 1280, height: 800 }, wa125))
      .toEqual({ x: 100, y: 16, width: 1280, height: 800 });
  });

  it("保存尺寸大于工作区时缩尺寸且位置归位", () => {
    expect(clampToWorkArea({ x: 200, y: 100, width: 1600, height: 900 }, wa150))
      .toEqual({ x: 0, y: 0, width: 1280, height: 672 });
  });

  it("负坐标副屏工作区内钳制", () => {
    const left = { x: -1536, y: 0, width: 1536, height: 816 };
    expect(clampToWorkArea({ x: -400, y: 700, width: 1280, height: 800 }, left))
      .toEqual({ x: -1280, y: 16, width: 1280, height: 800 });
  });

  it("pickWorkArea 选交集最大者；完全屏外选最近者", () => {
    const right = { x: 1536, y: 0, width: 1536, height: 816 };
    expect(pickWorkArea({ x: 1400, y: 0, width: 1280, height: 800 }, [wa125, right])).toBe(right);
    expect(pickWorkArea({ x: 9000, y: 0, width: 1280, height: 800 }, [wa125, right])).toBe(right);
    expect(pickWorkArea({ x: 0, y: 0, width: 100, height: 100 }, [])).toBeNull();
  });
});
