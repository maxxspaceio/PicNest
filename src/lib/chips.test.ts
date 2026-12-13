import { describe, expect, it } from "vitest";
import {
  addChip,
  applyChips,
  buildSuggestions,
  nextSuggestionIndex,
  removeChip,
  type Chip,
  type SuggestionSource,
} from "./chips";
import { buildAssetFilter, type FilterState } from "./filter";

const person = (id: number, label: string): Chip => ({ kind: "person", personId: id, label });
const tag = (id: number, label: string): Chip => ({ kind: "tag", tagId: id, label });

describe("addChip/removeChip", () => {
  it("实体 chip 可叠加多个，同键去重", () => {
    let chips: Chip[] = [];
    chips = addChip(chips, person(1, "甲"));
    chips = addChip(chips, person(2, "乙"));
    chips = addChip(chips, person(1, "甲"));
    expect(chips).toHaveLength(2);
    chips = removeChip(chips, person(1, "甲"));
    expect(chips).toEqual([person(2, "乙")]);
  });

  it("单值类后加替换先前（评分/颜色/类型/时间）", () => {
    let chips: Chip[] = [{ kind: "rating", min: 3, label: "3 星及以上" }];
    chips = addChip(chips, { kind: "rating", min: 5, label: "5 星及以上" });
    expect(chips).toEqual([{ kind: "rating", min: 5, label: "5 星及以上" }]);
    chips = addChip(chips, { kind: "media_kind", value: "image", label: "图片" });
    chips = addChip(chips, { kind: "media_kind", value: "video", label: "视频" });
    expect(chips.filter((c) => c.kind === "media_kind")).toEqual([
      { kind: "media_kind", value: "video", label: "视频" },
    ]);
  });
});

describe("applyChips 组装", () => {
  it("实体多值字段 + 单值字段一并写入", () => {
    const f = applyChips({ offset: 0, limit: 200, sort: "taken_at_desc", query: "海" }, [
      person(1, "甲"),
      person(2, "乙"),
      tag(3, "旅行"),
      { kind: "ai_tag", name: "风景", label: "风景" },
      { kind: "album", albumId: 9, label: "家人" },
      { kind: "favorite", label: "收藏" },
      { kind: "rating", min: 4, label: "4 星及以上" },
      { kind: "color", value: "red", label: "红色标记" },
      { kind: "date_range", from: "2026-01-01", to: "2026-12-31", label: "今年" },
    ]);
    expect(f).toMatchObject({
      query: "海",
      person_ids: [1, 2],
      tag_ids: [3],
      ai_tags: ["风景"],
      album_ids: [9],
      favorite: true,
      rating: 4,
      color: "red",
      date_from: "2026-01-01",
      date_to: "2026-12-31",
    });
  });

  it("地点 chip 与视图 ids 取交集；多个地点同样交集", () => {
    const place = (key: string, ids: number[]): Chip => ({
      kind: "place", placeKey: key, label: key, assetIds: ids,
    });
    expect(applyChips({ ids: [1, 2, 3] }, [place("上海", [2, 3, 4])]).ids).toEqual([2, 3]);
    expect(applyChips({}, [place("上海", [1, 2]), place("北京", [2, 3])]).ids).toEqual([2]);
  });

  it("类型 chip 与视图冲突时结果为空（不可能值），不覆盖视图", () => {
    const f = applyChips({ kind: "video" }, [{ kind: "media_kind", value: "image", label: "图片" }]);
    expect(f.kind).toBe("__none__");
    const g = applyChips({ kind: "video" }, [{ kind: "media_kind", value: "video", label: "视频" }]);
    expect(g.kind).toBe("video");
  });

  it("经 buildAssetFilter 与视图/搜索组合（相簿视图+人物+搜索）", () => {
    const base: FilterState = {
      view: { type: "album", albumId: 5 },
      offset: 0, limit: 200, sort: "taken_at_desc", query: "海边",
      rating: "", dateFrom: "", dateTo: "", minSizeMB: "", maxSizeMB: "",
      minDuration: "", maxDuration: "", color: "",
      chips: [person(1, "甲"), tag(2, "旅行")],
    };
    const f = buildAssetFilter(base);
    expect(f).toMatchObject({ album_id: 5, query: "海边", person_ids: [1], tag_ids: [2] });
  });

  it("无 chips 时不写多值字段", () => {
    const f = applyChips({ offset: 0 }, []);
    expect(f.tag_ids).toBeUndefined();
    expect(f.person_ids).toBeUndefined();
  });
});

