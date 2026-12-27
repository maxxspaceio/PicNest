import { invoke } from "@tauri-apps/api/core";
import { convertFileSrc } from "@tauri-apps/api/core";
import { editCacheKey } from "./edit";

/** Re-exported so views can build thumbnail URLs from absolute paths. */
export { convertFileSrc };

// ---------- Types (must match CONTRACT.md exactly) ----------

export interface Asset {
  id: number;
  path: string;
  filename: string;
  format: string;
  kind: "image" | "video" | "other";
  size: number;
  width: number;
  height: number;
  duration: number; // seconds, 0 for images
  taken_at: string | null;
  created_at: string;
  rating: number; // 0-5
  favorite: boolean;
  color: string | null; // red|orange|green|blue|purple|null
  sha256: string | null;
  phash: string | null;
  ai_tags: string[];
  exif: Record<string, string>;
  thumb_small: string | null;
  thumb_large: string | null; // absolute paths, use convertFileSrc
  missing: boolean;
  deleted_at: string | null;
  ocr_text: string | null; // OCR 识别文本（已脱敏）；null=未索引
  semantic_score: number | null; // 语义补充结果相似度，精确命中为 null
  hidden: boolean;
  caption: string | null;
  edit_json: string | null; // 非破坏编辑参数 JSON；null=未编辑
  edited_preview: string | null; // 查看器编辑预览图绝对路径
  lat: number | null; // EXIF GPS 纬度（南为负）
  lon: number | null; // EXIF GPS 经度（西为负）
  place_name: string | null; // 离线粗粒度地点名（内置城市表）
  is_screenshot: boolean; // 截屏集合成员（启发式判定或手动标记）
  ai_tag_source: string; // zero_shot 模型 / heuristic_final 启发式 / manual 人工 / '' 未分类
  is_pet: boolean; // 宠物集合成员（AI 判定或手动加入）
  pet_label: string | null; // AI 判定标签（猫/狗/…）；手动加入为 null
}

export interface PetStatus {
  model_available: boolean;
  count: number;
  ai_count: number;
  manual_count: number;
  excluded_count: number;
  indexed: number;
  total_images: number;
  note: string;
}

export interface Memory {
  key: string;
  title: string;
  kind: string; // trip | memory
  start_at: string;
  end_at: string;
  count: number;
  cover_asset_id: number | null;
  cover_thumb_small: string | null;
  place_name: string | null;
  asset_ids: number[];
}

export interface Place {
  key: string;
  name: string;
  lat: number;
  lon: number;
  count: number;
  cover_asset_id: number | null;
  cover_thumb_small: string | null;
  asset_ids: number[];
}

export interface CropRect { x: number; y: number; w: number; h: number }

/** 非破坏编辑参数（后端 edit::EditParams，camelCase）。 */
export interface EditParams {
  rotate: number; // 0|90|180|270 顺时针
  flipH: boolean;
  flipV: boolean;
  crop: CropRect | null; // 归一化坐标
  straighten: number; // -15..15 度
  exposure: number; // -2..2 EV
  contrast: number; // -1..1
  saturation: number; // -1..1
  temperature: number; // -1 冷..1 暖
  filter: string; // none|vivid|warm|cool|mono|fade|dramatic
}

export interface BatchEditResult { updated: number; errors: string[] }

export interface Tag {
  id: number;
  name: string;
  color: string;
}

export interface Person {
  id: number;
  name: string;
  face_count: number;
  cover_asset_id: number | null;
}

export interface Face {
  id: number;
  asset_id: number;
  person_id: number | null;
  bbox: string;
  confidence: number;
  ignored: boolean;
  removed_person_id: number | null;
}

export interface AssetPerson {
  face_id: number;
  person_id: number | null;
  person_name: string | null;
  bbox: string;
  confidence: number;
}

export interface RemoveFacesResult {
  removed: number;
  errors: string[];
}

export interface DuplicateGroup {
  group_id: string;
  kind: string;
  similarity: number;
  asset_ids: number[];
}

export interface AiTagCount {
  name: string;
  count: number;
}

export interface Album {
  id: number;
  name: string;
  created_at: string;
  asset_count: number;
  cover_asset_id: number | null;
  cover_thumb_small: string | null;
}

