import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { formatDuration, thumbUrl, type Asset } from "../lib/api";
import { IconCheck, IconHeart, IconImage, IconPlay, IconVideo } from "./icons";

const GAP = 3; // Apple Photos style tight grid
const OVERSCAN_ROWS = 3;

/**
 * Virtualized square-tile grid: only renders visible rows (+overscan).
 * Tiles are square-cropped, edge to edge, no cards / filenames.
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
  hasMore,
  loadingMore,
  emptyText = "没有找到素材，试试导入文件夹或调整筛选。",
  badgeText,
}: {
  items: Asset[];
  selectedIds: Set<number>;
  onToggleSelect: (id: number, additive: boolean, shiftKey?: boolean) => void;
  onOpen: (asset: Asset) => void;
  onContextMenu?: (asset: Asset, e: React.MouseEvent) => void;
  focusedId?: number | null;
  /** 目标格子边长（密度），Ctrl+滚轮连续缩放 */
  targetCell?: number;
  onTargetCellChange?: (cell: number) => void;
  onFocusIndex?: (index: number) => void;
  onColumnsChange?: (columns: number) => void;
  onLoadMore: () => void;
  hasMore: boolean;
  loadingMore: boolean;
  emptyText?: string;
  badgeText?: (asset: Asset) => string | null;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(600);
  const [containerWidth, setContainerWidth, ] = useState(900);

  const columns = Math.max(2, Math.floor(containerWidth / targetCell));
  const cell = Math.max(80, (containerWidth - GAP * (columns + 1)) / columns);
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

  useEffect(() => { onColumnsChange?.(columns); }, [columns, onColumnsChange]);

  // 键盘焦点滚动到可见区
  useEffect(() => {
    if (focusedId == null) return;
    const idx = items.findIndex((a) => a.id === focusedId);
    const el = containerRef.current;
    if (idx < 0 || !el) return;
    const row = Math.floor(idx / columns);
    const top = GAP + row * rowHeight;
    if (top < el.scrollTop) el.scrollTop = top - GAP;
    else if (top + cell > el.scrollTop + el.clientHeight) el.scrollTop = top + cell - el.clientHeight + GAP;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusedId]);

  const rowCount = Math.ceil(items.length / columns);
  const totalHeight = rowCount * rowHeight + GAP;

  const startRow = Math.max(0, Math.floor(scrollTop / rowHeight) - OVERSCAN_ROWS);
  const endRow = Math.min(rowCount, Math.ceil((scrollTop + viewportHeight) / rowHeight) + OVERSCAN_ROWS);

  const visibleRows = useMemo(() => {
    const rows: Asset[][] = [];
    for (let r = startRow; r < endRow; r++) {
      rows.push(items.slice(r * columns, (r + 1) * columns));
    }
    return rows;
  }, [items, startRow, endRow, columns]);

  // Ctrl+滚轮缩放密度（需 non-passive 才能 preventDefault 阻止页面缩放）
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

  const onScroll = useCallback(() => {
    const el = containerRef.current;
    if (!el) return;
    setScrollTop(el.scrollTop);
    if (hasMore && !loadingMore && el.scrollHeight - el.scrollTop - el.clientHeight < 800) {
      onLoadMore();
    }
  }, [hasMore, loadingMore, onLoadMore]);

  if (items.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 text-[#86868B]">
        <IconImage size={40} className="text-black/15" />
        <p className="text-[13px]">{emptyText}</p>
      </div>
    );
  }

  return (
    <div ref={containerRef} onScroll={onScroll} className="h-full overflow-y-auto bg-white">
      <div style={{ height: totalHeight, position: "relative" }}>
        {visibleRows.map((row, ri) => {
          const rowIndex = startRow + ri;
          return (
            <div
              key={rowIndex}
              className="absolute left-0 right-0 grid"
              style={{
                top: GAP + rowIndex * rowHeight,
                height: cell,
                gap: GAP,
                paddingLeft: GAP,
                paddingRight: GAP,
                gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
              }}
            >
              {row.map((asset, ci) => {
                const selected = selectedIds.has(asset.id);
                const url = thumbUrl(asset);
                return (
                  <div
                    key={asset.id}
                    onClick={(e) => { onFocusIndex?.(rowIndex * columns + ci); onToggleSelect(asset.id, e.metaKey || e.ctrlKey, e.shiftKey); }}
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
                    {focusedId === asset.id && !selected && <span className="pointer-events-none absolute inset-0 shadow-[inset_0_0_0_2px_rgba(0,122,255,0.65)]" />}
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
  );
}
