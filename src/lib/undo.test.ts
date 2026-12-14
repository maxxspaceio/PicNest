import { describe, expect, it, vi } from "vitest";
import {
  UndoStack,
  deriveRatings,
  fieldMap,
  groupRestorePlan,
  newlyAdded,
  restorePlan,
  snapshotAssetFields,
  snapshotPriorAlbumMembers,
  snapshotPriorTagMembership,
  tagPairsToRemove,
  type AssetState,
  type SnapshotDeps,
} from "./undo";

describe("UndoStack", () => {
  it("后进先出，空栈返回 undefined", () => {
    const stack = new UndoStack<{ label: string }>(20);
    expect(stack.pop()).toBeUndefined();
    stack.push({ label: "a" });
    stack.push({ label: "b" });
    expect(stack.peek()?.label).toBe("b");
    expect(stack.pop()?.label).toBe("b");
    expect(stack.pop()?.label).toBe("a");
    expect(stack.size).toBe(0);
  });
  it("超过容量丢弃最旧", () => {
    const stack = new UndoStack<{ label: string }>(3);
    for (const label of ["1", "2", "3", "4"]) stack.push({ label });
    expect(stack.size).toBe(3);
    expect(stack.pop()?.label).toBe("4");
    expect(stack.pop()?.label).toBe("3");
    expect(stack.pop()?.label).toBe("2");
  });
});

describe("撤销只回滚本次新增/改变", () => {
  it("newlyAdded 排除操作前已有成员（相簿/收藏）", () => {
    expect(newlyAdded([1, 2, 3], new Set([2]))).toEqual([1, 3]);
    expect(newlyAdded([1], new Set([1]))).toEqual([]);
  });

  it("tagPairsToRemove 只含本次新增的标签关联", () => {
    const prior = new Map([
      [10, new Set([1])], // 素材1 原本就有标签10
      [11, new Set<number>()],
    ]);
    expect(tagPairsToRemove([1, 2], [10, 11], prior)).toEqual([
      { assetId: 2, tagId: 10 },
      { assetId: 1, tagId: 11 },
      { assetId: 2, tagId: 11 },
    ]);
  });

  it("restorePlan 恢复各自操作前值而非取反（评分）", () => {
    const prior = new Map([
      [1, 5],
      [2, 3], // 本次写入也是 3，未改变，不用恢复
      [3, 0],
    ]);
    expect(restorePlan([1, 2, 3], prior, 3)).toEqual([
      { id: 1, value: 5 },
      { id: 3, value: 0 },
    ]);
  });

  it("restorePlan 收藏：原本已收藏的不被取消", () => {
    const prior = new Map([
      [1, true],
      [2, false],
    ]);
    expect(restorePlan([1, 2], prior, true)).toEqual([{ id: 2, value: false }]);
  });

  it("groupRestorePlan 按目标值分组（隐藏批量恢复）", () => {
    const plan = [
      { id: 1, value: false },
      { id: 2, value: true },
      { id: 3, value: false },
    ];
    expect(groupRestorePlan(plan)).toEqual(
      new Map([
        [false, [1, 3]],
        [true, [2]],
      ]),
    );
  });

  it("deriveRatings 由 ≥k 集合反推确切评分", () => {
    const sets = new Map([
      [1, new Set([1, 2, 3])],
      [3, new Set([1, 2])],
      [5, new Set([1])],
    ]);
    expect(deriveRatings([1, 2, 3, 4], sets)).toEqual(
      new Map([
        [1, 5],
        [2, 3],
        [3, 1],
        [4, 0],
      ]),
    );
  });
});

function fakeDeps(overrides: Partial<SnapshotDeps> = {}): SnapshotDeps {
  return {
    listAssetIds: vi.fn(async () => []),
    listAssetTags: vi.fn(async () => []),
    getAsset: vi.fn(async () => ({ favorite: false, rating: 0, hidden: false, color: null })),
    ...overrides,
  };
}

