//! 回忆/旅行：按时间间隔 + 地点簇自动分段生成集合卡片。
//! 分段规则（可解释、无模型）：可见素材按拍摄时间排序，相邻间隔
//! >72 小时切分；或地点跳变 >150km 且间隔 >12 小时切分（换城市）。
//! 每段 >=3 项生成一张卡片；有 GPS 且跨度 >=20 小时标为「旅行」，
//! 其余为「回忆」；无 GPS 时纯按时间簇生成并在 UI 说明。封面精选：
//! 收藏 > 评分 > 分辨率（清晰度代理）。隐藏某条回忆按稳定 key
//! （起始日 + 地点簇）持久化到 hidden_memories 表。

use crate::db;
use crate::places::{haversine_km, place_name};
use crate::AppState;
use rusqlite::params;
use serde::Serialize;
use tauri::State;

const GAP_SPLIT_SECS: i64 = 72 * 3600;
const PLACE_JUMP_KM: f64 = 150.0;
const PLACE_JUMP_GAP_SECS: i64 = 12 * 3600;
const MIN_ITEMS: usize = 3;

#[derive(Clone, Debug, Serialize)]
pub struct Memory {
    pub key: String,
    pub title: String,
    /// trip | memory
    pub kind: String,
    pub start_at: String,
    pub end_at: String,
    pub count: i64,
    pub cover_asset_id: Option<i64>,
    pub cover_thumb_small: Option<String>,
    pub place_name: Option<String>,
    pub asset_ids: Vec<i64>,
}

#[derive(Serialize)]
pub struct MemoriesOut {
    pub memories: Vec<Memory>,
    pub hidden_count: i64,
}

#[derive(Clone)]
struct Row {
    id: i64,
    taken: String,
    ts: i64,
    lat: Option<f64>,
    lon: Option<f64>,
    favorite: bool,
    rating: i64,
    width: i64,
    height: i64,
}

fn parse_ts(s: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S")
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0)
}

/// 分段：输入已按时间升序。返回每段的行下标范围。
pub fn segment_ranges(rows: &[(i64, Option<f64>, Option<f64>)]) -> Vec<(usize, usize)> {
    // rows: (ts, lat, lon)
    if rows.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for i in 1..rows.len() {
        let gap = rows[i].0 - rows[i - 1].0;
        let place_jump = match (rows[i - 1].1, rows[i - 1].2, rows[i].1, rows[i].2) {
            (Some(a), Some(b), Some(c), Some(d)) => {
                gap > PLACE_JUMP_GAP_SECS && haversine_km(a, b, c, d) > PLACE_JUMP_KM
            }
            _ => false,
        };
        if gap > GAP_SPLIT_SECS || place_jump {
            ranges.push((start, i));
            start = i;
        }
    }
    ranges.push((start, rows.len()));
    ranges
}

fn cover_score(r: &Row) -> f64 {
    (if r.favorite { 1000.0 } else { 0.0 })
        + r.rating as f64 * 100.0
        + ((r.width.max(0) * r.height.max(0)) as f64 / 1_000_000.0).min(50.0)
}

