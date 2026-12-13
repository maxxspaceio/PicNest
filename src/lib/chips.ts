import type { AssetFilter } from "./api";
import { colorMark } from "./color";

/**
 * 组合筛选 chips（10a）：搜索建议点选与筛选面板共用同一状态。
 * 语义一律 AND：同类实体 chip 可叠加多个（人物甲+人物乙=两人同框），
 * 单值类（类型/收藏/评分/颜色/时间范围）后加的替换先前的。
 * 与当前视图（相簿/标签/收藏等）同样 AND，冲突时结果为空而不是
 * 悄悄改掉视图口径（见 applyChips 的 kind/favorite 冲突处理）。
 */
export type Chip =
  | { kind: "person"; personId: number; label: string }
  | { kind: "place"; placeKey: string; label: string; assetIds: number[] }
  | { kind: "tag"; tagId: number; label: string }
  | { kind: "ai_tag"; name: string; label: string }
  | { kind: "album"; albumId: number; label: string }
  | { kind: "media_kind"; value: "image" | "video"; label: string }
  | { kind: "favorite"; label: string }
  | { kind: "rating"; min: number; label: string }
  | { kind: "color"; value: string; label: string }
  | { kind: "date_range"; from: string; to: string; label: string };

/** chip 的稳定键：同键视为同一个（去重/移除/单值替换都按它）。 */
export function chipKey(chip: Chip): string {
  switch (chip.kind) {
    case "person": return `person:${chip.personId}`;
    case "place": return `place:${chip.placeKey}`;
    case "tag": return `tag:${chip.tagId}`;
    case "ai_tag": return `ai_tag:${chip.name}`;
    case "album": return `album:${chip.albumId}`;
    case "media_kind": return "media_kind";
    case "favorite": return "favorite";
    case "rating": return "rating";
    case "color": return "color";
    case "date_range": return "date_range";
  }
}

/** 加入 chip：同键已存在则原样返回（不重复）；单值类同键替换为新值。 */
export function addChip(chips: Chip[], chip: Chip): Chip[] {
  const key = chipKey(chip);
  const existing = chips.findIndex((c) => chipKey(c) === key);
  if (existing >= 0) {
    if (JSON.stringify(chips[existing]) === JSON.stringify(chip)) return chips;
    const next = [...chips];
    next[existing] = chip;
    return next;
  }
  return [...chips, chip];
}

export function removeChip(chips: Chip[], chip: Chip): Chip[] {
  const key = chipKey(chip);
  return chips.filter((c) => chipKey(c) !== key);
}

export function findChip<K extends Chip["kind"]>(
  chips: Chip[],
  kind: K,
): Extract<Chip, { kind: K }> | undefined {
  return chips.find((c): c is Extract<Chip, { kind: K }> => c.kind === kind);
}

/** chip 前缀文案（类别），界面上与 label 拼成「人物 · 甲」。 */
export function chipCategory(chip: Chip): string {
  switch (chip.kind) {
    case "person": return "人物";
    case "place": return "地点";
    case "tag": return "标签";
    case "ai_tag": return "AI 标签";
    case "album": return "相簿";
    case "media_kind": return "类型";
    case "favorite": return "收藏";
    case "rating": return "评分";
    case "color": return "颜色";
    case "date_range": return "时间";
  }
}

function intersectIds(a: number[], b: number[]): number[] {
  const set = new Set(b);
  return a.filter((id) => set.has(id));
}

/**
 * 把 chips 叠加进已组装好的 AssetFilter（视图+搜索+面板数值筛选）。
 * - 实体类写多值字段 tag_ids/ai_tags/album_ids/person_ids（后端逐值 AND）；
 * - 地点 chip 以其素材 id 集与现有 ids（地点/回忆视图）取交集；
 * - 类型/收藏与视图冲突（如视频视图+图片 chip）写不可能值，
 *   结果为空并由无结果文案引导移除 chip，不静默覆盖视图；
 * - 评分/颜色/时间范围覆盖面板同名值（chip 是唯一来源，面板读写 chip）。
 */
export function applyChips(filter: AssetFilter, chips: Chip[]): AssetFilter {
  const f: AssetFilter = { ...filter };
  const tagIds: number[] = [];
  const aiTags: string[] = [];
  const albumIds: number[] = [];
  const personIds: number[] = [];
  for (const chip of chips) {
    switch (chip.kind) {
      case "person": personIds.push(chip.personId); break;
      case "tag": tagIds.push(chip.tagId); break;
      case "ai_tag": aiTags.push(chip.name); break;
      case "album": albumIds.push(chip.albumId); break;
      case "place":
        f.ids = f.ids ? intersectIds(f.ids, chip.assetIds) : [...chip.assetIds];
        break;
      case "media_kind":
        if (f.kind && f.kind !== chip.value) f.kind = "__none__";
        else f.kind = chip.value;
        break;
      case "favorite":
        f.favorite = true;
        break;
      case "rating":
        f.rating = chip.min;
        break;
      case "color":
        if (colorMark(chip.value)) f.color = chip.value;
        break;
      case "date_range":
        if (chip.from) f.date_from = chip.from; else delete f.date_from;
        if (chip.to) f.date_to = chip.to; else delete f.date_to;
        break;
    }
  }
  if (tagIds.length) f.tag_ids = tagIds;
  if (aiTags.length) f.ai_tags = aiTags;
  if (albumIds.length) f.album_ids = albumIds;
  if (personIds.length) f.person_ids = personIds;
  return f;
}

// ---------------------------------------------------------------------------
// 搜索建议
// ---------------------------------------------------------------------------

