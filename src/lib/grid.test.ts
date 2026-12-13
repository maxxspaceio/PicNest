import { describe, expect, it } from "vitest";
import {
  PrefetchClaimCache,
  RequestSequencer,
  loadMoreThresholdPx,
  nextScrollDirection,
  thumbPrefetchRange,
  viewerPreloadIndices,
  bucketOffsets,
  clampWindowOffset,
  monthLabel,
  monthOf,
  pickTimeBucket,
  prependCount,
  refreshWindow,
  viewerGlobalIndex,
  viewerHasNext,
  viewerHasPrev,
} from "./grid";
import { COLOR_MARKS, colorMark, isColorMarkValue } from "./color";

describe("RequestSequencer（loadPage 竞态）", () => {
  it("只有最新序号可写入，旧响应被丢弃", () => {
    const seq = new RequestSequencer();
    const first = seq.next();
    const second = seq.next();
    expect(seq.isCurrent(first)).toBe(false);
    expect(seq.isCurrent(second)).toBe(true);
    expect(seq.current).toBe(second);
  });
  it("invalidate 后在途响应全部失效", () => {
    const seq = new RequestSequencer();
    const pending = seq.next();
    seq.invalidate();
    expect(seq.isCurrent(pending)).toBe(false);
  });
});

describe("refreshWindow / clampWindowOffset（刷新保持窗口）", () => {
  it("保持窗口起点与已加载数量", () => {
    expect(refreshWindow(600, 450, 200)).toEqual({ offset: 600, limit: 450 });
    expect(refreshWindow(0, 50, 200)).toEqual({ offset: 0, limit: 200 });
    expect(refreshWindow(-5, 0, 200)).toEqual({ offset: 0, limit: 200 });
  });
  it("窗口越过新总数时钳制到最后一窗", () => {
    expect(clampWindowOffset(600, 1000, 200)).toBe(600);
    expect(clampWindowOffset(1000, 1000, 200)).toBe(800);
    expect(clampWindowOffset(600, 0, 200)).toBe(0);
    expect(clampWindowOffset(600, 150, 200)).toBe(0);
  });
});

describe("时间滚动条桶定位", () => {
  const buckets = [
    { month: "2026-12", count: 100 },
    { month: "2026-11", count: 300 },
    { month: "2026-10", count: 100 },
  ];
  it("bucketOffsets 累加", () => {
    expect(bucketOffsets(buckets)).toEqual([0, 100, 400]);
    expect(bucketOffsets([])).toEqual([]);
  });
  it("比例映射到月份与全局 offset，边界钳制", () => {
    expect(pickTimeBucket(buckets, 0)).toEqual({ index: 0, offset: 0, month: "2026-12" });
    expect(pickTimeBucket(buckets, 0.5)).toEqual({ index: 1, offset: 100, month: "2026-11" });
    expect(pickTimeBucket(buckets, 1)).toEqual({ index: 2, offset: 400, month: "2026-10" });
    expect(pickTimeBucket(buckets, -1)?.index).toBe(0);
    expect(pickTimeBucket(buckets, 2)?.index).toBe(2);
    expect(pickTimeBucket([], 0.5)).toBeNull();
  });
});

describe("月份分组", () => {
  it("monthOf 优先 taken_at", () => {
    expect(monthOf({ taken_at: "2026-03-05T10:00:00", created_at: "2026-12-01T00:00:00" })).toBe("2026-03");
    expect(monthOf({ taken_at: null, created_at: "2026-12-01T00:00:00" })).toBe("2026-12");
  });
  it("monthLabel", () => {
    expect(monthLabel("2026-03")).toBe("2026年3月");
    expect(monthLabel("")).toBe("未知日期");
  });
});

describe("prependCount（前置加载滚动补偿）", () => {
  it("旧首项被推到后面时返回新增数", () => {
    expect(prependCount(10, [1, 2, 10, 11])).toBe(2);
  });
  it("刷新替换/追加时旧首项仍在首位，不补偿", () => {
    expect(prependCount(10, [10, 11, 12])).toBe(0);
    expect(prependCount(10, [11, 12])).toBe(0);
    expect(prependCount(null, [1, 2])).toBe(0);
  });
});

