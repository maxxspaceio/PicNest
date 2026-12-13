# PicNest — Frontend <-> Rust 契约（唯一接口定义，A/B 两 agent 都以此为准）

库数据目录（运行时决定，默认 Tauri app_data_dir/picnest）：
- `library.db` SQLite WAL，`thumbs/small/<id>.jpg` (256px), `thumbs/large/<id>.jpg` (1024px)
- `models/` ONNX 模型目录，`exports/` 备份目录

## Asset JSON（Rust -> TS）
```ts
interface Asset {
  id: number; path: string; filename: string; format: string; // jpg/png/mp4/...
  kind: "image" | "video" | "other";
  size: number; width: number; height: number; duration: number; // 秒，图片为 0
  taken_at: string | null; created_at: string; rating: number; // 0-5
  favorite: boolean; color: string | null; // red|orange|green|blue|purple|null
  sha256: string | null; phash: string | null;
  ai_tags: string[]; exif: Record<string,string>;
  thumb_small: string | null; thumb_large: string | null; // 绝对路径，前端用 convertFileSrc
  missing: boolean;
}
interface Tag { id:number; name:string; color:string }
interface Person { id:number; name:string; face_count:number; cover_asset_id:number|null }
interface Face { id:number; asset_id:number; person_id:number|null; bbox:string; confidence:number }
interface DuplicateGroup { group_id:string; kind:string; similarity:number; asset_ids:number[] }
interface SmartFolder { id:number; name:string; rules:string; } // rules 为 JSON 字符串
interface LibraryStats { total:number; images:number; videos:number; total_size:number; duplicates:number; tags:number; persons:number; scanned:number }
interface AiStatus { clip_available:boolean; face_available:boolean; clip_path:string|null; face_path:string|null; ffmpeg_available:boolean; models_dir:string; note:string }
interface ScanProgress { phase:string; done:number; total:number; added:number; updated:number; skipped:number; running:boolean }
```

## Tauri Commands（invoke 名称，必须完全一致）
- `get_library_stats() -> LibraryStats`
- `list_assets(filter: AssetFilter) -> { items: Asset[], total: number }`
  AssetFilter: `{ query?: string|null, tag_id?: number|null, rating?: number|null, favorite?: boolean|null, kind?: string|null, min_size?: number|null, max_size?: number|null, date_from?: string|null, date_to?: string|null, min_duration?: number|null, max_duration?: number|null, person_id?: number|null, smart_folder_id?: number|null, sort?: string|null, offset?: number, limit?: number }`
- `get_asset(id: number) -> Asset`
- `import_folders(paths: string[]) -> { scanned:number, added:number, updated:number, skipped:number, errors:string[] }`（同步跑全量扫描+缩略图+哈希；内部批量事务每500条提交；后台队列限速 CPU核数-1）
- `get_scan_progress() -> ScanProgress`
- `list_tags() -> Tag[]`
- `create_tag(name: string, color: string) -> Tag`
- `delete_tag(id: number) -> boolean`
- `set_rating(id: number, rating: number) -> boolean`
- `set_favorite(id: number, favorite: boolean) -> boolean`
- `set_color(id: number, color: string|null) -> boolean`
- `add_tags_to_asset(id: number, tag_ids: number[]) -> boolean`
- `remove_tag_from_asset(id: number, tag_id: number) -> boolean`
- `list_asset_tags(id: number) -> Tag[]`（查询某素材已挂标签）
- `batch_tag(ids: number[], tag_ids: number[]) -> number`（返回成功数）
- `batch_move(ids: number[], dest_dir: string) -> { moved:number, errors:string[] }`
- `batch_rename(ids: number[], pattern: string) -> { renamed:number, errors:string[] }`（pattern 含 {n} 序号、{name} 原名、{date} 拍摄日期）
- `batch_delete(ids: number[]) -> { deleted:number, errors:string[] }`（移到系统回收站，用 trash crate；失败则返回错误不硬删）
- `find_duplicates() -> DuplicateGroup[]`（SHA256 精确 + pHash 汉明距离<=8 近似）
- `list_smart_folders() -> SmartFolder[]`
- `create_smart_folder(name: string, rules: string) -> SmartFolder`
- `delete_smart_folder(id: number) -> boolean`
- `get_ai_status() -> AiStatus`
- `download_model(kind: string) -> { ok:boolean, message:string }`（kind=clip|face；从 HuggingFace 下载到 models/；失败返回 ok:false+原因，不谎报成功）
- `classify_assets(ids?: number[]|null) -> { classified:number, used_clip:boolean, fallback:boolean, message:string }`
  - 有 CLIP 模型时用 ort 真跑；无模型时用本地启发式 fallback（EXIF/文件名/尺寸/长宽比），并在返回中明确 fallback:true，UI 必须显示“启发式分类，非 CLIP”
