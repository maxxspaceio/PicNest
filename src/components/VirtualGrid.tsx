import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  convertFileSrc,
  formatDate,
  formatDuration,
  thumbUrl,
  type Asset,
  type TimeBucket,
} from "../lib/api";
import { HOVER_DELAY_MS, previewPlacement } from "../lib/hover";
import { colorMark } from "../lib/color";
import {
  PrefetchClaimCache,
  bucketOffsets as computeBucketOffsets,
  loadMoreThresholdPx,
  monthLabel,
  monthOf,
  nextScrollDirection,
  pickTimeBucket,
  prependCount,
  thumbPrefetchRange,
  type ScrollDirection,
} from "../lib/grid";
import { IconCheck, IconHeart, IconImage, IconPlay, IconVideo } from "./icons";

const GAP = 3; // Apple Photos style tight grid
const OVERSCAN_ROWS = 3;
const HEADER_H = 38;
/** 时间轨拖动时两次跳转的最小间隔：合并高频 pointermove，松手时补发最后位置。 */
const RAIL_JUMP_THROTTLE_MS = 120;

type Row =
  | { kind: "header"; month: string; label: string }
  | { kind: "assets"; start: number; count: number };

/**
 * Virtualized square-tile grid: only renders visible rows (+overscan).
 * 可选按月分组（吸顶标题 + 右侧时间滚动条跳转），行高可变时用
 * 前缀和偏移 + 二分查找定位可见行，3 万张也不卡。
 */
