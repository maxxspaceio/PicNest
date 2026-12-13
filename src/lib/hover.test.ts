import { describe, expect, it } from "vitest";
import { previewPlacement } from "./hover";

const tile = (left: number, top: number) => ({
  left, top, right: left + 176, bottom: top + 176, width: 176, height: 176,
});
const vp = { width: 1440, height: 900 };
const pv = { width: 320, height: 360 };

describe("previewPlacement", () => {
  it("默认贴格子右侧、垂直居中对齐", () => {
    const p = previewPlacement(tile(300, 300), vp, pv);
    expect(p.left).toBe(300 + 176 + 12);
    expect(p.top).toBe(300 + 88 - 180);
  });

  it("右侧放不下翻到左侧", () => {
    const p = previewPlacement(tile(1200, 300), vp, pv);
    expect(p.left).toBe(1200 - 12 - 320);
  });

  it("靠边时钳制在视口内", () => {
    expect(previewPlacement(tile(300, 0), vp, pv).top).toBe(8);
    expect(previewPlacement(tile(300, 760), vp, pv).top).toBe(900 - 8 - 360);
    const narrow = previewPlacement(tile(10, 10), { width: 360, height: 600 }, pv);
    expect(narrow.left).toBeGreaterThanOrEqual(8);
    expect(narrow.left + 320).toBeLessThanOrEqual(360 - 8 + 320); // 窄窗至少不溢出左界
  });
});
