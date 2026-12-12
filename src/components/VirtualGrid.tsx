import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { formatDuration, thumbUrl, type Asset, type TimeBucket } from "../lib/api";
import { IconCheck, IconHeart, IconImage, IconPlay, IconVideo } from "./icons";

const GAP = 3; // Apple Photos style tight grid
const OVERSCAN_ROWS = 3;
const HEADER_H = 38;

type Row =
  | { kind: "header"; month: string; label: string }
  | { kind: "assets"; start: number; count: number };

function monthOf(a: Asset): string {
  return (a.taken_at ?? a.created_at ?? "").slice(0, 7);
}
function monthLabel(month: string): string {
  const [y, m] = month.split("-");
  if (!y || !m) return "未知日期";
  return `${y}年${Number(m)}月`;
}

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
  emptyText = "没有找到素材，试试导入文件夹或调整筛选。",
  badgeText,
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
  emptyText?: string;
  badgeText?: (asset: Asset) => string | null;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(600);
  const [containerWidth, setContainerWidth] = useState(900);
  const [railBubble, setRailBubble] = useState<{ label: string; top: number } | null>(null);

  const columns = Math.max(2, Math.floor(containerWidth / targetCell));
  const cell = Math.max(60, (containerWidth - GAP * (columns + 1)) / columns);
  const rowHeight = cell + GAP;

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const update = () => {
      setViewportHeight(el.clientHeight);
      setContainerWidth(el.clientWidth);
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    onColumnsChange?.(columns);
  }, [columns, onColumnsChange]);

  // Ctrl+滚轮缩放密度（non-passive 才能 preventDefault）
  useEffect(() => {
    const el = containerRef.current;
    if (!el || !onTargetCellChange) return;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const next = Math.min(360, Math.max(72, Math.round(targetCell * Math.exp(-e.deltaY * 0.0012))));
      if (next !== targetCell) onTargetCellChange(next);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [targetCell, onTargetCellChange]);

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

  // 前置加载（时间跳转后向上滚动）时保持滚动位置不跳
  const prevFirstIdRef = useRef<number | null>(null);
  const prevLenRef = useRef(0);
  useEffect(() => {
    const el = containerRef.current;
    const firstId = items[0]?.id ?? null;
    if (
      el &&
      prevFirstIdRef.current !== null &&
      firstId !== prevFirstIdRef.current &&
      items.length > prevLenRef.current
    ) {
      const added = items.length - prevLenRef.current;
      el.scrollTop += Math.ceil(added / columns) * rowHeight;
    }
    prevFirstIdRef.current = firstId;
    prevLenRef.current = items.length;
  }, [items, columns, rowHeight]);

  const onScroll = useCallback(() => {
    const el = containerRef.current;
    if (!el) return;
    setScrollTop(el.scrollTop);
    if (hasMore && !loadingMore && el.scrollHeight - el.scrollTop - el.clientHeight < 800) {
      onLoadMore();
    }
    if (onLoadPrev && el.scrollTop < 400) onLoadPrev();
  }, [hasMore, loadingMore, onLoadMore, onLoadPrev]);

  // 时间滚动条：按桶比例定位，拖动/点击跳转
  const buckets = timeBuckets ?? [];
  const bucketOffsets = useMemo(() => {
    const arr: number[] = [];
    let acc = 0;
    for (const b of buckets) {
      arr.push(acc);
      acc += b.count;
    }
    return arr;
  }, [buckets]);

  const railPick = (e: React.PointerEvent<HTMLDivElement>, jump: boolean) => {
    if (buckets.length === 0) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const ratio = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
    const totalCount = buckets.reduce((s, b) => s + b.count, 0) || 1;
    const target = ratio * totalCount;
    let idx = buckets.findIndex((b, i) => target < bucketOffsets[i] + b.count);
    if (idx < 0) idx = buckets.length - 1;
    setRailBubble({ label: monthLabel(buckets[idx].month), top: e.clientY - rect.top });
    if (jump) onJumpToOffset?.(bucketOffsets[idx]);
  };

  if (items.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 text-[#86868B]">
        <IconImage size={40} className="text-black/15" />
        <p className="max-w-md px-6 text-center text-[13px] leading-relaxed">{emptyText}</p>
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
      <div ref={containerRef} onScroll={onScroll} className="h-full overflow-y-auto">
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
                      onClick={(e) => {
                        onFocusIndex?.(row.start + ci);
                        onToggleSelect(asset.id, e.metaKey || e.ctrlKey, e.shiftKey);
                      }}
                      onDoubleClick={() => onOpen(asset)}
                      onContextMenu={(e) => {
                        if (onContextMenu) {
                          e.preventDefault();
                          onContextMenu(asset, e);
                        }
                      }}
                      className={`group relative cursor-pointer overflow-hidden bg-[#F5F5F7] transition duration-150 ${
                        selected ? "shadow-[inset_0_0_0_3px_#007AFF]" : ""
                      }`}
                      title={`${asset.filename}\n${asset.path}`}
                    >
                      {url ? (
                        <img src={url} alt={asset.filename} loading="lazy" draggable={false} className="h-full w-full object-cover transition duration-150 group-hover:brightness-[0.92]" />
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
                      {asset.favorite && (
                        <span className="absolute bottom-1.5 left-1.5 text-white drop-shadow-[0_1px_2px_rgba(0,0,0,0.45)]">
                          <IconHeart size={14} filled />
                        </span>
                      )}
                      {badgeText?.(asset) && (
                        <span className="absolute left-1.5 top-1.5 rounded-full bg-black/55 px-1.5 py-px text-[11px] tabular-nums text-white backdrop-blur-sm">{badgeText(asset)}</span>
                      )}
                      {asset.missing && (
                        <span className="absolute left-1.5 top-1.5 rounded-full bg-black/55 px-1.5 py-px text-[11px] text-white backdrop-blur-sm">离线</span>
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
          <p className="py-4 text-center text-xs tabular-nums text-[#86868B]">共 {items.length.toLocaleString()} 项</p>
        )}
      </div>

      {/* 右侧时间滚动条 */}
      {groupByMonth && buckets.length > 1 && (
        <div
          className="absolute bottom-3 right-1 top-12 z-10 w-5 cursor-pointer touch-none"
          role="scrollbar"
          aria-label="时间滚动条"
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            railPick(e, true);
          }}
          onPointerMove={(e) => railPick(e, e.buttons === 1)}
          onPointerLeave={() => setRailBubble(null)}
          onPointerUp={() => setRailBubble(null)}
        >
          <div className="absolute bottom-0 right-[7px] top-0 w-[3px] rounded-full bg-black/[0.08]" />
          {buckets.map((b, i) => {
            const totalCount = buckets.reduce((s, x) => s + x.count, 0) || 1;
            const topPct = (bucketOffsets[i] / totalCount) * 100;
            const isYearStart = b.month.endsWith("-01") || i === 0;
            return (
              <div key={b.month} className="absolute right-0 flex items-center gap-1" style={{ top: `${topPct}%` }}>
                {isYearStart && (
                  <span className="pointer-events-none absolute right-4 -translate-y-1/2 whitespace-nowrap text-[10px] tabular-nums text-[#86868B]">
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
