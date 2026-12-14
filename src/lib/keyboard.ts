/** 全局键盘守卫的纯逻辑：决定一次按键归谁处理，避免弹窗/输入框/查看器穿透。 */

export interface KeyTargetLike {
  tagName?: string;
  isContentEditable?: boolean;
}

export function isEditableTarget(target: unknown): boolean {
  if (!target || typeof target !== "object") return false;
  const el = target as KeyTargetLike;
  return (
    el.tagName === "INPUT" ||
    el.tagName === "TEXTAREA" ||
    el.tagName === "SELECT" ||
    el.isContentEditable === true
  );
}

const NON_GRID_VIEWS = new Set(["duplicates", "settings", "persons", "recently_deleted", "places", "memories"]);

/**
 * - "ignore"：输入框/查看器/弹窗/菜单/智能文件夹管理页打开时，网格快捷键一律不处理。
 * - "global"：非网格视图，只允许 Ctrl+F / Ctrl+Z 这类全局键。
 * - "grid"：网格视图，全部快捷键可用。
 */
export type GridKeyScope = "ignore" | "global" | "grid";

export function gridKeyScope(opts: {
  target: unknown;
  viewerOpen: boolean;
  dialogOpen: boolean;
  menuOpen: boolean;
  viewType: string;
  smartManageOpen: boolean;
}): GridKeyScope {
  if (
    isEditableTarget(opts.target) ||
    opts.viewerOpen ||
    opts.dialogOpen ||
    opts.menuOpen ||
    opts.smartManageOpen
  ) {
    return "ignore";
  }
  if (NON_GRID_VIEWS.has(opts.viewType)) return "global";
  return "grid";
}

/** 查看器 Esc 分层：有模态弹窗时不处理（弹窗自己关）；信息面板开着先关面板；否则退出查看器。 */
export type ViewerEscapeAction = "ignore" | "close-info" | "close-viewer";
export function viewerEscapeAction(opts: { infoOpen: boolean; modalOpen: boolean }): ViewerEscapeAction {
  if (opts.modalOpen) return "ignore";
  return opts.infoOpen ? "close-info" : "close-viewer";
}

/** 信息按钮开关：开↔关，不影响查看器本身。 */
export function toggleInfoOpen(open: boolean): boolean {
  return !open;
}
