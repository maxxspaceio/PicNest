/**
 * 网格悬停大图预览定位（10c）：优先贴在格子右侧，放不下翻到左侧，
 * 垂直方向与格子对齐并钳制在视口内。纯函数便于单测。
 */
export interface RectLike {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export function previewPlacement(
  tile: RectLike,
  viewport: { width: number; height: number },
  preview: { width: number; height: number },
  gap = 12,
  margin = 8,
): { left: number; top: number } {
  let left = tile.right + gap;
  if (left + preview.width > viewport.width - margin) {
    left = tile.left - gap - preview.width;
  }
  left = Math.max(margin, Math.min(left, viewport.width - margin - preview.width));
  const tileCenterY = tile.top + tile.height / 2;
  let top = tileCenterY - preview.height / 2;
  top = Math.max(margin, Math.min(top, viewport.height - margin - preview.height));
  return { left, top };
}

/** 悬停触发延迟：约 0.5s，避免快速扫过网格时闪烁/抢解码。 */
export const HOVER_DELAY_MS = 500;
