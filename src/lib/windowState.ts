/**
 * 窗口状态记忆（10d）：大小/位置/最大化 + 侧栏宽度，localStorage 持久化。
 * Tauri 调用在 App 侧动态导入并守卫（浏览器/mock 环境静默跳过）；
 * 这里只做可单测的解析与钳制。权限：读取与事件在 core:default 内，
 * 写入需 capabilities 补 core:window:allow-set-size/set-position/maximize。
 */
export interface WindowState {
  width: number;
  height: number;
  x: number;
  y: number;
  maximized: boolean;
}

export const WINDOW_STATE_KEY = "picnest.windowState";
export const SIDEBAR_WIDTH_KEY = "picnest.sidebarWidth";
export const SIDEBAR_MIN = 200;
export const SIDEBAR_MAX = 360;
export const SIDEBAR_DEFAULT = 240;

function clamp(n: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, n));
}

export function parseWindowState(raw: string | null | undefined): WindowState | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as Partial<WindowState>;
    if (
      typeof v.width !== "number" || typeof v.height !== "number" ||
      typeof v.x !== "number" || typeof v.y !== "number" ||
      !Number.isFinite(v.width) || !Number.isFinite(v.height) ||
      !Number.isFinite(v.x) || !Number.isFinite(v.y)
    ) {
      return null;
    }
    return {
      width: clamp(Math.round(v.width), 900, 7680),
      height: clamp(Math.round(v.height), 600, 4320),
      x: Math.round(v.x),
      y: Math.round(v.y),
      maximized: v.maximized === true,
    };
  } catch {
    return null;
  }
}

export function parseSidebarWidth(raw: string | null | undefined): number {
  const n = Number(raw);
  if (!Number.isFinite(n) || n <= 0) return SIDEBAR_DEFAULT;
  return clamp(Math.round(n), SIDEBAR_MIN, SIDEBAR_MAX);
}

/**
 * 恢复位置是否落在任一显示器内（逻辑坐标近似）：显示器被拔掉时
 * 旧位置可能完全在屏幕外，此时只恢复大小、不恢复位置。
 */
export function isPositionVisible(
  x: number,
  y: number,
  monitors: { x: number; y: number; width: number; height: number }[],
): boolean {
  if (monitors.length === 0) return true;
  // 标题栏至少一部分可见即可拖回
  return monitors.some(
    (m) => x + 120 > m.x && x < m.x + m.width - 40 && y >= m.y - 8 && y < m.y + m.height - 40,
  );
}

/** 显示器工作区（逻辑坐标，已扣除任务栏/Dock）。 */
export interface WorkArea {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const DEFAULT_WINDOW_WIDTH = 1280;
export const DEFAULT_WINDOW_HEIGHT = 800;

/**
 * 选窗口应落入的工作区：与窗口矩形交集最大的那个；
 * 完全不相交时选中心距离最近的（显示器被拔/分辨率变化后仍有落点）。
 */
export function pickWorkArea(
  rect: { x: number; y: number; width: number; height: number },
  workAreas: WorkArea[],
): WorkArea | null {
  if (workAreas.length === 0) return null;
  let best: WorkArea | null = null;
  let bestArea = 0;
  for (const wa of workAreas) {
    const overlapW = Math.min(rect.x + rect.width, wa.x + wa.width) - Math.max(rect.x, wa.x);
    const overlapH = Math.min(rect.y + rect.height, wa.y + wa.height) - Math.max(rect.y, wa.y);
    const area = overlapW > 0 && overlapH > 0 ? overlapW * overlapH : 0;
    if (area > bestArea) {
      bestArea = area;
      best = wa;
    }
  }
  if (best) return best;
  const cx = rect.x + rect.width / 2;
  const cy = rect.y + rect.height / 2;
  let nearest = workAreas[0];
  let nearestDist = Infinity;
  for (const wa of workAreas) {
    const dx = cx - (wa.x + wa.width / 2);
    const dy = cy - (wa.y + wa.height / 2);
    const dist = dx * dx + dy * dy;
    if (dist < nearestDist) {
      nearestDist = dist;
      nearest = wa;
    }
  }
  return nearest;
}

/**
 * 把窗口大小与位置完整钳制进工作区：先把尺寸缩到不超过工作区，
 * 再把位置拉回使四边都在工作区内（底部不被任务栏遮挡）。
 * 工作区比最小窗口还小时以工作区为准（宁可小于 min 也不出界）。
 */
export function clampToWorkArea(
  rect: { x: number; y: number; width: number; height: number },
  workArea: WorkArea,
): { x: number; y: number; width: number; height: number } {
  const width = Math.min(Math.round(rect.width), Math.round(workArea.width));
  const height = Math.min(Math.round(rect.height), Math.round(workArea.height));
  const x = clamp(Math.round(rect.x), Math.round(workArea.x), Math.round(workArea.x + workArea.width - width));
  const y = clamp(Math.round(rect.y), Math.round(workArea.y), Math.round(workArea.y + workArea.height - height));
  return { x, y, width, height };
}

/** 尺寸先钳制进工作区，再在工作区内居中（首次启动/旧位置失效时）。 */
export function centerInWorkArea(
  width: number,
  height: number,
  workArea: WorkArea,
): { x: number; y: number; width: number; height: number } {
  const w = Math.min(Math.round(width), Math.round(workArea.width));
  const h = Math.min(Math.round(height), Math.round(workArea.height));
  return {
    x: Math.round(workArea.x + (workArea.width - w) / 2),
    y: Math.round(workArea.y + (workArea.height - h) / 2),
    width: w,
    height: h,
  };
}
