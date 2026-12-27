//! Tauri Commands：CONTRACT.md 的全部命令，名称与 JSON 字段必须完全一致。

use crate::ai;
use crate::db::{self, Album, Asset, DuplicateGroup, Face, LibraryStats, Person, SmartFolder, Tag};
use crate::scanner;
use crate::{AppState, ScanProgress};
use rusqlite::types::Value;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::State;

// ---------------------------------------------------------------------------
// 内部辅助
// ---------------------------------------------------------------------------

fn err<T>(msg: impl Into<String>) -> Result<T, String> {
    Err(msg.into())
}

/// 长任务/大查询统一走 spawn_blocking：Tauri 同步 command 在主线程
/// 执行，扫描/索引/下载/批量文件操作会冻结窗口；async command
/// 本身只做参数搬运，阻塞活全部进阻塞线程池。invoke 签名与
/// 返回类型不变，前端零改动。
async fn blocking<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("后台任务执行失败: {}", e))?
}

/// 开始一类长任务（同类互斥，见 tasks 模块）。
fn begin_task(
    state: &AppState,
    kind_name: &str,
    label: &str,
) -> Result<crate::tasks::TaskHandle, String> {
    state.tasks.begin(kind_name, label).ok_or_else(|| {
        format!(
            "{}已在运行（可能是自动索引在跑），请等待完成或先取消后再试",
            label
        )
    })
}

fn busy_result_ocr(message: String) -> crate::ocr::OcrIndexResult {
    crate::ocr::OcrIndexResult { indexed: 0, with_text: 0, skipped: 0, errors: vec![], message }
}
fn busy_result_semantic(message: String) -> crate::semantic::SemanticIndexResult {
    crate::semantic::SemanticIndexResult { indexed: 0, errors: vec![], message }
}
fn busy_result_classify(message: String) -> ai::ClassifyResult {
    ai::ClassifyResult { classified: 0, used_clip: false, fallback: false, message }
}
fn busy_result_faces(message: String) -> ai::DetectResult {
    ai::DetectResult { faces: 0, used_model: false, message }
}

/// 给 Asset 补上缩略图绝对路径（文件存在时才给）。
/// 整页补缩略图路径：存在性走 thumbs 目录集合缓存，不逐张 stat。
fn with_thumbs_batch(state: &AppState, items: Vec<Asset>) -> Vec<Asset> {
    let (small_ids, large_ids) = crate::thumbs::thumb_id_sets(&state.library_dir);
    items
        .into_iter()
        .map(|mut asset| {
            if small_ids.contains(&asset.id) {
                asset.thumb_small = Some(
                    crate::thumbs::small_path(&state.library_dir, asset.id)
                        .to_string_lossy()
                        .to_string(),
                );
            }
            if large_ids.contains(&asset.id) {
                asset.thumb_large = Some(
                    crate::thumbs::large_path(&state.library_dir, asset.id)
                        .to_string_lossy()
                        .to_string(),
                );
            }
            if let (Some(lat), Some(lon)) = (asset.lat, asset.lon) {
                asset.place_name = Some(crate::places::place_name(lat, lon));
            }
            if asset.edit_json.is_some() {
                let preview = crate::edit::edited_preview_path(&state.library_dir, asset.id);
                if preview.exists() {
                    asset.edited_preview = Some(preview.to_string_lossy().to_string());
                }
            }
            asset
        })
        .collect()
}

fn with_thumbs(state: &AppState, mut asset: Asset) -> Asset {
    let small = crate::thumbs::small_path(&state.library_dir, asset.id);
    let large = crate::thumbs::large_path(&state.library_dir, asset.id);
    if small.exists() {
        asset.thumb_small = Some(small.to_string_lossy().to_string());
    }
    if large.exists() {
        asset.thumb_large = Some(large.to_string_lossy().to_string());
    }
    if let (Some(lat), Some(lon)) = (asset.lat, asset.lon) {
        asset.place_name = Some(crate::places::place_name(lat, lon));
    }
    if asset.edit_json.is_some() {
        let preview = crate::edit::edited_preview_path(&state.library_dir, asset.id);
        if preview.exists() {
            asset.edited_preview = Some(preview.to_string_lossy().to_string());
        }
    }
    asset
}

fn get_asset_or_err(conn: &rusqlite::Connection, id: i64) -> Result<Asset, String> {
    db::get_asset_by_id(conn, id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("资产不存在: {}", id))
}

/// 资产列表返回体。
#[derive(Serialize)]
pub struct AssetListOut {
    pub items: Vec<Asset>,
    pub total: i64,
    /// 语义相关度截断隐藏的弱相关结果数（满足其它筛选且非精确命中）；
    /// 前端据此显示「显示全部」入口。无搜索词/已显示全部时为 0。
    pub semantic_hidden: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AssetFilter {
    pub query: Option<String>,
    pub tag_id: Option<i64>,
    pub rating: Option<i64>,
    pub favorite: Option<bool>,
    pub kind: Option<String>,
    pub min_size: Option<i64>,
    pub max_size: Option<i64>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub min_duration: Option<f64>,
    pub max_duration: Option<f64>,
    pub person_id: Option<i64>,
    /// 颜色标记筛选：red|orange|green|blue|purple（与 set_color 存值一致）；
    /// "none" 表示未标记（color IS NULL）；空字符串不筛选。
    pub color: Option<String>,
    pub smart_folder_id: Option<i64>,
    pub deleted_only: Option<bool>,
    pub ai_tag: Option<String>,
    pub album_id: Option<i64>,
    /// 媒体类型/实用工具集合：screenshots|selfies|portraits|panoramas|animated|recent|hidden
    pub collection: Option<String>,
    /// 限定素材 id 集合（地点/回忆等聚合视图点进网格用）；空数组=空集。
    /// 隐藏/删除排除规则不变（普通视图仍不泄漏隐藏项）。
    pub ids: Option<Vec<i64>>,
    /// 组合筛选 chips 的多值字段（10a）：每个值各成一条条件，彼此 AND；
    /// 与单值 tag_id/ai_tag/album_id/person_id 并存时同样 AND（视图+chip 叠加）。
    pub tag_ids: Option<Vec<i64>>,
    pub ai_tags: Option<Vec<String>>,
    pub album_ids: Option<Vec<i64>>,
    pub person_ids: Option<Vec<i64>>,
    pub sort: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
    /// 语义搜索显示全部候选（按相关度排序）；默认 false 只显示
    /// 相关度截断后的真正匹配（精确命中始终保留在前）。
    pub semantic_all: Option<bool>,
}

fn sort_sql(sort: &Option<String>) -> &'static str {
    match sort.as_deref() {
        Some("date_asc") | Some("taken_at_asc") => "COALESCE(taken_at, created_at) ASC, id ASC",
        Some("date_desc") | Some("taken_at_desc") => "COALESCE(taken_at, created_at) DESC, id DESC",
        Some("created_at_desc") => "created_at DESC, id DESC",
        Some("created_at_asc") => "created_at ASC, id ASC",
        Some("size_desc") => "size DESC, id DESC",
        Some("size_asc") => "size ASC, id ASC",
        Some("name_asc") => "filename ASC, id ASC",
        Some("name_desc") => "filename DESC, id DESC",
        _ => "COALESCE(taken_at, created_at) DESC, id DESC",
    }
}

// ---------------------------------------------------------------------------
// 库统计 / 资产查询
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_library_stats(state: State<'_, AppState>) -> Result<LibraryStats, String> {
    let state = state.inner().clone();
    blocking(move || get_library_stats_blocking(&state)).await
}

pub fn get_library_stats_blocking(state: &AppState) -> Result<LibraryStats, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    // 可见集单趟聚合走 idx_assets_stats 覆盖索引（含集合判定生成列
    // is_screenshot/is_selfie/is_portrait，表达式与 collection_predicate
    // 一致）：旧实现全表逐行求值多个 LIKE 谓词，30000 条约 122ms，
    // 新路径约 16ms。生成列缺失的极旧库回退旧谓词聚合。
    let vis = "deleted_at IS NULL AND hidden = 0";
    let agg_sql = format!(
        "SELECT COUNT(*), \
         COALESCE(SUM(kind='image'),0), COALESCE(SUM(kind='video'),0), \
         COALESCE(SUM(size),0), \
         COALESCE(SUM(is_screenshot),0), COALESCE(SUM(is_selfie),0), \
         COALESCE(SUM(is_portrait),0), \
         COALESCE(SUM(kind='image' AND width > 0 AND height > 0 AND width * 2 >= height * 5),0), \
         COALESCE(SUM(format='gif'),0) \
         FROM assets INDEXED BY idx_assets_stats WHERE {vis}",
        vis = vis
    );
    let agg = conn.query_row(&agg_sql, [], |r| {
        Ok((
            r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?, r.get::<_, i64>(7)?, r.get::<_, i64>(8)?,
        ))
    });
    let (total, images, videos, total_size, screenshots, selfies, portraits, panoramas, animated) =
        match agg {
            Ok(v) => v,
            Err(_) => {
                let pred = |name: &str| collection_predicate(name).unwrap();
                let sql = format!(
                    "SELECT COALESCE(SUM(CASE WHEN {vis} THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} AND kind='image' THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} AND kind='video' THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} THEN size ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} AND ({}) THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} AND ({}) THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} AND ({}) THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} AND ({}) THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN {vis} AND ({}) THEN 1 ELSE 0 END), 0) \
                     FROM assets",
                    pred("screenshots"), pred("selfies"), pred("portraits"),
                    pred("panoramas"), pred("animated"),
                    vis = vis,
                );
                conn.query_row(&sql, [], |r| {
                    Ok((
                        r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?, r.get::<_, i64>(7)?, r.get::<_, i64>(8)?,
                    ))
                })
                .unwrap_or((0, 0, 0, 0, 0, 0, 0, 0, 0))
            }
        };
    let (recently_deleted, hidden) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM assets WHERE deleted_at IS NOT NULL), \
                    (SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 1)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .unwrap_or((0, 0));
    // 宠物计数从宠物小表驱动（UNION 去重后 join 可见资产），
    // 不再对全库逐行 EXISTS；语义与 PET_PREDICATE 一致。
    let pets: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ( \
                 SELECT asset_id FROM pet_ai_assets \
                 UNION SELECT asset_id FROM pet_corrections WHERE action = 'include' \
             ) p CROSS JOIN assets a ON a.id = p.asset_id \
             WHERE a.deleted_at IS NULL AND a.hidden = 0 \
               AND NOT EXISTS (SELECT 1 FROM pet_corrections c \
                               WHERE c.asset_id = a.id AND c.action = 'exclude')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    // 截屏计数含人工纠正（生成列只是启发式）：(启发式 ∪ 手动标记)
    // − 纠正移出，与 collection_predicate 同口径；生成列缺失的极旧库
    // 回退上面聚合值（已是谓词口径）。
    let screenshots: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 \
               AND ((is_screenshot = 1 \
                     OR EXISTS (SELECT 1 FROM screenshot_corrections c \
                                WHERE c.asset_id = assets.id AND c.action = 'include')) \
                    AND NOT EXISTS (SELECT 1 FROM screenshot_corrections c \
                                    WHERE c.asset_id = assets.id AND c.action = 'exclude'))",
            [],
            |r| r.get(0),
        )
        .unwrap_or(screenshots);
    let favorites: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND favorite = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let duplicates: i64 = conn
        .query_row("SELECT COUNT(*) FROM duplicates", [], |r| r.get(0))
        .unwrap_or(0);
    let tags: i64 = conn
        .query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0))
        .unwrap_or(0);
    let persons: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT f.person_id) FROM faces f CROSS JOIN assets a ON a.id = f.asset_id \
             WHERE f.person_id IS NOT NULL AND a.deleted_at IS NULL AND a.hidden = 0",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    Ok(LibraryStats {
        total,
        images,
        videos,
        total_size,
        duplicates,
        tags,
        persons,
        scanned: total,
        recently_deleted,
        hidden,
        screenshots,
        selfies,
        portraits,
        panoramas,
        animated,
        favorites,
        pets,
    })
}

#[tauri::command]
pub async fn list_assets(
    state: State<'_, AppState>,
    filter: AssetFilter,
) -> Result<AssetListOut, String> {
    let state = state.inner().clone();
    blocking(move || list_assets_blocking(&state, filter)).await
}

fn list_assets_blocking(state: &AppState, filter: AssetFilter) -> Result<AssetListOut, String> {
    list_assets_impl(&state, filter, 1000)
}

/// 当前筛选条件下的全部素材 id（含未分页加载的），供「全选当前视图」。
/// 人物/标签/收藏/智能文件夹/搜索等 filter 与 list_assets 完全一致。
#[tauri::command]
pub async fn list_asset_ids(
    state: State<'_, AppState>,
    filter: AssetFilter,
) -> Result<Vec<i64>, String> {
    let state = state.inner().clone();
    blocking(move || list_asset_ids_blocking(&state, filter)).await
}

fn list_asset_ids_blocking(state: &AppState, filter: AssetFilter) -> Result<Vec<i64>, String> {
    list_asset_ids_impl(state, filter)
}

/// 全选专用路径：只 SELECT id，不物化 Asset（不解析 exif/ai_tags JSON、
/// 不带 ocr_text、不对每条做缩略图 exists stat）。旧实现复用
/// list_assets(limit=100000)，30000 条全选约 729ms。
/// 筛选/排序/语义补充合并与 list_assets 完全一致：精确命中在前
/// （同序），语义补充在后，总数上限 100000。
pub fn list_asset_ids_impl(state: &AppState, filter: AssetFilter) -> Result<Vec<i64>, String> {
    const MAX_IDS: i64 = 100_000;
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let (filter, conds, values, deleted_only, fts_query) = build_filter_conditions(&conn, filter);
    let where_sql = conds.join(" AND ");
    let order = order_sql(&filter, deleted_only);

    let run = |use_fts: bool, use_bigram: bool| -> Result<(Vec<i64>, i64), rusqlite::Error> {
        let (c, vals) = exact_where(&filter, &where_sql, &values, fts_query.as_deref(), use_fts, use_bigram);
        let total: i64 = count_assets(&conn, &c, &vals)?;
        let mut stmt = conn.prepare(&format!(
            "SELECT id FROM assets WHERE {} ORDER BY {} LIMIT ?",
            c, order
        ))?;
        let mut qvals = vals;
        qvals.push(Value::from(MAX_IDS));
        let rows = stmt.query_map(rusqlite::params_from_iter(qvals.iter()), |r| r.get::<_, i64>(0))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?);
        }
        Ok((ids, total))
    };
    let (mut ids, total) = match run(fts_query.is_some(), true) {
        Ok(r) => r,
        Err(e) => {
            if fts_query.is_some() {
                run(false, false).map_err(|e2| format!("查询失败: {} / 回退失败: {}", e, e2))?
            } else {
                return err(format!("查询失败: {}", e));
            }
        }
    };

    // 语义补充（与 list_assets 合并逻辑一致，含相关度截断与
    // semantic_all）：精确命中未占满上限时，语义结果按相似度补在
    // 后面，仍须满足其它筛选条件。全选范围与网格展示一致。
    let query_text = filter.query.as_deref().unwrap_or("").trim().to_string();
    if !query_text.is_empty() && !deleted_only && total < MAX_IDS {
        let (hits, _hidden) = crate::semantic::semantic_search(
            state,
            &query_text,
            filter.semantic_all.unwrap_or(false),
            filter.collection.as_deref() == Some("hidden"),
        );
        if !hits.is_empty() {
            let exact_ids: std::collections::HashSet<i64> = ids.iter().cloned().collect();
            let cand_ids: Vec<i64> = hits
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !exact_ids.contains(id))
                .collect();
            if !cand_ids.is_empty() {
                let in_list = cand_ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
                let mut allowed = std::collections::HashSet::new();
                if let Ok(mut stmt) = conn.prepare(&format!(
                    "SELECT id FROM assets WHERE {} AND id IN ({})",
                    where_sql, in_list
                )) {
                    if let Ok(rows) = stmt.query_map(
                        rusqlite::params_from_iter(values.iter()),
                        |r| r.get::<_, i64>(0),
                    ) {
                        for id in rows.flatten() {
                            allowed.insert(id);
                        }
                    }
                }
                for id in cand_ids {
                    if ids.len() as i64 >= MAX_IDS {
                        break;
                    }
                    if allowed.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
    }
    Ok(ids)
}

/// 媒体类型集合判定（真实可解释的启发式，无可靠依据的集合不做）：
/// - screenshots：文件名/路径含 Screenshot/截屏 等截屏命名，或 PNG
///   无相机 Make 且尺寸命中常见屏幕分辨率；含人工纠正（手动标记
///   加入、误判移出后重扫不回加），见 db::screenshot_predicate_sql
/// - selfies：EXIF 含前置镜头标识（front/前置/TrueDepth）
/// - portraits：EXIF 含人像模式标识（portrait/人像）
/// - panoramas：宽高比 >= 2.5
/// - animated：GIF
/// - recent：按导入时间排序（无额外条件）
/// - hidden：hidden=1（由调用方处理 hidden 条件）
pub fn collection_predicate(collection: &str) -> Option<std::borrow::Cow<'static, str>> {
    use std::borrow::Cow;
    match collection {
        "screenshots" => Some(Cow::Owned(db::screenshot_predicate_sql())),
        "selfies" => Some(Cow::Borrowed(
            "kind='image' AND (lower(exif) LIKE '%front%' OR exif LIKE '%前置%' OR lower(exif) LIKE '%truedepth%')",
        )),
        "portraits" => Some(Cow::Borrowed(
            "kind='image' AND (lower(exif) LIKE '%portrait%' OR exif LIKE '%人像%')",
        )),
        "panoramas" => Some(Cow::Borrowed("kind='image' AND width > 0 AND height > 0 AND width * 2 >= height * 5")),
        "animated" => Some(Cow::Borrowed("format='gif'")),
        "pets" => Some(Cow::Borrowed(crate::pets::PET_PREDICATE)),
        _ => None,
    }
}

/// 手动标记为截屏（member=true）/ 移出误判（member=false），
/// 持久化纠正（screenshot_corrections），重扫不回加。返回变更数。
pub fn set_screenshot_membership_impl(
    state: &AppState,
    ids: &[i64],
    member: bool,
) -> Result<i64, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let action = if member { "include" } else { "exclude" };
    let mut changed = 0i64;
    for id in ids {
        let exists: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE id = ?1 AND deleted_at IS NULL AND kind = 'image'",
                params![id],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if !exists {
            continue;
        }
        conn.execute(
            "INSERT INTO screenshot_corrections (asset_id, action) VALUES (?1, ?2) \
             ON CONFLICT(asset_id) DO UPDATE SET action = excluded.action",
            params![id, action],
        )
        .map_err(|e| e.to_string())?;
        changed += 1;
    }
    Ok(changed)
}

/// 人工纠正 AI 标签（删除/改/清空）：来源置 manual，
/// 重跑分类不覆盖；清空后显示未分类且不再被自动回填。
pub fn set_ai_tags_impl(state: &AppState, id: i64, tags: &[String]) -> Result<bool, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let clean: Vec<String> = tags
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && t.chars().count() <= 32)
        .take(8)
        .collect();
    let json = serde_json::to_string(&clean).unwrap_or_else(|_| "[]".into());
    let n = conn
        .execute(
            "UPDATE assets SET ai_tags = ?1, ai_tag_source = 'manual' \
             WHERE id = ?2 AND deleted_at IS NULL",
            params![json, id],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

#[tauri::command]
pub async fn set_ai_tags(
    state: State<'_, AppState>,
    id: i64,
    tags: Vec<String>,
) -> Result<bool, String> {
    let state = state.inner().clone();
    blocking(move || set_ai_tags_impl(&state, id, &tags)).await
}

#[tauri::command]
pub async fn set_screenshot_membership(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    member: bool,
) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || set_screenshot_membership_impl(&state, &ids, member)).await
}