export interface SmartFolder {
  id: number;
  name: string;
  rules: string; // JSON string
}

export interface LibraryStats {
  total: number;
  images: number;
  videos: number;
  total_size: number;
  duplicates: number;
  tags: number;
  persons: number;
  scanned: number;
  recently_deleted: number;
  hidden: number;
  screenshots: number;
  selfies: number;
  portraits: number;
  panoramas: number;
  animated: number;
  pets: number;
  favorites: number;
}

export interface AiStatus {
  clip_available: boolean;
  face_available: boolean;
  clip_path: string | null;
  face_path: string | null;
  ffmpeg_available: boolean;
  models_dir: string;
  note: string;
}

export interface ScanProgress {
  phase: string;
  done: number;
  total: number;
  added: number;
  updated: number;
  skipped: number;
  running: boolean;
}

export interface AssetFilter {
  query?: string | null;
  tag_id?: number | null;
  rating?: number | null;
  favorite?: boolean | null;
  kind?: string | null;
  min_size?: number | null;
  max_size?: number | null;
  date_from?: string | null;
  date_to?: string | null;
  min_duration?: number | null;
  max_duration?: number | null;
  person_id?: number | null;
  smart_folder_id?: number | null;
  deleted_only?: boolean | null;
  ai_tag?: string | null;
  album_id?: number | null;
  collection?: string | null;
  ids?: number[] | null; // 限定 id 集合（地点/回忆网格）
  /** 组合筛选 chips 多值字段（后端逐值 AND，与单值字段并存同样 AND）。 */
  tag_ids?: number[] | null;
  ai_tags?: string[] | null;
  album_ids?: number[] | null;
  person_ids?: number[] | null;
  /** 颜色标记筛选：red|orange|green|blue|purple，省略/null 表示不限（后端 AssetFilter.color）。 */
  color?: string | null;
  sort?: string | null;
  offset?: number;
  limit?: number;
  /** 语义搜索显示全部候选（按相关度排序）；省略/false 只显示相关度截断后的匹配。 */
  semantic_all?: boolean;
}

export interface TimeBucket {
  month: string; // YYYY-MM
  count: number;
}

export interface ImportResult {
  scanned: number;
  added: number;
  updated: number;
  skipped: number;
  errors: string[];
}

export interface ClassifyResult {
  classified: number;
  used_clip: boolean;
  fallback: boolean;
  message: string;
}

export interface DetectFacesResult {
  faces: number;
  used_model: boolean;
  message: string;
}

export interface OcrStatus {
  model_available: boolean;
  indexed: number;
  total_images: number;
  note: string;
}

export interface OcrIndexResult {
  indexed: number;
  with_text: number;
  skipped: number;
  errors: string[];
  message: string;
}

export interface SemanticStatus {
  model_available: boolean;
  indexed: number;
  total_images: number;
  note: string;
}

export interface SemanticIndexResult {
  indexed: number;
  errors: string[];
  message: string;
}

export interface DownloadModelResult {
  ok: boolean;
  message: string;
}

export interface IndexQueueStatus {
  state: string; // idle | running | paused
  current: string;
  current_kind: string; // ocr | semantic | faces | classify | ""
  done: number;
  total: number;
  pending_ocr: number;
  pending_semantic: number;
  pending_faces: number;
  pending_classify: number;
  last_message: string;
}

/** 后台长任务进度（get_task_progress）；kind 见 cancelTask。 */
export interface TaskProgress {
  kind: string; // scan | download | classify | faces | ocr | semantic | duplicates | batch | xmp | export
  label: string;
  phase: string;
  done: number;
  total: number; // 0 = 总量未知（下载未拿到 Content-Length 等）
  running: boolean;
  cancelled: boolean;
  message: string;
}

export interface BatchMoveResult {
  moved: number;
  errors: string[];
}

export interface BatchRenameResult {
  renamed: number;
  errors: string[];
}

export interface BatchDeleteResult {
  deleted: number;
  errors: string[];
}

export interface RestoreResult {
  restored: number;
  errors: string[];
}

export interface WriteXmpResult {
  written: number;
  errors: string[];
}

export interface ExportResult {
  ok: boolean;
  message: string;
}

// ---------- Invoke wrappers (command names must match CONTRACT.md) ----------