const source: SuggestionSource = {
  persons: [
    { id: 1, name: "小明", face_count: 12 },
    { id: 2, name: "明明", face_count: 3 },
    { id: 3, name: "", face_count: 99 },
  ],
  places: [{ key: "31.23,121.47", name: "上海", count: 40, asset_ids: [1, 2] }],
  tags: [{ id: 7, name: "上海旅行" }],
  aiTags: [{ name: "风景", count: 100 }],
  albums: [{ id: 9, name: "上海之行", asset_count: 5 }],
};

describe("buildSuggestions", () => {
  it("空输入无建议；未命名人物不出现", () => {
    expect(buildSuggestions("", source, [])).toEqual([]);
    expect(buildSuggestions("  ", source, [])).toEqual([]);
  });

  it("前缀匹配排在包含匹配前，类别齐全", () => {
    const out = buildSuggestions("明", source, []);
    expect(out.map((s) => s.label)).toEqual(["明明", "小明"]);
    expect(out[0].category).toBe("人物");
  });

  it("地点/标签/相簿同名都出现且 chip 正确", () => {
    const out = buildSuggestions("上海", source, []);
    expect(out.map((s) => s.category)).toEqual(["地点", "标签", "相簿"]);
    expect(out[0].chip).toMatchObject({ kind: "place", assetIds: [1, 2] });
  });

  it("已选 chip 不再建议", () => {
    const out = buildSuggestions("上海", source, [
      { kind: "place", placeKey: "31.23,121.47", label: "上海", assetIds: [1, 2] },
    ]);
    expect(out.map((s) => s.category)).toEqual(["标签", "相簿"]);
  });

  it("静态建议：收藏/类型/时间预设", () => {
    expect(buildSuggestions("收", source, [])[0].chip.kind).toBe("favorite");
    expect(buildSuggestions("视频", source, [])[0].chip).toMatchObject({ kind: "media_kind", value: "video" });
    const now = new Date(2026, 11, 13);
    const year = buildSuggestions("今年", source, [], now)[0];
    expect(year.chip).toMatchObject({ kind: "date_range", from: "2026-01-01", to: "2026-12-31" });
    const month = buildSuggestions("本月", source, [], now)[0];
    expect(month.chip).toMatchObject({ kind: "date_range", from: "2026-12-01", to: "2026-12-31" });
  });

  it("无匹配返回空（界面回车走普通搜索）", () => {
    expect(buildSuggestions("不存在的东西xyz", source, [])).toEqual([]);
  });
});

describe("nextSuggestionIndex 键盘导航", () => {
  it("下键进入第一项、到底回绕；上键进入最后一项", () => {
    expect(nextSuggestionIndex(-1, 1, 3)).toBe(0);
    expect(nextSuggestionIndex(0, 1, 3)).toBe(1);
    expect(nextSuggestionIndex(2, 1, 3)).toBe(0);
    expect(nextSuggestionIndex(-1, -1, 3)).toBe(2);
    expect(nextSuggestionIndex(0, -1, 3)).toBe(2);
  });
  it("无建议时恒为 -1", () => {
    expect(nextSuggestionIndex(-1, 1, 0)).toBe(-1);
    expect(nextSuggestionIndex(0, -1, 0)).toBe(-1);
  });
});