/// 把 AssetFilter 展开为 SQL 条件（智能文件夹规则在此展开）。
/// 返回 (展开后的 filter, 条件列表, 参数, 是否只看最近删除, FTS 查询词)。
/// list_assets 与 list_time_buckets 共用，保证分组计数与列表一致。
fn build_filter_conditions(
    conn: &rusqlite::Connection,
    filter: AssetFilter,
) -> (AssetFilter, Vec<String>, Vec<Value>, bool, Option<String>) {
    // 智能文件夹规则 -> 展开为过滤条件
    let mut filter = filter;
    let mut impossible = false;
    if let Some(sf_id) = filter.smart_folder_id {
        if let Ok(Some(sf)) = conn
            .query_row(
                "SELECT id, name, rules FROM smart_folders WHERE id = ?1",
                params![sf_id],
                |r| {
                    Ok(SmartFolder {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        rules: r.get(2)?,
                    })
                },
            )
            .optional()
        {
            let parsed = serde_json::from_str::<serde_json::Value>(&sf.rules);
            match &parsed {
                Ok(v) if v.as_object().map(|o| !o.is_empty()).unwrap_or(false) => {}
                _ => impossible = true,
            }
            if let Ok(rules) = parsed {
                if filter.tag_id.is_none() {
                    filter.tag_id = rules.get("tag_id").and_then(|v| v.as_i64());
                    // 兼容旧规则：前端曾保存 rules.tag=标签名，按名称查 id
                    if filter.tag_id.is_none() {
                        if let Some(name) = rules.get("tag").and_then(|v| v.as_str()) {
                            filter.tag_id = conn
                                .query_row(
                                    "SELECT id FROM tags WHERE name = ?1",
                                    params![name],
                                    |r| r.get::<_, i64>(0),
                                )
                                .optional()
                                .ok()
                                .flatten();
                        }
                    }
                }
                if filter.date_from.is_none() {
                    filter.date_from = rules.get("date_from").and_then(|v| v.as_str()).map(|s| s.to_string());
                }
                if filter.date_to.is_none() {
                    filter.date_to = rules.get("date_to").and_then(|v| v.as_str()).map(|s| s.to_string());
                }
                if filter.rating.is_none() {
                    filter.rating = rules.get("rating").and_then(|v| v.as_i64());
                }
                if filter.kind.is_none() {
                    filter.kind = rules
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                }
                if filter.favorite.is_none() {
                    filter.favorite = rules.get("favorite").and_then(|v| v.as_bool());
                }
                if filter.ai_tag.is_none() {
                    filter.ai_tag = rules.get("ai_tag").and_then(|v| v.as_str()).map(|s| s.to_string());
                }
                if filter.color.is_none() {
                    filter.color = rules.get("color").and_then(|v| v.as_str()).map(|s| s.to_string());
                }
                if filter.collection.is_none() {
                    filter.collection = rules.get("collection").and_then(|v| v.as_str()).map(|s| s.to_string());
                }
                // 任一已声明规则无法生效（类型错误/值域非法/标签不存在）：
                // 返回空集，绝不退化为整个图库
                for (key, value) in rules.as_object().map(|o| o.iter()).into_iter().flatten() {
                    let effective = match key.as_str() {
                        "tag_id" => value.as_i64().is_some() && filter.tag_id.is_some(),
                        "tag" => value.as_str().is_some() && filter.tag_id.is_some(),
                        "ai_tag" => value.as_str().map(|v| !v.trim().is_empty()).unwrap_or(false),
                        "favorite" => value.as_bool().is_some(),
                        "rating" => value.as_i64().map(|v| (1..=5).contains(&v)).unwrap_or(false),
                        "kind" => matches!(value.as_str(), Some("image") | Some("video")),
                        "date_from" | "date_to" => value.as_str().map(|v| v.len() >= 10).unwrap_or(false),
                        "color" => value.as_str().map(|v| !v.trim().is_empty()).unwrap_or(false),
                        "collection" => matches!(
                            value.as_str(),
                            Some("screenshots") | Some("selfies") | Some("portraits")
                                | Some("panoramas") | Some("animated") | Some("pets") | Some("recent")
                        ),
                        _ => false,
                    };
                    if !effective {
                        impossible = true;
                    }
                }
            }
        }
    }

    if filter.smart_folder_id.is_some() {
        // 智能文件夹不存在或规则无效：返回空集，绝不退化为整个图库
        let exists = filter.smart_folder_id.map(|id| {
            conn.query_row("SELECT COUNT(*) FROM smart_folders WHERE id=?1", params![id], |r| r.get::<_, i64>(0))
                .map(|n| n > 0).unwrap_or(false)
        }).unwrap_or(false);
        if !exists { impossible = true; }
    }
    let deleted_only = filter.deleted_only.unwrap_or(false);
    let mut conds: Vec<String> = vec![if deleted_only { "deleted_at IS NOT NULL".to_string() } else { "deleted_at IS NULL".to_string() }];
    // 已隐藏：普通视图/搜索默认排除；已隐藏集合只看隐藏项；最近删除不受影响
    match filter.collection.as_deref() {
        Some("hidden") => conds.push("hidden = 1".to_string()),
        _ if !deleted_only => conds.push("hidden = 0".to_string()),
        _ => {}
    }
    if let Some(collection) = &filter.collection {
        if let Some(pred) = collection_predicate(collection) {
            conds.push(format!("({})", pred));
        } else if collection != "recent" && collection != "hidden" {
            impossible = true;
        }
    }
    if impossible {
        conds.push("1 = 0".to_string());
    }
    let mut values: Vec<Value> = Vec::new();
    let mut fts_query: Option<String> = None;

    if let Some(q) = &filter.query {
        let q = q.trim();
        if !q.is_empty() {
            // FTS5 + LIKE 子串并行（见 search_condition）；FTS 语法失败时纯 LIKE
            fts_query = Some(format!("\"{}\"", q.replace('"', "")));
        }
    }
    if let Some(tag_id) = filter.tag_id {
        conds.push(
            "id IN (SELECT asset_id FROM asset_tags WHERE tag_id = ?)".to_string(),
        );
        values.push(Value::from(tag_id));
    }
    if let Some(rating) = filter.rating {
        conds.push("rating >= ?".to_string());
        values.push(Value::from(rating));
    }
    if let Some(fav) = filter.favorite {
        conds.push("favorite = ?".to_string());
        values.push(Value::from(if fav { 1i64 } else { 0i64 }));
    }
    if let Some(kind) = &filter.kind {
        if kind != "all" && !kind.is_empty() {
            conds.push("kind = ?".to_string());
            values.push(Value::from(kind.clone()));
        }
    }
    if let Some(v) = filter.min_size {
        conds.push("size >= ?".to_string());
        values.push(Value::from(v));
    }
    if let Some(v) = filter.max_size {
        conds.push("size <= ?".to_string());
        values.push(Value::from(v));
    }
    if let Some(v) = &filter.date_from {
        conds.push("COALESCE(taken_at, created_at) >= ?".to_string());
        values.push(Value::from(v.clone()));
    }
    if let Some(v) = &filter.date_to {
        conds.push("COALESCE(taken_at, created_at) <= ?".to_string());
        // 纯日期 (YYYY-MM-DD) 含当天全天
        let v = if v.len() == 10 { format!("{}T23:59:59", v) } else { v.clone() };
        values.push(Value::from(v));
    }
    if let Some(v) = filter.min_duration {
        conds.push("duration >= ?".to_string());
        values.push(Value::from(v));
    }
    if let Some(v) = filter.max_duration {
        conds.push("duration <= ?".to_string());
        values.push(Value::from(v));
    }
    if let Some(ai_tag) = &filter.ai_tag {
        let ai_tag = ai_tag.trim();
        if !ai_tag.is_empty() {
            conds.push(
                "EXISTS (SELECT 1 FROM json_each(ai_tags) WHERE value = ?)".to_string(),
            );
            values.push(Value::from(ai_tag.to_string()));
        }
    }
    if let Some(album_id) = filter.album_id {
        conds.push(
            "id IN (SELECT asset_id FROM album_assets WHERE album_id = ?)".to_string(),
        );
        values.push(Value::from(album_id));
    }
    if let Some(pid) = filter.person_id {
        conds.push(
            "id IN (SELECT asset_id FROM faces WHERE person_id = ?)".to_string(),
        );
        values.push(Value::from(pid));
    }
    // 多值 chips：逐值 AND（同一素材须同时满足每个标签/人物/相簿/AI 标签）
    if let Some(tag_ids) = &filter.tag_ids {
        for tag_id in tag_ids.iter().take(64) {
            conds.push("id IN (SELECT asset_id FROM asset_tags WHERE tag_id = ?)".to_string());
            values.push(Value::from(*tag_id));
        }
    }
    if let Some(ai_tags) = &filter.ai_tags {
        for ai_tag in ai_tags.iter().take(64) {
            let ai_tag = ai_tag.trim();
            if !ai_tag.is_empty() {
                conds.push("EXISTS (SELECT 1 FROM json_each(ai_tags) WHERE value = ?)".to_string());
                values.push(Value::from(ai_tag.to_string()));
            }
        }
    }
    if let Some(album_ids) = &filter.album_ids {
        for album_id in album_ids.iter().take(64) {
            conds.push("id IN (SELECT asset_id FROM album_assets WHERE album_id = ?)".to_string());
            values.push(Value::from(*album_id));
        }
    }
    if let Some(person_ids) = &filter.person_ids {
        for pid in person_ids.iter().take(64) {
            conds.push("id IN (SELECT asset_id FROM faces WHERE person_id = ?)".to_string());
            values.push(Value::from(*pid));
        }
    }
    if let Some(ids) = &filter.ids {
        if ids.is_empty() {
            conds.push("1 = 0".to_string());
        } else {
            let capped = &ids[..ids.len().min(100_000)];
            let placeholders = vec!["?"; capped.len()].join(",");
            conds.push(format!("id IN ({})", placeholders));
            for id in capped {
                values.push(Value::from(*id));
            }
        }
    }
    if let Some(color) = &filter.color {
        let color = color.trim();
        if color.eq_ignore_ascii_case("none") {
            conds.push("color IS NULL".to_string());
        } else if !color.is_empty() {
            conds.push("color = ? COLLATE NOCASE".to_string());
            values.push(Value::from(color.to_string()));
        }
    }

    (filter, conds, values, deleted_only, fts_query)
}

/// LIKE 子串模式：转义 \ % _ 后包 %..%，配合 ESCAPE '\' 使用，
/// 用户输入的 %/_ 按字面匹配而不是通配符。
fn like_pattern(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 2);
    out.push('%');
    for ch in q.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

/// 搜索条件（list 与时间桶共用，保证计数一致）。
/// FTS5 unicode61 分词把整段中文当一个词，搜「银行」匹配不到
/// 「中国建设银行」——故文件名/路径同时走 LIKE 子串回退，与说明/OCR/
/// AI 标签的 LIKE 语义统一；FTS 仍保留（英文整词/短语命中不丢）。
/// 精确命中集合内部排序不变，语义补充仍排在精确命中之后。
fn search_condition(query: &str, fts_query: Option<&str>, use_bigram: bool) -> (String, Vec<Value>) {
    let like = like_pattern(query.trim());
    let mut vals: Vec<Value> = Vec::new();
    // OR 短路求值：便宜的 LIKE 在前，json_each 与 FTS IN 子查询在后，
    // 命中行不必逐个评估昂贵项（语义不变）
    let mut parts: Vec<&str> = Vec::new();
    for col in [
        "filename LIKE ? ESCAPE '\\'",
        "path LIKE ? ESCAPE '\\'",
        "caption LIKE ? ESCAPE '\\'",
        "ocr_text LIKE ? ESCAPE '\\'",
        "EXISTS (SELECT 1 FROM json_each(ai_tags) WHERE value LIKE ? ESCAPE '\\')",
    ] {
        parts.push(col);
        vals.push(Value::from(like.clone()));
    }
    if let Some(fq) = fts_query {
        parts.push("id IN (SELECT rowid FROM assets_fts WHERE assets_fts MATCH ?)");
        vals.push(Value::from(fq.to_string()));
    }
    let exact = format!("({})", parts.join(" OR "));
    // bigram 候选限制：简单查询（>=2 字符、全字母数字/CJK）时，
    // 任一字段 LIKE 子串命中必含全部查询 bigram，故先用 bigram FTS
    // 缩小候选再 LIKE 复核，结果与纯 LIKE 完全一致，免全表扫描。
    // 复杂查询（空格/标点/单字）search_bigram_match 返回 None 走原路径。
    if use_bigram {
        if let Some(bigram_match) = db::search_bigram_match(query) {
            let mut out_vals = vec![Value::from(bigram_match)];
            out_vals.extend(vals);
            return (
                format!(
                    "(id IN (SELECT rowid FROM assets_bigram WHERE assets_bigram MATCH ?) AND {})",
                    exact
                ),
                out_vals,
            );
        }
    }
    (exact, vals)
}

/// 列表排序（list / list_asset_ids 共用，保证全选顺序与列表一致）。
fn order_sql(filter: &AssetFilter, deleted_only: bool) -> &'static str {
    if deleted_only {
        "deleted_at DESC, id DESC"
    } else if filter.collection.as_deref() == Some("recent") {
        "created_at DESC, id DESC"
    } else {
        sort_sql(&filter.sort)
    }
}

/// COUNT 查询：默认可见集（无筛选无搜索）走 stats 部分索引计数，
/// 免全表扫描（30000 条约 8.8ms -> 1.3ms）；其它条件保持通用路径，
/// 索引缺失时回退无提示查询。
fn count_assets(conn: &rusqlite::Connection, where_sql: &str, vals: &[Value]) -> Result<i64, rusqlite::Error> {
    if where_sql == "deleted_at IS NULL AND hidden = 0" && vals.is_empty() {
        if let Ok(n) = conn.query_row(
            "SELECT COUNT(*) FROM assets INDEXED BY idx_assets_stats WHERE deleted_at IS NULL AND hidden = 0",
            [],
            |r| r.get::<_, i64>(0),
        ) {
            return Ok(n);
        }
    }
    conn.query_row(
        &format!("SELECT COUNT(*) FROM assets WHERE {}", where_sql),
        rusqlite::params_from_iter(vals.iter()),
        |r| r.get(0),
    )
}

/// 基础条件 + 搜索条件拼成的精确命中 WHERE 与参数。
fn exact_where(
    filter: &AssetFilter,
    where_sql: &str,
    values: &[Value],
    fts_query: Option<&str>,
    use_fts: bool,
    use_bigram: bool,
) -> (String, Vec<Value>) {
    let mut c = where_sql.to_string();
    let mut vals = values.to_vec();
    if let Some(q) = &filter.query {
        let q = q.trim();
        if !q.is_empty() {
            let (cond, mut cond_vals) = search_condition(
                q,
                if use_fts { fts_query } else { None },
                use_bigram,
            );
            c.push_str(" AND ");
            c.push_str(&cond);
            vals.append(&mut cond_vals);
        }
    }
    (c, vals)
}

pub fn list_assets_impl(
    state: &AppState,
    filter: AssetFilter,
    max_limit: i64,
) -> Result<AssetListOut, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let (filter, conds, values, deleted_only, fts_query) = build_filter_conditions(&conn, filter);

    let where_sql = conds.join(" AND ");
    let order = order_sql(&filter, deleted_only);
    let limit = filter.limit.unwrap_or(200).clamp(1, max_limit);
    let offset = filter.offset.unwrap_or(0).max(0);

    // use_fts/use_bigram=false 是 FTS 语法或索引表缺失时的纯 LIKE 回退
    let run = |use_fts: bool, use_bigram: bool| -> Result<(Vec<Asset>, i64, String, Vec<Value>), rusqlite::Error> {
        let (c, vals) = exact_where(&filter, &where_sql, &values, fts_query.as_deref(), use_fts, use_bigram);
        let total: i64 = count_assets(&conn, &c, &vals)?;
        // 两阶段分页：先只取本页 id（默认排序走 idx_assets_sort_date
        // 索引序扫描，免全量排序；直接 SELECT 全部列时规划器因随机
        // 行访问太贵宁可全表排序），再按 id 取整行并恢复页内顺序。
        let page_ids: Vec<i64> = {
            let mut stmt = conn.prepare(&format!(
                "SELECT id FROM assets WHERE {} ORDER BY {} LIMIT ? OFFSET ?",
                c, order
            ))?;
            let mut qvals = vals.clone();
            qvals.push(Value::from(limit));
            qvals.push(Value::from(offset));
            let rows = stmt.query_map(rusqlite::params_from_iter(qvals.iter()), |r| {
                r.get::<_, i64>(0)
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };
        let mut items = Vec::with_capacity(page_ids.len());
        if !page_ids.is_empty() {
            let in_list = page_ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
            let mut by_id: std::collections::HashMap<i64, Asset> = std::collections::HashMap::new();
            let mut stmt = conn.prepare(&format!(
                "SELECT {} FROM assets WHERE id IN ({})",
                db::ASSET_COLUMNS, in_list
            ))?;
            let rows = stmt.query_map([], db::asset_from_row)?;
            for row in rows {
                let asset = row?;
                by_id.insert(asset.id, asset);
            }
            for id in &page_ids {
                if let Some(asset) = by_id.remove(id) {
                    items.push(asset);
                }
            }
        }
        Ok((items, total, c, vals))
    };

    let (items, total, exact_where, exact_vals) = match run(fts_query.is_some(), true) {
        Ok(r) => r,
        Err(e) => {
            if fts_query.is_some() {
                run(false, false).map_err(|e2| format!("查询失败: {} / 回退失败: {}", e, e2))?
            } else {
                return err(format!("查询失败: {}", e));
            }
        }
    };

    // 语义补充：有搜索词且不在最近删除时，精确命中（文件名/路径/AI标签/OCR）
    // 排前面且始终保留，Chinese-CLIP 语义结果按相似度补充在后并标
    // semantic_score。默认只展示相关度截断后的真正匹配（semantic_search
    // 内截断），被截断的弱相关数按其它筛选条件实算后返回，前端据此
    // 显示「显示全部」入口；semantic_all=true 时展示全部候选。
    let query_text = filter.query.as_deref().unwrap_or("").trim().to_string();
    if !query_text.is_empty() && !deleted_only {
        let show_all = filter.semantic_all.unwrap_or(false);
        let (hits, hidden_hits) =
            crate::semantic::semantic_search(state, &query_text, show_all, filter.collection.as_deref() == Some("hidden"));
        if !hits.is_empty() || !hidden_hits.is_empty() {
            // 去重只需知道语义候选（<=TOP_K）里哪些已是精确命中：
            // 把精确条件限定到候选 id 上查，不再拉回全部精确命中 id
            // （常用词精确命中数千条时旧实现每页都全量扫描）。
            let all_ids: Vec<i64> = hits
                .iter()
                .chain(hidden_hits.iter())
                .map(|(id, _)| *id)
                .collect();
            let mut exact_ids = std::collections::HashSet::new();
            if !all_ids.is_empty() {
                let in_list = all_ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
                if let Ok(mut stmt) = conn.prepare(&format!(
                    "SELECT id FROM assets WHERE {} AND id IN ({})",
                    exact_where, in_list
                )) {
                    if let Ok(rows) = stmt.query_map(
                        rusqlite::params_from_iter(exact_vals.iter()),
                        |r| r.get::<_, i64>(0),
                    ) {
                        for id in rows.flatten() {
                            exact_ids.insert(id);
                        }
                    }
                }
            }
            // 语义候选仍须满足其它筛选条件（where_sql 不含搜索词条件）
            let cand_ids: Vec<i64> = hits
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !exact_ids.contains(id))
                .collect();
            let hidden_ids: Vec<i64> = hidden_hits
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !exact_ids.contains(id))
                .collect();
            // 被截断数实算：只数满足其它筛选条件的，计数与切到
            // 「显示全部」后新增的结果数一致。
            let semantic_hidden = if hidden_ids.is_empty() {
                0
            } else {
                let in_list = hidden_ids
                    .iter()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                conn.query_row(
                    &format!(
                        "SELECT COUNT(*) FROM assets WHERE {} AND id IN ({})",
                        where_sql, in_list
                    ),
                    rusqlite::params_from_iter(values.iter()),
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0)
            };
            let mut extra: Vec<Asset> = Vec::new();
            if !cand_ids.is_empty() {
                let in_list = cand_ids
                    .iter()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                let mut by_id: std::collections::HashMap<i64, Asset> =
                    std::collections::HashMap::new();
                if let Ok(mut stmt) = conn.prepare(&format!(
                    "SELECT {} FROM assets WHERE {} AND id IN ({})",
                    db::ASSET_COLUMNS,
                    where_sql,
                    in_list
                )) {
                    if let Ok(rows) = stmt.query_map(
                        rusqlite::params_from_iter(values.iter()),
                        db::asset_from_row,
                    ) {
                        for asset in rows.flatten() {
                            by_id.insert(asset.id, asset);
                        }
                    }
                }
                let score_of: std::collections::HashMap<i64, f32> =
                    hits.into_iter().collect();
                extra = cand_ids
                    .iter()
                    .filter_map(|id| by_id.remove(id))
                    .map(|mut a| {
                        a.semantic_score = score_of.get(&a.id).cloned();
                        a
                    })
                    .collect();
            }
            let merged_total = total + extra.len() as i64;
            // 当前页在精确结果范围内时不混入语义；超出部分由语义结果补齐
            let page_start = offset;
            let page_end = offset + limit;
            let mut page_items = items;
            if page_end > total {
                let extra_skip = (page_start - total).max(0) as usize;
                let extra_take = (page_end - total.max(page_start)).max(0) as usize;
                page_items.extend(extra.drain(..).skip(extra_skip).take(extra_take));
            }
            let mut page_items: Vec<Asset> = with_thumbs_batch(state, page_items);
            crate::pets::fill_pet_info_batch(&conn, &mut page_items);
            db::fill_screenshot_info_batch(&conn, &mut page_items);
            return Ok(AssetListOut {
                items: page_items,
                total: merged_total,
                semantic_hidden,
            });
        }
    }
    let mut items: Vec<Asset> = with_thumbs_batch(state, items);
    crate::pets::fill_pet_info_batch(&conn, &mut items);
    db::fill_screenshot_info_batch(&conn, &mut items);
    Ok(AssetListOut { items, total, semantic_hidden: 0 })
}

#[derive(Serialize)]
pub struct TimeBucket {
    pub month: String, // YYYY-MM
    pub count: i64,
}

/// 按月聚合计数（与 list_assets 同一筛选条件），供时间分组标题与
/// 右侧时间滚动条跳转。月份取 COALESCE(taken_at, created_at)。
/// 语义补充结果不计入（分组视图在有搜索词时前端会关闭）。
#[tauri::command]
pub async fn list_time_buckets(
    state: State<'_, AppState>,
    filter: AssetFilter,
) -> Result<Vec<TimeBucket>, String> {
    let state = state.inner().clone();
    blocking(move || list_time_buckets_blocking(&state, filter)).await
}

fn list_time_buckets_blocking(state: &AppState, filter: AssetFilter) -> Result<Vec<TimeBucket>, String> {
    list_time_buckets_impl(&state, filter)
}

pub fn list_time_buckets_impl(
    state: &AppState,
    filter: AssetFilter,
) -> Result<Vec<TimeBucket>, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let asc = matches!(filter.sort.as_deref(), Some("taken_at_asc") | Some("date_asc"));
    let dir = if asc { "ASC" } else { "DESC" };
    // 与 list 相同的搜索条件（含 FTS + bigram + LIKE 子串），桶计数才一致；
    // FTS/bigram 不可用时回退纯 LIKE（与 list 回退语义一致）。
    let attempt = |use_fts: bool, use_bigram: bool| -> Result<Vec<TimeBucket>, rusqlite::Error> {
        let (filter, conds, values, _deleted_only, fts) =
            build_filter_conditions(&conn, filter.clone());
        let (where_sql, values) = exact_where(
            &filter,
            &conds.join(" AND "),
            &values,
            fts.as_deref(),
            use_fts,
            use_bigram,
        );
        let sql = format!(
            "SELECT substr(COALESCE(taken_at, created_at), 1, 7) AS month, COUNT(*) \
             FROM assets WHERE {} GROUP BY month ORDER BY month {}",
            where_sql, dir
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |r| {
            Ok(TimeBucket {
                month: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                count: r.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
    };
    match attempt(true, true) {
        Ok(r) => Ok(r),
        Err(e) => attempt(false, false)
            .map_err(|e2| format!("查询失败: {} / 回退失败: {}", e, e2)),
    }
}

#[tauri::command]
pub async fn get_asset(state: State<'_, AppState>, id: i64) -> Result<Asset, String> {
    let state = state.inner().clone();
    blocking(move || get_asset_blocking(&state, id)).await
}

fn get_asset_blocking(state: &AppState, id: i64) -> Result<Asset, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let asset = get_asset_or_err(&conn, id)?;
    let mut asset = with_thumbs(&state, asset);
    crate::pets::fill_pet_info_batch(&conn, std::slice::from_mut(&mut asset));
    db::fill_screenshot_info_batch(&conn, std::slice::from_mut(&mut asset));
    Ok(asset)
}

// ---------------------------------------------------------------------------
// 导入 / 扫描进度
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct ImportResult {
    pub scanned: u64,
    pub added: u64,
    pub updated: u64,
    pub skipped: u64,
    pub errors: Vec<String>,
}

/// 拖放导入前的路径分类（10b）：目录与图片/视频文件可导入，
/// 其余逐条给出拒绝原因，前端确认弹窗展示后再走 import_folders。
#[derive(Serialize)]
pub struct ImportPathClass {
    pub accepted: Vec<String>,
    pub rejected: Vec<String>,
}

pub fn classify_import_paths_impl(paths: &[String]) -> ImportPathClass {
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for path in paths {
        let p = std::path::Path::new(path);
        if p.is_dir() || (p.is_file() && scanner::is_supported(p)) {
            accepted.push(path.clone());
        } else if !p.exists() {
            rejected.push(format!("路径不存在: {}", path));
        } else {
            rejected.push(format!("不支持的文件类型（只接受图片/视频文件或文件夹）: {}", path));
        }
    }
    ImportPathClass { accepted, rejected }
}

#[tauri::command]
pub fn classify_import_paths(paths: Vec<String>) -> ImportPathClass {
    classify_import_paths_impl(&paths)
}

#[tauri::command]
pub async fn import_folders(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<ImportResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::SCAN, "扫描")?;
    blocking(move || {
        let ctx = handle.context();
        let outcome = scanner::scan_folders_ctx(&state, &paths, &ctx);
        handle.finish(if outcome.cancelled {
            "扫描已取消"
        } else {
            "扫描完成"
        });
        // 导入/扫描完成后自动排队增量索引（取消时已入库的也需要索引；
        // 未入库的不会被队列处理，因为队列只看库中待索引项）
        crate::index_queue::enqueue(state.clone());
        Ok(ImportResult {
            scanned: outcome.scanned,
            added: outcome.added,
            updated: outcome.updated,
            skipped: outcome.skipped,
            errors: outcome.errors,
        })
    })
    .await
}

#[tauri::command]
pub async fn get_index_queue_status(
    state: State<'_, AppState>,
) -> Result<crate::index_queue::IndexQueueStatus, String> {
    let state = state.inner().clone();
    blocking(move || get_index_queue_status_blocking(&state)).await
}

fn get_index_queue_status_blocking(state: &AppState) -> Result<crate::index_queue::IndexQueueStatus, String> {
    Ok(crate::index_queue::status(&state))
}

#[tauri::command]
pub fn enqueue_index_queue(state: State<'_, AppState>) -> Result<bool, String> {
    crate::index_queue::enqueue(state.inner().clone());
    Ok(true)
}

/// 全部长任务进度快照（扫描/下载/分类/人脸/OCR/语义/批量等），
/// 设置页与横幅轮询展示进度条与取消按钮。
#[tauri::command]
pub fn get_task_progress(
    state: State<'_, AppState>,
) -> Result<Vec<crate::tasks::TaskProgress>, String> {
    Ok(state.tasks.snapshot())
}

/// 取消长任务：kind 取 TaskProgress.kind，或 "index_queue"
/// 取消整个自动索引轮次。协作式取消：已处理保留、未处理不标记。
/// 返回是否有运行中的任务被取消。
#[tauri::command]
pub fn cancel_task(state: State<'_, AppState>, kind: String) -> Result<bool, String> {
    if kind == crate::tasks::kind::INDEX_QUEUE {
        return Ok(crate::index_queue::cancel_queue(&state));
    }
    Ok(state.tasks.cancel(&kind))
}

#[tauri::command]
pub fn set_index_queue_paused(paused: bool) -> Result<bool, String> {
    crate::index_queue::set_paused(paused);
    Ok(true)
}

#[tauri::command]
pub fn get_scan_progress(state: State<'_, AppState>) -> ScanProgress {
    state.progress.lock().unwrap().clone()
}

// ---------------------------------------------------------------------------
// 标签
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_tags(state: State<'_, AppState>) -> Result<Vec<Tag>, String> {
    let state = state.inner().clone();
    blocking(move || list_tags_blocking(&state)).await
}

fn list_tags_blocking(state: &AppState) -> Result<Vec<Tag>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, name, color FROM tags ORDER BY name")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_tag(state: State<'_, AppState>, name: String, color: String) -> Result<Tag, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return err("标签名不能为空");
    }
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO tags (name, color) VALUES (?1, ?2) \
         ON CONFLICT(name) DO UPDATE SET color=excluded.color",
        params![name, color],
    )
    .map_err(|e| e.to_string())?;
    let tag = conn
        .query_row(
            "SELECT id, name, color FROM tags WHERE name = ?1",
            params![name],
            |r| {
                Ok(Tag {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                })
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(tag)
}

#[tauri::command]
pub fn delete_tag(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM asset_tags WHERE tag_id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    let n = conn
        .execute("DELETE FROM tags WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

// ---------------------------------------------------------------------------
// 评分 / 收藏 / 颜色
// ---------------------------------------------------------------------------

fn update_asset_field(
    state: &State<'_, AppState>,
    id: i64,
    sql: &str,
    param: Value,
) -> Result<bool, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    if !db::asset_exists(&conn, id).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    conn.execute(sql, rusqlite::params_from_iter([param, Value::from(id)].iter()))
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub fn set_rating(state: State<'_, AppState>, id: i64, rating: i64) -> Result<bool, String> {
    let rating = rating.clamp(0, 5);
    update_asset_field(
        &state,
        id,
        "UPDATE assets SET rating = ?1 WHERE id = ?2",
        Value::from(rating),
    )
}

#[tauri::command]
pub fn set_favorite(state: State<'_, AppState>, id: i64, favorite: bool) -> Result<bool, String> {
    update_asset_field(
        &state,
        id,
        "UPDATE assets SET favorite = ?1 WHERE id = ?2",
        Value::from(if favorite { 1i64 } else { 0i64 }),
    )
}

#[tauri::command]
pub fn set_color(
    state: State<'_, AppState>,
    id: i64,
    color: Option<String>,
) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    if !db::asset_exists(&conn, id).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    conn.execute(
        "UPDATE assets SET color = ?1 WHERE id = ?2",
        params![color, id],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// 资产标签关联
// ---------------------------------------------------------------------------

/// 隐藏/取消隐藏（只改库标记，不动真实文件；隐藏项不出现在普通视图与搜索）。
#[tauri::command]
pub async fn set_hidden(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    hidden: bool,
) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || set_hidden_blocking(&state, ids, hidden)).await
}

fn set_hidden_blocking(state: &AppState, ids: Vec<i64>, hidden: bool) -> Result<i64, String> {
    set_hidden_impl(&state, &ids, hidden)
}

pub fn set_hidden_impl(state: &AppState, ids: &[i64], hidden: bool) -> Result<i64, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut n = 0i64;
    for id in ids {
        n += conn
            .execute(
                "UPDATE assets SET hidden = ?1 WHERE id = ?2",
                params![if hidden { 1i64 } else { 0i64 }, id],
            )
            .map_err(|e| e.to_string())? as i64;
    }
    Ok(n)
}

/// 设置说明文字（只改库记录，不动真实文件；空字符串清除）。
#[tauri::command]
pub fn set_caption(state: State<'_, AppState>, id: i64, caption: Option<String>) -> Result<bool, String> {
    set_caption_impl(&state, id, caption)
}

pub fn set_caption_impl(state: &AppState, id: i64, caption: Option<String>) -> Result<bool, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    if !db::asset_exists(&conn, id).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    let caption = caption.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
    conn.execute("UPDATE assets SET caption = ?1 WHERE id = ?2", params![caption, id])
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// 修改拍摄日期（批量；只改库记录。date_edited=1 后重扫不被 EXIF 覆盖。
/// taken_at 传 None 清除并恢复跟随 EXIF。格式 YYYY-MM-DDTHH:MM:SS 或 YYYY-MM-DD。）
#[tauri::command]
pub async fn set_taken_at(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    taken_at: Option<String>,
) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || set_taken_at_blocking(&state, ids, taken_at)).await
}