export const api = {
  getLibraryStats: () => invoke<LibraryStats>("get_library_stats"),
  listAssets: (filter: AssetFilter) =>
    invoke<{ items: Asset[]; total: number; semantic_hidden: number }>("list_assets", { filter }),
  listAssetIds: (filter: AssetFilter) =>
    invoke<number[]>("list_asset_ids", { filter }),
  listTimeBuckets: (filter: AssetFilter) =>
    invoke<TimeBucket[]>("list_time_buckets", { filter }),
  getAsset: (id: number) => invoke<Asset>("get_asset", { id }),
  importFolders: (paths: string[]) =>
    invoke<ImportResult>("import_folders", { paths }),
  classifyImportPaths: (paths: string[]) =>
    invoke<{ accepted: string[]; rejected: string[] }>("classify_import_paths", { paths }),
  getScanProgress: () => invoke<ScanProgress>("get_scan_progress"),

  listTags: () => invoke<Tag[]>("list_tags"),
  listAiTags: () => invoke<AiTagCount[]>("list_ai_tags"),
  createTag: (name: string, color: string) =>
    invoke<Tag>("create_tag", { name, color }),
  deleteTag: (id: number) => invoke<boolean>("delete_tag", { id }),
  setRating: (id: number, rating: number) =>
    invoke<boolean>("set_rating", { id, rating }),
  setFavorite: (id: number, favorite: boolean) =>
    invoke<boolean>("set_favorite", { id, favorite }),
  setColor: (id: number, color: string | null) =>
    invoke<boolean>("set_color", { id, color }),
  setHidden: (ids: number[], hidden: boolean) =>
    invoke<number>("set_hidden", { ids, hidden }),
  setCaption: (id: number, caption: string | null) =>
    invoke<boolean>("set_caption", { id, caption }),
  setTakenAt: (ids: number[], taken_at: string | null) =>
    invoke<number>("set_taken_at", { ids, takenAt: taken_at }),
  addTagsToAsset: (id: number, tag_ids: number[]) =>
    invoke<boolean>("add_tags_to_asset", { id, tagIds: tag_ids }),
  removeTagFromAsset: (id: number, tag_id: number) =>
    invoke<boolean>("remove_tag_from_asset", { id, tagId: tag_id }),
  listAssetTags: (id: number) =>
    invoke<Tag[]>("list_asset_tags", { id }),

  batchTag: (ids: number[], tag_ids: number[]) =>
    invoke<number>("batch_tag", { ids, tagIds: tag_ids }),
  batchMove: (ids: number[], dest_dir: string) =>
    invoke<BatchMoveResult>("batch_move", { ids, destDir: dest_dir }),
  batchRename: (ids: number[], pattern: string) =>
    invoke<BatchRenameResult>("batch_rename", { ids, pattern }),
  batchDelete: (ids: number[]) =>
    invoke<BatchDeleteResult>("batch_delete", { ids }),
  restoreDeleted: (ids: number[]) =>
    invoke<RestoreResult>("restore_deleted", { ids }),
  permanentDelete: (ids: number[]) =>
    invoke<BatchDeleteResult>("permanent_delete", { ids }),
  emptyRecentlyDeleted: () =>
    invoke<BatchDeleteResult>("empty_recently_deleted"),

  findDuplicates: () => invoke<DuplicateGroup[]>("find_duplicates"),

  listSmartFolders: () => invoke<SmartFolder[]>("list_smart_folders"),
  updateSmartFolder: (id: number, name: string, rules: string) =>
    invoke<boolean>("update_smart_folder", { id, name, rules }),
  getAssetPaths: (ids: number[]) => invoke<string[]>("get_asset_paths", { ids }),
  createSmartFolder: (name: string, rules: string) =>
    invoke<SmartFolder>("create_smart_folder", { name, rules }),
  deleteSmartFolder: (id: number) =>
    invoke<boolean>("delete_smart_folder", { id }),

  getAiStatus: () => invoke<AiStatus>("get_ai_status"),
  downloadModel: (kind: string) =>
    invoke<DownloadModelResult>("download_model", { kind }),
  classifyAssets: (ids?: number[] | null) =>
    invoke<ClassifyResult>("classify_assets", { ids: ids ?? null }),
  detectFaces: (ids?: number[] | null) =>
    invoke<DetectFacesResult>("detect_faces", { ids: ids ?? null }),

  listPersons: () => invoke<Person[]>("list_persons"),
  renamePerson: (id: number, name: string) =>
    invoke<boolean>("rename_person", { id, name }),
  mergePersons: (source_id: number, target_id: number) =>
    invoke<boolean>("merge_persons", { sourceId: source_id, targetId: target_id }),
  splitPerson: (person_id: number, face_ids: number[]) =>
    invoke<number>("split_person", { personId: person_id, faceIds: face_ids }),
  searchPersonAssets: (person_id: number) =>
    invoke<Asset[]>("search_person_assets", { personId: person_id }),
  listFaces: () => invoke<Face[]>("list_faces"),
  removeFromPerson: (person_id: number, asset_ids: number[]) =>
    invoke<RemoveFacesResult>("remove_from_person", { personId: person_id, assetIds: asset_ids }),
  listAssetPersons: (asset_id: number) =>
    invoke<AssetPerson[]>("list_asset_persons", { assetId: asset_id }),
  assignFaceToPerson: (face_id: number, person_id: number) =>
    invoke<boolean>("assign_face_to_person", { faceId: face_id, personId: person_id }),

  writeXmp: (ids: number[]) => invoke<WriteXmpResult>("write_xmp", { ids }),
  exportLibrary: (path: string) =>
    invoke<ExportResult>("export_library", { path }),
  backupLibrary: (path: string) =>
    invoke<ExportResult>("backup_library", { path }),
  openInFolder: (id: number) => invoke<boolean>("open_in_folder", { id }),
  openFile: (id: number) => invoke<boolean>("open_file", { id }),

  getFolders: () => invoke<string[]>("get_folders"),
  addFolder: (path: string) => invoke<boolean>("add_folder", { path }),
  removeFolder: (path: string) =>
    invoke<boolean>("remove_folder", { path }),
  saveAiLabels: (labels: string[]) =>
    invoke<boolean>("save_ai_labels", { labels }),
  getOcrStatus: () => invoke<OcrStatus>("get_ocr_status"),
  runOcrIndex: (ids?: number[] | null) =>
    invoke<OcrIndexResult>("run_ocr_index", { ids: ids ?? null }),
  clearOcrIndex: () => invoke<number>("clear_ocr_index"),
  listAlbums: () => invoke<Album[]>("list_albums"),
  listAssetAlbums: (id: number) => invoke<Album[]>("list_asset_albums", { id }),
  createAlbum: (name: string) => invoke<Album>("create_album", { name }),
  renameAlbum: (id: number, name: string) => invoke<boolean>("rename_album", { id, name }),
  deleteAlbum: (id: number) => invoke<boolean>("delete_album", { id }),
  addToAlbum: (album_id: number, asset_ids: number[]) =>
    invoke<number>("add_to_album", { albumId: album_id, assetIds: asset_ids }),
  removeFromAlbum: (album_id: number, asset_ids: number[]) =>
    invoke<number>("remove_from_album", { albumId: album_id, assetIds: asset_ids }),
  getSemanticStatus: () => invoke<SemanticStatus>("get_semantic_status"),
  runSemanticIndex: (ids?: number[] | null) =>
    invoke<SemanticIndexResult>("run_semantic_index", { ids: ids ?? null }),
  clearSemanticIndex: () => invoke<number>("clear_semantic_index"),
  getIndexQueueStatus: () => invoke<IndexQueueStatus>("get_index_queue_status"),
  enqueueIndexQueue: () => invoke<boolean>("enqueue_index_queue"),
  setIndexQueuePaused: (paused: boolean) =>
    invoke<boolean>("set_index_queue_paused", { paused }),
  getTaskProgress: () => invoke<TaskProgress[]>("get_task_progress"),
  /** 取消长任务：kind 同 TaskProgress.kind，或 "index_queue" 取消整个自动索引轮次。返回是否有任务被取消。 */
  cancelTask: (kind: string) => invoke<boolean>("cancel_task", { kind }),
  setAssetEdit: (id: number, edit: EditParams | null) =>
    invoke<boolean>("set_asset_edit", { id, edit }),
  batchSetAssetEdit: (ids: number[], edit: EditParams | null) =>
    invoke<BatchEditResult>("batch_set_asset_edit", { ids, edit }),
  listPlaces: () => invoke<Place[]>("list_places"),
  listMemories: () =>
    invoke<{ memories: Memory[]; hidden_count: number }>("list_memories"),
  hideMemory: (key: string) => invoke<boolean>("hide_memory", { key }),
  unhideAllMemories: () => invoke<number>("unhide_all_memories"),
  duplicateRecommendation: (ids: number[]) =>
    invoke<{ keep_id: number; scores: { id: number; score: number; reasons: string[] }[] }>(
      "duplicate_recommendation", { ids }),
  mergeDuplicates: (keepId: number, mergeIds: number[]) =>
    invoke<{ merged: number; errors: string[] }>("merge_duplicates", { keepId, mergeIds }),
  listPersonSuggestions: () =>
    invoke<PersonSuggestion[]>("list_person_suggestions"),
  dismissPersonSuggestion: (personA: number, personB: number) =>
    invoke<boolean>("dismiss_person_suggestion", { personA, personB }),
  setPersonCover: (personId: number, assetId: number) =>
    invoke<boolean>("set_person_cover", { personId, assetId }),
  exportAssets: (ids: number[], destDir: string, options: ExportOptions) =>
    invoke<ExportReport>("export_assets", { ids, destDir, options }),
  getPetStatus: () => invoke<PetStatus>("get_pet_status"),
  refreshPets: () => invoke<PetStatus>("refresh_pets"),
  setPetMembership: (ids: number[], member: boolean) =>
    invoke<number>("set_pet_membership", { ids, member }),
  setScreenshotMembership: (ids: number[], member: boolean) =>
    invoke<number>("set_screenshot_membership", { ids, member }),
  setAiTags: (id: number, tags: string[]) =>
    invoke<boolean>("set_ai_tags", { id, tags }),
};

