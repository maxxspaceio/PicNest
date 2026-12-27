/** 纯格式化逻辑（无 Tauri 依赖，可单测）。api.ts 转出以保持既有 import 路径。 */

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024)
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  if (bytes < 1024 * 1024 * 1024 * 1024)
    return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
  // 目标库规模 1TB：无 TB 档会显示「1024.00 GB」，与用户对容量的认知不符。
  return `${(bytes / 1024 / 1024 / 1024 / 1024).toFixed(2)} TB`;
}

export function formatDuration(sec: number): string {
  if (!sec || sec <= 0) return "";
  // 先四舍五入到整秒再拆分，避免 59.6 秒显示成 0:60。
  const total = Math.round(sec);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  // 超 1 小时用 h:mm:ss（Apple Photos 口径），避免「61:01」被误读。
  if (h > 0) return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  return `${m}:${String(s).padStart(2, "0")}`;
}

/** 后端 created_at/deleted_at 是 UTC 裸字符串，按 UTC 解析再转本地显示。 */
export function parseUtcNaive(iso: string): Date {
  return new Date(/Z$|[+-]\d{2}:?\d{2}$/.test(iso) ? iso : `${iso}Z`);
}

export function formatUtcDate(iso: string | null): string {
  if (!iso) return "—";
  const d = parseUtcNaive(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString("zh-CN", { hour12: false });
}

export function formatDate(iso: string | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString("zh-CN", { hour12: false });
}