describe("查看器全局序号", () => {
  it("窗口起点参与计数", () => {
    expect(viewerGlobalIndex(600, 0)).toBe(600);
    expect(viewerHasNext(600, 199, 1000)).toBe(true);
    expect(viewerHasNext(600, 399, 1000)).toBe(false);
    expect(viewerHasPrev(600, 0)).toBe(true);
    expect(viewerHasPrev(0, 0)).toBe(false);
  });
});

describe("颜色标记定义", () => {
  it("五色齐全且 hex 合法", () => {
    expect(COLOR_MARKS.map((c) => c.value)).toEqual(["red", "orange", "green", "blue", "purple"]);
    for (const c of COLOR_MARKS) expect(c.hex).toMatch(/^#[0-9A-F]{6}$/);
  });
  it("colorMark 查询与非法值", () => {
    expect(colorMark("red")?.label).toBe("红");
    expect(colorMark(null)).toBeNull();
    expect(colorMark("pink")).toBeNull();
    expect(isColorMarkValue("blue")).toBe(true);
    expect(isColorMarkValue("")).toBe(false);
  });
});

describe("滚动方向 / 缩略图预取窗口", () => {
  it("方向判定，未动时保持上次方向", () => {
    expect(nextScrollDirection(0, 100, 0)).toBe(1);
    expect(nextScrollDirection(100, 50, 1)).toBe(-1);
    expect(nextScrollDirection(50, 50, -1)).toBe(-1);
  });
  it("向下预取前方多、后方少；向上镜像；边界钳制", () => {
    const base = { firstRendered: 100, lastRendered: 160, total: 1000, columns: 10 };
    expect(thumbPrefetchRange({ ...base, direction: 1 })).toEqual({ start: 80, end: 240 });
    expect(thumbPrefetchRange({ ...base, direction: -1 })).toEqual({ start: 20, end: 180 });
    expect(thumbPrefetchRange({ ...base, direction: 0 })).toEqual({ start: 80, end: 240 });
    expect(
      thumbPrefetchRange({ firstRendered: 0, lastRendered: 60, total: 70, columns: 10, direction: 1 }),
    ).toEqual({ start: 0, end: 70 });
  });
  it("loadMore 阈值：至少 1.5 视口，快速滚动提前且有上限", () => {
    expect(loadMoreThresholdPx(800, 0)).toBe(1200);
    expect(loadMoreThresholdPx(800, 5)).toBe(2000);
    expect(loadMoreThresholdPx(800, 100)).toBe(3200);
    expect(loadMoreThresholdPx(400, 0)).toBe(800);
  });
});

describe("查看器相邻预加载 / 预取去重缓存", () => {
  it("前后各 2 张，方向一侧优先，越界剔除", () => {
    expect(viewerPreloadIndices(5, 20, 1)).toEqual([6, 4, 7, 3]);
    expect(viewerPreloadIndices(5, 20, -1)).toEqual([4, 6, 3, 7]);
    expect(viewerPreloadIndices(0, 20, 1)).toEqual([1, 2]);
    expect(viewerPreloadIndices(19, 20, 1)).toEqual([18, 17]);
    expect(viewerPreloadIndices(0, 1, 1)).toEqual([]);
  });
  it("claim 去重，超上限 FIFO 淘汰后可重新 claim", () => {
    const cache = new PrefetchClaimCache(3);
    expect(cache.claim(["a", "b", "a", ""])).toEqual(["a", "b"]);
    expect(cache.claim(["b", "c"])).toEqual(["c"]);
    expect(cache.claim(["d"])).toEqual(["d"]); // 淘汰 a
    expect(cache.size).toBe(3);
    expect(cache.claim(["a"])).toEqual(["a"]);
    expect(cache.claim(["d"])).toEqual([]);
  });
});