- `detect_faces(ids?: number[]|null) -> { faces:number, used_model:boolean, message:string }`
  - 无人脸模型时返回 faces:0, used_model:false，UI 显示“模型未下载”；绝不编造人脸
- `list_persons() -> Person[]`
- `rename_person(id: number, name: string) -> boolean`
- `merge_persons(source_id: number, target_id: number) -> boolean`
- `split_person(person_id: number, face_ids: number[]) -> number`（把指定 faces 拆为新人物，返回新人物 id）
- `search_person_assets(person_id: number) -> Asset[]`
- `write_xmp(ids: number[]) -> { written:number, errors:string[] }`（写 <path>.xmp sidecar，含标签/评分/描述）
- `export_library(path: string) -> { ok:boolean, message:string }`（导出 library.db + 元数据 JSON）
- `backup_library(path: string) -> { ok:boolean, message:string }`
- `open_in_folder(id: number) -> boolean`（用系统文件管理器打开所在文件夹并选中文件，失败返回 false）
- `get_folders() -> string[]`
- `add_folder(path: string) -> boolean`
- `remove_folder(path: string) -> boolean`
- `list_faces() -> Face[]`

## 内置 AI 标签词表（classify 用）
风景/人像/美食/建筑/截图/文档/动物/夜景/植物/车辆
自定义词表：前端设置页可编辑，存 localStorage `picnest.ai_labels`，classify 时把词表传给后端？简化：后端读 `models/ai_labels.json`（若存在），前端保存词表时调用 `save_ai_labels(labels: string[]) -> boolean`；后端 classify 优先读该文件。

## 前端路由/视图（单页，左侧栏切换）
全部/图片/视频/收藏/按标签/按人物/重复/智能文件夹/设置（AI模型状态、词表、缓存清理）
详情面板右侧：EXIF、尺寸、路径、打开所在文件夹、标签编辑、评分、AI标签
批量栏：选中后出现，批量打标签/移动/重命名/删除（删除需 confirm）

## 性能约束
- list_assets 默认 limit 200，offset 分页；网格虚拟化（只渲染可视行）
- 导入批量事务 500 条/提交；缩略图 rayon 线程池，线程数 = CPU核数-1（最少1）
- 视频：ffprobe 取时长/分辨率；缩略图只取首帧；去重只用关键帧 phash（首帧+中间帧），不全帧

## OCR 文字搜索（2026-12-10 追加）
- Asset 增加 `ocr_text: string|null`（已脱敏；null=未索引）
- `download_model(kind)` kind 增加 `ocr`（PP-OCRv4 检测+识别+字典三件套，约 15.6MB，HuggingFace webnn/PP-OCRv4-ONNX）
- `get_ocr_status() -> { model_available, indexed, total_images, note }`
- `run_ocr_index(ids?: number[]|null) -> { indexed, with_text, skipped, errors, message }`（增量：只处理 ocr_text IS NULL；进度走 get_scan_progress，phase="OCR 索引"）
- `clear_ocr_index() -> number`
- 顶部搜索 query 同时匹配 ocr_text

## 相簿（2026-12-10 追加）
- `list_albums() -> Album[]`（含 asset_count 与封面 cover_asset_id/cover_thumb_small）
- `create_album(name) / rename_album(id,name) / delete_album(id)`（删相簿不删照片）
- `add_to_album(album_id, asset_ids) -> number / remove_from_album(album_id, asset_ids) -> number`
- AssetFilter 增加 `album_id`

