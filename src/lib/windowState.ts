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