export interface SuggestionSource {
  persons: { id: number; name: string; face_count: number }[];
  places: { key: string; name: string; count: number; asset_ids: number[] }[];
  tags: { id: number; name: string }[];
  aiTags: { name: string; count: number }[];
  albums: { id: number; name: string; asset_count: number }[];
}

export interface Suggestion {
  chip: Chip;
  /** 主文案（实体名） */
  label: string;
  /** 类别文案（人物/地点/…） */
  category: string;
  /** 次要文案（数量等），可空 */
  detail: string;
}

const STATIC_SUGGESTIONS: { keywords: string; suggestion: Suggestion }[] = [
  { keywords: "收藏 favorite 喜欢", suggestion: { chip: { kind: "favorite", label: "收藏" }, label: "收藏", category: "收藏", detail: "" } },
  { keywords: "图片 照片 image photo", suggestion: { chip: { kind: "media_kind", value: "image", label: "图片" }, label: "图片", category: "类型", detail: "" } },
  { keywords: "视频 video", suggestion: { chip: { kind: "media_kind", value: "video", label: "视频" }, label: "视频", category: "类型", detail: "" } },
  { keywords: "评分 高分 星", suggestion: { chip: { kind: "rating", min: 4, label: "4 星及以上" }, label: "4 星及以上", category: "评分", detail: "" } },
];

/** 日期预设建议（今年/去年/本月），now 可注入便于测试。 */
export function datePresetSuggestions(now: Date): { keywords: string; suggestion: Suggestion }[] {
  const y = now.getFullYear();
  const m = now.getMonth() + 1;
  const mm = String(m).padStart(2, "0");
  const lastDay = new Date(y, m, 0).getDate();
  const mk = (label: string, from: string, to: string): Suggestion => ({
    chip: { kind: "date_range", from, to, label },
    label,
    category: "时间",
    detail: `${from} ~ ${to}`,
  });
  return [
    { keywords: `今年 ${y}`, suggestion: mk("今年", `${y}-01-01`, `${y}-12-31`) },
    { keywords: `去年 ${y - 1}`, suggestion: mk("去年", `${y - 1}-01-01`, `${y - 1}-12-31`) },
    { keywords: "本月 这个月", suggestion: mk("本月", `${y}-${mm}-01`, `${y}-${mm}-${String(lastDay).padStart(2, "0")}`) },
  ];
}

function matchScore(text: string, q: string): number {
  const t = text.toLowerCase();
  if (t === q) return 0;
  if (t.startsWith(q)) return 1;
  if (t.includes(q)) return 2;
  return -1;
}

/**
 * 按输入生成建议：人物/地点/手动标签/AI 标签/相簿 + 收藏/类型/评分/时间预设。
 * 已选 chip 不再出现；空输入不给建议（避免一聚焦就弹层）。
 * 排序：完全匹配 > 前缀 > 包含，同分保持类别顺序（人物在前）。
 */
export function buildSuggestions(
  input: string,
  source: SuggestionSource,
  activeChips: Chip[],
  now: Date = new Date(),
  limit = 8,
): Suggestion[] {
  const q = input.trim().toLowerCase();
  if (!q) return [];
  const active = new Set(activeChips.map(chipKey));
  const scored: { score: number; order: number; suggestion: Suggestion }[] = [];
  let order = 0;
  const push = (suggestion: Suggestion, matchText: string) => {
    const score = matchScore(matchText, q);
    if (score < 0) return;
    if (active.has(chipKey(suggestion.chip))) return;
    scored.push({ score, order: order++, suggestion });
  };
  for (const p of source.persons) {
    if (!p.name.trim()) continue; // 未命名人物无法按名建议
    push(
      { chip: { kind: "person", personId: p.id, label: p.name }, label: p.name, category: "人物", detail: `${p.face_count} 张` },
      p.name,
    );
  }
  for (const p of source.places) {
    push(
      { chip: { kind: "place", placeKey: p.key, label: p.name, assetIds: p.asset_ids }, label: p.name, category: "地点", detail: `${p.count} 项` },
      p.name,
    );
  }
  for (const t of source.tags) {
    push({ chip: { kind: "tag", tagId: t.id, label: t.name }, label: t.name, category: "标签", detail: "" }, t.name);
  }
  for (const t of source.aiTags) {
    push(
      { chip: { kind: "ai_tag", name: t.name, label: t.name }, label: t.name, category: "AI 标签", detail: `${t.count} 项` },
      t.name,
    );
  }
  for (const a of source.albums) {
    push(
      { chip: { kind: "album", albumId: a.id, label: a.name }, label: a.name, category: "相簿", detail: `${a.asset_count} 项` },
      a.name,
    );
  }
  for (const s of [...STATIC_SUGGESTIONS, ...datePresetSuggestions(now)]) {
    // 静态建议按关键词包含匹配（输入「收」命中「收藏」）
    if (s.keywords.toLowerCase().includes(q) || matchScore(s.suggestion.label, q) >= 0) {
      if (!active.has(chipKey(s.suggestion.chip))) {
        scored.push({ score: matchScore(s.suggestion.label, q) >= 0 ? matchScore(s.suggestion.label, q) : 2, order: order++, suggestion: s.suggestion });
      }
    }
  }
  scored.sort((a, b) => a.score - b.score || a.order - b.order);
  return scored.slice(0, limit).map((s) => s.suggestion);
}

/**
 * 建议列表键盘导航：-1 表示未高亮（回车走普通搜索）。
 * 下键从未高亮进入第一项、到底回绕；上键从未高亮进入最后一项。
 */
export function nextSuggestionIndex(current: number, delta: 1 | -1, count: number): number {
  if (count <= 0) return -1;
  if (current < 0) return delta === 1 ? 0 : count - 1;
  return (current + delta + count) % count;
}
