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

/** 滚动方向：1 向下 / -1 向上 / 0 未动（保持上次方向供预取用）。 */
export type ScrollDirection = 1 | -1 | 0;

export function nextScrollDirection(
  prevTop: number,
  nextTop: number,
  prevDir: ScrollDirection,
): ScrollDirection {
  if (nextTop > prevTop) return 1;
  if (nextTop < prevTop) return -1;
  return prevDir;
}

/**
 * 缩略图预取窗口（资产下标 [start, end)）：可见区 + overscan 已由
 * 渲染层加载，预取只补滚动方向前方若干行、后方少量行，
 * 避免与可见图抢带宽/解码。方向未知（首屏）时向下预取。
 */
export function thumbPrefetchRange(opts: {
  firstRendered: number;
  lastRendered: number; // 不含
  total: number;
  columns: number;
  direction: ScrollDirection;
  aheadRows?: number;
  behindRows?: number;
}): { start: number; end: number } {
  const { firstRendered, lastRendered, total, columns } = opts;
  const ahead = (opts.aheadRows ?? 8) * Math.max(1, columns);
  const behind = (opts.behindRows ?? 2) * Math.max(1, columns);
  const down = opts.direction >= 0;
  const start = Math.max(0, firstRendered - (down ? behind : ahead));
  const end = Math.min(total, lastRendered + (down ? ahead : behind));
  return { start, end: Math.max(start, end) };
}

/**
 * 触发 loadMore 的距底阈值（px）：至少 1.5 个视口，
 * 快速滚动时按速度再提前（约 0.4s 的滚动距离），上限 4 个视口，
 * 避免一页 200 张还没滚到底就反复触发。
 */
export function loadMoreThresholdPx(viewportHeight: number, velocityPxPerMs: number): number {
  const base = Math.max(800, viewportHeight * 1.5);
  const byVelocity = Math.abs(velocityPxPerMs) * 400;
  return Math.min(Math.max(base, byVelocity), Math.max(base, viewportHeight * 4));
}

/**
 * 查看器相邻预加载顺序：前后各 radius 张，方向一侧优先
 * （向后翻时 +1,-1,+2,-2；向前翻时镜像）。越界下标剔除。
 */
export function viewerPreloadIndices(
  index: number,
  itemCount: number,
  direction: ScrollDirection,
  radius = 2,
): number[] {
  const out: number[] = [];
  for (let d = 1; d <= radius; d++) {
    const pair = direction < 0 ? [index - d, index + d] : [index + d, index - d];
    for (const i of pair) {
      if (i >= 0 && i < itemCount) out.push(i);
    }
  }
  return out;
}

/**
 * 有界预取去重缓存：claim 返回真正需要发起加载的 URL，
 * 已 claim 过的不重复发；超上限时按 FIFO 淘汰最旧记录
 * （浏览器自身缓存仍在，淘汰只是允许将来重新 claim）。
 */
export class PrefetchClaimCache {
  private seen = new Set<string>();
  private order: string[] = [];
  constructor(private maxEntries = 800) {}
  claim(urls: Iterable<string>): string[] {
    const fresh: string[] = [];
    for (const url of urls) {
      if (!url || this.seen.has(url)) continue;
      this.seen.add(url);
      this.order.push(url);
      fresh.push(url);
    }
    while (this.order.length > this.maxEntries) {
      const evicted = this.order.splice(0, this.order.length - this.maxEntries);
      for (const url of evicted) this.seen.delete(url);
    }
    return fresh;
  }
  get size(): number {
    return this.seen.size;
  }
}
