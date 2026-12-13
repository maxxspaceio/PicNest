//! 重复合并：保留一张，其余元数据（相簿/收藏/标签/评分取最高/说明
//! 拼接去重/颜色/AI 标签并集）汇到保留项，其余移入最近删除（30 天
//! 可恢复，恢复后元数据仍保留在保留项上，UI 明示）。后端校验禁止
//! 删除全部副本：保留项不得出现在待删列表、待删不得为空。
//! 推荐保留评分：分辨率 + 文件大小 + EXIF 完整度，理由可展示。

use crate::db;
use crate::AppState;
use rusqlite::params;
use serde::Serialize;
use tauri::State;

#[derive(Serialize)]
pub struct KeepScore {
    pub id: i64,
    pub score: f64,
    pub reasons: Vec<String>,
}

#[derive(Serialize)]
pub struct KeepRecommendation {
    pub keep_id: i64,
    pub scores: Vec<KeepScore>,
}

#[derive(Serialize)]
pub struct MergeResult {
    pub merged: i64,
    pub errors: Vec<String>,
}

/// 清晰度/完整度评分（越高越值得保留）+ 人类可读理由。
pub fn score_asset(a: &db::Asset) -> (f64, Vec<String>) {
    let megapixels = (a.width.max(0) * a.height.max(0)) as f64 / 1_000_000.0;
    let mut score = megapixels.min(100.0) * 2.0;
    let mut reasons = Vec::new();
    if a.width > 0 && a.height > 0 {
        reasons.push(format!("分辨率 {}×{}", a.width, a.height));
    }
    // 文件大小：同图大文件通常压缩更少（对数计分防视频碾压图片）
    score += ((a.size.max(1) as f64).ln() - 10.0).max(0.0) * 3.0;
    if a.size > 0 {
        reasons.push(format!("文件 {:.1} MB", a.size as f64 / 1_048_576.0));
    }
    let exif_count = a.exif.len();
    score += exif_count as f64 * 1.5;
    if exif_count >= 4 {
        reasons.push(format!("EXIF 信息较完整（{} 项）", exif_count));
    }
    if a.lat.is_some() {
        score += 2.0;
        reasons.push("带 GPS 定位".into());
    }
    if a.edit_json.is_some() {
        score += 5.0;
        reasons.push("已有编辑调整".into());
    }
    (score, reasons)
}

