import { describe, expect, it } from "vitest";
import { DEFAULT_EDIT, cropForAspect, cssFilter, editCacheKey, isIdentityEdit, parseEdit } from "./edit";

describe("非破坏编辑前端逻辑", () => {
  it("parseEdit 合并默认值，坏 JSON 回退恒等", () => {
    expect(parseEdit(null)).toEqual(DEFAULT_EDIT);
    expect(parseEdit("not json")).toEqual(DEFAULT_EDIT);
    const p = parseEdit('{"rotate":90,"exposure":0.5}');
    expect(p.rotate).toBe(90);
    expect(p.filter).toBe("none");
    expect(isIdentityEdit(p)).toBe(false);
    expect(isIdentityEdit(DEFAULT_EDIT)).toBe(true);
  });

  it("cssFilter 与后端公式对齐（曝光 2^EV、黑白 saturate 0）", () => {
    expect(cssFilter({ ...DEFAULT_EDIT, exposure: 1 })).toContain("brightness(2.000)");
    expect(cssFilter({ ...DEFAULT_EDIT, filter: "mono" })).toContain("saturate(0.000)");
    expect(cssFilter({ ...DEFAULT_EDIT, temperature: 1 })).toContain("sepia(");
  });

  it("cropForAspect 居中归一化", () => {
    // 4000x3000 裁 1:1 -> 宽占 0.75，左右各留 0.125
    expect(cropForAspect(4000, 3000, 1)).toEqual({ x: 0.125, y: 0, w: 0.75, h: 1 });
    const c = cropForAspect(3000, 4000, 16 / 9);
    expect(c?.w).toBe(1);
    expect(c?.h).toBeCloseTo(0.421875);
    expect(cropForAspect(4000, 3000, 4 / 3)).toBeNull();
    expect(cropForAspect(4000, 3000, null)).toBeNull();
  });

  it("editCacheKey 随参数变化", () => {
    expect(editCacheKey(null)).toBe("");
    expect(editCacheKey('{"rotate":90}')).not.toBe(editCacheKey('{"rotate":180}'));
    expect(editCacheKey('{"rotate":90}')).toBe(editCacheKey('{"rotate":90}'));
  });
});
