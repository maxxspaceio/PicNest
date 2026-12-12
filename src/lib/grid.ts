/** 网格/查看器分页与竞态的纯逻辑。 */

/**
 * 请求序号器：每次发起网格加载先 next() 领号，响应回来时只有
 * 仍是最新号的才允许写入状态，旧请求（快速切视图/搜索/拖时间轨）
 * 不会覆盖新结果。序号在操作发起时领取，而不是请求真正发出时，
 * 这样「先刷新、途中切视图」时刷新也不会反超新视图。
 */
export class RequestSequencer {
  private seq = 0;
  next(): number {
    this.seq += 1;
    return this.seq;
  }
  isCurrent(seq: number): boolean {
    return seq === this.seq;
  }
  get current(): number {
    return this.seq;
  }
  invalidate(): void {
    this.seq += 1;
  }
}

/** 操作后刷新应重载的窗口：保持当前窗口起点与已加载数量，不回第一页。 */
export function refreshWindow(
  windowStart: number,
  loadedCount: number,
  pageLimit: number,
): { offset: number; limit: number } {
  return {
    offset: Math.max(0, windowStart),
    limit: Math.max(pageLimit, loadedCount),
  };
}

/** 窗口起点已越过新总数（如末尾一批被删）时，钳制到最后一窗。 */
export function clampWindowOffset(offset: number, total: number, limit: number): number {
  if (total <= 0) return 0;
  if (offset < total) return Math.max(0, offset);
  return Math.max(0, total - limit);
}

export interface TimeBucketLike {
  month: string;
  count: number;
}

export function bucketOffsets(buckets: TimeBucketLike[]): number[] {
  const arr: number[] = [];
  let acc = 0;
  for (const b of buckets) {
    arr.push(acc);
    acc += b.count;
  }
  return arr;
}

/** 时间滚动条位置比例 → 目标月份桶及其全局 offset。 */
export function pickTimeBucket(
  buckets: TimeBucketLike[],
  ratio: number,
): { index: number; offset: number; month: string } | null {
  if (buckets.length === 0) return null;
  const offsets = bucketOffsets(buckets);
  const total = buckets.reduce((s, b) => s + b.count, 0) || 1;
  const target = Math.min(1, Math.max(0, ratio)) * total;
  let idx = buckets.findIndex((b, i) => target < offsets[i] + b.count);
  if (idx < 0) idx = buckets.length - 1;
  return { index: idx, offset: offsets[idx], month: buckets[idx].month };
}

export function monthOf(a: { taken_at: string | null; created_at: string }): string {
  return (a.taken_at ?? a.created_at ?? "").slice(0, 7);
}

export function monthLabel(month: string): string {
  const [y, m] = month.split("-");
  if (!y || !m) return "未知日期";
  return `${y}年${Number(m)}月`;
}

/**
 * 前置加载后旧首项在新列表中的位置，即真正新增到前面的数量。
 * 刷新替换/追加时旧首项仍在第 0 位，返回 0，不应调整滚动。
 */
export function prependCount(prevFirstId: number | null, nextIds: number[]): number {
  if (prevFirstId === null) return 0;
  const idx = nextIds.indexOf(prevFirstId);
  return idx > 0 ? idx : 0;
}

/** 查看器计数用全局序号（窗口起点 + 窗口内下标），0 基。 */
export function viewerGlobalIndex(windowStart: number, index: number): number {
  return windowStart + index;
}

export function viewerHasNext(windowStart: number, index: number, total: number): boolean {
  return viewerGlobalIndex(windowStart, index) < total - 1;
}

export function viewerHasPrev(windowStart: number, index: number): boolean {
  return viewerGlobalIndex(windowStart, index) > 0;
}