describe("操作前快照", () => {
  it("少量目标逐项查标签（准确含已隐藏素材）", async () => {
    const deps = fakeDeps({
      listAssetTags: vi.fn(async (id: number) => (id === 1 ? [{ id: 10 }] : [])),
    });
    const prior = await snapshotPriorTagMembership(deps, [1, 2], [10, 11]);
    expect(prior.get(10)).toEqual(new Set([1]));
    expect(prior.get(11)).toEqual(new Set());
    expect(deps.listAssetIds).not.toHaveBeenCalled();
  });

  it("大量目标按标签整表求交", async () => {
    const ids = Array.from({ length: 301 }, (_, i) => i + 1);
    const deps = fakeDeps({
      listAssetIds: vi.fn(async (f) => (f.tag_id === 10 ? [1, 9999] : [2])),
    });
    const prior = await snapshotPriorTagMembership(deps, ids, [10, 11]);
    expect(prior.get(10)).toEqual(new Set([1]));
    expect(prior.get(11)).toEqual(new Set([2]));
    expect(deps.listAssetTags).not.toHaveBeenCalled();
  });

  it("相簿成员快照求交", async () => {
    const deps = fakeDeps({ listAssetIds: vi.fn(async () => [2, 3, 99]) });
    expect(await snapshotPriorAlbumMembers(deps, [1, 2, 3], 7)).toEqual(new Set([2, 3]));
  });

  it("字段快照：已加载用内存值，未加载逐项取", async () => {
    const loaded = new Map<number, AssetState>([
      [1, { favorite: true, rating: 4, hidden: false, color: "red" }],
    ]);
    const deps = fakeDeps({
      getAsset: vi.fn(async () => ({ favorite: false, rating: 2, hidden: true, color: null })),
    });
    const snap = await snapshotAssetFields(deps, [1, 2], loaded, ["favorite", "rating"]);
    expect(fieldMap(snap, "favorite")).toEqual(new Map([[1, true], [2, false]]));
    expect(fieldMap(snap, "rating")).toEqual(new Map([[1, 4], [2, 2]]));
    expect(deps.getAsset).toHaveBeenCalledTimes(1);
  });

  it("字段快照：大量未加载走整表集合反推", async () => {
    const ids = Array.from({ length: 301 }, (_, i) => i + 1);
    const deps = fakeDeps({
      listAssetIds: vi.fn(async (f) => {
        // 后端语义：普通查询只含可见项，collection:"hidden" 只含已隐藏项（3 号）
        if (f.collection === "hidden") {
          return f.favorite || f.rating || f.color ? [] : [3];
        }
        if (f.favorite) return [1, 2];
        if (f.rating === 5) return [1];
        if (f.rating === 1) return [1, 2];
        if (f.rating) return [1];
        if (f.color === "blue") return [2];
        return [];
      }),
    });
    const snap = await snapshotAssetFields(deps, ids, new Map(), ["favorite", "hidden", "rating", "color"]);
    expect(snap.get(1)).toEqual({ favorite: true, hidden: false, rating: 5, color: null });
    expect(snap.get(2)).toEqual({ favorite: true, hidden: false, rating: 1, color: "blue" });
    expect(snap.get(3)).toEqual({ favorite: false, hidden: true, rating: 0, color: null });
    expect(deps.getAsset).not.toHaveBeenCalled();
  });

  it("已隐藏视图大量快照：隐藏项的操作前收藏/评分不被误判", async () => {
    const ids = Array.from({ length: 301 }, (_, i) => i + 1);
    const deps = fakeDeps({
      listAssetIds: vi.fn(async (f) => {
        if (f.collection === "hidden") {
          if (f.favorite) return [1];
          if (f.rating === 5) return [1];
          if (f.rating) return [1];
          return ids;
        }
        return [];
      }),
    });
    const snap = await snapshotAssetFields(deps, ids, new Map(), ["favorite", "rating"]);
    expect(snap.get(1)).toEqual({ favorite: true, rating: 5 });
    expect(snap.get(2)).toEqual({ favorite: false, rating: 0 });
  });

  it("快照查询失败抛错，调用方据此中止操作", async () => {
    const deps = fakeDeps({
      getAsset: vi.fn(async () => {
        throw new Error("ipc down");
      }),
    });
    await expect(snapshotAssetFields(deps, [1], new Map(), ["favorite"])).rejects.toThrow("ipc down");
  });
});