fn set_taken_at_blocking(state: &AppState, ids: Vec<i64>, taken_at: Option<String>) -> Result<i64, String> {
    set_taken_at_impl(&state, &ids, taken_at)
}

pub fn set_taken_at_impl(
    state: &AppState,
    ids: &[i64],
    taken_at: Option<String>,
) -> Result<i64, String> {
    let normalized = match taken_at {
        Some(v) => {
            let v = v.trim().to_string();
            if v.is_empty() {
                None
            } else if v.len() == 10 {
                Some(format!("{}T00:00:00", v))
            } else if v.len() == 16 {
                Some(format!("{}:00", v))
            } else {
                Some(v)
            }
        }
        None => None,
    };
    if let Some(v) = &normalized {
        if chrono::NaiveDateTime::parse_from_str(v, "%Y-%m-%dT%H:%M:%S").is_err() {
            return err(format!("日期格式不正确: {}", v));
        }
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut n = 0i64;
    for id in ids {
        n += conn
            .execute(
                "UPDATE assets SET taken_at = ?1, date_edited = ?2 WHERE id = ?3",
                params![normalized, if normalized.is_some() { 1i64 } else { 0i64 }, id],
            )
            .map_err(|e| e.to_string())? as i64;
    }
    Ok(n)
}

#[tauri::command]
pub fn add_tags_to_asset(
    state: State<'_, AppState>,
    id: i64,
    tag_ids: Vec<i64>,
) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    if !db::asset_exists(&conn, id).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    for tag_id in tag_ids {
        let exists: i64 = conn
            .query_row("SELECT COUNT(*) FROM tags WHERE id = ?1", params![tag_id], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if exists == 0 {
            return err(format!("标签不存在: {}", tag_id));
        }
        conn.execute(
            "INSERT OR IGNORE INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)",
            params![id, tag_id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[tauri::command]
pub fn remove_tag_from_asset(
    state: State<'_, AppState>,
    id: i64,
    tag_id: i64,
) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "DELETE FROM asset_tags WHERE asset_id = ?1 AND tag_id = ?2",
            params![id, tag_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

#[tauri::command]
pub async fn list_asset_tags(state: State<'_, AppState>, id: i64) -> Result<Vec<db::Tag>, String> {
    let state = state.inner().clone();
    blocking(move || list_asset_tags_blocking(&state, id)).await
}

fn list_asset_tags_blocking(state: &AppState, id: i64) -> Result<Vec<db::Tag>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    db::tags_for_asset(&conn, id).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// 批量操作
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn batch_tag(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    tag_ids: Vec<i64>,
) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || batch_tag_blocking(&state, ids, tag_ids)).await
}

fn batch_tag_blocking(state: &AppState, ids: Vec<i64>, tag_ids: Vec<i64>) -> Result<i64, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    for tag_id in &tag_ids {
        let exists: i64 = conn
            .query_row("SELECT COUNT(*) FROM tags WHERE id = ?1", params![tag_id], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if exists == 0 {
            return err(format!("标签不存在: {}", tag_id));
        }
    }
    let mut ok = 0i64;
    for id in ids {
        if !db::asset_exists(&conn, id).map_err(|e| e.to_string())? {
            continue;
        }
        for tag_id in &tag_ids {
            conn.execute(
                "INSERT OR IGNORE INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)",
                params![id, tag_id],
            )
            .map_err(|e| e.to_string())?;
        }
        ok += 1;
    }
    Ok(ok)
}

/// 移动文件（同盘 rename；跨盘复制+校验+删源）。目标已存在时报错不覆盖。
fn move_file_cross_device(from: &Path, to: &Path) -> std::io::Result<()> {
    move_file_with(
        from,
        to,
        false,
        &|src, dst| std::fs::copy(src, dst),
        &|p| std::fs::remove_file(p),
    )
}

/// move_file_cross_device 的可注入版本（测试模拟跨盘/复制损坏/删源失败）。
/// 跨盘路径的安全顺序，任一步失败都不丢源文件、不留半成品目标：
/// 1. 复制到目标同目录临时文件（不直接写目标名，失败只清临时文件）；
/// 2. 校验临时文件大小与源一致且 SHA256 一致（同大小内容损坏也能发现）；
/// 3. fsync 后用 hard_link 原子落位到目标名（目标被抢先创建则失败，
///    不像 rename 在 Unix 上会静默覆盖）；hard_link 不支持时退回
///    复查不存在 + rename；
/// 4. 最后才删源文件；删源失败则回滚删除目标副本，源仍是唯一完整副本。
fn move_file_with(
    from: &Path,
    to: &Path,
    force_copy: bool,
    copier: &dyn Fn(&Path, &Path) -> std::io::Result<u64>,
    remover: &dyn Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if to.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("目标已存在同名文件，跳过不覆盖: {}", to.display()),
        ));
    }
    if !force_copy {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {}
            Err(e) => return Err(e),
        }
    }
    // ---- 跨盘：复制到临时文件 -> 校验 -> 落位 -> 删源 ----
    let src_meta = std::fs::metadata(from)?;
    let src_size = src_meta.len();
    let parent = to.parent().unwrap_or_else(|| Path::new("."));
    let file_name = to
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{}.picnest-partial-{}-{}",
        file_name,
        std::process::id(),
        seq
    ));
    let cleanup_temp = |temp: &Path| {
        let _ = std::fs::remove_file(temp);
    };
    let copied = copier(from, &temp).map_err(|e| {
        cleanup_temp(&temp);
        std::io::Error::new(
            e.kind(),
            format!("跨盘复制失败，源文件未动: {} -> {}: {}", from.display(), to.display(), e),
        )
    })?;
    // 校验：复制字节数、临时文件大小、SHA256 三者与源一致才落位
    let verify = (|| -> std::io::Result<()> {
        if copied != src_size {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("复制字节数不一致（{} vs 源 {}）", copied, src_size),
            ));
        }
        let temp_size = std::fs::metadata(&temp)?.len();
        if temp_size != src_size {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("副本大小不一致（{} vs 源 {}）", temp_size, src_size),
            ));
        }
        let src_hash = crate::hash::sha256_file(from)?;
        let temp_hash = crate::hash::sha256_file(&temp)?;
        if src_hash != temp_hash {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "副本 SHA256 与源不一致（复制损坏）".to_string(),
            ));
        }
        // 落盘后再落位，避免断电留下空文件冒充完整副本
        std::fs::File::open(&temp)?.sync_all()?;
        Ok(())
    })();
    if let Err(e) = verify {
        cleanup_temp(&temp);
        return Err(std::io::Error::new(
            e.kind(),
            format!("跨盘复制校验失败，已删除副本、源文件未动: {}: {}", to.display(), e),
        ));
    }
    // 原子落位：hard_link 在目标已存在时失败，绝不覆盖
    match std::fs::hard_link(&temp, to) {
        Ok(()) => cleanup_temp(&temp),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            cleanup_temp(&temp);
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("目标在复制期间被创建，跳过不覆盖、源文件未动: {}", to.display()),
            ));
        }
        Err(_) => {
            // 文件系统不支持硬链接：复查后 rename（同目录，仍是原子改名）
            if to.exists() {
                cleanup_temp(&temp);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("目标在复制期间被创建，跳过不覆盖、源文件未动: {}", to.display()),
                ));
            }
            if let Err(e) = std::fs::rename(&temp, to) {
                cleanup_temp(&temp);
                return Err(e);
            }
        }
    }
    // 目标完整落位后才删源；删源失败回滚目标，避免双份且记录指向源
    if let Err(e) = remover(from) {
        match std::fs::remove_file(to) {
            Ok(()) => {
                return Err(std::io::Error::new(
                    e.kind(),
                    format!("删除源文件失败，已回滚目标副本、源文件保留: {}: {}", from.display(), e),
                ));
            }
            Err(rollback_e) => {
                return Err(std::io::Error::new(
                    e.kind(),
                    format!(
                        "删除源文件失败且回滚目标也失败，源与目标两份都在: {} / {}: {} / {}",
                        from.display(),
                        to.display(),
                        e,
                        rollback_e
                    ),
                ));
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
pub struct BatchResult {
    pub moved: i64,
    pub renamed: i64,
    pub deleted: i64,
    pub errors: Vec<String>,
}

#[tauri::command]
pub async fn batch_move(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    dest_dir: String,
) -> Result<BatchResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::BATCH, "批量移动")?;
    blocking(move || {
        let ctx = handle.context();
        let result = batch_move_blocking(&state, ids, dest_dir, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn batch_move_blocking(
    state: &AppState,
    ids: Vec<i64>,
    dest_dir: String,
    ctx: &crate::tasks::TaskContext) -> Result<BatchResult, String> {
    let dest = PathBuf::from(&dest_dir);
    if !dest.is_dir() {
        return err(format!("目标文件夹不存在: {}", dest_dir));
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut moved = 0i64;
    let mut errors = Vec::new();
    let total = ids.len() as u64;
    ctx.report(0, total, "批量移动");
    for (done, id) in ids.into_iter().enumerate() {
        if ctx.checkpoint() {
            errors.push(format!(
                "已取消：已处理 {}/{}，剩余 {} 项未移动",
                done,
                total,
                total - done as u64
            ));
            break;
        }
        let asset = match db::get_asset_by_id(&conn, id) {
            Ok(Some(a)) => a,
            _ => {
                errors.push(format!("资产 {} 不存在", id));
                continue;
            }
        };
        if asset.deleted_at.is_some() {
            errors.push(format!("{}: 已在最近删除中，请先恢复", asset.filename));
            continue;
        }
        if let Err(e) = ensure_regular_file(Path::new(&asset.path)) {
            errors.push(format!("{}: {}", asset.filename, e));
            continue;
        }
        let target = dest.join(&asset.filename);
        match move_file_cross_device(Path::new(&asset.path), &target) {
            Ok(()) => {
                let new_path = target.to_string_lossy().to_string();
                match conn.execute(
                    "UPDATE assets SET path = ?1, filename = ?2 WHERE id = ?3 AND path = ?4",
                    params![new_path, asset.filename, id, asset.path],
                ) {
                    Ok(1) => {
                        moved += 1;
                        if let Some(w) = move_sidecar(Path::new(&asset.path), &target) {
                            errors.push(format!("{}: {}", asset.filename, w));
                        }
                    }
                    Ok(_) => {
                        match move_file_cross_device(&target, Path::new(&asset.path)) {
                            Ok(()) => errors.push(format!("{}: 记录已被并发修改，移动已回滚", asset.filename)),
                            Err(re) => errors.push(format!("{}: 记录已被并发修改且回滚失败（{}），文件现位于 {}", asset.filename, re, target.display())),
                        }
                    }
                    Err(e) => {
                        match move_file_cross_device(&target, Path::new(&asset.path)) {
                            Ok(()) => errors.push(format!("{}: 移动后更新记录失败，已移回: {}", asset.filename, e)),
                            Err(re) => errors.push(format!("{}: 更新记录失败（{}）且回滚失败（{}），文件现位于 {}", asset.filename, e, re, target.display())),
                        }
                    }
                }
            }
            Err(e) => errors.push(format!("{}: {}", asset.path, e)),
        }
        ctx.report(done as u64 + 1, total, "批量移动");
    }
    Ok(BatchResult {
        moved,
        renamed: 0,
        deleted: 0,
        errors,
    })
}



/// 移动/重命名前核对源仍是普通文件（防路径被目录/链接替换时整目录被移动）。
fn ensure_regular_file(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.is_file() && !md.file_type().is_symlink() => Ok(()),
        Ok(_) => Err("原路径已不是普通文件（目录或链接），拒绝操作".into()),
        Err(e) => Err(format!("原文件不可达：{}", e)),
    }
}

/// .xmp sidecar 跟随主文件移动/改名；目标已存在则保留原地并报告。
fn move_sidecar(from: &Path, to: &Path) -> Option<String> {
    let src = PathBuf::from(format!("{}.xmp", from.to_string_lossy()));
    if !src.exists() {
        return None;
    }
    let dst = PathBuf::from(format!("{}.xmp", to.to_string_lossy()));
    if dst.exists() {
        return Some(format!("XMP sidecar 目标已存在，未跟随移动：{}", dst.display()));
    }
    match std::fs::rename(&src, &dst).or_else(|_| {
        std::fs::copy(&src, &dst).and_then(|_| std::fs::remove_file(&src))
    }) {
        Ok(()) => None,
        Err(e) => Some(format!("XMP sidecar 跟随移动失败（{}）：{}", src.display(), e)),
    }
}

/// 新文件名必须是单一文件名：拒绝路径分隔符/绝对路径/Windows 非法字符与保留名，
/// 防止重命名 pattern 把文件移出原目录。
fn validate_filename(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("新文件名不能为空".into());
    }
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(format!("新文件名含非法字符: {}", name));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(format!("新文件名不能以点或空格结尾: {}", name));
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem[3..].chars().all(|c| c.is_ascii_digit()))
    {
        return Err(format!("新文件名是 Windows 保留名: {}", name));
    }
    Ok(())
}

#[tauri::command]
pub async fn batch_rename(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    pattern: String,
) -> Result<BatchResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::BATCH, "批量重命名")?;
    blocking(move || {
        let ctx = handle.context();
        let result = batch_rename_blocking(&state, ids, pattern, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn batch_rename_blocking(
    state: &AppState,
    ids: Vec<i64>,
    pattern: String,
    ctx: &crate::tasks::TaskContext) -> Result<BatchResult, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut renamed = 0i64;
    let mut errors = Vec::new();
    let total = ids.len() as u64;
    ctx.report(0, total, "批量重命名");
    for (i, id) in ids.iter().enumerate() {
        if ctx.checkpoint() {
            errors.push(format!(
                "已取消：已处理 {}/{}，剩余 {} 项未重命名",
                i,
                total,
                total - i as u64
            ));
            break;
        }
        let asset = match db::get_asset_by_id(&conn, *id) {
            Ok(Some(a)) => a,
            _ => {
                errors.push(format!("资产 {} 不存在", id));
                continue;
            }
        };
        if asset.deleted_at.is_some() {
            errors.push(format!("{}: 已在最近删除中，请先恢复", asset.filename));
            continue;
        }
        let stem = Path::new(&asset.filename)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = Path::new(&asset.filename)
            .extension()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let date = asset
            .taken_at
            .clone()
            .unwrap_or_else(|| asset.created_at.clone())
            .chars()
            .take(10)
            .collect::<String>()
            .replace('-', "");
        let new_name = pattern
            .replace("{n}", &format!("{}", i + 1))
            .replace("{name}", &stem)
            .replace("{date}", &date);
        let new_name = if ext.is_empty() {
            new_name
        } else {
            format!("{}.{}", new_name, ext)
        };
        if let Err(e) = validate_filename(&new_name) {
            errors.push(format!("{}: {}", asset.filename, e));
            continue;
        }
        let old_path = PathBuf::from(&asset.path);
        let new_path = old_path.with_file_name(&new_name);
        if new_path.exists() && new_path != old_path {
            errors.push(format!("目标已存在，跳过: {}", new_name));
            continue;
        }
        if let Err(e) = ensure_regular_file(&old_path) {
            errors.push(format!("{}: {}", asset.filename, e));
            continue;
        }
        match std::fs::rename(&old_path, &new_path) {
            Ok(()) => {
                let new_path_s = new_path.to_string_lossy().to_string();
                match conn.execute(
                    "UPDATE assets SET path = ?1, filename = ?2 WHERE id = ?3 AND path = ?4",
                    params![new_path_s, new_name, id, asset.path],
                ) {
                    Ok(1) => {
                        renamed += 1;
                        if let Some(w) = move_sidecar(&old_path, &new_path) {
                            errors.push(format!("{}: {}", asset.filename, w));
                        }
                    }
                    Ok(_) => {
                        match std::fs::rename(&new_path, &old_path) {
                            Ok(()) => errors.push(format!("{}: 记录已被并发修改，重命名已回滚", asset.filename)),
                            Err(re) => errors.push(format!("{}: 记录已被并发修改且回滚失败（{}），文件现为 {}", asset.filename, re, new_path.display())),
                        }
                    }
                    Err(e) => {
                        match std::fs::rename(&new_path, &old_path) {
                            Ok(()) => errors.push(format!("{}: 重命名后更新记录失败，已改回: {}", asset.filename, e)),
                            Err(re) => errors.push(format!("{}: 更新记录失败（{}）且回滚失败（{}），文件现为 {}", asset.filename, e, re, new_path.display())),
                        }
                    }
                }
            }
            Err(e) => errors.push(format!("{}: {}", asset.path, e)),
        }
        ctx.report(i as u64 + 1, total, "批量重命名");
    }
    Ok(BatchResult {
        moved: 0,
        renamed,
        deleted: 0,
        errors,
    })
}

#[tauri::command]
pub async fn batch_delete(
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> Result<BatchResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::BATCH, "批量删除")?;
    blocking(move || {
        let ctx = handle.context();
        let result = batch_delete_blocking(&state, ids, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn batch_delete_blocking(
    state: &AppState,
    ids: Vec<i64>,
    ctx: &crate::tasks::TaskContext) -> Result<BatchResult, String> {
    // 普通删除 = 软删除：只标记 deleted_at，不动原文件/缩略图/标签评分。
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let (deleted, errors) = soft_delete_assets_ctx(&conn, &ids, &now, ctx);
    Ok(BatchResult { moved: 0, renamed: 0, deleted, errors })
}

/// 软删除（可测）：已删/不存在的跳过并记 error。
pub fn soft_delete_assets(conn: &rusqlite::Connection, ids: &[i64], now: &str) -> (i64, Vec<String>) {
    soft_delete_assets_ctx(conn, ids, now, &crate::tasks::TaskContext::none())
}

pub fn soft_delete_assets_ctx(
    conn: &rusqlite::Connection,
    ids: &[i64],
    now: &str,
    ctx: &crate::tasks::TaskContext,
) -> (i64, Vec<String>) {
    let mut deleted = 0i64;
    let mut errors = Vec::new();
    let total = ids.len() as u64;
    ctx.report(0, total, "批量删除");
    for (done, id) in ids.iter().enumerate() {
        if ctx.checkpoint() {
            errors.push(format!(
                "已取消：已处理 {}/{}，剩余 {} 项未删除",
                done,
                total,
                total - done as u64
            ));
            break;
        }
        ctx.report(done as u64 + 1, total, "批量删除");
        match conn.execute(
            "UPDATE assets SET deleted_at = ?1 WHERE id = ?2 AND deleted_at IS NULL",
            params![now, id],
        ) {
            Ok(1) => {
                deleted += 1;
                // 重复组统计随之失效，find_duplicates 会重建（且排除已删）
                let _ = conn.execute("DELETE FROM duplicates", []);
            }
            Ok(_) => errors.push(format!("资产 {} 不存在或已在最近删除中", id)),
            Err(e) => errors.push(format!("资产 {}: {}", id, e)),
        }
    }
    (deleted, errors)
}

/// 恢复（可测）：清空 deleted_at，标签/评分/收藏原样保留。
pub fn restore_assets(conn: &rusqlite::Connection, ids: &[i64]) -> (i64, Vec<String>) {
    restore_assets_ctx(conn, ids, &crate::tasks::TaskContext::none())
}

pub fn restore_assets_ctx(
    conn: &rusqlite::Connection,
    ids: &[i64],
    ctx: &crate::tasks::TaskContext,
) -> (i64, Vec<String>) {
    let mut restored = 0i64;
    let mut errors = Vec::new();
    let total = ids.len() as u64;
    ctx.report(0, total, "恢复删除");
    for (done, id) in ids.iter().enumerate() {
        if ctx.checkpoint() {
            errors.push(format!(
                "已取消：已处理 {}/{}，剩余 {} 项未恢复",
                done,
                total,
                total - done as u64
            ));
            break;
        }
        ctx.report(done as u64 + 1, total, "恢复删除");
        match conn.execute(
            "UPDATE assets SET deleted_at = NULL WHERE id = ?1 AND deleted_at IS NOT NULL",
            params![id],
        ) {
            Ok(1) => restored += 1,
            Ok(_) => errors.push(format!("资产 {} 不存在或不在最近删除中", id)),
            Err(e) => errors.push(format!("资产 {}: {}", id, e)),
        }
    }
    (restored, errors)
}

/// 彻底删除（可测，deleter 可注入）：先把原文件移入系统回收站，
/// 成功（或文件已不存在）才删库记录与缩略图；失败保留库记录。
pub fn permanent_delete_assets(
    conn: &rusqlite::Connection,
    library_dir: &Path,
    ids: &[i64],
    deleter: &dyn Fn(&Path) -> Result<(), String>,
) -> (i64, Vec<String>) {
    permanent_delete_assets_ctx(
        conn,
        library_dir,
        ids,
        deleter,
        &crate::tasks::TaskContext::none(),
        None,
    )
}

pub fn permanent_delete_assets_ctx(
    conn: &rusqlite::Connection,
    library_dir: &Path,
    ids: &[i64],
    deleter: &dyn Fn(&Path) -> Result<(), String>,
    ctx: &crate::tasks::TaskContext,
    purge_cutoff: Option<&str>,
) -> (i64, Vec<String>) {
    let mut deleted = 0i64;
    let mut errors = Vec::new();
    let total = ids.len() as u64;
    ctx.report(0, total, "彻底删除");
    for (done, id) in ids.iter().enumerate() {
        // 取消只在项与项之间：单项的回收站删除+删记录不被中途打断
        if ctx.checkpoint() {
            errors.push(format!(
                "已取消：已处理 {}/{}，剩余 {} 项保留在最近删除中",
                done,
                total,
                total - done as u64
            ));
            break;
        }
        ctx.report(done as u64 + 1, total, "彻底删除");
        let asset = match db::get_asset_by_id(conn, *id) {
            Ok(Some(a)) => a,
            _ => { errors.push(format!("资产 {} 不存在", id)); continue; }
        };
        if asset.deleted_at.is_none() {
            errors.push(format!("{}: 不在最近删除中，不能彻底删除", asset.filename));
            continue;
        }
        // 过期清理 CAS：选出后被恢复又重新删除的，deleted_at 已更新，不再过期
        if let Some(cutoff) = purge_cutoff {
            if asset.deleted_at.as_deref().map(|d| d > cutoff).unwrap_or(true) {
                continue;
            }
        }
        let path = Path::new(&asset.path);
        // 删除前核对：必须是普通文件且大小与入库记录一致，
        // 防止软删除后同路径被新文件/目录/链接替换时误删
        let res = match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()), // 文件已不存在，只清记录
            Err(e) => Err(format!("无法核对原文件（{}），已保留记录", e)),
            Ok(md) if md.file_type().is_symlink() || !md.is_file() => {
                Err("原路径已不是普通文件（目录或链接），拒绝删除".to_string())
            }
            Ok(md) if asset.size > 0 && md.len() != asset.size as u64 => {
                Err(format!("文件大小与入库记录不一致（{} vs {}），可能是新文件，拒绝删除", md.len(), asset.size))
            }
            Ok(_) => {
                // 同大小替换防护：有入库 SHA 时核对内容指纹
                if let Some(expected) = asset.sha256.as_deref().filter(|h| !h.is_empty()) {
                    match crate::hash::sha256_file(path) {
                        Ok(actual) if actual.eq_ignore_ascii_case(expected) => deleter(path),
                        Ok(_) => Err("文件内容与入库记录不一致（同路径可能是新文件），拒绝删除".to_string()),
                        Err(e) => Err(format!("无法核对文件内容（{}），已保留记录", e)),
                    }
                } else {
                    deleter(path)
                }
            }
        };
        match res {
            Ok(()) => match conn.execute("DELETE FROM embeddings WHERE asset_id = ?1", params![id])
                .and_then(|_| conn.execute("DELETE FROM assets WHERE id = ?1", params![id])) {
                Ok(_) => {
                    let _ = std::fs::remove_file(crate::thumbs::small_path(library_dir, *id));
                    let _ = std::fs::remove_file(crate::thumbs::large_path(library_dir, *id));
                    let _ = std::fs::remove_file(crate::edit::edited_preview_path(library_dir, *id));
                    deleted += 1;
                }
                Err(e) => errors.push(format!("{}: 删除记录失败 ({})", asset.path, e)),
            },
            Err(e) => errors.push(format!("{}: 移入系统回收站失败 ({})，已保留记录", asset.path, e)),
        }
    }
    (deleted, errors)
}

fn trash_deleter(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

/// 清理超过保留期的最近删除（可测）：cutoff 为 ISO 时间字符串，
/// deleted_at <= cutoff 的彻底删除；失败保留记录并记 error。
pub fn purge_expired_deleted(
    conn: &rusqlite::Connection,
    library_dir: &Path,
    cutoff: &str,
    deleter: &dyn Fn(&Path) -> Result<(), String>,
) -> (i64, Vec<String>) {
    let ids: Vec<i64> = {
        let mut stmt = match conn.prepare(
            "SELECT id FROM assets WHERE deleted_at IS NOT NULL AND deleted_at <= ?1 ORDER BY deleted_at ASC",
        ) { Ok(s) => s, Err(e) => return (0, vec![e.to_string()]) };
        let rows = stmt.query_map(params![cutoff], |r| r.get::<_, i64>(0));
        match rows { Ok(m) => m.filter_map(|r| r.ok()).collect(), Err(e) => return (0, vec![e.to_string()]) }
    };
    if ids.is_empty() { return (0, Vec::new()); }
    permanent_delete_assets_ctx(
        conn, library_dir, &ids, deleter,
        &crate::tasks::TaskContext::none(), Some(cutoff),
    )
}

pub const RECENTLY_DELETED_RETENTION_DAYS: i64 = 30;

/// 启动时清理过期最近删除（真实回收站删除）。返回 (清理数, errors)。
pub fn purge_expired_on_startup(state: &AppState) -> (i64, Vec<String>) {
    let conn = match db::connect(state) { Ok(c) => c, Err(e) => return (0, vec![e.to_string()]) };
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(RECENTLY_DELETED_RETENTION_DAYS))
        .format("%Y-%m-%dT%H:%M:%S").to_string();
    purge_expired_deleted(&conn, &state.library_dir, &cutoff, &trash_deleter)
}

#[derive(Serialize)]
pub struct RestoreResult { pub restored: i64, pub errors: Vec<String> }

#[tauri::command]
pub async fn restore_deleted(state: State<'_, AppState>, ids: Vec<i64>) -> Result<RestoreResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::BATCH, "恢复删除")?;
    blocking(move || {
        let ctx = handle.context();
        let result = restore_deleted_blocking(&state, ids, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn restore_deleted_blocking(state: &AppState, ids: Vec<i64>, ctx: &crate::tasks::TaskContext) -> Result<RestoreResult, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let (restored, errors) = restore_assets_ctx(&conn, &ids, ctx);
    Ok(RestoreResult { restored, errors })
}

#[tauri::command]
pub async fn permanent_delete(state: State<'_, AppState>, ids: Vec<i64>) -> Result<BatchResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::BATCH, "彻底删除")?;
    blocking(move || {
        let ctx = handle.context();
        let result = permanent_delete_blocking(&state, ids, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn permanent_delete_blocking(state: &AppState, ids: Vec<i64>, ctx: &crate::tasks::TaskContext) -> Result<BatchResult, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let (deleted, errors) =
        permanent_delete_assets_ctx(&conn, &state.library_dir, &ids, &trash_deleter, ctx, None);
    Ok(BatchResult { moved: 0, renamed: 0, deleted, errors })
}

#[tauri::command]
pub async fn empty_recently_deleted(state: State<'_, AppState>) -> Result<BatchResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::BATCH, "清空最近删除")?;
    blocking(move || {
        let ctx = handle.context();
        let result = empty_recently_deleted_blocking(&state, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn empty_recently_deleted_blocking(state: &AppState, ctx: &crate::tasks::TaskContext) -> Result<BatchResult, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM assets WHERE deleted_at IS NOT NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?;
        rows.filter_map(|r| r.ok()).collect()
    };
    let (deleted, errors) =
        permanent_delete_assets_ctx(&conn, &state.library_dir, &ids, &trash_deleter, ctx, None);
    Ok(BatchResult { moved: 0, renamed: 0, deleted, errors })
}

// ---------------------------------------------------------------------------
// 重复识别
// ---------------------------------------------------------------------------

/// 近似重复阈值：64bit pHash 汉明距离 <= 8 视为近似重复。
pub const NEAR_DUP_MAX_DISTANCE: u32 = 8;

/// 近似重复分组（可测纯函数）。
///
/// 旧实现按 pHash 前 4 位 hex 分桶：只要差异落在前 16bit 内就跨桶漏检
/// （距离 1 也漏），且贪心配对（每张只配一次、顺序取决于 HashMap）
/// 会让距离 8 的差配对挡住距离 0 的好配对、链式相似的第三张落单。
///
/// 新实现：
/// - 分桶：64bit 切 9 带（8+7*8）。距离 <=8 时由鸽巢原理至少有一带
///   完全相同，故按 (带号, 带值) 分桶生成候选对**保证不漏检**；
///   visited 时间戳数组去重候选对，避免 HashSet 存全部候选对。
/// - 分组：全部达标边按距离升序做并查集合并（最小生成森林），
///   连通分量即一组；similarity 取合并所用最弱边的相似度。
/// - exact_pairs（同 SHA256 的对）不连边，避免与精确组重复；
///   但它们可经第三方近似图进入同一近似组（组内含新图时不丢信息）。
/// 输出确定性排序：组内 id 升序，组按首 id 升序。
pub fn near_duplicate_groups(
    items: &[(i64, u64)],
    exact_pairs: &std::collections::HashSet<(i64, i64)>,
) -> Vec<DuplicateGroup> {
    // 带划分：(起始位, 位宽)，自高位起 8,7,7,... 合计 64
    const BANDS: [(u32, u32); 9] = [
        (56, 8), (49, 7), (42, 7), (35, 7), (28, 7), (21, 7), (14, 7), (7, 7), (0, 7),
    ];
    let n = items.len();
    if n < 2 {
        return Vec::new();
    }
    let mut buckets: std::collections::HashMap<(u8, u64), Vec<usize>> =
        std::collections::HashMap::new();
    for (idx, (_, hash)) in items.iter().enumerate() {
        for (band, (shift, width)) in BANDS.iter().enumerate() {
            let value = (hash >> shift) & ((1u64 << width) - 1);
            buckets.entry((band as u8, value)).or_default().push(idx);
        }
    }
    // 候选对 -> 达标边 (距离, i, j)
    let mut edges: Vec<(u32, usize, usize)> = Vec::new();
    let mut visited = vec![usize::MAX; n];
    for i in 0..n {
        for (band, (shift, width)) in BANDS.iter().enumerate() {
            let value = (items[i].1 >> shift) & ((1u64 << width) - 1);
            if let Some(members) = buckets.get(&(band as u8, value)) {
                for &j in members {
                    if j <= i || visited[j] == i {
                        continue;
                    }
                    visited[j] = i;
                    let dist = crate::hash::hamming_distance_u64(items[i].1, items[j].1);
                    if dist > NEAR_DUP_MAX_DISTANCE {
                        continue;
                    }
                    let (a, b) = (items[i].0, items[j].0);
                    let pair = if a < b { (a, b) } else { (b, a) };
                    if exact_pairs.contains(&pair) {
                        continue;
                    }
                    edges.push((dist, i, j));
                }
            }
        }
    }
    // 按距离升序合并（同距按 id，保证结果与输入顺序无关地确定）
    edges.sort_by(|x, y| {
        x.0.cmp(&y.0)
            .then(items[x.1].0.cmp(&items[y.1].0))
            .then(items[x.2].0.cmp(&items[y.2].0))
    });
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    // 每组最弱合并边距离（按根记录，合并时取 max）
    let mut weakest = vec![0u32; n];
    for (dist, i, j) in edges {
        let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
        if ri != rj {
            parent[rj] = ri;
            weakest[ri] = weakest[ri].max(weakest[rj]).max(dist);
        }
    }
    let mut by_root: std::collections::HashMap<usize, Vec<i64>> =
        std::collections::HashMap::new();
    for (idx, (id, _)) in items.iter().enumerate() {
        let root = find(&mut parent, idx);
        by_root.entry(root).or_default().push(*id);
    }
    let mut groups: Vec<DuplicateGroup> = by_root
        .into_iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(root, mut ids)| {
            ids.sort_unstable();
            DuplicateGroup {
                group_id: format!("near-{}", ids[0]),
                kind: "near".into(),
                similarity: 1.0 - weakest[root] as f64 / 64.0,
                asset_ids: ids,
            }
        })
        .collect();
    groups.sort_by_key(|g| g.asset_ids[0]);
    groups
}

#[tauri::command]
pub async fn find_duplicates(
    state: State<'_, AppState>,
) -> Result<Vec<DuplicateGroup>, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::DUPLICATES, "查找重复")?;
    blocking(move || {
        let ctx = handle.context();
        let result = find_duplicates_blocking(&state, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn find_duplicates_blocking(
    state: &AppState,
    ctx: &crate::tasks::TaskContext,
) -> Result<Vec<DuplicateGroup>, String> {
    ctx.report(0, 0, "查找重复");
    let mut conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut groups: Vec<DuplicateGroup> = Vec::new();

    // 1) SHA256 精确重复
    {
        let mut stmt = conn
            .prepare(
                "SELECT sha256, GROUP_CONCAT(id) FROM assets \
                 WHERE deleted_at IS NULL AND hidden = 0 AND sha256 IS NOT NULL AND sha256 != '' \
                 GROUP BY sha256 HAVING COUNT(*) > 1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let (sha, ids_s) = row;
            let ids: Vec<i64> = ids_s
                .split(',')
                .filter_map(|s| s.parse::<i64>().ok())
                .collect();
            if ids.len() > 1 {
                groups.push(DuplicateGroup {
                    group_id: format!("exact-{}", &sha[..16.min(sha.len())]),
                    kind: "exact".into(),
                    similarity: 1.0,
                    asset_ids: ids,
                });
            }
        }
    }

    // 2) pHash 近似重复：9 带分桶不漏检 + 并查集分组（见 near_duplicate_groups）
    {
        let exact_pairs: std::collections::HashSet<(i64, i64)> = groups
            .iter()
            .filter(|g| g.kind == "exact")
            .flat_map(|g| {
                let ids = &g.asset_ids;
                (0..ids.len()).flat_map(move |i| {
                    ((i + 1)..ids.len()).map(move |j| {
                        if ids[i] < ids[j] {
                            (ids[i], ids[j])
                        } else {
                            (ids[j], ids[i])
                        }
                    })
                })
            })
            .collect();
        let mut stmt = conn
            .prepare("SELECT id, phash FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND phash IS NOT NULL AND phash != ''")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let items: Vec<(i64, u64)> = rows
            .flatten()
            .filter_map(|(id, ph)| {
                u64::from_str_radix(ph.trim(), 16).ok().map(|h| (id, h))
            })
            .collect();
        groups.extend(near_duplicate_groups(&items, &exact_pairs));
    }

    // 取消时不写回：duplicates 表保持上次结果，不留半成品统计
    if ctx.checkpoint() {
        return err("查找重复已取消");
    }
    // 写回 duplicates 表（供统计用）
    {
        let _ = conn.execute("DELETE FROM duplicates", []);
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for g in &groups {
            let ids_json = serde_json::to_string(&g.asset_ids).unwrap_or_else(|_| "[]".into());
            let _ = tx.execute(
                "INSERT INTO duplicates (group_id, asset_ids, similarity, kind) VALUES (?1, ?2, ?3, ?4)",
                params![g.group_id, ids_json, g.similarity, g.kind],
            );
        }
        let _ = tx.commit();
    }
    Ok(groups)
}


#[derive(Serialize)]
pub struct AiTagCount {
    pub name: String,
    pub count: i64,
}

/// AI 标签及计数（排除最近删除），按计数倒序。
pub fn ai_tag_counts(conn: &rusqlite::Connection) -> Result<Vec<AiTagCount>, String> {
    // INDEXED BY 部分覆盖索引：只读索引内 ai_tags，不扫宽表行；
    // 索引缺失的极旧库回退无提示查询。
    let hinted = "SELECT je.value, COUNT(*) FROM assets a INDEXED BY idx_assets_ai_tags, json_each(a.ai_tags) je \
         WHERE a.deleted_at IS NULL AND a.hidden = 0 GROUP BY je.value ORDER BY COUNT(*) DESC, je.value ASC";
    let plain = "SELECT je.value, COUNT(*) FROM assets a, json_each(a.ai_tags) je \
         WHERE a.deleted_at IS NULL AND a.hidden = 0 GROUP BY je.value ORDER BY COUNT(*) DESC, je.value ASC";
    let mut stmt = match conn.prepare(hinted) {
        Ok(stmt) => stmt,
        Err(_) => conn.prepare(plain).map_err(|e| e.to_string())?,
    };
    let rows = stmt.query_map([], |r| Ok(AiTagCount { name: r.get(0)?, count: r.get(1)? }))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_ai_tags(state: State<'_, AppState>) -> Result<Vec<AiTagCount>, String> {
    let state = state.inner().clone();
    blocking(move || list_ai_tags_blocking(&state)).await
}

fn list_ai_tags_blocking(state: &AppState) -> Result<Vec<AiTagCount>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    ai_tag_counts(&conn)
}


// ---------------------------------------------------------------------------
// 相簿（用户手动建的相册；一张照片可进多个相簿，加入不移动真实文件）
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_albums(state: State<'_, AppState>) -> Result<Vec<Album>, String> {
    let state = state.inner().clone();
    blocking(move || list_albums_blocking(&state)).await
}

fn list_albums_blocking(state: &AppState) -> Result<Vec<Album>, String> {
    list_albums_impl(&state)
}

pub fn list_albums_impl(state: &AppState) -> Result<Vec<Album>, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.name, a.created_at,              (SELECT COUNT(*) FROM album_assets aa JOIN assets s ON s.id = aa.asset_id               WHERE aa.album_id = a.id AND s.deleted_at IS NULL AND s.hidden = 0),              (SELECT aa.asset_id FROM album_assets aa JOIN assets s ON s.id = aa.asset_id               WHERE aa.album_id = a.id AND s.deleted_at IS NULL AND s.hidden = 0 ORDER BY aa.added_at DESC, aa.asset_id DESC LIMIT 1)              FROM albums a ORDER BY a.created_at, a.id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Album {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                asset_count: r.get(3)?,
                cover_asset_id: r.get(4)?,
                cover_thumb_small: None,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut albums: Vec<Album> = rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    for album in albums.iter_mut() {
        if let Some(cover_id) = album.cover_asset_id {
            let thumb = crate::thumbs::small_path(&state.library_dir, cover_id);
            if thumb.exists() {
                album.cover_thumb_small = Some(thumb.to_string_lossy().to_string());
            }
        }
    }
    Ok(albums)
}

/// 某素材所属的相簿（详情面板相簿区：看归属/移出/加入）。
#[tauri::command]
pub async fn list_asset_albums(state: State<'_, AppState>, id: i64) -> Result<Vec<Album>, String> {
    let state = state.inner().clone();
    blocking(move || list_asset_albums_impl(&state, id)).await
}

pub fn list_asset_albums_impl(state: &AppState, asset_id: i64) -> Result<Vec<Album>, String> {
    let member_ids: std::collections::HashSet<i64> = {
        let conn = db::connect(state).map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT album_id FROM album_assets WHERE asset_id = ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![asset_id], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    Ok(list_albums_impl(state)?
        .into_iter()
        .filter(|a| member_ids.contains(&a.id))
        .collect())
}

#[tauri::command]
pub fn create_album(state: State<'_, AppState>, name: String) -> Result<Album, String> {
    create_album_impl(&state, name)
}

pub fn create_album_impl(state: &AppState, name: String) -> Result<Album, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return err("相簿名不能为空");
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let created_at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    conn.execute(
        "INSERT INTO albums (name, created_at) VALUES (?1, ?2)",
        params![name, created_at],
    )
    .map_err(|e| e.to_string())?;
    Ok(Album {
        id: conn.last_insert_rowid(),
        name,
        created_at,
        asset_count: 0,
        cover_asset_id: None,
        cover_thumb_small: None,
    })
}

#[tauri::command]
pub fn rename_album(state: State<'_, AppState>, id: i64, name: String) -> Result<bool, String> {
    rename_album_impl(&state, id, name)
}

pub fn rename_album_impl(state: &AppState, id: i64, name: String) -> Result<bool, String> {
    if name.trim().is_empty() {
        return err("相簿名不能为空");
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let n = conn
        .execute("UPDATE albums SET name = ?1 WHERE id = ?2", params![name.trim(), id])
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

/// 删除相簿：只删相簿与关联，不删照片文件/素材记录。
#[tauri::command]
pub fn delete_album(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    delete_album_impl(&state, id)
}

pub fn delete_album_impl(state: &AppState, id: i64) -> Result<bool, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM album_assets WHERE album_id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    let n = conn
        .execute("DELETE FROM albums WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

/// 加入相簿（已在相簿内的自动跳过）。返回实际新增数。不移动真实文件。
#[tauri::command]
pub async fn add_to_album(
    state: State<'_, AppState>,
    album_id: i64,
    asset_ids: Vec<i64>,
) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || add_to_album_blocking(&state, album_id, asset_ids)).await
}

fn add_to_album_blocking(state: &AppState, album_id: i64, asset_ids: Vec<i64>) -> Result<i64, String> {
    add_to_album_impl(&state, album_id, asset_ids)
}

pub fn add_to_album_impl(
    state: &AppState,
    album_id: i64,
    asset_ids: Vec<i64>,
) -> Result<i64, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let exists: i64 = conn
        .query_row("SELECT COUNT(*) FROM albums WHERE id = ?1", params![album_id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if exists == 0 {
        return err(format!("相簿不存在: {}", album_id));
    }
    let added_at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut added = 0i64;
    for asset_id in asset_ids {
        added += conn
            .execute(
                "INSERT OR IGNORE INTO album_assets (album_id, asset_id, added_at)                  SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM assets WHERE id = ?2 AND deleted_at IS NULL)",
                params![album_id, asset_id, added_at],
            )
            .map_err(|e| e.to_string())? as i64;
    }
    Ok(added)
}

/// 从相簿移除（只解除关联，不删照片）。返回实际移除数。
#[tauri::command]
pub async fn remove_from_album(
    state: State<'_, AppState>,
    album_id: i64,
    asset_ids: Vec<i64>,
) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || remove_from_album_blocking(&state, album_id, asset_ids)).await
}

fn remove_from_album_blocking(state: &AppState, album_id: i64, asset_ids: Vec<i64>) -> Result<i64, String> {
    remove_from_album_impl(&state, album_id, asset_ids)
}

pub fn remove_from_album_impl(
    state: &AppState,
    album_id: i64,
    asset_ids: Vec<i64>,
) -> Result<i64, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut removed = 0i64;
    for asset_id in asset_ids {
        removed += conn
            .execute(
                "DELETE FROM album_assets WHERE album_id = ?1 AND asset_id = ?2",
                params![album_id, asset_id],
            )
            .map_err(|e| e.to_string())? as i64;
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// 智能文件夹
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_smart_folders(state: State<'_, AppState>) -> Result<Vec<SmartFolder>, String> {
    let state = state.inner().clone();
    blocking(move || list_smart_folders_blocking(&state)).await
}

fn list_smart_folders_blocking(state: &AppState) -> Result<Vec<SmartFolder>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, name, rules FROM smart_folders ORDER BY name")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SmartFolder {
                id: r.get(0)?,
                name: r.get(1)?,
                rules: r.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn validate_smart_rules(rules: &str) -> Result<(), String> {
    let parsed = serde_json::from_str::<serde_json::Value>(rules)
        .map_err(|e| format!("rules 不是合法 JSON: {}", e))?;
    let obj = parsed.as_object().ok_or("rules 必须是 JSON 对象")?;
    if obj.is_empty() {
        return err("rules 不能为空");
    }
    for (key, value) in obj {
        let ok = match key.as_str() {
            "tag_id" => value.as_i64().is_some(),
            "tag" | "ai_tag" | "color" => {
                value.as_str().map(|v| !v.trim().is_empty()).unwrap_or(false)
            }
            "favorite" => value.as_bool().is_some(),
            "rating" => value.as_i64().map(|v| (1..=5).contains(&v)).unwrap_or(false),
            "kind" => matches!(value.as_str(), Some("image") | Some("video")),
            "date_from" | "date_to" => value.as_str().map(|v| v.len() >= 10).unwrap_or(false),
            "collection" => matches!(
                value.as_str(),
                Some("screenshots") | Some("selfies") | Some("portraits")
                    | Some("panoramas") | Some("animated") | Some("pets") | Some("recent")
            ),
            _ => false,
        };
        if !ok {
            return err(format!("规则 {} 的值不合法: {}", key, value));
        }
    }
    if let (Some(from), Some(to)) = (
        obj.get("date_from").and_then(|v| v.as_str()),
        obj.get("date_to").and_then(|v| v.as_str()),
    ) {
        if from > to {
            return err("规则日期范围不合法：开始日期晚于结束日期");
        }
    }
    Ok(())
}

#[tauri::command]
pub fn create_smart_folder(
    state: State<'_, AppState>,
    name: String,
    rules: String,
) -> Result<SmartFolder, String> {
    if name.trim().is_empty() {
        return err("智能文件夹名不能为空");
    }
    validate_smart_rules(&rules)?;
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO smart_folders (name, rules) VALUES (?1, ?2)",
        params![name, rules],
    )
    .map_err(|e| e.to_string())?;
    let id = conn.last_insert_rowid();
    Ok(SmartFolder { id, name, rules })
}

#[tauri::command]
pub fn update_smart_folder(
    state: State<'_, AppState>,
    id: i64,
    name: String,
    rules: String,
) -> Result<bool, String> {
    if name.trim().is_empty() {
        return err("智能文件夹名不能为空");
    }
    validate_smart_rules(&rules)?;
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "UPDATE smart_folders SET name = ?1, rules = ?2 WHERE id = ?3",
            params![name, rules, id],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

/// 按 id 批量取路径（复制路径用）：含未加载项，顺序与 ids 一致，缺失跳过。
#[tauri::command]
pub async fn get_asset_paths(state: State<'_, AppState>, ids: Vec<i64>) -> Result<Vec<String>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let conn = db::connect(&state).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(500) {
            let placeholders = chunk.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let sql = format!("SELECT id, path FROM assets WHERE id IN ({})", placeholders);
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            let map: std::collections::HashMap<i64, String> =
                rows.filter_map(|r| r.ok()).collect();
            for id in chunk {
                if let Some(path) = map.get(id) {
                    out.push(path.clone());
                }
            }
        }
        Ok(out)
    })
    .await
}

#[tauri::command]
pub fn delete_smart_folder(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let n = conn
        .execute("DELETE FROM smart_folders WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

// ---------------------------------------------------------------------------
// AI：状态 / 模型下载 / 分类 / 人脸
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_ai_status(state: State<'_, AppState>) -> Result<db::AiStatus, String> {
    let state = state.inner().clone();
    blocking(move || get_ai_status_blocking(&state)).await
}

fn get_ai_status_blocking(state: &AppState) -> Result<db::AiStatus, String> {
    Ok(ai::ai_status(&state))
}

const FACE_DET_DOWNLOAD_URL: &str =
    "https://github.com/opencv/opencv_zoo/raw/main/models/face_detection_yunet/face_detection_yunet_2023mar.onnx";
const FACE_REC_DOWNLOAD_URL: &str =
    "https://github.com/opencv/opencv_zoo/raw/main/models/face_recognition_sface/face_recognition_sface_2021dec.onnx";

#[derive(Serialize)]
pub struct DownloadResult {
    pub ok: bool,
    pub message: String,
}

/// 模型下载源列表：HuggingFace 走 hf-mirror 镜像优先、官方兜底（同路径）；
/// GitHub raw 无可靠官方镜像，保持官方源靠重试+断点续传。
fn download_sources(url: &str) -> Vec<String> {
    if let Some(rest) = url.strip_prefix("https://huggingface.co/") {
        vec![
            format!("https://hf-mirror.com/{}", rest),
            url.to_string(),
        ]
    } else {
        vec![url.to_string()]
    }
}

#[derive(Debug, PartialEq)]
enum ResumeAction {
    /// 206 且 Range 起点与已有字节一致：追加
    Append,
    /// 200（服务器忽略 Range）或已有字节超过总长：从头覆盖
    Overwrite,
    /// 416 且已有字节等于总长：其实已下载完整
    AlreadyComplete,
    /// 416 残文件 / 206 起点错位：响应体不可信，删临时文件从头下
    RestartFresh,
    Retryable,
    Fatal,
}

fn resume_decision(status: u16, existing: u64, range_start: Option<u64>, total: Option<u64>) -> ResumeAction {
    match status {
        200 => ResumeAction::Overwrite,
        206 => {
            if existing > 0 && range_start == Some(existing) {
                ResumeAction::Append
            } else if existing == 0 && range_start == Some(0) {
                ResumeAction::Overwrite
            } else {
                // Range 起点对不上：这段响应体拼不回完整文件，删临时文件重下
                ResumeAction::RestartFresh
            }
        }
        416 => match total {
            Some(t) if existing == t && existing > 0 => ResumeAction::AlreadyComplete,
            // 已有字节 != 总长（或总长未知）：残文件，删掉重下，
            // 绝不能把 416 错误页写进文件再 finalize 成成功
            _ => ResumeAction::RestartFresh,
        },
        408 | 429 => ResumeAction::Retryable,
        400..=499 => ResumeAction::Fatal,
        _ => ResumeAction::Retryable,
    }
}

/// 解析 Content-Range: bytes START-END/TOTAL（TOTAL 可为 *）
fn parse_content_range(v: &str) -> (Option<u64>, Option<u64>) {
    let v = v.trim().strip_prefix("bytes ").unwrap_or(v.trim());
    let (range, total) = match v.split_once('/') {
        Some((r, t)) => (r, t.trim().parse::<u64>().ok()),
        None => (v, None),
    };
    let start = range.split('-').next().and_then(|s| s.trim().parse::<u64>().ok());
    (start, total)
}

/// finalize 前的大小校验：期望总长已知时必须严丝合缝，
/// 多一字节少一字节都说明数据被污染/截断，绝不能把残文件当成功。
/// finalize 前的内容校验：镜像返回 200 错误页（HTML/JSON）时大小校验
/// 可能蒙混过关。ONNX 是 protobuf，首字节应为 field 1 varint tag 0x08；
/// 词表 txt 应为多行 UTF-8 文本。
fn check_model_content(path: &std::path::Path, filename: &str) -> Result<(), String> {
    use std::io::Read;
    let mut head = [0u8; 4096];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .map_err(|e| format!("读取下载文件失败: {}", e))?;
    let head = &head[..n];
    let first = head.iter().find(|b| !b.is_ascii_whitespace()).copied();
    if matches!(first, Some(b'<') | Some(b'{')) {
        return Err("下载到的不是模型文件（疑似错误页面），已拒绝保存".into());
    }
    if filename.ends_with(".onnx") && first != Some(0x08) {
        return Err("下载到的 ONNX 模型格式不正确，已拒绝保存".into());
    }
    if filename.ends_with(".txt") && std::str::from_utf8(head).is_err() {
        return Err("下载到的词表文件不是有效文本，已拒绝保存".into());
    }
    Ok(())
}

fn check_final_size(size: u64, expected: Option<u64>) -> Result<(), String> {
    if size < 1_000 {
        return Err(format!("下载文件过小（{} 字节），可能下载到了错误页面", size));
    }
    if let Some(total) = expected {
        if size != total {
            return Err(format!(
                "下载大小不一致：得到 {} 字节，期望 {} 字节",
                size, total
            ));
        }
    }
    Ok(())
}

/// 跨源续传污染防护：临时文件来自源 A、现在换源 B 续传，且两边声明的总长
/// 不一致 -> 说明不是同一份文件（版本/镜像内容不同），必须删掉重下，
/// 否则拼出来的文件大小对、内容错，模型加载才爆。
fn cross_source_conflict(
    prev_src: Option<&str>,
    prev_total: Option<u64>,
    new_src: &str,
    new_total: Option<u64>,
) -> bool {
    match (prev_src, prev_total, new_total) {
        (Some(prev), Some(pt), Some(nt)) => prev != new_src && pt != nt,
        _ => false,
    }
}

/// 临时文件元数据 sidecar（来源 URL + 已知总长），跨会话也能做跨源污染防护。
fn read_download_meta(meta: &std::path::Path) -> (Option<String>, Option<u64>) {
    let Ok(text) = std::fs::read_to_string(meta) else {
        return (None, None);
    };
    let mut lines = text.lines();
    let src = lines.next().map(|s| s.to_string()).filter(|s| !s.is_empty());
    let total = lines.next().and_then(|s| s.trim().parse::<u64>().ok());
    (src, total)
}

fn write_download_meta(meta: &std::path::Path, src: &str, total: Option<u64>) {
    let _ = std::fs::write(
        meta,
        format!("{}\n{}\n", src, total.map(|t| t.to_string()).unwrap_or_default()),
    );
}

/// 下载单个模型文件到 models/：镜像优先、断点续传、自动重试（退避）、
/// 大小校验后原子改名。失败保留 .download 临时文件，下次点击从断点继续；
/// 但 416/206 错位/跨源大小不一致时临时文件不可信，删掉从头下，
/// 绝不把错误页或拼接残文件 finalize 成"成功"。
#[cfg(test)]
fn download_one(state: &AppState, url: &str, filename: &str) -> Result<u64, String> {
    download_one_ctx(state, url, filename, &crate::tasks::TaskContext::none())
}

/// 可取消/报进度的下载：取消时保留 .download 临时文件与 meta 断点，
/// 不 finalize、不删除，再次点击从断点继续（与中断语义一致）。
/// 重试/续传/大小校验逻辑与原 download_one 完全一致，仅把
/// io::copy 换成逐块拷贝以便检查取消与上报字节进度。
fn download_one_ctx(
    state: &AppState,
    url: &str,
    filename: &str,
    ctx: &crate::tasks::TaskContext,
) -> Result<u64, String> {
    let dir = state.models_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 models 目录失败: {}", e))?;
    let target = dir.join(filename);
    let tmp = dir.join(format!("{}.download", filename));
    let meta = dir.join(format!("{}.download.meta", filename));
    let sources = download_sources(url);
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(30)))
        // 大文件（约 190MB）慢速网络也要下得完：body 总超时给足 1 小时/次尝试
        .timeout_recv_body(Some(std::time::Duration::from_secs(3600)))
        .build()
        .new_agent();

    let finalize = |tmp: &std::path::Path,
                    meta: &std::path::Path,
                    target: &std::path::Path,
                    expected: Option<u64>|
     -> Result<u64, String> {
        let size = std::fs::metadata(tmp).map(|m| m.len()).unwrap_or(0);
        check_final_size(size, expected)
            .and_then(|_| check_model_content(tmp, filename))
            .map_err(|e| {
                // 大小/内容对不上：残文件不可信，删掉避免下次续传继续污染
                let _ = std::fs::remove_file(tmp);
                let _ = std::fs::remove_file(meta);
                e
            })?;
        std::fs::rename(tmp, target).map_err(|e| format!("保存模型失败: {}", e))?;
        let _ = std::fs::remove_file(meta);
        Ok(size)
    };

    let mut last_err = String::new();
    let mut tried: Vec<String> = Vec::new();
    let mut skip_backoff = false;
    // 初次 + 重试，源之间轮换（镜像/官方交替）；RestartFresh 不算失败、不退避
    for attempt in 0..8u32 {
        if ctx.checkpoint() {
            let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
            return Err(format!(
                "下载已取消：已下载 {} 字节保留断点，再次点击下载会从断点继续",
                size
            ));
        }
        if attempt > 0 && !skip_backoff {
            let backoff = std::cmp::min(2u64 << (attempt - 1).min(4), 30);
            // 退避分片睡眠，取消不必等满退避时长
            let mut slept = 0u64;
            while slept < backoff * 1000 && !ctx.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(200));
                slept += 200;
            }
        }
        skip_backoff = false;
        let src = &sources[(attempt as usize) % sources.len()];
        if !tried.contains(src) {
            tried.push(src.clone());
        }
        let existing = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        let mut req = agent
            .get(src.as_str())
            .header("User-Agent", "PicNest/0.1 (model downloader)")
            .header("Accept-Encoding", "identity");
        if existing > 0 {
            req = req.header("Range", format!("bytes={}-", existing));
        }
        let mut resp = match req.call() {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("{} 连接失败: {}", src, e);
                continue;
            }
        };
        let status = resp.status().as_u16();
        let (range_start, range_total) = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .map(parse_content_range)
            .unwrap_or((None, None));
        let content_length = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        // 本次响应声明的总长（206/416 看 Content-Range，200 看 Content-Length）
        let declared_total = range_total.or(content_length);
        // 跨源污染：已有字节来自别的源且总长对不上 -> 删临时文件，从头来
        if existing > 0 && status != 200 {
            let (prev_src, prev_total) = read_download_meta(&meta);
            if cross_source_conflict(prev_src.as_deref(), prev_total, src, declared_total) {
                let _ = std::fs::remove_file(&tmp);
                let _ = std::fs::remove_file(&meta);
                last_err = format!(
                    "来源切换且文件大小不一致（{} 字节 vs {} 字节），已删除临时文件重新下载",
                    prev_total.unwrap_or(0),
                    declared_total.unwrap_or(0)
                );
                skip_backoff = true;
                continue;
            }
        }
        match resume_decision(status, existing, range_start, range_total) {
            ResumeAction::Fatal => {
                // 4xx 先换源再放弃（镜像 404 时官方可能可用）
                if (attempt as usize) + 1 < sources.len() {
                    last_err = format!("{} 返回 HTTP {}", src, status);
                    continue;
                }
                return Err(format!(
                    "下载失败: {} 返回 HTTP {}。已试来源: {}；已下载 {} 字节保留断点",
                    src, status, tried.join(", "), existing
                ));
            }
            ResumeAction::Retryable => {
                last_err = format!("{} 返回 HTTP {}", src, status);
                continue;
            }
            ResumeAction::AlreadyComplete => {
                // 416 且已有字节 == 总长：校验大小后 finalize（不把残文件当成功）
                return finalize(&tmp, &meta, &target, range_total);
            }
            ResumeAction::RestartFresh => {
                // 416 残文件 / 206 起点错位：响应体是错误页或错位片段，
                // 绝不能写入文件。删临时文件，下一轮不带 Range 从头下。
                let _ = std::fs::remove_file(&tmp);
                let _ = std::fs::remove_file(&meta);
                last_err = format!(
                    "{} 返回 HTTP {} 且与已有 {} 字节对不上，已删除临时文件重新下载",
                    src, status, existing
                );
                skip_backoff = true;
                continue;
            }
            action @ (ResumeAction::Append | ResumeAction::Overwrite) => {
                let append = action == ResumeAction::Append;
                let expected_total = if append {
                    range_total.or_else(|| content_length.map(|cl| existing + cl))
                } else {
                    content_length
                };
                write_download_meta(&meta, src, expected_total);
                let file = if append {
                    std::fs::OpenOptions::new().append(true).open(&tmp)
                } else {
                    std::fs::File::create(&tmp)
                };
                let mut file = match file {
                    Ok(f) => f,
                    Err(e) => return Err(format!("写入临时文件失败: {}", e)),
                };
                let mut reader = resp.body_mut().as_reader();
                // 逐块拷贝（等价 io::copy）：每块检查取消、上报字节进度。
                // 取消返回特殊标记错误，上层直接终止不重试、保留断点。
                let copy_result = (|| -> std::io::Result<()> {
                    use std::io::{Read, Write};
                    let base = if append { existing } else { 0 };
                    let mut written = 0u64;
                    let mut buf = [0u8; 64 * 1024];
                    ctx.report(base, expected_total.unwrap_or(0), filename);
                    loop {
                        if ctx.is_cancelled() {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::Interrupted,
                                "picnest-download-cancelled",
                            ));
                        }
                        let n = reader.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        file.write_all(&buf[..n])?;
                        written += n as u64;
                        ctx.report(base + written, expected_total.unwrap_or(0), filename);
                    }
                    file.flush()
                })();
                match copy_result {
                    Ok(_) => {
                        drop(file);
                        let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
                        if let Some(total) = expected_total {
                            if size < total {
                                last_err = format!(
                                    "{} 连接中断：已下载 {}/{} 字节",
                                    src, size, total
                                );
                                continue;
                            }
                            if size > total {
                                // 多出的数据说明拼接已污染，删掉重下（不截断蒙混）
                                let _ = std::fs::remove_file(&tmp);
                                let _ = std::fs::remove_file(&meta);
                                last_err = format!(
                                    "{} 下载大小超出期望（{}/{} 字节），已删除临时文件重新下载",
                                    src, size, total
                                );
                                skip_backoff = true;
                                continue;
                            }
                        }
                        return finalize(&tmp, &meta, &target, expected_total);
                    }
                    Err(e) => {
                        drop(file);
                        let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
                        if ctx.is_cancelled() {
                            return Err(format!(
                                "下载已取消：已下载 {} 字节保留断点，再次点击下载会从断点继续",
                                size
                            ));
                        }
                        last_err = format!("{} 下载中断: {}（已下载 {} 字节）", src, e, size);
                        continue;
                    }
                }
            }
        }
    }
    let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    Err(format!(
        "下载失败（多次重试仍未完成）: {}。已试来源: {}；已下载 {} 字节保留断点，再次点击下载会从断点继续",
        last_err,
        tried.join(", "),
        size
    ))
}

#[tauri::command]
pub async fn download_model(
    state: State<'_, AppState>,
    kind: String,
) -> Result<DownloadResult, String> {
    let state = state.inner().clone();
    // 替换使用中的模型文件在 Windows 上会因文件占用失败：
    // 同模型任务（手动或自动索引）在跑时先拒绝下载。
    let related: &[&str] = match kind.as_str() {
        "clip" | "cnclip" => &[crate::tasks::kind::CLASSIFY, crate::tasks::kind::SEMANTIC],
        "face" => &[crate::tasks::kind::FACES],
        "ocr" => &[crate::tasks::kind::OCR],
        _ => &[],
    };
    if related.iter().any(|k| state.tasks.is_running(k)) {
        return Ok(DownloadResult {
            ok: false,
            message: "相关索引/分类任务正在使用该模型，请等待完成或先取消后再下载（避免替换使用中的模型文件）".into(),
        });
    }
    let handle = match begin_task(&state, crate::tasks::kind::DOWNLOAD, "下载模型") {
        Ok(h) => h,
        Err(e) => return Ok(DownloadResult { ok: false, message: e }),
    };
    blocking(move || {
        let ctx = handle.context();
        let result = download_model_blocking(&state, &kind, &ctx);
        if let Ok(r) = &result {
            handle.finish(&r.message);
            if r.ok {
                // 模型刚就绪：失效旧引擎会话缓存，并自动补跑待索引项
                match kind.as_str() {
                    "clip" | "cnclip" => {
                        crate::semantic::invalidate_engine_cache();
                        // 启发式分类的图片待 zero-shot 重分类
                        if let Ok(conn) = db::connect(&state) {
                            let _ = conn.execute(
                                "UPDATE assets SET ai_tag_source = 'heuristic' WHERE ai_tag_source = 'heuristic_final' AND kind = 'image'",
                                [],
                            );
                        }
                    }
                    "face" => ai::invalidate_face_cache(),
                    "ocr" => crate::ocr::invalidate_engine_cache(),
                    _ => {}
                }
                crate::index_queue::enqueue(state.clone());
            }
        }
        result
    })
    .await
}

fn download_model_blocking(
    state: &AppState,
    kind: &str,
    ctx: &crate::tasks::TaskContext,
) -> Result<DownloadResult, String> {
    // kind -> [(url, filename)]；ocr 需检测+识别+字典三件套
    let files: Vec<(&str, &str)> = match kind {
        // 分类复用 Chinese-CLIP 双塔（英文 CLIP 单塔无法 zero-shot，已退役）
        "clip" | "cnclip" => vec![
            (crate::semantic::CNCLIP_MODEL_URL, crate::semantic::CNCLIP_MODEL_FILE),
            (crate::semantic::CNCLIP_VOCAB_URL, crate::semantic::CNCLIP_VOCAB_FILE),
        ],
        "face" => vec![
            (FACE_DET_DOWNLOAD_URL, ai::FACE_DET_MODEL_FILE),
            (FACE_REC_DOWNLOAD_URL, ai::FACE_REC_MODEL_FILE),
        ],
        "ocr" => vec![
            (crate::ocr::OCR_DET_URL, crate::ocr::OCR_DET_FILE),
            (crate::ocr::OCR_REC_URL, crate::ocr::OCR_REC_FILE),
            (crate::ocr::OCR_KEYS_URL, crate::ocr::OCR_KEYS_FILE),
        ],
        _ => {
            return Ok(DownloadResult {
                ok: false,
                message: format!("未知的模型类型: {}（仅支持 clip / face / ocr / cnclip）", kind),
            })
        }
    };
    let mut total = 0u64;
    let mut names = Vec::new();
    for (url, filename) in files {
        match download_one_ctx(state, url, filename, ctx) {
            Ok(size) => {
                total += size;
                names.push(filename.to_string());
            }
            Err(e) => {
                return Ok(DownloadResult {
                    ok: false,
                    message: format!("{} 下载失败: {}（已下载: {}）", filename, e, names.join(", ")),
                })
            }
        }
    }
    Ok(DownloadResult {
        ok: true,
        message: format!(
            "已下载 {}（共 {} 字节）到 {}",
            names.join(", "),
            total,
            state.models_dir().display()
        ),
    })
}

// ---------------------------------------------------------------------------
// OCR 文字搜索
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_ocr_status(state: State<'_, AppState>) -> Result<crate::ocr::OcrStatus, String> {
    let state = state.inner().clone();
    blocking(move || get_ocr_status_blocking(&state)).await
}

fn get_ocr_status_blocking(state: &AppState) -> Result<crate::ocr::OcrStatus, String> {
    Ok(crate::ocr::ocr_status(&state))
}

#[tauri::command]
pub async fn run_ocr_index(
    state: State<'_, AppState>,
    ids: Option<Vec<i64>>,
) -> Result<crate::ocr::OcrIndexResult, String> {
    let state = state.inner().clone();
    if state.tasks.is_running(crate::tasks::kind::DOWNLOAD) {
        return Ok(busy_result_ocr(format!(
            "模型下载正在进行，请等待下载完成或先取消后再运行OCR 索引"
        )));
    }
    let handle = match begin_task(&state, crate::tasks::kind::OCR, "OCR 索引") {
        Ok(h) => h,
        Err(e) => {
            return Ok(crate::ocr::OcrIndexResult {
                indexed: 0,
                with_text: 0,
                skipped: 0,
                errors: vec![],
                message: e,
            })
        }
    };
    blocking(move || {
        let result = crate::ocr::run_ocr_index_ctx(&state, ids, &handle.context());
        handle.finish(&result.message);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn clear_ocr_index(state: State<'_, AppState>) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || clear_ocr_index_blocking(&state)).await
}

fn clear_ocr_index_blocking(state: &AppState) -> Result<i64, String> {
    crate::ocr::clear_ocr_index(&state)
}

// ---------------------------------------------------------------------------
// 语义搜索（Chinese-CLIP）
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_semantic_status(
    state: State<'_, AppState>,
) -> Result<crate::semantic::SemanticStatus, String> {
    let state = state.inner().clone();
    blocking(move || get_semantic_status_blocking(&state)).await
}

fn get_semantic_status_blocking(state: &AppState) -> Result<crate::semantic::SemanticStatus, String> {
    Ok(crate::semantic::semantic_status(&state))
}

#[tauri::command]
pub async fn run_semantic_index(
    state: State<'_, AppState>,
    ids: Option<Vec<i64>>,
) -> Result<crate::semantic::SemanticIndexResult, String> {
    let state = state.inner().clone();
    if state.tasks.is_running(crate::tasks::kind::DOWNLOAD) {
        return Ok(busy_result_semantic(format!(
            "模型下载正在进行，请等待下载完成或先取消后再运行语义索引"
        )));
    }
    let handle = match begin_task(&state, crate::tasks::kind::SEMANTIC, "语义索引") {
        Ok(h) => h,
        Err(e) => {
            return Ok(crate::semantic::SemanticIndexResult {
                indexed: 0,
                errors: vec![],
                message: e,
            })
        }
    };
    blocking(move || {
        let result =
            crate::semantic::run_semantic_index_ctx(&state, ids, &handle.context());
        handle.finish(&result.message);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn clear_semantic_index(state: State<'_, AppState>) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || clear_semantic_index_blocking(&state)).await
}

fn clear_semantic_index_blocking(state: &AppState) -> Result<i64, String> {
    crate::semantic::clear_semantic_index(&state)
}

#[tauri::command]
pub async fn classify_assets(
    state: State<'_, AppState>,
    ids: Option<Vec<i64>>,
) -> Result<ai::ClassifyResult, String> {
    let state = state.inner().clone();
    if state.tasks.is_running(crate::tasks::kind::DOWNLOAD) {
        return Ok(busy_result_classify(format!(
            "模型下载正在进行，请等待下载完成或先取消后再运行AI 分类"
        )));
    }
    let handle = match begin_task(&state, crate::tasks::kind::CLASSIFY, "AI 分类") {
        Ok(h) => h,
        Err(e) => {
            return Ok(ai::ClassifyResult {
                classified: 0,
                used_clip: false,
                fallback: false,
                message: e,
            })
        }
    };
    blocking(move || {
        let result = ai::classify_assets_ctx(&state, ids, &handle.context());
        handle.finish(&result.message);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn detect_faces(
    state: State<'_, AppState>,
    ids: Option<Vec<i64>>,
) -> Result<ai::DetectResult, String> {
    let state = state.inner().clone();
    if state.tasks.is_running(crate::tasks::kind::DOWNLOAD) {
        return Ok(busy_result_faces(format!(
            "模型下载正在进行，请等待下载完成或先取消后再运行人脸检测"
        )));
    }
    let handle = match begin_task(&state, crate::tasks::kind::FACES, "人脸检测") {
        Ok(h) => h,
        Err(e) => {
            return Ok(ai::DetectResult {
                faces: 0,
                used_model: false,
                message: e,
            })
        }
    };
    blocking(move || {
        let result = ai::detect_faces_ctx(&state, ids, &handle.context());
        handle.finish(&result.message);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub fn save_ai_labels(state: State<'_, AppState>, labels: Vec<String>) -> Result<bool, String> {
    let labels: Vec<String> = labels
        .into_iter()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    ai::save_ai_labels(&state, &labels)?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// 人物
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_persons(state: State<'_, AppState>) -> Result<Vec<Person>, String> {
    let state = state.inner().clone();
    blocking(move || list_persons_blocking(&state)).await
}

pub fn list_persons_blocking(state: &AppState) -> Result<Vec<Person>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT p.id, p.name, COUNT(f.id), \
             COALESCE( \
               (SELECT f0.asset_id FROM faces f0 JOIN assets a0 ON a0.id = f0.asset_id \
                WHERE f0.id = p.cover_face_id AND f0.person_id = p.id \
                AND a0.deleted_at IS NULL AND a0.hidden = 0 LIMIT 1), \
               (SELECT f2.asset_id FROM faces f2 JOIN assets a2 ON a2.id = f2.asset_id \
                WHERE f2.person_id = p.id AND a2.deleted_at IS NULL AND a2.hidden = 0 LIMIT 1)) \
             FROM persons p LEFT JOIN faces f ON f.person_id = p.id \
             AND f.asset_id IN (SELECT id FROM assets WHERE deleted_at IS NULL AND hidden = 0) \
             GROUP BY p.id HAVING COUNT(f.id) > 0 ORDER BY p.id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Person {
                id: r.get(0)?,
                name: r.get(1)?,
                face_count: r.get(2)?,
                cover_asset_id: r.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rename_person(state: State<'_, AppState>, id: i64, name: String) -> Result<bool, String> {
    if name.trim().is_empty() {
        return err("人物名不能为空");
    }
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "UPDATE persons SET name = ?1 WHERE id = ?2",
            params![name.trim(), id],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

#[tauri::command]
pub async fn merge_persons(
    state: State<'_, AppState>,
    source_id: i64,
    target_id: i64,
) -> Result<bool, String> {
    let state = state.inner().clone();
    blocking(move || merge_persons_blocking(&state, source_id, target_id)).await
}

fn merge_persons_blocking(state: &AppState, source_id: i64, target_id: i64) -> Result<bool, String> {
    if source_id == target_id {
        return Ok(false);
    }
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM persons WHERE id IN (?1, ?2)",
            params![source_id, target_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if exists < 2 {
        return Ok(false);
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE faces SET person_id = ?1 WHERE person_id = ?2",
        params![target_id, source_id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM persons WHERE id = ?1", params![source_id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub async fn split_person(
    state: State<'_, AppState>,
    person_id: i64,
    face_ids: Vec<i64>,
) -> Result<i64, String> {
    let state = state.inner().clone();
    blocking(move || split_person_blocking(&state, person_id, face_ids)).await
}

fn split_person_blocking(state: &AppState, person_id: i64, face_ids: Vec<i64>) -> Result<i64, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let person_exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM persons WHERE id = ?1",
            params![person_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if person_exists == 0 {
        return err(format!("人物不存在: {}", person_id));
    }
    if face_ids.is_empty() {
        return err("请指定要拆分的人脸 id");
    }
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM persons", [], |r| r.get(0))
        .unwrap_or(0);
    let name = format!("人物{}", n + 1);
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("INSERT INTO persons (name) VALUES (?1)", params![name])
        .map_err(|e| e.to_string())?;
    let new_id = tx.last_insert_rowid();
    let mut moved = 0usize;
    for fid in &face_ids {
        moved += tx
            .execute(
                "UPDATE faces SET person_id = ?1 WHERE id = ?2 AND person_id = ?3",
                params![new_id, fid, person_id],
            )
            .map_err(|e| e.to_string())?;
    }
    if moved == 0 {
        // 无有效人脸：回滚，不留空人物
        return err("指定的人脸不属于该人物，未拆分");
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(new_id)
}

#[tauri::command]
pub async fn search_person_assets(
    state: State<'_, AppState>,
    person_id: i64,
) -> Result<Vec<Asset>, String> {
    let state = state.inner().clone();
    blocking(move || search_person_assets_blocking(&state, person_id)).await
}

fn search_person_assets_blocking(state: &AppState, person_id: i64) -> Result<Vec<Asset>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {} FROM assets WHERE id IN \
             (SELECT asset_id FROM faces WHERE person_id = ?1) AND deleted_at IS NULL AND hidden = 0 ORDER BY COALESCE(taken_at, created_at) DESC, id DESC",
            db::ASSET_COLUMNS
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![person_id], db::asset_from_row)
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    Ok(with_thumbs_batch(&state, items))
}

#[tauri::command]
pub async fn list_faces(state: State<'_, AppState>) -> Result<Vec<Face>, String> {
    let state = state.inner().clone();
    blocking(move || list_faces_blocking(&state)).await
}

fn list_faces_blocking(state: &AppState) -> Result<Vec<Face>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT f.id, f.asset_id, f.person_id, f.bbox, f.confidence, f.ignored, f.removed_person_id FROM faces f JOIN assets a ON a.id = f.asset_id WHERE a.deleted_at IS NULL AND a.hidden = 0 AND f.ignored = 0 ORDER BY f.id LIMIT 5000")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Face {
                id: r.get(0)?,
                asset_id: r.get(1)?,
                person_id: r.get(2)?,
                bbox: r.get(3)?,
                confidence: r.get(4)?,
                ignored: r.get::<_, i64>(5)? != 0,
                removed_person_id: r.get(6)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}


/// 从人物移除人脸（可测）：只解除关联并打 ignored 标记，
/// 不删照片文件；重跑检测/聚类时 ignored 人脸不会被加回（见 ai::detect_faces）。
pub fn remove_faces_from_person(
    conn: &rusqlite::Connection,
    person_id: i64,
    asset_ids: &[i64],
) -> (i64, Vec<String>) {
    let mut removed = 0i64;
    let mut errors = Vec::new();
    for asset_id in asset_ids {
        match conn.execute(
            "UPDATE faces SET person_id = NULL, ignored = 1, removed_person_id = ?1 \
             WHERE person_id = ?1 AND asset_id = ?2",
            params![person_id, asset_id],
        ) {
            Ok(n) if n > 0 => removed += n as i64,
            Ok(_) => errors.push(format!("素材 {} 不在此人物下", asset_id)),
            Err(e) => errors.push(format!("素材 {}: {}", asset_id, e)),
        }
    }
    (removed, errors)
}

#[derive(Serialize)]
pub struct RemoveFacesResult { pub removed: i64, pub errors: Vec<String> }

#[tauri::command]
pub async fn remove_from_person(
    state: State<'_, AppState>,
    person_id: i64,
    asset_ids: Vec<i64>,
) -> Result<RemoveFacesResult, String> {
    let state = state.inner().clone();
    blocking(move || remove_from_person_blocking(&state, person_id, asset_ids)).await
}

fn remove_from_person_blocking(state: &AppState, person_id: i64, asset_ids: Vec<i64>) -> Result<RemoveFacesResult, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let (removed, errors) = remove_faces_from_person(&conn, person_id, &asset_ids);
    Ok(RemoveFacesResult { removed, errors })
}

#[derive(Serialize)]
pub struct AssetPerson {
    pub face_id: i64,
    pub person_id: Option<i64>,
    pub person_name: Option<String>,
    pub bbox: String,
    pub confidence: f64,
}

#[tauri::command]
pub async fn list_asset_persons(
    state: State<'_, AppState>,
    asset_id: i64,
) -> Result<Vec<AssetPerson>, String> {
    let state = state.inner().clone();
    blocking(move || list_asset_persons_blocking(&state, asset_id)).await
}

fn list_asset_persons_blocking(state: &AppState, asset_id: i64) -> Result<Vec<AssetPerson>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let mut stmt = conn.prepare(
        "SELECT f.id, f.person_id, p.name, f.bbox, f.confidence FROM faces f \
         LEFT JOIN persons p ON p.id = f.person_id \
         WHERE f.asset_id = ?1 AND f.ignored = 0 ORDER BY f.id",
    ).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params![asset_id], |r| Ok(AssetPerson {
        face_id: r.get(0)?, person_id: r.get(1)?, person_name: r.get(2)?,
        bbox: r.get(3)?, confidence: r.get(4)?,
    })).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// 改派人脸到其他人物（清除 ignored 标记）。
#[tauri::command]
pub fn assign_face_to_person(
    state: State<'_, AppState>,
    face_id: i64,
    person_id: i64,
) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let exists: i64 = conn.query_row("SELECT COUNT(*) FROM persons WHERE id = ?1", params![person_id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if exists == 0 { return err(format!("人物不存在: {}", person_id)); }
    let n = conn.execute(
        "UPDATE faces SET person_id = ?1, ignored = 0, removed_person_id = NULL WHERE id = ?2",
        params![person_id, face_id],
    ).map_err(|e| e.to_string())?;
    Ok(n > 0)
}

// ---------------------------------------------------------------------------
// XMP / 导出 / 备份 / 打开所在文件夹 / 文件夹管理
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct WriteXmpResult {
    pub written: i64,
    pub errors: Vec<String>,
}

#[tauri::command]
pub async fn write_xmp(
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> Result<WriteXmpResult, String> {
    let state = state.inner().clone();
    let handle = begin_task(&state, crate::tasks::kind::XMP, "写入 XMP")?;
    blocking(move || {
        let ctx = handle.context();
        let result = write_xmp_blocking(&state, ids, &ctx);
        handle.finish(match &result {
            Ok(_) => "完成",
            Err(e) => e.as_str(),
        });
        result
    })
    .await
}

fn write_xmp_blocking(
    state: &AppState,
    ids: Vec<i64>,
    ctx: &crate::tasks::TaskContext,
) -> Result<WriteXmpResult, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut written = 0i64;
    let mut errors = Vec::new();
    let total = ids.len() as u64;
    ctx.report(0, total, "写入 XMP");
    for (done, id) in ids.into_iter().enumerate() {
        if ctx.checkpoint() {
            errors.push(format!(
                "已取消：已处理 {}/{}，剩余 {} 项未写入 XMP",
                done,
                total,
                total - done as u64
            ));
            break;
        }
        ctx.report(done as u64 + 1, total, "写入 XMP");
        let asset = match db::get_asset_by_id(&conn, id) {
            Ok(Some(a)) => a,
            _ => {
                errors.push(format!("资产 {} 不存在", id));
                continue;
            }
        };
        if asset.deleted_at.is_some() {
            errors.push(format!("{}: 已在最近删除中，请先恢复", asset.filename));
            continue;
        }
        let tags = db::tags_for_asset(&conn, id).unwrap_or_default();
        let description = asset.caption.clone().unwrap_or_default();
        match crate::xmp::write_sidecar(&asset, &tags, &description) {
            Ok(_) => written += 1,
            Err(e) => errors.push(format!("{}: {}", asset.path, e)),
        }
    }
    Ok(WriteXmpResult { written, errors })
}

#[derive(Serialize)]
pub struct OkMessage {
    pub ok: bool,
    pub message: String,
}

#[tauri::command]
pub async fn export_library(
    state: State<'_, AppState>,
    path: String,
) -> Result<OkMessage, String> {
    let state = state.inner().clone();
    let handle = match begin_task(&state, crate::tasks::kind::EXPORT, "导出库") {
        Ok(h) => h,
        Err(e) => return Ok(OkMessage { ok: false, message: e }),
    };
    blocking(move || {
        handle.set_phase("导出库");
        let result = match crate::backup::export_library_ctx(&state, &path, &handle.context()) {
            Ok(msg) => OkMessage { ok: true, message: msg },
            Err(e) => OkMessage { ok: false, message: e },
        };
        handle.finish(&result.message);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn backup_library(
    state: State<'_, AppState>,
    path: String,
) -> Result<OkMessage, String> {
    let state = state.inner().clone();
    let handle = match begin_task(&state, crate::tasks::kind::EXPORT, "备份库") {
        Ok(h) => h,
        Err(e) => return Ok(OkMessage { ok: false, message: e }),
    };
    blocking(move || {
        handle.set_phase("备份库");
        let result = match crate::backup::backup_library_ctx(&state, &path, &handle.context()) {
            Ok(msg) => OkMessage { ok: true, message: msg },
            Err(e) => OkMessage { ok: false, message: e },
        };
        handle.finish(&result.message);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn open_in_folder(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let state = state.inner().clone();
    blocking(move || open_in_folder_blocking(&state, id)).await
}

fn open_in_folder_blocking(state: &AppState, id: i64) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let asset = get_asset_or_err(&conn, id)?;
    let path = PathBuf::from(&asset.path);
    if !path.exists() {
        return Ok(false);
    }
    let parent = path.parent().unwrap_or(Path::new("/"));
    #[cfg(target_os = "windows")]
    let result = crate::proc::command("explorer")
        .arg("/select,")
        .arg(&path)
        .status();
    #[cfg(target_os = "macos")]
    let result = crate::proc::command("open")
        .arg("-R")
        .arg(&path)
        .status();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let result = crate::proc::command("xdg-open").arg(parent).status();
    Ok(result.map(|s| s.success()).unwrap_or(false))
}

/// 用系统默认程序打开原文件（查看器里视频/图片格式无法内嵌解码时的兜底）。
#[tauri::command]
pub async fn open_file(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let state = state.inner().clone();
    blocking(move || open_file_blocking(&state, id)).await
}

fn open_file_blocking(state: &AppState, id: i64) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let asset = get_asset_or_err(&conn, id)?;
    let path = PathBuf::from(&asset.path);
    if !path.exists() {
        return Ok(false);
    }
    #[cfg(target_os = "windows")]
    // 不经 cmd shell，避免文件名含 & 等特殊字符被再解析执行
    let result = crate::proc::command("rundll32")
        .arg("url.dll,FileProtocolHandler")
        .arg(&path)
        .status();
    #[cfg(target_os = "macos")]
    let result = crate::proc::command("open").arg(&path).status();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let result = crate::proc::command("xdg-open").arg(&path).status();
    Ok(result.map(|s| s.success()).unwrap_or(false))
}

#[tauri::command]
pub async fn get_folders(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let state = state.inner().clone();
    blocking(move || get_folders_blocking(&state)).await
}

fn get_folders_blocking(state: &AppState) -> Result<Vec<String>, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT path FROM folders ORDER BY path")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_folder(state: State<'_, AppState>, path: String) -> Result<bool, String> {
    if !Path::new(&path).is_dir() {
        return Ok(false);
    }
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO folders (path) VALUES (?1)",
            params![path],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

#[tauri::command]
pub fn remove_folder(state: State<'_, AppState>, path: String) -> Result<bool, String> {
    let conn = db::connect(&state).map_err(|e| e.to_string())?;
    let n = conn
        .execute("DELETE FROM folders WHERE path = ?1", params![path])
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}


#[cfg(test)]
mod recently_deleted_tests {
    use super::*;
    use crate::db::{self, NewAsset};

    pub(crate) fn setup(name: &str) -> (rusqlite::Connection, std::path::PathBuf, Vec<i64>, Vec<std::path::PathBuf>) {
        let base = std::env::temp_dir().join(format!("picnest-trash-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src"); let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap(); std::fs::create_dir_all(lib.join("thumbs/small")).unwrap();
        std::fs::create_dir_all(lib.join("thumbs/large")).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let mut conn = db::connect_path(&lib.join("library.db")).unwrap();
        let mut paths = Vec::new(); let mut assets = Vec::new();
        for i in 0..3 {
            let p = src.join(format!("photo{}.jpg", i));
            std::fs::write(&p, b"fake-jpeg").unwrap(); paths.push(p.clone());
            assets.push(NewAsset { path: p.to_string_lossy().to_string(), filename: format!("photo{}.jpg", i),
                format: "jpg".into(), kind: "image".into(), size: 9, width: 10, height: 10, duration: 0.0,
                taken_at: None, mtime: 1700000000, sha256: Some("42f114e0f62e883f51ee40aba3670315c6fefcb88f36b4058e5a99eab2c5f534".into()), phash: None, exif_json: "{}".into(), lat: None, lon: None });
        }
        let ids = db::insert_assets_batch(&mut conn, &assets).unwrap();
        // 标签+评分+收藏，验证恢复保留
        conn.execute("INSERT INTO tags (name, color) VALUES ('家人','#007AFF')", []).unwrap();
        let tag_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)", params![ids[0], tag_id]).unwrap();
        conn.execute("UPDATE assets SET rating=5, favorite=1 WHERE id=?1", params![ids[0]]).unwrap();
        for id in &ids {
            std::fs::write(crate::thumbs::small_path(&lib, *id), b"t").unwrap();
            std::fs::write(crate::thumbs::large_path(&lib, *id), b"t").unwrap();
        }
        (conn, lib, ids, paths)
    }
    fn count(conn: &rusqlite::Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn soft_delete_restore_and_list_exclusion() {
        let (conn, lib, ids, paths) = setup("soft");
        let (deleted, errors) = soft_delete_assets(&conn, &[ids[0]], "2026-12-10T00:00:00");
        assert_eq!((deleted, errors.len()), (1, 0));
        // 原文件与缩略图不动
        assert!(paths[0].exists());
        assert!(crate::thumbs::small_path(&lib, ids[0]).exists());
        // 正常列表排除、最近删除只含已删
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets WHERE deleted_at IS NOT NULL"), 1);
        // 重扫 upsert 不复活（insert_assets_batch 不清 deleted_at）
        let mut conn2 = db::connect_path(&lib.join("library.db")).unwrap();
        let again = vec![NewAsset { path: paths[0].to_string_lossy().to_string(), filename: "photo0.jpg".into(),
            format: "jpg".into(), kind: "image".into(), size: 9, width: 10, height: 10, duration: 0.0,
            taken_at: None, mtime: 1700000001, sha256: Some(format!("{:064}", 0)), phash: None, exif_json: "{}".into(), lat: None, lon: None }];
        db::insert_assets_batch(&mut conn2, &again).unwrap();
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets WHERE deleted_at IS NOT NULL"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets"), 3, "no duplicate row");
        // 恢复：标签评分收藏保留
        let (restored, errors) = restore_assets(&conn, &[ids[0]]);
        assert_eq!((restored, errors.len()), (1, 0));
        let a = db::get_asset_by_id(&conn, ids[0]).unwrap().unwrap();
        assert!(a.deleted_at.is_none() && a.rating == 5 && a.favorite);
        assert_eq!(db::tags_for_asset(&conn, ids[0]).unwrap().len(), 1);
    }

    #[test]
    fn permanent_delete_only_from_trash_and_failure_keeps_record() {
        let (conn, lib, ids, paths) = setup("perm");
        // 未软删不能彻底删除
        let (d, e) = permanent_delete_assets(&conn, &lib, &[ids[1]], &|p| std::fs::remove_file(p).map_err(|x| x.to_string()));
        assert_eq!(d, 0); assert_eq!(e.len(), 1); assert!(paths[1].exists());
        soft_delete_assets(&conn, &[ids[1], ids[2]], "2026-12-10T00:00:00");
        // 回收站失败：保留库记录与文件
        let (d, e) = permanent_delete_assets(&conn, &lib, &[ids[1]], &|_| Err("trash full".into()));
        assert_eq!(d, 0); assert_eq!(e.len(), 1);
        assert!(db::get_asset_by_id(&conn, ids[1]).unwrap().is_some());
        assert!(paths[1].exists());
        // 成功：文件删、库记录删、缩略图删
        let (d, e) = permanent_delete_assets(&conn, &lib, &[ids[2]], &|p| std::fs::remove_file(p).map_err(|x| x.to_string()));
        assert_eq!((d, e.len()), (1, 0));
        assert!(!paths[2].exists());
        assert!(db::get_asset_by_id(&conn, ids[2]).unwrap().is_none());
        assert!(!crate::thumbs::small_path(&lib, ids[2]).exists());
    }

    #[test]
    fn purge_expired_after_30_days() {
        let (conn, lib, ids, paths) = setup("purge");
        soft_delete_assets(&conn, &[ids[0]], "2026-11-01T00:00:00"); // 39天前（相对cutoff）
        soft_delete_assets(&conn, &[ids[1]], "2026-12-09T00:00:00"); // 未过期
        let (d, e) = purge_expired_deleted(&conn, &lib, "2026-11-10T00:00:00",
            &|p| std::fs::remove_file(p).map_err(|x| x.to_string()));
        assert_eq!((d, e.len()), (1, 0));
        assert!(!paths[0].exists() && paths[1].exists());
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets WHERE deleted_at IS NOT NULL"), 1);
    }

    #[test]
    fn migration_adds_deleted_at_to_old_db() {
        let dir = std::env::temp_dir().join(format!("picnest-old-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE assets (id INTEGER PRIMARY KEY, path TEXT UNIQUE, filename TEXT); INSERT INTO assets VALUES (1,'/tmp/a.jpg','a.jpg');").unwrap();
        }
        // init_db 建其余表 + 迁移补列（旧 assets 表缺很多列时 SCHEMA 的 CREATE IF NOT EXISTS 不会改它，
        // 故这里只验证 migrate 本身）
        let conn = rusqlite::Connection::open(&path).unwrap();
        db::migrate(&conn).unwrap();
        db::migrate(&conn).unwrap(); // 幂等
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn list_asset_ids_covers_full_filter_beyond_page() {
        let (conn, lib, ids, _paths) = setup("ids");
        soft_delete_assets(&conn, &[ids[2]], "2026-12-10T00:00:00");
        let state = crate::AppState::new(lib.clone());
        // 正常视图全选：排除最近删除
        let all = list_assets_impl(&state, AssetFilter { limit: Some(100_000), ..Default::default() }, 100_000).unwrap();
        assert_eq!(all.total, 2);
        assert_eq!(all.items.len(), 2);
        // 最近删除全选
        let trash = list_assets_impl(&state, AssetFilter { deleted_only: Some(true), limit: Some(100_000), ..Default::default() }, 100_000).unwrap();
        assert_eq!(trash.items.iter().map(|a| a.id).collect::<Vec<_>>(), vec![ids[2]]);
        // 移动同名冲突不覆盖
        let dir = lib.join("dest"); std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("photo0.jpg"); std::fs::write(&existing, b"keep-me").unwrap();
        let src = std::path::PathBuf::from(db::get_asset_by_id(&conn, ids[0]).unwrap().unwrap().path);
        let r = move_file_cross_device(&src, &existing);
        assert!(r.is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep-me");
        assert!(src.exists());
    }

    #[test]
    fn remove_from_person_excludes_from_person_queries() {
        let (conn, _lib, ids, paths) = setup("face-remove");
        conn.execute("INSERT INTO persons (name) VALUES ('妈妈')", []).unwrap();
        let pid = conn.last_insert_rowid();
        for id in &ids[..2] {
            conn.execute(
                "INSERT INTO faces (asset_id, bbox, person_id, confidence) VALUES (?1, '{}', ?2, 0.95)",
                params![id, pid],
            ).unwrap();
        }
        let person_assets = |c: &rusqlite::Connection| -> i64 {
            c.query_row(
                "SELECT COUNT(*) FROM assets WHERE id IN (SELECT asset_id FROM faces WHERE person_id = ?1 AND ignored = 0) AND deleted_at IS NULL",
                params![pid], |r| r.get(0)).unwrap()
        };
        assert_eq!(person_assets(&conn), 2);
        let (removed, errors) = remove_faces_from_person(&conn, pid, &[ids[0]]);
        assert_eq!((removed, errors.len()), (1, 0));
        assert_eq!(person_assets(&conn), 1, "removed photo no longer under person");
        assert!(paths[0].exists(), "photo file untouched");
        // ignored 标记保留，供重跑检测防复活
        let ignored = crate::ai::load_ignored_faces(&conn, ids[0]);
        assert_eq!(ignored.len(), 1);
        assert_eq!(ignored[0].removed_person_id, Some(pid));
        // 重复移除报错不误伤
        let (removed, errors) = remove_faces_from_person(&conn, pid, &[ids[0]]);
        assert_eq!(removed, 0); assert_eq!(errors.len(), 1);
    }

    #[test]
    fn ai_tag_filter_counts_and_search() {
        let (conn, lib, ids, _paths) = setup("ai-tag");
        conn.execute("UPDATE assets SET ai_tags = '[\"风景\",\"旅行\"]' WHERE id = ?1", params![ids[0]]).unwrap();
        conn.execute("UPDATE assets SET ai_tags = '[\"风景\"]' WHERE id = ?1", params![ids[1]]).unwrap();
        conn.execute("UPDATE assets SET ai_tags = '[\"美食\"]' WHERE id = ?1", params![ids[2]]).unwrap();
        // 计数
        let counts = ai_tag_counts(&conn).unwrap();
        assert_eq!(counts.iter().map(|c| (c.name.as_str(), c.count)).collect::<Vec<_>>(),
                   vec![("风景", 2), ("旅行", 1), ("美食", 1)]);
        let state = crate::AppState::new(lib.clone());
        // ai_tag 过滤（全选 id 同路径）
        let out = list_assets_impl(&state, AssetFilter { ai_tag: Some("风景".into()), limit: Some(100_000), ..Default::default() }, 100_000).unwrap();
        assert_eq!(out.total, 2);
        // 搜索命中 ai_tags（文件名不含“风景”）
        let out = list_assets_impl(&state, AssetFilter { query: Some("风景".into()), ..Default::default() }, 1000).unwrap();
        assert_eq!(out.total, 2, "search should match ai_tags");
        // 最近删除排除：删掉一张风景后计数与过滤都减少
        soft_delete_assets(&conn, &[ids[0]], "2026-12-10T00:00:00");
        let counts = ai_tag_counts(&conn).unwrap();
        assert_eq!(counts.iter().find(|c| c.name == "风景").unwrap().count, 1);
        let out = list_assets_impl(&state, AssetFilter { ai_tag: Some("风景".into()), ..Default::default() }, 1000).unwrap();
        assert_eq!(out.total, 1);
    }
    #[test]
    fn list_asset_ids_matches_list_and_stats_single_pass() {
        let (conn, lib, ids, _paths) = setup("ids-match");
        let state = crate::AppState::new(lib.clone());
        conn.execute("UPDATE assets SET ai_tags = '[\"风景\"]', caption = '海边日落', ocr_text = '中国建设银行' WHERE id = ?1", params![ids[0]]).unwrap();
        conn.execute("UPDATE assets SET filename = 'Screenshot_1.png', format = 'png', width = 1080, height = 2400 WHERE id = ?1", params![ids[1]]).unwrap();
        conn.execute("UPDATE assets SET hidden = 1 WHERE id = ?1", params![ids[2]]).unwrap();
        // 全选 id 与 list 结果一致（默认/搜索/ai_tag/收藏/最近删除）
        for filter in [
            AssetFilter::default(),
            AssetFilter { query: Some("海边".into()), ..Default::default() },
            AssetFilter { query: Some("银行".into()), ..Default::default() },
            AssetFilter { ai_tag: Some("风景".into()), ..Default::default() },
            AssetFilter { favorite: Some(true), ..Default::default() },
            AssetFilter { deleted_only: Some(true), ..Default::default() },
            AssetFilter { collection: Some("hidden".into()), ..Default::default() },
        ] {
            let listed = list_assets_impl(&state, AssetFilter { limit: Some(100_000), ..filter.clone() }, 100_000).unwrap();
            let selected = list_asset_ids_impl(&state, filter).unwrap();
            assert_eq!(
                selected,
                listed.items.iter().map(|a| a.id).collect::<Vec<_>>(),
                "ids must match list order/content"
            );
            assert_eq!(selected.len() as i64, listed.total);
        }
        // stats 单趟聚合结果正确：可见 2（1 隐藏），截图 1，隐藏 1
        let stats = get_library_stats_blocking(&state).unwrap();
        assert_eq!(stats.total, 2);
        assert_eq!(stats.images, 2);
        assert_eq!(stats.videos, 0);
        assert_eq!(stats.hidden, 1);
        assert_eq!(stats.screenshots, 1);
        assert_eq!(stats.recently_deleted, 0);
        assert_eq!(stats.tags, 1);
        assert_eq!(stats.scanned, stats.total);
    }

    #[test]
    fn bigram_search_consistent_with_like() {
        let (conn, lib, ids, _paths) = setup("bigram");
        let state = crate::AppState::new(lib.clone());
        // ids[0]: 说明含海边、OCR 含银行；ids[1]: 文件名海边；ids[2]: 无关
        conn.execute("UPDATE assets SET caption = '海边日落', ocr_text = '中国建设银行账单', ai_tags = '[\"海滩\"]' WHERE id = ?1", params![ids[0]]).unwrap();
        conn.execute("UPDATE assets SET filename = '风景_海边.jpg', path = '/tmp/风景_海边.jpg' WHERE id = ?1", params![ids[1]]).unwrap();
        conn.execute("UPDATE assets SET filename = 'IMG_2024.jpg', path = '/tmp/IMG_2024.jpg', caption = 'sea beach' WHERE id = ?1", params![ids[2]]).unwrap();
        let search = |q: &str| -> Vec<i64> {
            let mut got = list_asset_ids_impl(&state, AssetFilter { query: Some(q.into()), ..Default::default() }).unwrap();
            got.sort();
            got
        };
        let expect = |v: &[i64]| { let mut v = v.to_vec(); v.sort(); v };
        assert_eq!(search("海边"), expect(&[ids[0], ids[1]]));
        assert_eq!(search("银行"), expect(&[ids[0]]));
        assert_eq!(search("中国建设银行"), expect(&[ids[0]]));
        assert_eq!(search("海滩"), expect(&[ids[0]]), "ai_tags bigram");
        assert_eq!(search("海"), expect(&[ids[0], ids[1]]), "single char falls back to LIKE");
        assert_eq!(search("IMG_2024"), expect(&[ids[2]]), "underscore query falls back");
        assert_eq!(search("img2024"), Vec::<i64>::new(), "no false positive from bigram");
        assert_eq!(search("sea beach"), expect(&[ids[2]]), "space query falls back");
        assert_eq!(search("不存在词"), Vec::<i64>::new());
        // 更新说明后 bigram 同步（触发器 WHEN 字段）
        conn.execute("UPDATE assets SET caption = '山间云雾' WHERE id = ?1", params![ids[0]]).unwrap();
        assert_eq!(search("海边"), expect(&[ids[1]]));
        assert_eq!(search("云雾"), expect(&[ids[0]]));
        // 时间桶与 list 搜索计数一致
        let buckets = list_time_buckets_impl(&state, AssetFilter { query: Some("海边".into()), ..Default::default() }).unwrap();
        assert_eq!(buckets.iter().map(|b| b.count).sum::<i64>(), 1);
    }

}

#[cfg(test)]
mod smart_folder_tests {
    use super::*;
    use crate::db::{self, NewAsset};

    fn setup() -> (AppState, Vec<i64>, i64) {
        let dir = std::env::temp_dir().join(format!("picnest-smart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir);
        db::init_db(&state.db_path).unwrap();
        let mut conn = db::connect(&state).unwrap();
        let mk = |name: &str, taken: &str| NewAsset {
            path: format!("/tmp/{}", name), filename: name.into(), format: "jpg".into(),
            kind: "image".into(), size: 1, width: 10, height: 10, duration: 0.0,
            taken_at: Some(taken.into()), mtime: 1, sha256: None, phash: None,
            exif_json: "{}".into(), lat: None, lon: None,
        };
        let ids = db::insert_assets_batch(&mut conn, &[
            mk("a.jpg", "2026-05-01T10:00:00"),
            mk("b.jpg", "2026-06-15T10:00:00"),
            mk("c.jpg", "2025-01-01T10:00:00"),
        ]).unwrap();
        conn.execute("INSERT INTO tags (name, color) VALUES ('旅行','#007AFF')", []).unwrap();
        let tag_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)", params![ids[0], tag_id]).unwrap();
        conn.execute("UPDATE assets SET ai_tags = '[\"风景\"]', favorite = 1 WHERE id = ?1", params![ids[1]]).unwrap();
        conn.execute("UPDATE assets SET ai_tags = '[\"风景\"]' WHERE id = ?1", params![ids[2]]).unwrap();
        (state, ids, tag_id)
    }

    fn smart_ids(state: &AppState, rules: &str) -> Vec<i64> {
        let conn = db::connect(state).unwrap();
        conn.execute("INSERT INTO smart_folders (name, rules) VALUES ('t', ?1)", params![rules]).unwrap();
        let sf_id = conn.last_insert_rowid();
        drop(conn);
        let out = list_assets_impl(state, AssetFilter {
            smart_folder_id: Some(sf_id), ..Default::default()
        }, 1000).unwrap();
        let mut got: Vec<i64> = out.items.iter().map(|a| a.id).collect();
        got.sort();
        got
    }

    #[test]
    fn smart_folder_tag_id_legacy_tag_ai_tag_and_dates() {
        let (state, ids, tag_id) = setup();
        // 新 schema: tag_id
        assert_eq!(smart_ids(&state, &format!("{{\"tag_id\":{}}}", tag_id)), vec![ids[0]]);
        // 旧 schema: tag=标签名 兼容
        assert_eq!(smart_ids(&state, "{\"tag\":\"旅行\"}"), vec![ids[0]]);
        // AI 标签 + 收藏
        assert_eq!(smart_ids(&state, "{\"ai_tag\":\"风景\",\"favorite\":true}"), vec![ids[1]]);
        // 日期范围 (含 date_to 当天)
        let mut expect = vec![ids[0], ids[1]]; expect.sort();
        assert_eq!(smart_ids(&state, "{\"date_from\":\"2026-01-01\",\"date_to\":\"2026-06-15\"}"), expect);
        assert_eq!(smart_ids(&state, "{\"date_from\":\"2026-06-01\"}"), vec![ids[1]]);
    }
}


#[cfg(test)]
mod chips_filter_tests {
    use super::*;
    use crate::db::{self, NewAsset};

    /// 组合筛选 chips 后端多值字段：tag_ids/ai_tags/album_ids/person_ids
    /// 逐值 AND、与单值视图字段叠加、隐藏项不泄漏、全选与列表一致。
    #[test]
    fn multi_value_chips_and_semantics_and_hidden_guard() {
        let dir = std::env::temp_dir().join(format!("picnest-chips-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir);
        db::init_db(&state.db_path).unwrap();
        let mut conn = db::connect(&state).unwrap();
        let mk = |name: &str| NewAsset {
            path: format!("/tmp/{}", name), filename: name.into(), format: "jpg".into(),
            kind: "image".into(), size: 1, width: 10, height: 10, duration: 0.0,
            taken_at: Some("2026-05-01T10:00:00".into()), mtime: 1, sha256: None, phash: None,
            exif_json: "{}".into(), lat: None, lon: None,
        };
        let ids = db::insert_assets_batch(&mut conn, &[mk("a.jpg"), mk("b.jpg"), mk("c.jpg"), mk("d.jpg")]).unwrap();
        // 标签 t1: a,b,c；t2: a,b。AI 风景: a,b；美食: a。收藏: a,c。隐藏: d（带全部标记也不得泄漏）
        for name in ["t1", "t2"] {
            conn.execute("INSERT INTO tags (name, color) VALUES (?1,'#007AFF')", params![name]).unwrap();
        }
        let (t1, t2): (i64, i64) = (1, 2);
        for (asset, tag) in [(ids[0], t1), (ids[1], t1), (ids[2], t1), (ids[3], t1), (ids[0], t2), (ids[1], t2), (ids[3], t2)] {
            conn.execute("INSERT INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)", params![asset, tag]).unwrap();
        }
        conn.execute("UPDATE assets SET ai_tags='[\"风景\",\"美食\"]', favorite=1 WHERE id=?1", params![ids[0]]).unwrap();
        conn.execute("UPDATE assets SET ai_tags='[\"风景\"]' WHERE id=?1", params![ids[1]]).unwrap();
        conn.execute("UPDATE assets SET favorite=1 WHERE id=?1", params![ids[2]]).unwrap();
        conn.execute("UPDATE assets SET ai_tags='[\"风景\",\"美食\"]', favorite=1, hidden=1 WHERE id=?1", params![ids[3]]).unwrap();
        // 人物 p1: a,b；p2: a。相簿 al1: a,b,c；al2: a
        conn.execute("INSERT INTO persons (name) VALUES ('甲')", []).unwrap();
        conn.execute("INSERT INTO persons (name) VALUES ('乙')", []).unwrap();
        for (asset, person) in [(ids[0], 1i64), (ids[1], 1), (ids[3], 1), (ids[0], 2)] {
            conn.execute(
                "INSERT INTO faces (asset_id, person_id, bbox, confidence) VALUES (?1, ?2, '[]', 0.9)",
                params![asset, person],
            ).unwrap();
        }
        drop(conn);
        let al1 = create_album_impl(&state, "相簿一".into()).unwrap().id;
        let al2 = create_album_impl(&state, "相簿二".into()).unwrap().id;
        add_to_album_impl(&state, al1, vec![ids[0], ids[1], ids[2]]).unwrap();
        add_to_album_impl(&state, al2, vec![ids[0]]).unwrap();

        let run = |filter: AssetFilter| -> Vec<i64> {
            let out = list_assets_impl(&state, AssetFilter { limit: Some(1000), ..filter.clone() }, 1000).unwrap();
            let mut got: Vec<i64> = out.items.iter().map(|a| a.id).collect();
            got.sort();
            // 全选路径与列表同口径
            let mut all_ids = list_asset_ids_impl(&state, AssetFilter { limit: Some(1000), ..filter.clone() }).unwrap();
            all_ids.sort();
            assert_eq!(got, all_ids, "list_asset_ids 与 list_assets 不一致");
            got
        };
        // 单 chip
        assert_eq!(run(AssetFilter { tag_ids: Some(vec![t1]), ..Default::default() }), vec![ids[0], ids[1], ids[2]]);
        // 双标签 AND（不是 OR）
        assert_eq!(run(AssetFilter { tag_ids: Some(vec![t1, t2]), ..Default::default() }), vec![ids[0], ids[1]]);
        // AI 标签双值 AND + 收藏
        assert_eq!(
            run(AssetFilter { ai_tags: Some(vec!["风景".into(), "美食".into()]), favorite: Some(true), ..Default::default() }),
            vec![ids[0]]
        );
        // 人物双值 AND
        assert_eq!(run(AssetFilter { person_ids: Some(vec![1, 2]), ..Default::default() }), vec![ids[0]]);
        // 相簿双值 AND
        assert_eq!(run(AssetFilter { album_ids: Some(vec![al1, al2]), ..Default::default() }), vec![ids[0]]);
        // 视图单值 + chip 多值叠加（相簿视图内再筛标签）
        assert_eq!(
            run(AssetFilter { album_id: Some(al1), tag_ids: Some(vec![t2]), ..Default::default() }),
            vec![ids[0], ids[1]]
        );
        // 全部叠加且隐藏项 d 不泄漏
        assert_eq!(
            run(AssetFilter {
                tag_ids: Some(vec![t1, t2]),
                ai_tags: Some(vec!["风景".into()]),
                person_ids: Some(vec![1]),
                album_ids: Some(vec![al1]),
                favorite: Some(true),
                ..Default::default()
            }),
            vec![ids[0]]
        );
        // 空数组 = 不筛选（前端省略字段，此处防御）
        assert_eq!(run(AssetFilter { tag_ids: Some(vec![]), ..Default::default() }).len(), 3);
    }
}


#[cfg(test)]
mod import_classify_tests {
    use super::*;

    #[test]
    fn classify_accepts_dirs_and_media_rejects_rest() {
        let base = std::env::temp_dir().join(format!("picnest-classify-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("photos.vacation")).unwrap();
        std::fs::write(base.join("a.JPG"), b"x").unwrap();
        std::fs::write(base.join("b.mp4"), b"x").unwrap();
        std::fs::write(base.join("c.txt"), b"x").unwrap();
        let paths: Vec<String> = ["photos.vacation", "a.JPG", "b.mp4", "c.txt", "nope"]
            .iter()
            .map(|n| base.join(n).to_string_lossy().to_string())
            .collect();
        let out = classify_import_paths_impl(&paths);
        assert_eq!(out.accepted.len(), 3, "{:?}", out.rejected);
        assert_eq!(out.rejected.len(), 2);
        assert!(out.rejected.iter().any(|e| e.contains("不支持的文件类型")));
        assert!(out.rejected.iter().any(|e| e.contains("路径不存在")));
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod album_tests {
    use super::*;
    use crate::db::{self, NewAsset};

    #[test]
    fn album_crud_count_and_filter() {
        let dir = std::env::temp_dir().join(format!("picnest-album-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir);
        db::init_db(&state.db_path).unwrap();
        let mut conn = db::connect(&state).unwrap();
        let mk = |name: &str| NewAsset {
            path: format!("/tmp/{}", name), filename: name.into(), format: "jpg".into(),
            kind: "image".into(), size: 1, width: 10, height: 10, duration: 0.0,
            taken_at: None, mtime: 1, sha256: None, phash: None, exif_json: "{}".into(), lat: None, lon: None,
        };
        let ids = db::insert_assets_batch(&mut conn, &[mk("x.jpg"), mk("y.jpg"), mk("z.jpg")]).unwrap();
        drop(conn);

        let album = create_album_impl(&state, "旅行相簿".into()).unwrap();
        let album2 = create_album_impl(&state, "家人".into()).unwrap();
        assert_eq!(add_to_album_impl(&state, album.id, vec![ids[0], ids[1]]).unwrap(), 2);
        // 重复加入跳过
        assert_eq!(add_to_album_impl(&state, album.id, vec![ids[0]]).unwrap(), 0);
        // 一张照片可进多个相簿
        assert_eq!(add_to_album_impl(&state, album2.id, vec![ids[0]]).unwrap(), 1);

        let albums = list_albums_impl(&state).unwrap();
        assert_eq!(albums.len(), 2);
        // 详情相簿区：所属相簿查询
        assert_eq!(list_asset_albums_impl(&state, ids[0]).unwrap().len(), 2);
        assert_eq!(list_asset_albums_impl(&state, ids[1]).unwrap().len(), 1);
        assert_eq!(list_asset_albums_impl(&state, ids[2]).unwrap().len(), 0);
        assert_eq!(albums[0].asset_count, 2);
        assert!(albums[0].cover_asset_id.is_some());

        let out = list_assets_impl(&state, AssetFilter { album_id: Some(album.id), ..Default::default() }, 1000).unwrap();
        assert_eq!(out.total, 2);
        // 全选 id 同路径
        let out_ids = list_assets_impl(&state, AssetFilter { album_id: Some(album.id), limit: Some(100_000), ..Default::default() }, 100_000).unwrap();
        assert_eq!(out_ids.items.len(), 2);

        // 改名
        assert!(rename_album_impl(&state, album.id, "日本旅行".into()).unwrap());
        assert_eq!(list_albums_impl(&state).unwrap()[0].name, "日本旅行");

        // 最近删除排除计数与过滤
        let conn = db::connect(&state).unwrap();
        soft_delete_assets(&conn, &[ids[1]], "2026-12-10T00:00:00");
        drop(conn);
        assert_eq!(list_albums_impl(&state).unwrap()[0].asset_count, 1);
        let out = list_assets_impl(&state, AssetFilter { album_id: Some(album.id), ..Default::default() }, 1000).unwrap();
        assert_eq!(out.total, 1);

        // 从相簿移除不删素材
        assert_eq!(remove_from_album_impl(&state, album.id, vec![ids[0]]).unwrap(), 1);
        // 删除相簿不删素材
        assert!(delete_album_impl(&state, album.id).unwrap());
        assert_eq!(list_albums_impl(&state).unwrap().len(), 1);
        let conn = db::connect(&state).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
    }
    #[test]
    fn time_buckets_aggregate_by_month_with_filter() {
        let (_conn, lib, ids, _paths) = super::recently_deleted_tests::setup("buckets");
        let state = AppState::new(lib.clone());
        let conn = db::connect(&state).unwrap();
        // 三张图分属两个月；一张改成视频验证 kind 过滤
        conn.execute("UPDATE assets SET taken_at='2026-11-02T10:00:00' WHERE id=?1", params![ids[0]]).unwrap();
        conn.execute("UPDATE assets SET taken_at='2026-11-20T10:00:00' WHERE id=?1", params![ids[1]]).unwrap();
        conn.execute("UPDATE assets SET taken_at='2026-12-01T10:00:00', kind='video' WHERE id=?1", params![ids[2]]).unwrap();
        drop(conn);
        let buckets = list_time_buckets_impl(&state, AssetFilter::default()).unwrap();
        assert_eq!(buckets.len(), 2);
        assert_eq!((buckets[0].month.as_str(), buckets[0].count), ("2026-12", 1));
        assert_eq!((buckets[1].month.as_str(), buckets[1].count), ("2026-11", 2));
        // kind=image 过滤后只剩 11 月
        let buckets = list_time_buckets_impl(&state, AssetFilter { kind: Some("image".into()), ..Default::default() }).unwrap();
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].count, 2);
        // 升序
        let buckets = list_time_buckets_impl(&state, AssetFilter { sort: Some("taken_at_asc".into()), ..Default::default() }).unwrap();
        assert_eq!(buckets[0].month, "2026-11");
    }
    #[test]
    fn media_collections_and_hidden_filtering() {
        let (_conn, lib, ids, _paths) = super::recently_deleted_tests::setup("collections");
        let state = AppState::new(lib.clone());
        let conn = db::connect(&state).unwrap();
        // ids[0] 截屏（文件名标记），ids[1] 全景+自拍 EXIF，ids[2] 动图
        conn.execute("UPDATE assets SET filename='Screenshot_2026.png', format='png', width=1080, height=2400 WHERE id=?1", params![ids[0]]).unwrap();
        conn.execute(
            "UPDATE assets SET width=6000, height=1500, exif='{\"LensModel\":\"front TrueDepth camera\"}' WHERE id=?1",
            params![ids[1]],
        ).unwrap();
        conn.execute("UPDATE assets SET filename='anim.gif', format='gif' WHERE id=?1", params![ids[2]]).unwrap();
        drop(conn);
        let total_of = |collection: &str| {
            list_assets_impl(
                &state,
                AssetFilter { collection: Some(collection.into()), ..Default::default() },
                1000,
            )
            .unwrap()
            .total
        };
        assert_eq!(total_of("screenshots"), 1);
        assert_eq!(total_of("panoramas"), 1);
        assert_eq!(total_of("selfies"), 1);
        assert_eq!(total_of("portraits"), 0, "无 EXIF 人像标识应为空集合");
        assert_eq!(total_of("animated"), 1);
        assert_eq!(total_of("recent"), 3);
        // 隐藏 ids[0]：普通列表与搜索排除，已隐藏集合可见
        assert_eq!(set_hidden_impl(&state, &[ids[0]], true).unwrap(), 1);
        let all = list_assets_impl(&state, AssetFilter::default(), 1000).unwrap();
        assert_eq!(all.total, 2);
        let search = list_assets_impl(
            &state,
            AssetFilter { query: Some("Screenshot".into()), ..Default::default() },
            1000,
        )
        .unwrap();
        assert_eq!(search.total, 0, "隐藏项不应出现在搜索");
        assert_eq!(total_of("hidden"), 1);
        assert_eq!(total_of("screenshots"), 0, "隐藏后截屏集合也不再显示");
        // 取消隐藏恢复
        assert_eq!(set_hidden_impl(&state, &[ids[0]], false).unwrap(), 1);
        assert_eq!(list_assets_impl(&state, AssetFilter::default(), 1000).unwrap().total, 3);
    }
    #[test]
    fn caption_search_and_taken_at_edit_survives_rescan() {
        let (_conn, lib, ids, paths) = super::recently_deleted_tests::setup("caption");
        let state = AppState::new(lib.clone());
        assert!(set_caption_impl(&state, ids[0], Some("外婆的生日蛋糕".into())).unwrap());
        let out = list_assets_impl(
            &state,
            AssetFilter { query: Some("生日蛋糕".into()), ..Default::default() },
            1000,
        )
        .unwrap();
        assert_eq!(out.total, 1, "说明文字应可搜索");
        assert_eq!(out.items[0].caption.as_deref(), Some("外婆的生日蛋糕"));
        // 改拍摄日期到 2020-01，时间分组随之变化
        assert_eq!(set_taken_at_impl(&state, &[ids[0]], Some("2020-01-15T08:30".into())).unwrap(), 1);
        let buckets = list_time_buckets_impl(&state, AssetFilter::default()).unwrap();
        assert!(buckets.iter().any(|b| b.month == "2020-01" && b.count == 1));
        // 文件变更重扫 upsert 不覆盖用户改的日期
        let mut conn = db::connect(&state).unwrap();
        let again = vec![NewAsset {
            path: paths[0].to_string_lossy().to_string(), filename: "photo0.jpg".into(),
            format: "jpg".into(), kind: "image".into(), size: 10, width: 10, height: 10,
            duration: 0.0, taken_at: Some("2026-12-01T00:00:00".into()), mtime: 1700000002,
            sha256: Some(format!("{:064}", 0)), phash: None, exif_json: "{}".into(), lat: None, lon: None,
        }];
        db::insert_assets_batch(&mut conn, &again).unwrap();
        let a = db::get_asset_by_id(&conn, ids[0]).unwrap().unwrap();
        assert_eq!(a.taken_at.as_deref(), Some("2020-01-15T08:30:00"));
        assert_eq!(a.caption.as_deref(), Some("外婆的生日蛋糕"), "说明文字重扫保留");
        // 非法日期报错
        assert!(set_taken_at_impl(&state, &[ids[0]], Some("not-a-date".into())).is_err());
    }

    #[test]
    fn download_sources_mirror_first() {
        let s = download_sources("https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main/onnx/model_quantized.onnx");
        assert_eq!(s.len(), 2);
        assert!(s[0].starts_with("https://hf-mirror.com/Xenova/clip-vit-base-patch32/"));
        assert!(s[1].starts_with("https://huggingface.co/"));
        let g = download_sources("https://github.com/opencv/opencv_zoo/raw/main/models/face.onnx");
        assert_eq!(g.len(), 1);
    }

    #[test]
    fn resume_decision_cases() {
        // 206 且起点一致 -> 追加
        assert_eq!(resume_decision(206, 100, Some(100), Some(500)), ResumeAction::Append);
        // 200 服务器忽略 Range -> 覆盖
        assert_eq!(resume_decision(200, 100, None, None), ResumeAction::Overwrite);
        // 206 起点对不上 -> 删临时文件重下（响应体拼不回去）
        assert_eq!(resume_decision(206, 100, Some(0), Some(500)), ResumeAction::RestartFresh);
        // 416 且已完整 -> 已完成
        assert_eq!(resume_decision(416, 500, None, Some(500)), ResumeAction::AlreadyComplete);
        // 416 但已有字节 != 总长 -> 残文件删掉重下，绝不把错误页当成功
        assert_eq!(resume_decision(416, 100, None, Some(500)), ResumeAction::RestartFresh);
        assert_eq!(resume_decision(416, 600, None, Some(500)), ResumeAction::RestartFresh);
        assert_eq!(resume_decision(416, 100, None, None), ResumeAction::RestartFresh);
        // 404 不重试，503/429 重试
        assert_eq!(resume_decision(404, 0, None, None), ResumeAction::Fatal);
        assert_eq!(resume_decision(503, 0, None, None), ResumeAction::Retryable);
        assert_eq!(resume_decision(429, 0, None, None), ResumeAction::Retryable);
    }

    #[test]
    fn check_final_size_cases() {
        assert!(check_final_size(5000, Some(5000)).is_ok());
        assert!(check_final_size(5000, None).is_ok());
        // 少/多一字节都拒绝 finalize
        assert!(check_final_size(4999, Some(5000)).is_err());
        assert!(check_final_size(5001, Some(5000)).is_err());
        // 错误页大小拒绝
        assert!(check_final_size(500, None).is_err());
    }

    #[test]
    fn cross_source_conflict_cases() {
        // 换源且总长不一致 -> 污染，删掉重下
        assert!(cross_source_conflict(Some("https://hf-mirror.com/a"), Some(500), "https://huggingface.co/a", Some(600)));
        // 换源但总长一致 -> 可续传
        assert!(!cross_source_conflict(Some("https://hf-mirror.com/a"), Some(500), "https://huggingface.co/a", Some(500)));
        // 同源总长变化不算跨源污染（由 416/大小校验兜底）
        assert!(!cross_source_conflict(Some("https://hf-mirror.com/a"), Some(500), "https://hf-mirror.com/a", Some(600)));
        // 信息不全 -> 不误杀
        assert!(!cross_source_conflict(None, None, "https://huggingface.co/a", Some(600)));
        assert!(!cross_source_conflict(Some("https://hf-mirror.com/a"), Some(500), "https://huggingface.co/a", None));
    }

    /// 本地 HTTP 服务器集成测试：416 残文件删掉重下 + 断点续传拼接。
    #[test]
    fn download_one_416_restart_and_resume() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("picnest-dl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir.clone());
        std::fs::create_dir_all(state.models_dir()).unwrap();
        // 预置残文件 100 字节垃圾
        std::fs::write(state.models_dir().join("m.onnx.download"), vec![b'x'; 100]).unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut body: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        body[0] = 0x08; // ONNX protobuf 首字节
        let server_body = body.clone();
        let server = std::thread::spawn(move || {
            let mut requests: Vec<String> = Vec::new();
            // 请求1: 带 Range bytes=100- -> 416 总长 5000（残文件对不上）
            // 请求2: 无 Range -> 200 但只发 3000 字节就断开
            // 请求3: Range bytes=3000- -> 206 补齐 2000
            for round in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                requests.push(String::from_utf8_lossy(&buf[..n]).to_string());
                match round {
                    0 => {
                        let _ = stream.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */5000\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    1 => {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\nConnection: close\r\n\r\n");
                        let _ = stream.write_all(&server_body[..3000]);
                    }
                    _ => {
                        let _ = stream.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3000-4999/5000\r\nContent-Length: 2000\r\nConnection: close\r\n\r\n");
                        let _ = stream.write_all(&server_body[3000..]);
                    }
                }
                let _ = stream.flush();
            }
            requests
        });
        let url = format!("http://127.0.0.1:{}/m.onnx", port);
        let size = download_one(&state, &url, "m.onnx").expect("下载应成功");
        assert_eq!(size, 5000);
        let got = std::fs::read(state.models_dir().join("m.onnx")).unwrap();
        assert_eq!(got, body, "拼接内容应与源文件一致（416 垃圾字节不能混入）");
        assert!(!state.models_dir().join("m.onnx.download").exists());
        assert!(!state.models_dir().join("m.onnx.download.meta").exists());
        let requests = server.join().unwrap();
        assert!(requests[0].to_lowercase().contains("range: bytes=100-"), "首请求应带断点: {}", requests[0]);
        assert!(!requests[1].to_lowercase().contains("range:"), "416 后应无 Range 重下: {}", requests[1]);
        assert!(requests[2].to_lowercase().contains("range: bytes=3000-"), "断开后应从 3000 续传: {}", requests[2]);
    }

    #[test]
    fn parse_content_range_cases() {
        assert_eq!(parse_content_range("bytes 100-499/500"), (Some(100), Some(500)));
        assert_eq!(parse_content_range("bytes */500"), (None, Some(500)));
        assert_eq!(parse_content_range("bytes 0-99/*"), (Some(0), None));
    }

    #[test]
    fn validate_filename_rejects_traversal_and_reserved() {
        assert!(validate_filename("../x.jpg").is_err());
        assert!(validate_filename("a/b.jpg").is_err());
        assert!(validate_filename("CON.jpg").is_err());
        assert!(validate_filename("a.").is_err());
        assert!(validate_filename("正常照片 1.jpg").is_ok());
    }
}

#[cfg(test)]
mod backend_core_tests {
    use super::*;
    use crate::db::{self, NewAsset};

    fn setup(name: &str, files: &[(&str, &str)]) -> (AppState, Vec<i64>) {
        // files: (filename, taken_at)
        let dir = std::env::temp_dir().join(format!(
            "picnest-core-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir);
        db::init_db(&state.db_path).unwrap();
        let mut conn = db::connect(&state).unwrap();
        let assets: Vec<NewAsset> = files
            .iter()
            .enumerate()
            .map(|(i, (name, taken))| NewAsset {
                path: format!("/photos/{}", name),
                filename: name.to_string(),
                format: "jpg".into(),
                kind: "image".into(),
                size: 100,
                width: 10,
                height: 10,
                duration: 0.0,
                taken_at: Some(taken.to_string()),
                mtime: 1,
                sha256: Some(format!("{:064}", i + 1)),
                phash: None,
                exif_json: "{}".into(), lat: None, lon: None,
            })
            .collect();
        let ids = db::insert_assets_batch(&mut conn, &assets).unwrap();
        (state, ids)
    }

    fn search_ids(state: &AppState, q: &str) -> Vec<i64> {
        let out = list_assets_impl(
            state,
            AssetFilter { query: Some(q.into()), limit: Some(100_000), ..Default::default() },
            100_000,
        )
        .unwrap();
        assert_eq!(out.total as usize, out.items.len());
        let mut ids: Vec<i64> = out.items.iter().map(|a| a.id).collect();
        ids.sort();
        ids
    }

    #[test]
    fn search_chinese_substring_filename_caption_ocr() {
        let (state, ids) = setup(
            "search-substr",
            &[
                ("中国建设银行账单.jpg", "2026-11-01T10:00:00"),
                ("普通照片.jpg", "2026-11-02T10:00:00"),
                ("截图.png", "2026-11-03T10:00:00"),
                ("工商银行.jpg", "2026-11-04T10:00:00"),
            ],
        );
        let conn = db::connect(&state).unwrap();
        // ids[1] 说明含子串，ids[2] OCR 含子串
        conn.execute(
            "UPDATE assets SET caption='去中国建设银行取钱' WHERE id=?1",
            params![ids[1]],
        )
        .unwrap();
        conn.execute(
            "UPDATE assets SET ocr_text='中国建设银行 6222' WHERE id=?1",
            params![ids[2]],
        )
        .unwrap();
        drop(conn);
        // 搜「银行」：文件名子串(0,3)+说明(1)+OCR(2) 全命中（旧 FTS 整词匹配漏文件名）
        assert_eq!(search_ids(&state, "银行"), vec![ids[0], ids[1], ids[2], ids[3]]);
        // 搜「建设银行」：不含工商银行
        assert_eq!(search_ids(&state, "建设银行"), vec![ids[0], ids[1], ids[2]]);
        // 时间桶计数与列表一致
        let buckets = list_time_buckets_impl(
            &state,
            AssetFilter { query: Some("银行".into()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(buckets.iter().map(|b| b.count).sum::<i64>(), 4);
        // 无命中不报错
        assert!(search_ids(&state, "不存在的词").is_empty());
    }

    #[test]
    fn search_like_wildcards_are_literal() {
        let (state, ids) = setup(
            "search-wildcard",
            &[
                ("100%_完成.jpg", "2026-11-01T10:00:00"),
                ("1000x完成.jpg", "2026-11-02T10:00:00"),
            ],
        );
        // % 与 _ 按字面匹配，不能当通配符命中 1000x
        assert_eq!(search_ids(&state, "100%_"), vec![ids[0]]);
    }

    #[test]
    fn color_filter_list_ids_buckets_consistent() {
        let (state, ids) = setup(
            "color",
            &[
                ("a.jpg", "2026-11-01T10:00:00"),
                ("b.jpg", "2026-11-02T10:00:00"),
                ("c.jpg", "2026-12-01T10:00:00"),
                ("d.jpg", "2026-12-02T10:00:00"),
            ],
        );
        let conn = db::connect(&state).unwrap();
        conn.execute("UPDATE assets SET color='red' WHERE id IN (?1,?2)", params![ids[0], ids[2]]).unwrap();
        conn.execute("UPDATE assets SET color='blue' WHERE id=?1", params![ids[1]]).unwrap();
        drop(conn);
        let list = |color: &str| {
            list_assets_impl(
                &state,
                AssetFilter { color: Some(color.into()), limit: Some(100_000), ..Default::default() },
                100_000,
            )
            .unwrap()
        };
        let red = list("red");
        assert_eq!(red.total, 2);
        let mut red_ids: Vec<i64> = red.items.iter().map(|a| a.id).collect();
        red_ids.sort();
        assert_eq!(red_ids, vec![ids[0], ids[2]]);
        assert_eq!(list("blue").total, 1);
        assert_eq!(list("green").total, 0);
        // 未标记
        let none = list("none");
        assert_eq!(none.total, 1);
        assert_eq!(none.items[0].id, ids[3]);
        // 时间桶与列表一致（red 跨 11/12 两月各 1）
        let buckets = list_time_buckets_impl(
            &state,
            AssetFilter { color: Some("red".into()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(buckets.iter().map(|b| b.count).sum::<i64>(), 2);
        assert_eq!(buckets.len(), 2);
        // 与搜索组合
        let combo = list_assets_impl(
            &state,
            AssetFilter {
                color: Some("red".into()),
                query: Some("a.jpg".into()),
                ..Default::default()
            },
            1000,
        )
        .unwrap();
        assert_eq!(combo.total, 1);
        assert_eq!(combo.items[0].id, ids[0]);
        // 智能文件夹规则 color
        let conn = db::connect(&state).unwrap();
        conn.execute(
            "INSERT INTO smart_folders (name, rules) VALUES ('红标', '{\"color\":\"red\"}')",
            [],
        )
        .unwrap();
        let sf_id = conn.last_insert_rowid();
        drop(conn);
        let out = list_assets_impl(
            &state,
            AssetFilter { smart_folder_id: Some(sf_id), ..Default::default() },
            1000,
        )
        .unwrap();
        assert_eq!(out.total, 2);
    }

    #[test]
    fn near_dup_cross_bucket_and_chain_grouping() {
        let no_exact = std::collections::HashSet::new();
        // 跨旧分桶边界：前 4 hex 不同（0xxx vs 8xxx）但距离仅 1，旧实现漏检
        let groups = near_duplicate_groups(
            &[(1, 0x0123_4567_89ab_cdef), (2, 0x8123_4567_89ab_cdef), (3, 0xffff_0000_ffff_0000)],
            &no_exact,
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].asset_ids, vec![1, 2]);
        // 距离 8 分散在 8 个带里（每带 1 bit）：第 9 带相同保证候选生成
        let base: u64 = 0;
        let spread: u64 = (1 << 63) | (1 << 55) | (1 << 48) | (1 << 41)
            | (1 << 34) | (1 << 27) | (1 << 20) | (1 << 13);
        assert_eq!(crate::hash::hamming_distance_u64(base, spread), 8);
        let groups = near_duplicate_groups(&[(1, base), (2, spread)], &no_exact);
        assert_eq!(groups.len(), 1, "distance 8 spread across bands must be found");
        // 距离 9 不成组
        let nine = spread | (1 << 6);
        assert!(near_duplicate_groups(&[(1, base), (2, nine)], &no_exact).is_empty());
        // 链式相似 A~B~C（A-C 距离 16）：贪心配对会落单 C，分组应三张一组
        let a: u64 = 0;
        let b: u64 = 0xff; // 与 A 距离 8
        let c: u64 = 0xffff; // 与 B 距离 8，与 A 距离 16
        let groups = near_duplicate_groups(&[(1, a), (2, b), (3, c)], &no_exact);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].asset_ids, vec![1, 2, 3]);
        // 差配对不挡好配对：A-B 距离 8、A-C 距离 0、B-C 距离 8，
        // 三张同组且 similarity 按最弱合并边（先合 A-C 距离 0，再合距离 8）
        let groups = near_duplicate_groups(&[(1, 0), (2, 0xff), (3, 0)], &no_exact);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].asset_ids, vec![1, 2, 3]);
        assert!((groups[0].similarity - (1.0 - 8.0 / 64.0)).abs() < 1e-9);
        // exact 对不连边：只有 exact 一对时无近似组
        let exact: std::collections::HashSet<(i64, i64)> = [(1, 2)].into_iter().collect();
        assert!(near_duplicate_groups(&[(1, 0), (2, 0)], &exact).is_empty());
        // exact 对 + 第三张近似：近似组含第三张（信息不丢）
        let groups = near_duplicate_groups(&[(1, 0), (2, 0), (3, 0b111)], &exact);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].asset_ids, vec![1, 2, 3]);
    }

    #[test]
    fn near_dup_matches_brute_force() {
        // 确定性伪随机哈希 + 植入近似副本，与暴力两两比较的连通分量比对
        let mut seed: u64 = 0x1234_5678_9abc_def0;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut items: Vec<(i64, u64)> = (0..300).map(|i| (i + 1, next())).collect();
        // 每 10 张植入一张翻转 <=8 bit 的近似副本
        for k in 0..30 {
            let src = items[k * 10].1;
            let mut h = src;
            for bit in 0..(k % 9) {
                h ^= 1u64 << ((k * 7 + bit * 13) % 64);
            }
            items.push((1000 + k as i64, h));
        }
        let groups = near_duplicate_groups(&items, &std::collections::HashSet::new());
        // 暴力参考：全部边并查集
        let n = items.len();
        let mut parent: Vec<usize> = (0..n).collect();
        fn find(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        for i in 0..n {
            for j in (i + 1)..n {
                if crate::hash::hamming_distance_u64(items[i].1, items[j].1)
                    <= NEAR_DUP_MAX_DISTANCE
                {
                    let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                    if ri != rj {
                        parent[rj] = ri;
                    }
                }
            }
        }
        let mut expect: std::collections::HashMap<usize, Vec<i64>> =
            std::collections::HashMap::new();
        for (idx, (id, _)) in items.iter().enumerate() {
            expect.entry(find(&mut parent, idx)).or_default().push(*id);
        }
        let mut expect_groups: Vec<Vec<i64>> = expect
            .into_values()
            .filter(|ids| ids.len() > 1)
            .map(|mut ids| {
                ids.sort();
                ids
            })
            .collect();
        expect_groups.sort();
        let mut got_groups: Vec<Vec<i64>> =
            groups.iter().map(|g| g.asset_ids.clone()).collect();
        got_groups.sort();
        assert_eq!(got_groups, expect_groups, "banding must not miss any pair");
        assert!(!got_groups.is_empty());
    }

    #[test]
    fn cross_device_move_verified_copy_and_rollback() {
        let dir = std::env::temp_dir().join(format!(
            "picnest-move-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let src_dir = dir.join("src");
        let dst_dir = dir.join("dst");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();
        let content = b"photo-bytes-0123456789".repeat(100);

        // 1) 模拟跨盘成功复制：目标内容一致、源删除、无临时文件残留
        let from = src_dir.join("a.jpg");
        let to = dst_dir.join("a.jpg");
        std::fs::write(&from, &content).unwrap();
        move_file_with(
            &from,
            &to,
            true,
            &|s, d| std::fs::copy(s, d),
            &|p| std::fs::remove_file(p),
        )
        .unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), content);
        assert_eq!(std::fs::read_dir(&dst_dir).unwrap().count(), 1);

        // 2) 复制损坏（同大小错内容）：SHA 校验拦截，源保留、目标不存在、无残留
        let from = src_dir.join("b.jpg");
        let to = dst_dir.join("b.jpg");
        std::fs::write(&from, &content).unwrap();
        let r = move_file_with(
            &from,
            &to,
            true,
            &|_s, d| {
                std::fs::write(d, vec![0u8; content.len()])?;
                Ok(content.len() as u64)
            },
            &|p| std::fs::remove_file(p),
        );
        assert!(r.is_err());
        assert_eq!(std::fs::read(&from).unwrap(), content, "source intact");
        assert!(!to.exists());
        assert_eq!(std::fs::read_dir(&dst_dir).unwrap().count(), 1, "no partial left");

        // 3) 复制中途失败（写一半报错）：源保留、目标不存在、无残留
        let from = src_dir.join("c.jpg");
        let to = dst_dir.join("c.jpg");
        std::fs::write(&from, &content).unwrap();
        let r = move_file_with(
            &from,
            &to,
            true,
            &|_s, d| {
                std::fs::write(d, b"partial")?;
                Err(std::io::Error::new(std::io::ErrorKind::Other, "disk full"))
            },
            &|p| std::fs::remove_file(p),
        );
        assert!(r.is_err());
        assert!(from.exists() && !to.exists());
        assert_eq!(std::fs::read_dir(&dst_dir).unwrap().count(), 1);

        // 4) 删源失败：回滚目标副本，源保留
        let from = src_dir.join("d.jpg");
        let to = dst_dir.join("d.jpg");
        std::fs::write(&from, &content).unwrap();
        let r = move_file_with(
            &from,
            &to,
            true,
            &|s, d| std::fs::copy(s, d),
            &|_p| Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "locked")),
        );
        assert!(r.is_err());
        assert_eq!(std::fs::read(&from).unwrap(), content, "source kept after rollback");
        assert!(!to.exists(), "target rolled back");

        // 5) 目标冲突：不覆盖、源保留
        let from = src_dir.join("e.jpg");
        let to = dst_dir.join("a.jpg"); // 已存在
        std::fs::write(&from, &content).unwrap();
        let r = move_file_with(
            &from,
            &to,
            true,
            &|s, d| std::fs::copy(s, d),
            &|p| std::fs::remove_file(p),
        );
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert!(from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), content);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permanent_delete_cancel_between_items_keeps_rest() {
        // 中途取消（deleter 在第一项时触发取消）：第一项删完，
        // 第二项保留在最近删除中，文件与记录都不动。
        let (mut conn, lib, ids, paths) = super::recently_deleted_tests::setup("perm-cancel");
        soft_delete_assets(&conn, &ids, "2026-12-10T00:00:00");
        let state = AppState::new(lib.clone());
        let handle = state.tasks.begin(crate::tasks::kind::BATCH, "彻底删除").unwrap();
        let ctx = handle.context();
        let token = ctx.token();
        let deleter = move |p: &Path| {
            token.cancel();
            std::fs::remove_file(p).map_err(|e| e.to_string())
        };
        let (deleted, errors) =
            permanent_delete_assets_ctx(&conn, &lib, &ids[..2], &deleter, &ctx, None);
        assert_eq!(deleted, 1);
        assert!(errors.iter().any(|e| e.contains("已取消")), "errors={:?}", errors);
        assert!(!paths[0].exists(), "第一项文件应已删除");
        assert!(paths[1].exists(), "取消后第二项文件应保留");
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets WHERE id=?1", [ids[1]], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 1, "第二项记录应保留");
        handle.finish("已取消");
        let _ = &mut conn;
    }

    #[test]
    fn download_cancel_keeps_partial_for_resume() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("picnest-dl-cancel-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir.clone());
        std::fs::create_dir_all(state.models_dir()).unwrap();

        // 服务端分片慢发：每 100ms 发 10KB，共 200KB
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 204800\r\nConnection: close\r\n\r\n",
                );
                for _ in 0..20 {
                    if stream.write_all(&vec![b'y'; 10 * 1024]).is_err() {
                        break;
                    }
                    let _ = stream.flush();
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        });
        let handle = state.tasks.begin(crate::tasks::kind::DOWNLOAD, "下载模型").unwrap();
        let ctx = handle.context();
        let cancel_state = state.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(350));
            cancel_state.tasks.cancel(crate::tasks::kind::DOWNLOAD);
        });
        let url = format!("http://127.0.0.1:{}/m.onnx", port);
        let result = download_one_ctx(&state, &url, "m.onnx", &ctx);
        let err = result.expect_err("取消后下载应返回错误");
        assert!(err.contains("已取消"), "err={}", err);
        assert!(err.contains("保留断点"), "err={}", err);
        // 断点保留、目标文件不 finalize
        let partial = state.models_dir().join("m.onnx.download");
        assert!(partial.exists(), "取消应保留 .download 断点");
        let size = std::fs::metadata(&partial).unwrap().len();
        assert!(size > 0 && size < 204800, "partial size={}", size);
        assert!(!state.models_dir().join("m.onnx").exists());
        // 进度已上报字节数
        let snap = state.tasks.snapshot();
        let dl = snap.iter().find(|t| t.kind == "download").unwrap();
        assert!(dl.done > 0 && dl.total == 204800, "progress={:?}", dl);
        handle.finish("已取消");
        canceller.join().unwrap();
        server.join().unwrap();
    }

}
