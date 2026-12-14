import type { AssetFilter } from "./api";
import { COLOR_MARKS } from "./color";

/**
 * 撤销栈 + 「恢复到操作前状态」的纯逻辑。
 * 原则：撤销只回滚本次操作真正改变的关联/字段，
 * 操作前就存在的收藏/标签/相簿成员/隐藏/评分不被误删或取反。
 */

export interface UndoEntry {
  label: string;
  undo: () => Promise<void>;
}

export class UndoStack<T extends { label: string }> {
  private entries: T[] = [];
  constructor(private cap = 20) {}
  push(entry: T): void {
    this.entries.push(entry);
    if (this.entries.length > this.cap) this.entries.shift();
  }
  pop(): T | undefined {
    return this.entries.pop();
  }
  peek(): T | undefined {
    return this.entries[this.entries.length - 1];
  }
  get size(): number {
    return this.entries.length;
  }
  clear(): void {
    this.entries = [];
  }
}

/** 本次新加入集合的 id（操作前不在 prior 里的）。 */
export function newlyAdded(ids: number[], prior: Set<number>): number[] {
  return ids.filter((id) => !prior.has(id));
}

/** 撤销打标签时应移除的 (素材, 标签) 对：只含本次新增的关联。 */
export function tagPairsToRemove(
  ids: number[],
  tagIds: number[],
  priorByTag: Map<number, Set<number>>,
): { assetId: number; tagId: number }[] {
  const pairs: { assetId: number; tagId: number }[] = [];
  for (const tagId of tagIds) {
    const prior = priorByTag.get(tagId) ?? new Set<number>();
    for (const assetId of ids) {
      if (!prior.has(assetId)) pairs.push({ assetId, tagId });
    }
  }
  return pairs;
}

/**
 * 字段型撤销计划：只恢复操作前值与本次写入值不同的项，
 * 值恢复为各自的操作前值（不是简单取反）。
 */
export function restorePlan<T>(
  ids: number[],
  prior: Map<number, T>,
  appliedValue: T,
): { id: number; value: T }[] {
  const plan: { id: number; value: T }[] = [];
  for (const id of ids) {
    if (!prior.has(id)) continue;
    const value = prior.get(id) as T;
    if (value !== appliedValue) plan.push({ id, value });
  }
  return plan;
}

/** 把恢复计划按目标值分组，便于批量接口一次调用一组。 */
export function groupRestorePlan<T>(plan: { id: number; value: T }[]): Map<T, number[]> {
  const groups = new Map<T, number[]>();
  for (const { id, value } of plan) {
    groups.set(value, [...(groups.get(value) ?? []), id]);
  }
  return groups;
}

/** 由「评分 ≥ k」的成员集合反推每个 id 的确切评分（0-5）。 */
export function deriveRatings(
  ids: number[],
  setsByMinRating: Map<number, Set<number>>,
): Map<number, number> {
  const out = new Map<number, number>();
  for (const id of ids) {
    let rating = 0;
    for (let k = 5; k >= 1; k--) {
      if (setsByMinRating.get(k)?.has(id)) {
        rating = k;
        break;
      }
    }
    out.set(id, rating);
  }
  return out;
}

// ---------- 操作前状态快照（依赖注入，便于单测） ----------

export interface AssetState {
  favorite: boolean;
  rating: number;
  hidden: boolean;
  color: string | null;
}

export type AssetStateField = keyof AssetState;

export interface SnapshotDeps {
  listAssetIds: (filter: AssetFilter) => Promise<number[]>;
  listAssetTags: (id: number) => Promise<{ id: number }[]>;
  getAsset: (id: number) => Promise<AssetState>;
}

/** 超过此数量改走整表 id 集合查询，避免逐项 invoke 爆量（全选 3 万项时）。 */
export const SNAPSHOT_PER_ASSET_LIMIT = 300;

/** 整表 id 查询须含已隐藏项，否则已隐藏视图大批量撤销会误判操作前状态。 */
async function listIdsIncludingHidden(deps: SnapshotDeps, filter: AssetFilter): Promise<number[]> {
  const [visible, hidden] = await Promise.all([
    deps.listAssetIds(filter),
    deps.listAssetIds({ ...filter, collection: "hidden" }),
  ]);
  return [...new Set([...visible, ...hidden])];
}

async function mapChunked<T, R>(items: T[], size: number, fn: (item: T) => Promise<R>): Promise<R[]> {
  const out: R[] = [];
  for (let i = 0; i < items.length; i += size) {
    out.push(...(await Promise.all(items.slice(i, i + size).map(fn))));
  }
  return out;
}

/**
 * 快照每个标签在操作前已挂到哪些目标素材上。
 * 少量目标逐项查 listAssetTags（对已隐藏素材也准确）；
 * 大量目标按标签整表查 id 集合再求交。
 */