export default function VirtualGrid({
  items,
  selectedIds,
  onToggleSelect,
  onOpen,
  onContextMenu,
  focusedId,
  targetCell = 176,
  onTargetCellChange,
  onFocusIndex,
  onColumnsChange,
  onLoadMore,
  onLoadPrev,
  hasMore,
  loadingMore,
  groupByMonth = false,
  timeBuckets,
  onJumpToOffset,
  scrollResetToken = 0,
  emptyText = "没有找到素材，试试导入文件夹或调整筛选。",
  emptyAction,
  onAssetPointerDown,
  badgeText,
  totalCount,
  bottomInset = 0,
  badgeDanger,
}: {
  items: Asset[];
  selectedIds: Set<number>;
  onToggleSelect: (id: number, additive: boolean, shiftKey?: boolean) => void;
  onOpen: (asset: Asset) => void;
  onContextMenu?: (asset: Asset, e: React.MouseEvent) => void;
  focusedId?: number | null;
  targetCell?: number;
  onTargetCellChange?: (cell: number) => void;
  onFocusIndex?: (index: number) => void;
  onColumnsChange?: (columns: number) => void;
  onLoadMore: () => void;
  onLoadPrev?: () => void;
  hasMore: boolean;
  loadingMore: boolean;
  groupByMonth?: boolean;
  timeBuckets?: TimeBucket[];
  onJumpToOffset?: (offset: number) => void;
  /** 变化时滚动回顶部（切视图/筛选/时间跳转）；操作后刷新不改变它，滚动位置得以保持。 */
  scrollResetToken?: number;
  emptyText?: string;
  emptyAction?: { label: string; onClick: () => void };
  /** 拖放归类起点（指针拖拽，见 lib/drag.ts 说明）。 */
  onAssetPointerDown?: (asset: Asset, e: React.PointerEvent) => void;
  badgeText?: (asset: Asset) => string | null;
  /** 全部结果总数（页脚计数用；items 可能只是已加载窗口）。 */
  totalCount?: number;
  /** 底部浮动栏（BatchBar）高度预留，滚到底最后一行不被遮挡。 */
  bottomInset?: number;
  /** 徽标是否紧急（红色），如最近删除即将到期。 */
  badgeDanger?: (asset: Asset) => boolean;
}) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [containerNode, setContainerNode] = useState<HTMLDivElement | null>(null);
  const setContainer = useCallback((el: HTMLDivElement | null) => {
    containerRef.current = el;
    setContainerNode(el);
  }, []);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(600);
  const [containerWidth, setContainerWidth] = useState(900);
  const [railBubble, setRailBubble] = useState<{ label: string; top: number } | null>(null);
  // 滚动方向/速度（ref，不触发渲染）：缩略图预取与 loadMore 提前量用
  const scrollDirRef = useRef<ScrollDirection>(0);
  const scrollVelRef = useRef(0);
  const lastScrollRef = useRef<{ top: number; at: number }>({ top: 0, at: 0 });
  const prefetchCacheRef = useRef(new PrefetchClaimCache(800));
  const prefetchImgsRef = useRef<HTMLImageElement[]>([]);
  // 悬停大图预览（10c）：单定时器节流，离开/滚动/右键/按下即关闭，
  // 浮层 pointer-events-none 不干扰选择与右键。
  const [hover, setHover] = useState<{
    asset: Asset;
    left: number;
    top: number;
    persons: string[];
  } | null>(null);
  const hoverTimerRef = useRef<number | null>(null);
  const hoverIdRef = useRef<number | null>(null);
  const personsCacheRef = useRef(new Map<number, string[]>());
  const [hoverVideoFailed, setHoverVideoFailed] = useState(false);
  const clearHover = useCallback(() => {
    if (hoverTimerRef.current) window.clearTimeout(hoverTimerRef.current);
    hoverTimerRef.current = null;
    hoverIdRef.current = null;
    setHover(null);
  }, []);
  const scheduleHover = useCallback((asset: Asset, el: HTMLElement) => {
    if (hoverTimerRef.current) window.clearTimeout(hoverTimerRef.current);
    hoverIdRef.current = asset.id;
    const rect = el.getBoundingClientRect();
    hoverTimerRef.current = window.setTimeout(() => {
      if (hoverIdRef.current !== asset.id) return;
      const { left, top } = previewPlacement(
        rect,
        { width: window.innerWidth, height: window.innerHeight },
        { width: 320, height: 372 },
      );
      setHoverVideoFailed(false);
      setHover({ asset, left, top, persons: personsCacheRef.current.get(asset.id) ?? [] });
      if (!personsCacheRef.current.has(asset.id)) {
        api
          .listAssetPersons(asset.id)
          .then((rows) => {
            const names = rows
              .map((r) => r.person_name)
              .filter((n): n is string => !!n && n.trim().length > 0);
            personsCacheRef.current.set(asset.id, [...new Set(names)]);
            setHover((prev) =>
              prev && prev.asset.id === asset.id
                ? { ...prev, persons: personsCacheRef.current.get(asset.id) ?? [] }
                : prev,
            );
          })
          .catch(() => {
            // 人物信息拉取失败静默：浮层其余信息照常
            if (personsCacheRef.current.size > 500) personsCacheRef.current.clear();
            personsCacheRef.current.set(asset.id, []);
          });
      }
    }, HOVER_DELAY_MS);
  }, []);
  useEffect(() => clearHover, [clearHover]);

  const columns = Math.max(2, Math.floor(containerWidth / targetCell));
  const cell = Math.max(60, (containerWidth - GAP * (columns + 1)) / columns);
  const rowHeight = cell + GAP;

  useEffect(() => {
    const el = containerNode;
    if (!el) return;
    const update = () => {
      setViewportHeight(el.clientHeight);
      setContainerWidth(el.clientWidth);
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [containerNode]);

  useEffect(() => {
    onColumnsChange?.(columns);
  }, [columns, onColumnsChange]);

  // Ctrl+滚轮缩放密度（non-passive 才能 preventDefault）
  useEffect(() => {
    const el = containerNode;
    if (!el || !onTargetCellChange) return;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const next = Math.min(360, Math.max(72, Math.round(targetCell * Math.exp(-e.deltaY * 0.0012))));
      if (next !== targetCell) onTargetCellChange(next);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [targetCell, onTargetCellChange, containerNode]);

  // 行模型：分组时插入月份标题行
  const rows = useMemo<Row[]>(() => {
    const out: Row[] = [];
    let i = 0;
    while (i < items.length) {
      if (groupByMonth) {
        const month = monthOf(items[i]);
        out.push({ kind: "header", month, label: monthLabel(month) });
        let j = i;
        while (j < items.length && monthOf(items[j]) === month) j++;
        for (let k = i; k < j; k += columns) {
          out.push({ kind: "assets", start: k, count: Math.min(columns, j - k) });
        }
        i = j;
      } else {
        out.push({ kind: "assets", start: i, count: Math.min(columns, items.length - i) });
        i += columns;
      }
    }
    return out;
  }, [items, columns, groupByMonth]);

  const offsets = useMemo(() => {
    const arr = new Array<number>(rows.length + 1);
    arr[0] = GAP;
    for (let i = 0; i < rows.length; i++) {
      arr[i + 1] = arr[i] + (rows[i].kind === "header" ? HEADER_H : rowHeight);
    }
    return arr;
  }, [rows, rowHeight]);
  const totalHeight = offsets[rows.length] ?? GAP;

  // 二分查找可见行范围
  const findRow = useCallback(
    (y: number) => {
      let lo = 0;
      let hi = rows.length - 1;
      let ans = 0;
      while (lo <= hi) {
        const mid = (lo + hi) >> 1;
        if (offsets[mid] <= y) {
          ans = mid;
          lo = mid + 1;
        } else {
          hi = mid - 1;
        }
      }
      return ans;
    },
    [offsets, rows.length],
  );

  const startRow = Math.max(0, findRow(scrollTop) - OVERSCAN_ROWS);
  const endRow = Math.min(rows.length, findRow(scrollTop + viewportHeight) + OVERSCAN_ROWS + 1);

  // 吸顶当前月份
  const stickyLabel = useMemo(() => {
    if (!groupByMonth) return null;
    const r = findRow(scrollTop + HEADER_H);
    for (let i = Math.min(r, rows.length - 1); i >= 0; i--) {
      const row = rows[i];
      if (row.kind === "header") return row.label;
    }
    return null;
  }, [groupByMonth, findRow, scrollTop, rows]);

  // 缩略图预取：可见区+overscan 由渲染加载（高优先级），空闲时按滚动
  // 方向低优先级预取前方若干行，滚到时直接命中浏览器缓存解码。
  const renderedRange = useMemo(() => {
    let first = items.length;
    let last = 0;
    for (let i = startRow; i < endRow && i < rows.length; i++) {
      const row = rows[i];
      if (row.kind === "assets") {
        first = Math.min(first, row.start);
        last = Math.max(last, row.start + row.count);
      }
    }
    return first <= last ? { first, last } : { first: 0, last: 0 };
  }, [rows, startRow, endRow, items.length]);
  useEffect(() => {
    const { start, end } = thumbPrefetchRange({
      firstRendered: renderedRange.first,
      lastRendered: renderedRange.last,
      total: items.length,
      columns,
      direction: scrollDirRef.current,
    });
    const candidates = [
      ...items.slice(start, renderedRange.first),
      ...items.slice(renderedRange.last, end),
    ];
    if (candidates.length === 0) return;
    let cancelled = false;
    const run = () => {
      if (cancelled) return;
      const urls = prefetchCacheRef.current.claim(
        candidates.map((a) => thumbUrl(a)).filter((u): u is string => !!u),
      );
      for (const url of urls) {
        const img = new Image();
        img.decoding = "async";
        (img as HTMLImageElement & { fetchPriority?: string }).fetchPriority = "low";
        img.src = url;
        prefetchImgsRef.current.push(img);
      }
      // 只保留最近一批引用防 GC 取消在途加载，旧的交给浏览器缓存
      if (prefetchImgsRef.current.length > 160) {
        prefetchImgsRef.current.splice(0, prefetchImgsRef.current.length - 160);
      }
    };
    const ric = (window as Window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
      cancelIdleCallback?: (id: number) => void;
    }).requestIdleCallback;
    if (ric) {
      const id = ric(run, { timeout: 300 });
      return () => {
        cancelled = true;
        (window as Window & { cancelIdleCallback?: (id: number) => void }).cancelIdleCallback?.(id);
      };
    }
    const timer = window.setTimeout(run, 60);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [items, columns, renderedRange]);

  // 键盘焦点滚动到可见区
  useEffect(() => {
    if (focusedId == null) return;
    const idx = items.findIndex((a) => a.id === focusedId);
    const el = containerRef.current;
    if (idx < 0 || !el) return;
    const rowIdx = rows.findIndex((r) => r.kind === "assets" && idx >= r.start && idx < r.start + r.count);
    if (rowIdx < 0) return;
    const top = offsets[rowIdx];
    if (top < el.scrollTop + (groupByMonth ? HEADER_H : 0)) el.scrollTop = Math.max(0, top - (groupByMonth ? HEADER_H : GAP));
    else if (top + cell > el.scrollTop + el.clientHeight) el.scrollTop = top + cell - el.clientHeight + GAP;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusedId]);

  // 切视图/筛选/时间跳转时回顶部；操作后刷新不触发，滚动位置保持。
  // 同时暂时禁用前置加载，避免刚跳到某月顶部就被 loadPrev 拉走窗口。
  const canLoadPrevRef = useRef(true);
  useEffect(() => {
    const el = containerRef.current;
    if (el) el.scrollTop = 0;
    setScrollTop(0);
    canLoadPrevRef.current = false;
    const timer = window.setTimeout(() => {
      canLoadPrevRef.current = true;
    }, 700);
    return () => window.clearTimeout(timer);
  }, [scrollResetToken]);

  // 前置加载（时间跳转后向上滚动）时保持滚动位置不跳：
  // 只在旧首项确实被新项推到后面时补偿，刷新替换/追加不补偿。
  const prevFirstIdRef = useRef<number | null>(null);
  useEffect(() => {
    const el = containerRef.current;
    const added = prependCount(
      prevFirstIdRef.current,
      items.map((a) => a.id),
    );
    if (el && added > 0) {
      el.scrollTop += Math.ceil(added / columns) * rowHeight;
    }
    prevFirstIdRef.current = items[0]?.id ?? null;
  }, [items, columns, rowHeight]);

  const onScroll = useCallback(() => {
    clearHover();
    const el = containerRef.current;
    if (!el) return;
    const now = performance.now();
    const last = lastScrollRef.current;
    scrollDirRef.current = nextScrollDirection(last.top, el.scrollTop, scrollDirRef.current);
    if (now > last.at) {
      // 指数平滑速度（px/ms），供 loadMore 提前量
      const inst = Math.abs(el.scrollTop - last.top) / (now - last.at);
      scrollVelRef.current = scrollVelRef.current * 0.7 + inst * 0.3;
    }
    lastScrollRef.current = { top: el.scrollTop, at: now };
    setScrollTop(el.scrollTop);
    if (el.scrollTop > 600) canLoadPrevRef.current = true;
    const threshold = loadMoreThresholdPx(el.clientHeight, scrollVelRef.current);
    if (hasMore && !loadingMore && el.scrollHeight - el.scrollTop - el.clientHeight < threshold) {
      onLoadMore();
    }
    if (onLoadPrev && canLoadPrevRef.current && el.scrollTop < 400) onLoadPrev();
  }, [hasMore, loadingMore, onLoadMore, onLoadPrev, clearHover]);

  // 时间滚动条：按桶比例定位，拖动/点击跳转。
  // 拖动中数据加载不打断手势：网格保持挂载（App 侧）、跳转去重+节流、
  // pointer capture 锁定手势、松手补发最后位置。
  const buckets = timeBuckets ?? [];
  const bucketOffsets = useMemo(() => computeBucketOffsets(buckets), [buckets]);
  const totalBucketCount = useMemo(
    () => buckets.reduce((s, b) => s + b.count, 0) || 1,
    [buckets],
  );
  const railDraggingRef = useRef(false);
  const lastJumpOffsetRef = useRef<number | null>(null);
  const lastJumpAtRef = useRef(0);
  const pendingJumpRef = useRef<number | null>(null);
  const jumpTimerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (jumpTimerRef.current) window.clearTimeout(jumpTimerRef.current);
    },
    [],
  );

  const fireJump = useCallback(
    (offset: number) => {
      lastJumpOffsetRef.current = offset;
      lastJumpAtRef.current = Date.now();
      onJumpToOffset?.(offset);
    },
    [onJumpToOffset],
  );

  const scheduleJump = useCallback(
    (offset: number) => {
      if (offset === lastJumpOffsetRef.current) return;
      const elapsed = Date.now() - lastJumpAtRef.current;
      if (elapsed >= RAIL_JUMP_THROTTLE_MS) {
        pendingJumpRef.current = null;
        fireJump(offset);
        return;
      }
      pendingJumpRef.current = offset;
      if (jumpTimerRef.current === null) {
        jumpTimerRef.current = window.setTimeout(() => {
          jumpTimerRef.current = null;
          const pending = pendingJumpRef.current;
          pendingJumpRef.current = null;
          if (pending !== null && pending !== lastJumpOffsetRef.current) fireJump(pending);
        }, RAIL_JUMP_THROTTLE_MS - elapsed);
      }
    },
    [fireJump],
  );

  const endRailDrag = useCallback(
    (flush: boolean) => {
      railDraggingRef.current = false;
      if (jumpTimerRef.current) {
        window.clearTimeout(jumpTimerRef.current);
        jumpTimerRef.current = null;
      }
      const pending = pendingJumpRef.current;
      pendingJumpRef.current = null;
      if (flush && pending !== null && pending !== lastJumpOffsetRef.current) fireJump(pending);
      setRailBubble(null);
    },
    [fireJump],
  );

  const railPick = (e: React.PointerEvent<HTMLDivElement>, jump: boolean) => {
    if (buckets.length === 0) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const ratio = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
    const pick = pickTimeBucket(buckets, ratio);
    if (!pick) return;
    setRailBubble({ label: monthLabel(pick.month), top: e.clientY - rect.top });
    if (jump) scheduleJump(pick.offset);
  };

  if (items.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 text-[#86868B]">
        <IconImage size={40} className="text-black/15" />
        <p className="max-w-md px-6 text-center text-[13px] leading-relaxed">{emptyText}</p>
        {emptyAction && (
          <button
            type="button"
            onClick={emptyAction.onClick}
            className="mt-1 rounded-full bg-[#007AFF] px-4 py-1.5 text-[13px] text-white transition hover:bg-[#0066D6]"
          >
            {emptyAction.label}
          </button>
        )}
      </div>
    );
  }

  return (
    <div className="relative h-full bg-white">
      {stickyLabel && (
        <div className="pointer-events-none absolute inset-x-0 top-0 z-10 flex h-[38px] items-center bg-white/85 px-4 backdrop-blur-xl">
          <span className="text-[15px] font-semibold tracking-tight">{stickyLabel}</span>
        </div>
      )}
      <div ref={setContainer} onScroll={onScroll} className="h-full overflow-y-auto">
        <div style={{ height: totalHeight, position: "relative" }}>
          {rows.slice(startRow, endRow).map((row, ri) => {
            const rowIndex = startRow + ri;
            const top = offsets[rowIndex];
            if (row.kind === "header") {
              return (
                <div
                  key={`h-${rowIndex}`}
                  className="absolute left-0 right-0 flex items-end px-4 pb-1.5"
                  style={{ top, height: HEADER_H }}
                >
                  <span className="text-[15px] font-semibold tracking-tight">{row.label}</span>
                </div>
              );
            }
            const rowItems = items.slice(row.start, row.start + row.count);
            return (
              <div
                key={rowIndex}
                className="absolute left-0 right-0 grid"
                style={{
                  top,
                  height: cell,
                  gap: GAP,
                  paddingLeft: GAP,
                  paddingRight: GAP,
                  gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
                }}
              >
                {rowItems.map((asset, ci) => {
                  const selected = selectedIds.has(asset.id);
                  const url = thumbUrl(asset);
                  return (
                    <div
                      key={asset.id}
                      onPointerEnter={(e) => {
                        // 仅鼠标/笔悬停触发，触摸点按不弹预览
                        if (e.pointerType !== "touch" && e.buttons === 0) {
                          scheduleHover(asset, e.currentTarget);
                        }
                      }}
                      onPointerLeave={() => {
                        if (hoverIdRef.current === asset.id) clearHover();
                      }}
                      onPointerDown={(e) => {
                        clearHover();
                        onAssetPointerDown?.(asset, e);
                      }}
                      onClick={(e) => {
                        clearHover();
                        onFocusIndex?.(row.start + ci);
                        onToggleSelect(asset.id, e.metaKey || e.ctrlKey, e.shiftKey);
                      }}
                      onDoubleClick={() => onOpen(asset)}
                      onContextMenu={(e) => {
                        clearHover();
                        if (onContextMenu) {
                          e.preventDefault();
                          onContextMenu(asset, e);
                        }
                      }}
                      className={`group relative cursor-pointer overflow-hidden bg-[#F5F5F7] transition duration-150 ${
                        selected ? "shadow-[inset_0_0_0_3px_#007AFF]" : ""
                      }`}
                      title={`${asset.filename}\n${asset.path}`}
                      aria-label={`${asset.filename}${selected ? "（已选）" : ""}${asset.favorite ? "，已收藏" : ""}`}
                    >
                      {url ? (
                        <img src={url} alt={asset.filename} loading="lazy" decoding="async" draggable={false} className="h-full w-full object-cover transition duration-150 group-hover:brightness-[0.92]" />
                      ) : (
                        <div className="flex h-full items-center justify-center text-black/20">
                          {asset.kind === "video" ? <IconVideo size={28} /> : <IconImage size={28} />}
                        </div>
                      )}
                      {selected && <span className="pointer-events-none absolute inset-0 shadow-[inset_0_0_0_3px_#007AFF]" />}
                      {focusedId === asset.id && !selected && (
                        <span className="pointer-events-none absolute inset-0 shadow-[inset_0_0_0_2px_rgba(0,122,255,0.65)]" />
                      )}
                      {asset.kind === "video" && (
                        <span className="absolute bottom-1.5 right-1.5 flex items-center gap-1 rounded-full bg-black/55 px-1.5 py-px text-[11px] tabular-nums text-white backdrop-blur-sm">
                          <IconPlay size={9} />
                          {formatDuration(asset.duration)}
                        </span>
                      )}
                      {(asset.favorite || colorMark(asset.color)) && (
                        <span className="absolute bottom-1.5 left-1.5 flex items-center gap-1">
                          {asset.favorite && (
                            <span className="text-white drop-shadow-[0_1px_2px_rgba(0,0,0,0.45)]">
                              <IconHeart size={14} filled />
                            </span>
                          )}
                          {colorMark(asset.color) && (
                            <span
                              title={`颜色标记：${colorMark(asset.color)?.label}`}
                              aria-label={`颜色标记：${colorMark(asset.color)?.label}`}
                              className="h-3 w-3 rounded-full shadow-[0_1px_3px_rgba(0,0,0,0.45)] ring-1 ring-white/80"
                              style={{ backgroundColor: colorMark(asset.color)?.hex }}
                            />
                          )}
                        </span>
                      )}
                      {(badgeText?.(asset) || asset.missing) && (
                        <span className="absolute left-1.5 top-1.5 flex items-center gap-1">
                          {badgeText?.(asset) && (
                            <span className={`rounded-full px-1.5 py-px text-[11px] tabular-nums text-white backdrop-blur-sm ${badgeDanger?.(asset) ? "bg-[#FF3B30]/90" : "bg-black/55"}`}>{badgeText(asset)}</span>
                          )}
                          {asset.missing && (
                            <span className="rounded-full bg-black/55 px-1.5 py-px text-[11px] text-white backdrop-blur-sm">离线</span>
                          )}
                        </span>
                      )}
                      {selected && (
                        <span className="absolute right-1.5 top-1.5 flex h-5 w-5 items-center justify-center rounded-full bg-[#007AFF] text-white shadow-sm">
                          <IconCheck size={12} />
                        </span>
                      )}
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
        {loadingMore && <p className="py-3 text-center text-[13px] text-[#86868B]">加载更多…</p>}
        {!hasMore && items.length > 0 && (
          <p className="py-4 text-center text-xs tabular-nums text-[#86868B]">
            {totalCount != null && totalCount > items.length
              ? `已加载 ${items.length.toLocaleString()} / 共 ${totalCount.toLocaleString()} 项`
              : `共 ${(totalCount ?? items.length).toLocaleString()} 项`}
          </p>
        )}
        {bottomInset > 0 && <div style={{ height: bottomInset }} aria-hidden="true" />}
      </div>

      {/* 悬停大图预览浮层 */}
      {hover && (
        <div
          className="pointer-events-none fixed z-40 w-[320px] overflow-hidden rounded-2xl bg-white/95 shadow-[0_20px_60px_rgba(0,0,0,0.3)] backdrop-blur-xl"
          style={{ left: hover.left, top: hover.top }}
          aria-hidden="true"
        >
          <div className="flex aspect-[4/3] items-center justify-center bg-black">
            {hover.asset.kind === "video" && !hover.asset.missing && !hoverVideoFailed ? (
              <video
                src={convertFileSrc(hover.asset.path)}
                poster={thumbUrl(hover.asset, true) ?? undefined}
                muted
                autoPlay
                loop
                playsInline
                className="h-full w-full object-contain"
                onError={() => setHoverVideoFailed(true)}
              />
            ) : thumbUrl(hover.asset, true) ? (
              <img
                src={thumbUrl(hover.asset, true) as string}
                alt=""
                className="h-full w-full object-contain"
              />
            ) : (
              <span className="text-white/50">
                {hover.asset.kind === "video" ? <IconVideo size={36} /> : <IconImage size={36} />}
              </span>
            )}
          </div>
          <div className="space-y-0.5 px-3.5 py-2.5 text-[13px]">
            <p className="truncate font-medium">{hover.asset.filename}</p>
            <p className="text-xs tabular-nums text-[#86868B]">
              {formatDate(hover.asset.taken_at ?? hover.asset.created_at)}
              {hover.asset.place_name ? ` · ${hover.asset.place_name}` : ""}
              {hover.asset.kind === "video" ? ` · ${formatDuration(hover.asset.duration)}` : ""}
              {hover.asset.rating > 0 ? ` · ${hover.asset.rating} 星` : ""}
              {hover.asset.favorite ? " · 已收藏" : ""}
            </p>
            {hover.persons.length > 0 && (
              <p className="truncate text-xs text-[#86868B]">人物：{hover.persons.join("、")}</p>
            )}
            {hover.asset.caption && (
              <p className="line-clamp-2 text-xs leading-5 text-[#86868B]">{hover.asset.caption}</p>
            )}
          </div>
        </div>
      )}

      {/* 右侧时间滚动条 */}
      {groupByMonth && buckets.length > 1 && (
        <div
          className="absolute bottom-3 right-1 top-12 z-10 w-5 cursor-pointer touch-none"
          role="scrollbar"
          aria-label="时间滚动条"
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            railDraggingRef.current = true;
            // 新一次手势允许跳回同一月份（期间可能已滚动离开）
            lastJumpOffsetRef.current = null;
            lastJumpAtRef.current = 0;
            railPick(e, true);
          }}
          onPointerMove={(e) => railPick(e, railDraggingRef.current && e.buttons === 1)}
          onPointerLeave={() => {
            if (!railDraggingRef.current) setRailBubble(null);
          }}
          onPointerUp={() => endRailDrag(true)}
          onPointerCancel={() => endRailDrag(false)}
        >
          <div className="absolute bottom-0 right-[7px] top-0 w-[3px] rounded-full bg-black/[0.08]" />
          {buckets.map((b, i) => {
            const topPct = (bucketOffsets[i] / totalBucketCount) * 100;
            const isYearStart = b.month.endsWith("-01") || i === 0;
            return (
              <div key={b.month} className="absolute right-0 flex items-center gap-1" style={{ top: `${topPct}%` }}>
                {isYearStart && (
                  <span className="pointer-events-none absolute right-4 -translate-y-1/2 whitespace-nowrap rounded bg-white/70 px-1 text-[10px] tabular-nums text-[#6E6E73] backdrop-blur-sm">
                    {b.month.slice(0, 4)}
                  </span>
                )}
                <span className={`block h-[3px] rounded-full ${isYearStart ? "w-3 bg-black/30" : "w-2 bg-black/15"}`} />
              </div>
            );
          })}
          {railBubble && (
            <div
              className="pointer-events-none absolute right-6 -translate-y-1/2 whitespace-nowrap rounded-full bg-[#1D1D1F]/90 px-3 py-1 text-xs font-medium text-white shadow-lg backdrop-blur"
              style={{ top: railBubble.top }}
            >
              {railBubble.label}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