pub fn recommend_keep_impl(state: &AppState, ids: &[i64]) -> Result<KeepRecommendation, String> {
    if ids.is_empty() {
        return Err("没有可推荐的素材".into());
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut scores = Vec::new();
    for id in ids {
        let asset = db::get_asset_by_id(&conn, *id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("资产不存在: {}", id))?;
        let (score, reasons) = score_asset(&asset);
        scores.push(KeepScore { id: *id, score, reasons });
    }
    let keep_id = scores
        .iter()
        .max_by(|a, b| a.score.partial_cmp(&b.score).unwrap_or(std::cmp::Ordering::Equal))
        .map(|s| s.id)
        .unwrap();
    Ok(KeepRecommendation { keep_id, scores })
}

pub fn merge_duplicates_impl(
    state: &AppState,
    keep_id: i64,
    merge_ids: &[i64],
) -> Result<MergeResult, String> {
    // 禁止删全部副本：保留项必须在待删之外且待删非空
    if merge_ids.is_empty() {
        return Err("没有要合并删除的副本".into());
    }
    if merge_ids.contains(&keep_id) {
        return Err("保留项不能同时被删除：禁止删除全部副本，至少保留一张".into());
    }
    let mut unique: Vec<i64> = Vec::new();
    for id in merge_ids {
        if !unique.contains(id) {
            unique.push(*id);
        }
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let keep = db::get_asset_by_id(&conn, keep_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("保留项不存在: {}", keep_id))?;
    if keep.deleted_at.is_some() || keep.hidden {
        return Err("保留项已删除或已隐藏，不能作为合并目标".into());
    }
    let mut others: Vec<db::Asset> = Vec::new();
    for id in &unique {
        let a = db::get_asset_by_id(&conn, *id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("副本不存在: {}", id))?;
        if a.deleted_at.is_some() {
            return Err(format!("副本 #{} 已在最近删除中", id));
        }
        others.push(a);
    }

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    for other in &others {
        // 相簿 / 标签汇聚
        tx.execute(
            "INSERT OR IGNORE INTO album_assets (album_id, asset_id, added_at) \
             SELECT album_id, ?1, added_at FROM album_assets WHERE asset_id = ?2",
            params![keep_id, other.id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR IGNORE INTO asset_tags (asset_id, tag_id) \
             SELECT ?1, tag_id FROM asset_tags WHERE asset_id = ?2",
            params![keep_id, other.id],
        )
        .map_err(|e| e.to_string())?;
    }
    // 收藏 OR、评分取最高、颜色保留项优先、说明拼接去重、AI 标签并集
    let favorite = keep.favorite || others.iter().any(|a| a.favorite);
    let rating = others.iter().map(|a| a.rating).fold(keep.rating, i64::max);
    let color = keep
        .color
        .clone()
        .or_else(|| others.iter().find_map(|a| a.color.clone()));
    let mut captions: Vec<String> = Vec::new();
    for c in std::iter::once(&keep.caption).chain(others.iter().map(|a| &a.caption)) {
        if let Some(text) = c {
            let text = text.trim();
            if !text.is_empty() && !captions.iter().any(|x: &String| x == text) {
                captions.push(text.to_string());
            }
        }
    }
    let caption = if captions.is_empty() {
        None
    } else {
        Some(captions.join("\n---\n"))
    };
    let mut ai_tags: Vec<String> = keep.ai_tags.clone();
    for a in &others {
        for t in &a.ai_tags {
            if !ai_tags.contains(t) {
                ai_tags.push(t.clone());
            }
        }
    }
    tx.execute(
        "UPDATE assets SET favorite = ?1, rating = ?2, color = ?3, caption = ?4, ai_tags = ?5 WHERE id = ?6",
        params![
            if favorite { 1 } else { 0 },
            rating,
            color,
            caption,
            serde_json::to_string(&ai_tags).unwrap_or_else(|_| "[]".into()),
            keep_id
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;

    // 其余进最近删除（30 天可恢复；原文件不动）
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let (deleted, errors) = crate::commands::soft_delete_assets(&conn, &unique, &now);
    Ok(MergeResult {
        merged: deleted,
        errors,
    })
}

#[tauri::command]
pub async fn duplicate_recommendation(
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> Result<KeepRecommendation, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || recommend_keep_impl(&state, &ids)).await
}

#[tauri::command]
pub async fn merge_duplicates(
    state: State<'_, AppState>,
    keep_id: i64,
    merge_ids: Vec<i64>,
) -> Result<MergeResult, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || merge_duplicates_impl(&state, keep_id, &merge_ids)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (AppState, std::path::PathBuf, Vec<i64>) {
        let base = std::env::temp_dir().join(format!("picnest-dupmerge-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib);
        let mut conn = db::connect(&state).unwrap();
        // keep: 大图 EXIF 全；other1: 小图带收藏/5星/说明/颜色；other2: 带相簿/标签/重复说明
        let mk = |name: &str, w: i64, size: i64, exif: &str| db::NewAsset {
            path: format!("/tmp/{}", name), filename: name.into(), format: "jpg".into(),
            kind: "image".into(), size, width: w, height: w * 3 / 4, duration: 0.0,
            taken_at: None, mtime: 1, sha256: None, phash: None,
            exif_json: exif.into(), lat: None, lon: None,
        };
        let ids = db::insert_assets_batch(&mut conn, &[
            mk("keep.jpg", 4000, 5_000_000, "{\"Make\":\"Canon\",\"Model\":\"R5\",\"FNumber\":\"2.8\",\"ISO\":\"100\"}"),
            mk("small.jpg", 800, 200_000, "{}"),
            mk("copy.jpg", 4000, 4_900_000, "{\"Make\":\"Canon\"}"),
        ]).unwrap();
        conn.execute("UPDATE assets SET favorite=1, rating=5, color='red', caption='海边日落', ai_tags='[\"风景\"]' WHERE id=?1", params![ids[1]]).unwrap();
        conn.execute("UPDATE assets SET rating=3, caption='海边日落', ai_tags='[\"夜景\"]' WHERE id=?1", params![ids[2]]).unwrap();
        conn.execute("UPDATE assets SET caption='原说明' WHERE id=?1", params![ids[0]]).unwrap();
        conn.execute("INSERT INTO albums (name) VALUES ('旅行')", []).unwrap();
        let album_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO album_assets (album_id, asset_id) VALUES (?1, ?2)", params![album_id, ids[2]]).unwrap();
        conn.execute("INSERT INTO tags (name, color) VALUES ('家人', '#007AFF')", []).unwrap();
        let tag_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)", params![ids[1], tag_id]).unwrap();
        (state, base, ids)
    }

    #[test]
    fn merge_semantics_and_recommendation() {
        let (state, base, ids) = setup("merge");
        // 推荐保留最清晰（大图+EXIF 全）
        let rec = recommend_keep_impl(&state, &ids).unwrap();
        assert_eq!(rec.keep_id, ids[0]);
        assert!(rec.scores[0].reasons.iter().any(|r| r.contains("分辨率")));

        let r = merge_duplicates_impl(&state, ids[0], &[ids[1], ids[2]]).unwrap();
        assert_eq!(r.merged, 2);
        assert!(r.errors.is_empty());
        let conn = db::connect(&state).unwrap();
        let keep = db::get_asset_by_id(&conn, ids[0]).unwrap().unwrap();
        assert!(keep.favorite, "favorite OR");
        assert_eq!(keep.rating, 5, "rating max");
        assert_eq!(keep.color.as_deref(), Some("red"), "color from copy");
        assert_eq!(keep.caption.as_deref(), Some("原说明\n---\n海边日落"), "caption dedup join");
        assert!(keep.ai_tags.contains(&"风景".to_string()) && keep.ai_tags.contains(&"夜景".to_string()));
        // 相簿/标签汇聚
        let in_album: i64 = conn.query_row(
            "SELECT COUNT(*) FROM album_assets WHERE asset_id = ?1", params![ids[0]], |r| r.get(0)).unwrap();
        assert_eq!(in_album, 1);
        assert_eq!(db::tags_for_asset(&conn, ids[0]).unwrap().len(), 1);
        // 其余进最近删除（可恢复）
        for id in &ids[1..] {
            assert!(db::get_asset_by_id(&conn, *id).unwrap().unwrap().deleted_at.is_some());
        }
        drop(conn);
        // 恢复路径：restore 后副本回来（元数据仍在保留项）
        let conn = db::connect(&state).unwrap();
        let (restored, errors) = crate::commands::restore_assets(&conn, &ids[1..]);
        assert_eq!((restored, errors.len()), (2, 0));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn forbids_deleting_all_copies() {
        let (state, base, ids) = setup("forbid");
        // 保留项在待删列表 -> 拒绝
        assert!(merge_duplicates_impl(&state, ids[0], &ids).is_err());
        // 待删为空 -> 拒绝
        assert!(merge_duplicates_impl(&state, ids[0], &[]).is_err());
        // 不存在 -> 拒绝
        assert!(merge_duplicates_impl(&state, ids[0], &[99999]).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
