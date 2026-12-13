import type { CropRect, EditParams } from "./api";

/** 非破坏编辑参数前端逻辑（与后端 edit.rs 管线/预设保持一致）。 */

export const DEFAULT_EDIT: EditParams = {
  rotate: 0,
  flipH: false,
  flipV: false,
  crop: null,
  straighten: 0,
  exposure: 0,
  contrast: 0,
  saturation: 0,
  temperature: 0,
  filter: "none",
};

export const FILTER_PRESETS: { value: string; label: string }[] = [
  { value: "none", label: "原图" },
  { value: "vivid", label: "鲜艳" },
  { value: "warm", label: "暖阳" },
  { value: "cool", label: "清冷" },
  { value: "mono", label: "黑白" },
  { value: "fade", label: "褪色" },
  { value: "dramatic", label: "戏剧" },
];

/** 与后端 filter_delta 相同：(exposure, contrast, saturation, temperature)。 */
export function filterDelta(filter: string): [number, number, number, number] {
  switch (filter) {
    case "vivid": return [0, 0.1, 0.35, 0];
    case "warm": return [0.05, 0, 0.1, 0.45];
    case "cool": return [0, 0.05, 0.05, -0.45];
    case "mono": return [0, 0.1, -1, 0];
    case "fade": return [0.15, -0.25, -0.3, 0.1];
    case "dramatic": return [-0.1, 0.35, 0.15, 0];
    default: return [0, 0, 0, 0];
  }
}

export function parseEdit(editJson: string | null | undefined): EditParams {
  if (!editJson) return { ...DEFAULT_EDIT };
  try {
    const p = JSON.parse(editJson) as Partial<EditParams>;
    return { ...DEFAULT_EDIT, ...p, crop: p.crop ?? null };
  } catch {
    return { ...DEFAULT_EDIT };
  }
}

export function isIdentityEdit(p: EditParams): boolean {
  return (
    p.rotate % 360 === 0 && !p.flipH && !p.flipV && !p.crop &&
    p.straighten === 0 && p.exposure === 0 && p.contrast === 0 &&
    p.saturation === 0 && p.temperature === 0 && p.filter === "none"
  );
}

/**
 * 滑杆实时预览的 CSS filter 近似：曝光/对比/饱和与后端公式一致，
 * 色温用 sepia/hue 近似（后端为红蓝通道增益），保存后以后端渲染为准。
 */
export function cssFilter(p: EditParams): string {
  const [fe, fc, fs, ft] = filterDelta(p.filter);
  const brightness = Math.pow(2, p.exposure + fe);
  const contrast = 1 + Math.max(-1, Math.min(1, p.contrast + fc));
  const saturate = 1 + Math.max(-1, Math.min(1, p.saturation + fs));
  const temp = Math.max(-1, Math.min(1, p.temperature + ft));
  const tempCss = temp > 0
    ? ` sepia(${(temp * 0.35).toFixed(3)})`
    : temp < 0
      ? ` hue-rotate(${(-temp * 12).toFixed(1)}deg)`
      : "";
  return `brightness(${brightness.toFixed(3)}) contrast(${contrast.toFixed(3)}) saturate(${saturate.toFixed(3)})${tempCss}`;
}

/** 居中裁剪到目标宽高比（归一化坐标）；aspect=null 表示自由/无裁剪。 */
export function cropForAspect(imgW: number, imgH: number, aspect: number | null): CropRect | null {
  if (!aspect || imgW <= 0 || imgH <= 0) return null;
  const imgAspect = imgW / imgH;
  if (Math.abs(imgAspect - aspect) < 0.01) return null;
  if (imgAspect > aspect) {
    const w = aspect / imgAspect;
    return { x: (1 - w) / 2, y: 0, w, h: 1 };
  }
  const h = imgAspect / aspect;
  return { x: 0, y: (1 - h) / 2, w: 1, h };
}

export const CROP_PRESETS: { label: string; aspect: number | null }[] = [
  { label: "自由", aspect: null },
  { label: "1:1", aspect: 1 },
  { label: "4:3", aspect: 4 / 3 },
  { label: "3:2", aspect: 3 / 2 },
  { label: "16:9", aspect: 16 / 9 },
  { label: "3:4", aspect: 3 / 4 },
  { label: "9:16", aspect: 9 / 16 },
];

/** 编辑参数短哈希：缩略图 URL 缓存失效（同路径文件已重渲染）。 */
export function editCacheKey(editJson: string | null | undefined): string {
  if (!editJson) return "";
  let h = 5381;
  for (let i = 0; i < editJson.length; i++) h = ((h << 5) + h + editJson.charCodeAt(i)) >>> 0;
  return h.toString(36);
}
