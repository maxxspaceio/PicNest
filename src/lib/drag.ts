/**
 * 拖放归类纯逻辑（10b）。
 *
 * 网格→侧栏用指针事件自实现而不是 HTML5 drag-and-drop：
 * Tauri 的 dragDropEnabled（文件拖入窗口所必需）在 Windows WebView2
 * 下会禁用 HTML5 DnD，两者不可兼得；指针拖拽在两条路径下都可靠。
 * 拖出到资源管理器需要原生 OLE drag source，Tauri 无官方 API、
 * 社区插件在 Windows 上不可靠，故不做（右键「在资源管理器中显示」替代）。
 */

/** 拖拽触发阈值（px）：小于它视为点击选择，不进入拖拽。 */
export const DRAG_THRESHOLD_PX = 6;

export function dragThresholdExceeded(
  startX: number,
  startY: number,
  x: number,
  y: number,
): boolean {
  return Math.hypot(x - startX, y - startY) >= DRAG_THRESHOLD_PX;
}

/** 拖起的素材集：拖的在多选集内则整集，否则只拖当前一张（与右键菜单口径一致）。 */
export function dragIdsFor(assetId: number, selectedIds: Set<number>): number[] {
  if (selectedIds.has(assetId) && selectedIds.size > 1) return [...selectedIds];
  return [assetId];
}

export type DropTarget =
  | { type: "album"; albumId: number }
  | { type: "tag"; tagId: number };

/** 侧栏目标的 data-drop-target 值，如 "album:3" / "tag:7"。 */
export function dropTargetKey(target: DropTarget): string {
  return target.type === "album" ? `album:${target.albumId}` : `tag:${target.tagId}`;
}

export function parseDropTarget(raw: string | null | undefined): DropTarget | null {
  if (!raw) return null;
  const m = /^(album|tag):(\d+)$/.exec(raw);
  if (!m) return null;
  const id = Number(m[2]);
  if (!Number.isInteger(id) || id <= 0) return null;
  return m[1] === "album" ? { type: "album", albumId: id } : { type: "tag", tagId: id };
}
