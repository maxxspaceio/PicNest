/** 颜色标记的唯一定义：值与后端 Asset.color / AssetFilter.color 约定一致。 */

export interface ColorMark {
  value: string;
  label: string;
  hex: string;
}

export const COLOR_MARKS: ColorMark[] = [
  { value: "red", label: "红", hex: "#FF3B30" },
  { value: "orange", label: "橙", hex: "#FF9500" },
  { value: "green", label: "绿", hex: "#34C759" },
  { value: "blue", label: "蓝", hex: "#007AFF" },
  { value: "purple", label: "紫", hex: "#AF52DE" },
];

export function colorMark(value: string | null | undefined): ColorMark | null {
  if (!value) return null;
  return COLOR_MARKS.find((c) => c.value === value) ?? null;
}

export function isColorMarkValue(value: string): boolean {
  return COLOR_MARKS.some((c) => c.value === value);
}
