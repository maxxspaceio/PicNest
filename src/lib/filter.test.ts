import { describe, expect, it } from "vitest";
import { buildAssetFilter, viewDescriptor, type FilterState } from "./filter";

const base: FilterState = {
  view: { type: "all" },
  offset: 0,
  limit: 200,
  sort: "taken_at_desc",
  query: "",
  rating: "",
  dateFrom: "",
  dateTo: "",
  minSizeMB: "",
  maxSizeMB: "",
  minDuration: "",
  maxDuration: "",
  color: "",
};

describe("buildAssetFilter", () => {
  it("空筛选只带 offset/limit/sort，不传 null 字段", () => {
    expect(buildAssetFilter(base)).toEqual({ offset: 0, limit: 200, sort: "taken_at_desc" });
  });

  it("通用筛选组装（含 MB 换算与颜色标记）", () => {
    const f = buildAssetFilter({
      ...base,
      offset: 400,
      query: "猫",
      rating: "3",
      dateFrom: "2026-01-01",
      dateTo: "2026-12-31",
      minSizeMB: "1.5",
      maxSizeMB: "10",
      minDuration: "5",
      maxDuration: "60",
      color: "red",
    });
    expect(f).toMatchObject({
      offset: 400,
      query: "猫",
      rating: 3,
      date_from: "2026-01-01",
      date_to: "2026-12-31",
      min_size: Math.round(1.5 * 1024 * 1024),
      max_size: 10 * 1024 * 1024,
      min_duration: 5,
      max_duration: 60,
      color: "red",
    });
  });

  it("semantic_all 仅在有搜索词且开启显示全部时传给后端", () => {
    expect(buildAssetFilter({ ...base, query: "海边" }).semantic_all).toBeUndefined();
    expect(buildAssetFilter({ ...base, query: "海边", semanticAll: true }).semantic_all).toBe(true);
    expect(buildAssetFilter({ ...base, semanticAll: true }).semantic_all).toBeUndefined();
  });

  it("非法颜色/非数字输入被省略而不是传给后端", () => {
    const f = buildAssetFilter({ ...base, color: "pink", rating: "abc", minSizeMB: "x" });
    expect(f.color).toBeUndefined();
    expect(f.rating).toBeUndefined();
    expect(f.min_size).toBeUndefined();
  });

  it("各视图映射到对应筛选字段", () => {
    expect(buildAssetFilter({ ...base, view: { type: "images" } }).kind).toBe("image");
    expect(buildAssetFilter({ ...base, view: { type: "videos" } }).kind).toBe("video");
    expect(buildAssetFilter({ ...base, view: { type: "favorites" } }).favorite).toBe(true);
    expect(buildAssetFilter({ ...base, view: { type: "tag", tagId: 7 } }).tag_id).toBe(7);
    expect(buildAssetFilter({ ...base, view: { type: "ai_tag", aiTagName: "风景" } }).ai_tag).toBe("风景");
    expect(buildAssetFilter({ ...base, view: { type: "album", albumId: 3 } }).album_id).toBe(3);
    expect(buildAssetFilter({ ...base, view: { type: "person", personId: 9 } }).person_id).toBe(9);
    expect(buildAssetFilter({ ...base, view: { type: "smart", folderId: 2 } }).smart_folder_id).toBe(2);
    expect(buildAssetFilter({ ...base, view: { type: "collection", collectionKey: "hidden" } }).collection).toBe("hidden");
  });

  it("颜色筛选与视图筛选可叠加", () => {
    const f = buildAssetFilter({ ...base, view: { type: "album", albumId: 3 }, color: "blue" });
    expect(f.album_id).toBe(3);
    expect(f.color).toBe("blue");
  });
});

describe("viewDescriptor", () => {
  it("只保留筛选相关字段，改名不改变描述", () => {
    expect(viewDescriptor({ type: "album", albumId: 3, name: "旧名" })).toEqual(
      viewDescriptor({ type: "album", albumId: 3, name: "新名" }),
    );
    expect(viewDescriptor({ type: "tag", tagId: 1, name: "x" })).toEqual({ type: "tag", tagId: 1 });
    expect(viewDescriptor({ type: "collection", key: "hidden", name: "已隐藏" })).toEqual({
      type: "collection",
      collectionKey: "hidden",
    });
    expect(viewDescriptor({ type: "all" })).toEqual({ type: "all" });
  });
});
