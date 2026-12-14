import type { AssetFilter } from "./api";
import { isColorMarkValue } from "./color";
import { applyChips, type Chip } from "./chips";

/** 与筛选相关的视图描述（不含 name 等展示字段，改名不应触发网格重载）。 */
export interface ViewDescriptor {
  type: string;
  tagId?: number;
  aiTagName?: string;
  albumId?: number;
  personId?: number;
  folderId?: number;
  collectionKey?: string;
  assetIds?: number[];
}

export function viewDescriptor(view: {
  type: string;
  tagId?: number;
  name?: string;
  albumId?: number;
  personId?: number;
  folderId?: number;
  key?: string;
  ids?: number[];
}): ViewDescriptor {
  switch (view.type) {
    case "tag":
      return { type: view.type, tagId: view.tagId };
    case "ai_tag":
      return { type: view.type, aiTagName: view.name };
    case "album":
      return { type: view.type, albumId: view.albumId };
    case "person":
      return { type: view.type, personId: view.personId };
    case "smart":
      return { type: view.type, folderId: view.folderId };
    case "collection":
      return { type: view.type, collectionKey: view.key };
    case "asset_ids":
      return { type: view.type, assetIds: view.ids };
    default:
      return { type: view.type };
  }
}

export interface FilterState {
  view: ViewDescriptor;
  offset: number;
  limit: number;
  sort: string;
  query: string;
  rating: string;
  dateFrom: string;
  dateTo: string;
  minSizeMB: string;
  maxSizeMB: string;
  minDuration: string;
  maxDuration: string;
  /** 颜色标记筛选："" 表示不限；合法值见 color.ts COLOR_MARKS。 */
  color: string;
  /** 组合筛选 chips（10a），叠加在视图与上述筛选之上，AND 语义。 */
  chips?: Chip[];
  /** 语义搜索显示全部候选；默认 false 只显示相关度截断后的匹配。 */
  semanticAll?: boolean;
}

function numOrUndef(raw: string): number | undefined {
  if (!raw) return undefined;
  const n = Number(raw);
  return Number.isNaN(n) ? undefined : n;
}

/**
 * 组装后端 AssetFilter。空筛选一律省略字段（不传 null），
 * 这样后端尚未实现的新字段（如 color）在未启用时不会出现在请求里。
 */
export function buildAssetFilter(s: FilterState): AssetFilter {
  const f: AssetFilter = { offset: s.offset, limit: s.limit, sort: s.sort };
  if (s.query) f.query = s.query;
  if (s.query && s.semanticAll) f.semantic_all = true;
  const rating = numOrUndef(s.rating);
  if (rating !== undefined) f.rating = rating;
  if (s.dateFrom) f.date_from = s.dateFrom;
  if (s.dateTo) f.date_to = s.dateTo;
  const minSize = numOrUndef(s.minSizeMB);
  if (minSize !== undefined) f.min_size = Math.round(minSize * 1024 * 1024);
  const maxSize = numOrUndef(s.maxSizeMB);
  if (maxSize !== undefined) f.max_size = Math.round(maxSize * 1024 * 1024);
  const minDuration = numOrUndef(s.minDuration);
  if (minDuration !== undefined) f.min_duration = minDuration;
  const maxDuration = numOrUndef(s.maxDuration);
  if (maxDuration !== undefined) f.max_duration = maxDuration;
  if (s.color && isColorMarkValue(s.color)) f.color = s.color;
  switch (s.view.type) {
    case "images":
      f.kind = "image";
      break;
    case "videos":
      f.kind = "video";
      break;
    case "favorites":
      f.favorite = true;
      break;
    case "tag":
      f.tag_id = s.view.tagId;
      break;
    case "ai_tag":
      f.ai_tag = s.view.aiTagName;
      break;
    case "album":
      f.album_id = s.view.albumId;
      break;
    case "person":
      f.person_id = s.view.personId;
      break;
    case "smart":
      f.smart_folder_id = s.view.folderId;
      break;
    case "collection":
      f.collection = s.view.collectionKey;
      break;
    case "asset_ids":
      f.ids = s.view.assetIds ?? [];
      break;
    default:
      break;
  }
  return s.chips && s.chips.length ? applyChips(f, s.chips) : f;
}