## 语义搜索（2026-12-10 追加）
- Asset 增加 `semantic_score: number|null`（语义补充结果相似度）
- `download_model(kind)` kind 增加 `cnclip`（Chinese-CLIP 量化模型+词表，约 190.8MB，HuggingFace Xenova/chinese-clip-vit-base-patch16）
- `get_semantic_status() / run_semantic_index(ids?) / clear_semantic_index()`
- 顶部搜索：精确命中（文件名/路径/AI标签/OCR）在前，语义结果按相似度补充在后；搜索框麦克风走 WebView 语音识别，不可用时提示 Win+H

## 长任务异步化与取消（2026-12-13 追加）
- 长任务/批量/大查询 command 改 async + spawn_blocking（invoke 签名与返回不变）：import_folders、download_model、classify_assets、detect_faces、run_ocr_index、run_semantic_index、find_duplicates、batch_move/batch_rename/batch_delete/restore_deleted/permanent_delete/empty_recently_deleted、write_xmp、export_library/backup_library，及 list_*/get_library_stats/get_index_queue_status 等查询与批量标记。单行小写（评分/收藏/颜色/说明/标签/相簿改名等）保持同步，保快速连续编辑的顺序。
- `get_task_progress() -> TaskProgress[]`：{ kind, label, phase, done, total(0=未知), running, cancelled, message }；kind = scan|download|classify|faces|ocr|semantic|duplicates|batch|xmp|export。
- `cancel_task(kind) -> boolean`：协作式取消（kind 同上，或 "index_queue" 取消整个自动索引轮次）。已处理项保留落库，未处理项不标记已索引，可断点续跑；下载取消保留 .download 断点；扫描取消注销本次新注册文件夹且不标 missing。返回是否有运行中任务被取消。
- 同类任务互斥：手动任务与自动索引同类不双跑（手动点击返回「已在运行」提示，队列等待手动任务结束）。不同类可并发，模型 Session 全进程缓存复用（指纹变化/下载完成失效重载）。
- 自动索引触发：启动、导入完成、watcher 新文件/对账、模型下载完成、设置页手动入队；暂停/取消在单张粒度生效。IndexQueueStatus 增加 `current_kind`。

## 非破坏编辑（批次C-1 追加）
- Asset 增加 `edit_json: string|null`（编辑参数 JSON）、`edited_preview: string|null`（查看器编辑预览图路径，2048px 上限）。
- `set_asset_edit(id, edit: EditParams|null) -> boolean`：edit=null 或恒等参数=还原原图；先按参数重渲染缩略图两档+编辑预览成功才落库，原图永不动。
- `batch_set_asset_edit(ids, edit) -> { updated, errors }`：同一调整批量应用（视频逐项报错跳过）。
- EditParams（camelCase）：`{ rotate:0|90|180|270, flipH, flipV, crop:{x,y,w,h}|null（归一化）, straighten:-15..15, exposure:-2..2, contrast/saturation/temperature:-1..1, filter:none|vivid|warm|cool|mono|fade|dramatic }`。管线：旋转/翻转->水平校正（内切裁剪）->裁剪->色彩；重扫缩略图按 edit_json 渲染不丢失。

## 地点（批次C-2 追加）
- Asset 增加 `lat/lon: number|null`（EXIF GPS 十进制度）、`place_name: string|null`（离线粗粒度命名）。
- `list_places() -> Place[]`：`{ key, name, lat, lon, count, cover_asset_id, cover_thumb_small, asset_ids }`，30km 半径贪心聚类，隐藏/已删除不计入；首次调用回填旧库 GPS（gps_checked 标记，不重复读文件）。命名为内置约 70 城坐标表最近城市匹配（80km 内），不联网逆地理。
- AssetFilter 增加 `ids?: number[]`（限定 id 集合，地点/回忆点进网格；隐藏排除规则不变）。

## 回忆/旅行（批次C-3 追加）
- `list_memories() -> { memories: Memory[], hidden_count }`：Memory=`{key,title,kind:trip|memory,start_at,end_at,count,cover_asset_id,cover_thumb_small,place_name,asset_ids}`。分段：时间间隔>72h 或地点跳变>150km 且间隔>12h 切分，每段>=3 项；有 GPS（过半）且跨度>=20h 为旅行；无 GPS 按时间簇。封面：收藏>评分>分辨率。隐藏/已删除不计入。
- `hide_memory(key) -> boolean` / `unhide_all_memories() -> number`：隐藏按稳定 key（起始日+地点簇）持久化于 hidden_memories 表。