export async function snapshotPriorTagMembership(
  deps: SnapshotDeps,
  ids: number[],
  tagIds: number[],
): Promise<Map<number, Set<number>>> {
  const priorByTag = new Map<number, Set<number>>(tagIds.map((t) => [t, new Set<number>()]));
  if (ids.length <= SNAPSHOT_PER_ASSET_LIMIT) {
    const attached = await mapChunked(ids, 32, (id) => deps.listAssetTags(id));
    ids.forEach((id, i) => {
      for (const t of attached[i]) priorByTag.get(t.id)?.add(id);
    });
  } else {
    const idSet = new Set(ids);
    await Promise.all(
      tagIds.map(async (tagId) => {
        const members = await listIdsIncludingHidden(deps, { tag_id: tagId });
        const set = priorByTag.get(tagId) as Set<number>;
        for (const id of members) if (idSet.has(id)) set.add(id);
      }),
    );
  }
  return priorByTag;
}

/**
 * 快照相簿在操作前已包含哪些目标素材。
 * 后端没有逐素材查相簿的接口，只能整表查相簿成员 id 求交；
 * 成员查询含已隐藏素材（collection:"hidden" 合并），
 * 已隐藏视图里加入相簿后撤销不会误删原本的成员关系。
 */
export async function snapshotPriorAlbumMembers(
  deps: SnapshotDeps,
  ids: number[],
  albumId: number,
): Promise<Set<number>> {
  const idSet = new Set(ids);
  const members = await listIdsIncludingHidden(deps, { album_id: albumId });
  return new Set(members.filter((id) => idSet.has(id)));
}

/**
 * 快照目标素材指定字段的操作前值。
 * 已加载项直接用内存值；未加载项少量时逐项 getAsset，
 * 大量时用整表 id 集合（收藏/已隐藏/颜色/评分≥k）反推。
 * 任一查询失败直接抛错，调用方应中止操作而不是带着不完整快照执行，
 * 否则撤销可能破坏既有状态。
 */
export async function snapshotAssetFields(
  deps: SnapshotDeps,
  ids: number[],
  loaded: Map<number, AssetState>,
  fields: AssetStateField[],
): Promise<Map<number, Partial<AssetState>>> {
  const out = new Map<number, Partial<AssetState>>();
  const missing: number[] = [];
  for (const id of ids) {
    const state = loaded.get(id);
    if (state) {
      const picked: Partial<AssetState> = {};
      for (const f of fields) picked[f] = state[f] as never;
      out.set(id, picked);
    } else {
      missing.push(id);
    }
  }
  if (missing.length === 0) return out;

  if (missing.length <= SNAPSHOT_PER_ASSET_LIMIT) {
    const fetched = await mapChunked(missing, 32, (id) => deps.getAsset(id));
    missing.forEach((id, i) => {
      const picked: Partial<AssetState> = {};
      for (const f of fields) picked[f] = fetched[i][f] as never;
      out.set(id, picked);
    });
    return out;
  }

  const missingSet = new Set(missing);
  const ensure = (id: number) => {
    let entry = out.get(id);
    if (!entry) {
      entry = {};
      out.set(id, entry);
    }
    return entry;
  };
  for (const id of missing) ensure(id);

  if (fields.includes("favorite")) {
    const favs = new Set(await listIdsIncludingHidden(deps, { favorite: true }));
    for (const id of missing) ensure(id).favorite = favs.has(id);
  }
  if (fields.includes("hidden")) {
    const hidden = new Set(await deps.listAssetIds({ collection: "hidden" }));
    for (const id of missing) ensure(id).hidden = hidden.has(id);
  }
  if (fields.includes("rating")) {
    const sets = new Map<number, Set<number>>();
    for (let k = 1; k <= 5; k++) {
      const members = await listIdsIncludingHidden(deps, { rating: k });
      sets.set(k, new Set(members.filter((id) => missingSet.has(id))));
    }
    for (const [id, rating] of deriveRatings(missing, sets)) ensure(id).rating = rating;
  }
  if (fields.includes("color")) {
    for (const id of missing) ensure(id).color = null;
    for (const mark of COLOR_MARKS) {
      const members = await listIdsIncludingHidden(deps, { color: mark.value });
      for (const id of members) {
        if (missingSet.has(id)) ensure(id).color = mark.value;
      }
    }
  }
  return out;
}

/** 从字段快照里抽出单字段的 id→值 映射，供 restorePlan 使用。 */
export function fieldMap<K extends AssetStateField>(
  snapshot: Map<number, Partial<AssetState>>,
  field: K,
): Map<number, AssetState[K]> {
  const out = new Map<number, AssetState[K]>();
  for (const [id, state] of snapshot) {
    if (field in state) out.set(id, state[field] as AssetState[K]);
  }
  return out;
}
