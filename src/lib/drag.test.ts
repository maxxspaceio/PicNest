import { describe, expect, it } from "vitest";
import {
  dragIdsFor,
  dragThresholdExceeded,
  dropTargetKey,
  parseDropTarget,
} from "./drag";

describe("dragIdsFor", () => {
  it("拖多选集内的一项带整集，集外只带自己", () => {
    const sel = new Set([1, 2, 3]);
    expect(dragIdsFor(2, sel).sort()).toEqual([1, 2, 3]);
    expect(dragIdsFor(9, sel)).toEqual([9]);
    expect(dragIdsFor(1, new Set([1]))).toEqual([1]);
    expect(dragIdsFor(1, new Set())).toEqual([1]);
  });
});

describe("dragThresholdExceeded", () => {
  it("小于阈值是点击，达到阈值进入拖拽", () => {
    expect(dragThresholdExceeded(100, 100, 103, 104)).toBe(false);
    expect(dragThresholdExceeded(100, 100, 106, 100)).toBe(true);
    expect(dragThresholdExceeded(100, 100, 100, 92)).toBe(true);
  });
});

describe("parseDropTarget", () => {
  it("解析相簿/标签目标，非法值返回 null", () => {
    expect(parseDropTarget("album:3")).toEqual({ type: "album", albumId: 3 });
    expect(parseDropTarget("tag:7")).toEqual({ type: "tag", tagId: 7 });
    expect(parseDropTarget("album:0")).toBeNull();
    expect(parseDropTarget("person:1")).toBeNull();
    expect(parseDropTarget("")).toBeNull();
    expect(parseDropTarget(null)).toBeNull();
    expect(dropTargetKey({ type: "album", albumId: 3 })).toBe("album:3");
  });
});