## 重复合并（批次C-4 追加）
- `duplicate_recommendation(ids) -> { keep_id, scores: [{id, score, reasons}] }`：分辨率+文件大小+EXIF 完整度+GPS/编辑评分推荐保留。
- `merge_duplicates(keep_id, merge_ids) -> { merged, errors }`：相簿/标签汇聚、收藏 OR、评分取最高、说明拼接去重、颜色保留项优先、AI 标签并集；其余进最近删除。保留项在 merge_ids 内或 merge_ids 为空时后端拒绝（禁止删全部副本）。撤销=restore_deleted 恢复副本（汇聚元数据保留在保留项）。

## 人物建议与封面（批次C-5 追加）
- `list_person_suggestions() -> PersonSuggestion[]`：质心余弦>=0.32 的相似人物对（已忽略的不再提示，隐藏/删除照片的人脸不计入质心）。
- `dismiss_person_suggestion(person_a, person_b) -> boolean`：忽略持久化于 dismissed_person_pairs。
- `set_person_cover(person_id, asset_id) -> boolean`：手动封面持久化 persons.cover_face_id；list_persons 优先手动封面，封面照片隐藏/删除时回退首张可见。

## 导出与幻灯片（批次C-6 追加）
- `export_assets(ids, dest_dir, options) -> ExportReport`：options=`{format:jpeg|png|original, maxDimension:number|null, quality, stripLocation（默认开）, applyEdit, conflict:rename|skip, includeHidden}`；report=`{exported,skipped,renamed,errors,notes,dest_dir}`。库目录拒绝、永不覆盖、隐藏默认不导出（已隐藏视图 includeHidden 才导）、已删除不导、视频仅原图；进度走 get_task_progress kind=export，可 cancel_task 取消。JPEG/PNG 重编码不保留 EXIF；原图+去位置对 JPEG/PNG 重编码、其它格式跳过报错。
- 幻灯片为纯前端：全屏、间隔可调、淡入、空格暂停/左右/Esc、视频封面点播或跳过。

## 宠物（批次C-7 追加）
- `get_pet_status() -> PetStatus{model_available,count,ai_count,manual_count,excluded_count,indexed,total_images,note}`；`refresh_pets() -> PetStatus`（CN-CLIP 猫/狗/兔子/鸟/宠物提示词对已有语义向量打分，阈值 0.31，AI 标签猫/狗/宠物辅助；无模型清空 AI 判定并说明）；`set_pet_membership(ids, member) -> number`（手动加入/移出误判，纠正持久化、重跑不回加）。
- 集合走 `collection="pets"` 谓词：(AI 判定 ∪ 手动加入) − 纠正移除；隐藏/删除排除；`LibraryStats.pets` 计数。Asset 新增 `is_pet/pet_label`。

## 组合筛选 chips（loop 第3阶段 10a 追加）
- AssetFilter 增加多值字段 `tag_ids?: number[]`、`ai_tags?: string[]`、`album_ids?: number[]`、`person_ids?: number[]`：每个值各成一条条件、彼此 AND，与单值 `tag_id/ai_tag/album_id/person_id`（视图）及 query/收藏/评分/颜色/日期并存时同样 AND；空数组=不筛选；每类最多取前 64 个值。隐藏/已删除排除规则不变，`list_assets`/`list_asset_ids`/`list_time_buckets` 同口径。
- 地点 chip 前端以 Place.asset_ids 与现有 `ids` 取交集实现（无新后端字段）。

## 拖放（loop 第3阶段 10b 追加）
- `classify_import_paths(paths: string[]) -> { accepted: string[], rejected: string[] }`：目录与图片/视频文件可导入，其余逐条拒绝原因；前端拖入窗口后先分类、确认弹窗展示，再走 `import_folders`。
- `import_folders` 可传单文件：只有目录注册进 folders 表（watcher 监听），单个图片/视频文件只入库不注册；不支持的单文件类型逐条报错。
- 窗口 `dragDropEnabled: true`（文件拖入必需）；网格→侧栏归类因此用指针拖拽自实现（HTML5 DnD 在 Windows WebView2 下与 dragDropEnabled 互斥）。拖出到资源管理器无可靠 Tauri API，不做。