pub fn list_memories_impl(state: &AppState) -> Result<MemoriesOut, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    crate::places::backfill_gps(&conn);
    let hidden_keys: std::collections::HashSet<String> = {
        let mut stmt = conn
            .prepare("SELECT key FROM hidden_memories")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let rows: Vec<Row> = {
        // INDEXED BY 覆盖索引免逐行回表；索引缺失的极旧库回退无提示
        let hinted = "SELECT id, COALESCE(taken_at, created_at), lat, lon, favorite, rating, width, height \
                 FROM assets INDEXED BY idx_assets_memories WHERE deleted_at IS NULL AND hidden = 0 \
                 ORDER BY COALESCE(taken_at, created_at) ASC, id ASC";
        let plain = "SELECT id, COALESCE(taken_at, created_at), lat, lon, favorite, rating, width, height \
                 FROM assets WHERE deleted_at IS NULL AND hidden = 0 \
                 ORDER BY COALESCE(taken_at, created_at) ASC, id ASC";
        let mut stmt = match conn.prepare(hinted) {
            Ok(stmt) => stmt,
            Err(_) => conn.prepare(plain).map_err(|e| e.to_string())?,
        };
        let mapped = stmt
            .query_map([], |r| {
                let taken: String = r.get(1)?;
                Ok(Row {
                    id: r.get(0)?,
                    ts: parse_ts(&taken),
                    taken,
                    lat: r.get(2)?,
                    lon: r.get(3)?,
                    favorite: r.get::<_, i64>(4)? != 0,
                    rating: r.get(5)?,
                    width: r.get(6)?,
                    height: r.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        mapped.flatten().collect()
    };
    let seg_input: Vec<(i64, Option<f64>, Option<f64>)> =
        rows.iter().map(|r| (r.ts, r.lat, r.lon)).collect();
    let mut memories: Vec<Memory> = Vec::new();
    let mut hidden_current = 0i64;
    for (start, end) in segment_ranges(&seg_input) {
        let seg = &rows[start..end];
        if seg.len() < MIN_ITEMS {
            continue;
        }
        // 地点：段内 GPS 质心命名（过半有 GPS 才算有地点，避免单张误导）
        let gps: Vec<&Row> = seg.iter().filter(|r| r.lat.is_some() && r.lon.is_some()).collect();
        let place = if gps.len() * 2 >= seg.len() && !gps.is_empty() {
            let lat = gps.iter().map(|r| r.lat.unwrap()).sum::<f64>() / gps.len() as f64;
            let lon = gps.iter().map(|r| r.lon.unwrap()).sum::<f64>() / gps.len() as f64;
            Some((place_name(lat, lon), lat, lon))
        } else {
            None
        };
        let start_at = seg.first().unwrap().taken.clone();
        let end_at = seg.last().unwrap().taken.clone();
        let span_secs = seg.last().unwrap().ts - seg.first().unwrap().ts;
        let is_trip = place.is_some() && span_secs >= 20 * 3600;
        let date_label = |s: &str| -> String {
            // YYYY-MM-DD -> YYYY年M月D日
            let y = &s[0..4.min(s.len())];
            let m: i32 = s.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(0);
            let d: i32 = s.get(8..10).and_then(|v| v.parse().ok()).unwrap_or(0);
            format!("{}年{}月{}日", y, m, d)
        };
        let title = match (&place, is_trip) {
            (Some((name, _, _)), true) => format!("{}之旅", name.trim_end_matches("附近")),
            (Some((name, _, _)), false) => format!("{} · {}", name, date_label(&start_at)),
            (None, _) => {
                if start_at.get(0..7) == end_at.get(0..7) {
                    let y = &start_at[0..4];
                    let m: i32 = start_at.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(0);
                    format!("{}年{}月回忆", y, m)
                } else {
                    format!("{} – {}", date_label(&start_at), date_label(&end_at))
                }
            }
        };
        // 稳定 key：起始日 + 地点簇（1 位小数约 11km）或 time
        let key = match &place {
            Some((_, lat, lon)) => format!("{}|{:.1},{:.1}", &start_at[0..10.min(start_at.len())], lat, lon),
            None => format!("{}|time", &start_at[0..10.min(start_at.len())]),
        };
        if hidden_keys.contains(&key) {
            hidden_current += 1;
            continue;
        }
        let cover = seg
            .iter()
            .max_by(|a, b| cover_score(a).partial_cmp(&cover_score(b)).unwrap_or(std::cmp::Ordering::Equal))
            .map(|r| r.id);
        let thumb = cover.and_then(|cid| {
            let p = crate::thumbs::small_path(&state.library_dir, cid);
            if p.exists() {
                Some(p.to_string_lossy().to_string())
            } else {
                None
            }
        });
        memories.push(Memory {
            key,
            title,
            kind: if is_trip { "trip".into() } else { "memory".into() },
            start_at,
            end_at,
            count: seg.len() as i64,
            cover_asset_id: cover,
            cover_thumb_small: thumb,
            place_name: place.map(|(n, _, _)| n),
            asset_ids: seg.iter().map(|r| r.id).collect(),
        });
    }
    memories.reverse(); // 最近的在前
    Ok(MemoriesOut {
        memories,
        hidden_count: hidden_current,
    })
}

pub fn hide_memory_impl(state: &AppState, key: &str) -> Result<bool, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT OR IGNORE INTO hidden_memories (key, hidden_at) VALUES (?1, ?2)",
        params![key, chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn unhide_all_memories_impl(state: &AppState) -> Result<i64, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let n = conn
        .execute("DELETE FROM hidden_memories", [])
        .map_err(|e| e.to_string())?;
    Ok(n as i64)
}

#[tauri::command]
pub async fn list_memories(state: State<'_, AppState>) -> Result<MemoriesOut, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || list_memories_impl(&state)).await
}

#[tauri::command]
pub fn hide_memory(state: State<'_, AppState>, key: String) -> Result<bool, String> {
    hide_memory_impl(&state, &key)
}

#[tauri::command]
pub fn unhide_all_memories(state: State<'_, AppState>) -> Result<i64, String> {
    unhide_all_memories_impl(&state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (AppState, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("picnest-memories-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        (AppState::new(lib), base)
    }

    fn add(state: &AppState, name: &str, taken: &str, gps: Option<(f64, f64)>, fav: bool, rating: i64) -> i64 {
        let mut conn = db::connect(state).unwrap();
        let ids = db::insert_assets_batch(&mut conn, &[db::NewAsset {
            path: format!("/tmp/{}", name), filename: name.into(), format: "jpg".into(),
            kind: "image".into(), size: 1, width: 4000, height: 3000, duration: 0.0,
            taken_at: Some(taken.into()), mtime: 1, sha256: None, phash: None,
            exif_json: "{}".into(), lat: gps.map(|g| g.0), lon: gps.map(|g| g.1),
        }]).unwrap();
        conn.execute(
            "UPDATE assets SET favorite = ?1, rating = ?2 WHERE id = ?3",
            params![if fav { 1 } else { 0 }, rating, ids[0]],
        ).unwrap();
        ids[0]
    }

    #[test]
    fn trip_memory_generation_and_hide_persists() {
        let (state, base) = setup("gen");
        // 上海三日游（跨度 >20h、有 GPS）+ 收藏封面
        add(&state, "a.jpg", "2026-05-01T10:00:00", Some((31.23, 121.47)), false, 0);
        let cover = add(&state, "b.jpg", "2026-05-02T10:00:00", Some((31.24, 121.48)), true, 0);
        add(&state, "c.jpg", "2026-05-03T10:00:00", Some((31.22, 121.46)), false, 5);
        // 两个月后无 GPS 时间簇
        add(&state, "d.jpg", "2026-07-10T10:00:00", None, false, 0);
        add(&state, "e.jpg", "2026-07-10T12:00:00", None, false, 0);
        add(&state, "f.jpg", "2026-07-11T09:00:00", None, false, 0);
        // 隐藏项不计入（单独一张隐藏的上海照片不进旅行段计数）
        let hidden_id = add(&state, "g.jpg", "2026-05-02T12:00:00", Some((31.23, 121.47)), false, 0);
        let conn = db::connect(&state).unwrap();
        conn.execute("UPDATE assets SET hidden = 1 WHERE id = ?1", params![hidden_id]).unwrap();
        drop(conn);

        let out = list_memories_impl(&state).unwrap();
        assert_eq!(out.memories.len(), 2, "{:?}", out.memories.iter().map(|m| &m.title).collect::<Vec<_>>());
        let trip = out.memories.iter().find(|m| m.kind == "trip").expect("trip");
        assert_eq!(trip.title, "上海之旅");
        assert_eq!(trip.count, 3, "hidden excluded");
        assert_eq!(trip.cover_asset_id, Some(cover), "favorite wins cover");
        let mem = out.memories.iter().find(|m| m.kind == "memory").expect("memory");
        assert_eq!(mem.title, "2026年7月回忆");
        assert!(mem.place_name.is_none());

        // 隐藏旅行并持久化；恢复全部后回来
        hide_memory_impl(&state, &trip.key).unwrap();
        let out = list_memories_impl(&state).unwrap();
        assert_eq!(out.memories.len(), 1);
        assert_eq!(out.hidden_count, 1);
        assert_eq!(unhide_all_memories_impl(&state).unwrap(), 1);
        assert_eq!(list_memories_impl(&state).unwrap().memories.len(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn segment_splits_on_gap_and_place_jump() {
        let h = 3600;
        // 间隔 4 天切分
        let rows = vec![(0, None, None), (h, None, None), (5 * 24 * h, None, None)];
        assert_eq!(segment_ranges(&rows), vec![(0, 2), (2, 3)]);
        // 上海->北京（>150km）间隔 13h 切分；间隔 1h 不切（连拍转场不误切）
        let rows = vec![
            (0, Some(31.23), Some(121.47)),
            (13 * h, Some(39.90), Some(116.40)),
        ];
        assert_eq!(segment_ranges(&rows).len(), 2);
        let rows = vec![
            (0, Some(31.23), Some(121.47)),
            (h, Some(39.90), Some(116.40)),
        ];
        assert_eq!(segment_ranges(&rows).len(), 1);
    }
}