export interface ExportOptions {
  format: string; // jpeg | png | original
  maxDimension: number | null;
  quality: number;
  stripLocation: boolean;
  applyEdit: boolean;
  conflict: string; // rename | skip
  includeHidden: boolean;
}

export interface ExportReport {
  exported: number;
  skipped: number;
  renamed: number;
  errors: string[];
  notes: string[];
  dest_dir: string;
}

export interface PersonSuggestion {
  person_a: number;
  name_a: string;
  count_a: number;
  cover_a: number | null;
  person_b: number;
  name_b: string;
  count_b: number;
  cover_b: number | null;
  similarity: number;
}

export function safeSetItem(key: string, value: string): void {
  try { localStorage.setItem(key, value); } catch { /* 存储不可用时静默 */ }
}

// ---------- Helpers ----------

export const DEFAULT_AI_LABELS = [
  "风景",
  "人像",
  "美食",
  "建筑",
  "截图",
  "文档",
  "动物",
  "夜景",
  "植物",
  "车辆",
];

export function loadAiLabels(): string[] {
  try {
    const raw = localStorage.getItem("picnest.ai_labels");
    if (!raw) return [...DEFAULT_AI_LABELS];
    const parsed = JSON.parse(raw) as unknown;
    if (Array.isArray(parsed) && parsed.every((x) => typeof x === "string")) {
      return parsed.length > 0 ? parsed : [...DEFAULT_AI_LABELS];
    }
    return [...DEFAULT_AI_LABELS];
  } catch {
    return [...DEFAULT_AI_LABELS];
  }
}

export function saveAiLabelsLocal(labels: string[]) {
  safeSetItem("picnest.ai_labels", JSON.stringify(labels));
}

/** Thumbnail URL for grid / preview; falls back to the original file path. */
export function thumbUrl(asset: Asset, large = false): string | null {
  const p = large ? asset.thumb_large ?? asset.thumb_small : asset.thumb_small;
  if (p) {
    const url = convertFileSrc(p);
    // 编辑后缩略图同路径重渲染：带参数哈希破 WebView 缓存
    return asset.edit_json ? `${url}?v=${editCacheKey(asset.edit_json)}` : url;
  }
  return convertFileSrc(asset.path);
}

// 格式化纯逻辑在 format.ts（可单测），此处转出保持既有 import 路径。
export { formatSize, formatDuration, parseUtcNaive, formatUtcDate, formatDate } from "./format";
