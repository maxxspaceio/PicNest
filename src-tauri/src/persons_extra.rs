//! 人物建议：相似人物对（人脸质心余弦）提示合并，可一键合并或忽略
//! 且忽略持久化不再提示；人物封面可手动从该人物照片中选（持久化到
//! persons.cover_face_id，列表优先用手动封面，封面照片隐藏/删除时
//! 自动回退首张可见照片）。
//! 阈值：SFace 官方同人判定余弦 0.363、聚类阈值 0.4；建议阈值取
//! 0.32，覆盖「差一点没聚到一起」的拆分人物，低于此不打扰。

use crate::db;
use crate::AppState;
use rusqlite::params;
use serde::Serialize;
use tauri::State;

pub const SUGGEST_THRESHOLD: f32 = 0.32;

#[derive(Serialize)]
pub struct PersonSuggestion {
    pub person_a: i64,
    pub name_a: String,
    pub count_a: i64,
    pub cover_a: Option<i64>,
    pub person_b: i64,
    pub name_b: String,
    pub count_b: i64,
    pub cover_b: Option<i64>,
    pub similarity: f64,
}

fn blob_to_embedding(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na * nb)
    }
}

struct PersonInfo {
    id: i64,
    name: String,
    count: i64,
    cover: Option<i64>,
    centroid: Vec<f32>,
}

pub fn list_person_suggestions_impl(state: &AppState) -> Result<Vec<PersonSuggestion>, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let dismissed: std::collections::HashSet<(i64, i64)> = {
        let mut stmt = conn
            .prepare("SELECT person_a, person_b FROM dismissed_person_pairs")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    // 每个人物的质心（可见、未 ignored、有向量的人脸均值）
    let mut persons: Vec<PersonInfo> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.name, f.asset_id, f.embedding FROM persons p \
                 JOIN faces f ON f.person_id = p.id \
                 JOIN assets a ON a.id = f.asset_id \
                 WHERE a.deleted_at IS NULL AND a.hidden = 0 AND f.ignored = 0 \
                 AND f.embedding IS NOT NULL ORDER BY p.id, f.id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let (pid, name, asset_id, blob) = row;
            let emb = blob_to_embedding(&blob);
            if emb.is_empty() {
                continue;
            }
            match persons.iter_mut().find(|p| p.id == pid) {
                Some(p) => {
                    if p.centroid.len() == emb.len() {
                        for (c, v) in p.centroid.iter_mut().zip(&emb) {
                            *c += v;
                        }
                        p.count += 1;
                    }
                }
                None => persons.push(PersonInfo {
                    id: pid,
                    name,
                    count: 1,
                    cover: Some(asset_id),
                    centroid: emb,
                }),
            }
        }
    }
    let mut out: Vec<PersonSuggestion> = Vec::new();
    for i in 0..persons.len() {
        for j in (i + 1)..persons.len() {
            let (a, b) = (&persons[i], &persons[j]);
            let pair = (a.id.min(b.id), a.id.max(b.id));
            if dismissed.contains(&pair) {
                continue;
            }
            let sim = cosine(&a.centroid, &b.centroid);
            if sim >= SUGGEST_THRESHOLD {
                out.push(PersonSuggestion {
                    person_a: a.id,
                    name_a: a.name.clone(),
                    count_a: a.count,
                    cover_a: a.cover,
                    person_b: b.id,
                    name_b: b.name.clone(),
                    count_b: b.count,
                    cover_b: b.cover,
                    similarity: sim as f64,
                });
            }
        }
    }
    out.sort_by(|x, y| y.similarity.partial_cmp(&x.similarity).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(20);
    Ok(out)
}

pub fn dismiss_person_suggestion_impl(state: &AppState, a: i64, b: i64) -> Result<bool, String> {
    if a == b {
        return Err("不能忽略人物与自己的配对".into());
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT OR IGNORE INTO dismissed_person_pairs (person_a, person_b) VALUES (?1, ?2)",
        params![a.min(b), a.max(b)],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

/// 手动选封面：asset 必须含该人物的人脸且可见。
pub fn set_person_cover_impl(state: &AppState, person_id: i64, asset_id: i64) -> Result<bool, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let face_id: Option<i64> = conn
        .query_row(
            "SELECT f.id FROM faces f JOIN assets a ON a.id = f.asset_id \
             WHERE f.person_id = ?1 AND f.asset_id = ?2 AND f.ignored = 0 \
             AND a.deleted_at IS NULL AND a.hidden = 0 LIMIT 1",
            params![person_id, asset_id],
            |r| r.get(0),
        )
        .ok();
    let face_id = face_id.ok_or("该照片不含此人物的人脸（或已隐藏/删除），不能设为封面")?;
    let n = conn
        .execute(
            "UPDATE persons SET cover_face_id = ?1 WHERE id = ?2",
            params![face_id, person_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

#[tauri::command]
pub async fn list_person_suggestions(
    state: State<'_, AppState>,
) -> Result<Vec<PersonSuggestion>, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || list_person_suggestions_impl(&state)).await
}

#[tauri::command]
pub fn dismiss_person_suggestion(
    state: State<'_, AppState>,
    person_a: i64,
    person_b: i64,
) -> Result<bool, String> {
    dismiss_person_suggestion_impl(&state, person_a, person_b)
}

#[tauri::command]
pub fn set_person_cover(
    state: State<'_, AppState>,
    person_id: i64,
    asset_id: i64,
) -> Result<bool, String> {
    set_person_cover_impl(&state, person_id, asset_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emb_blob(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    #[test]
    fn suggestions_dismiss_and_cover() {
        let base = std::env::temp_dir().join(format!("picnest-persons-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib);
        let mut conn = db::connect(&state).unwrap();
        let mk_asset = |conn: &mut rusqlite::Connection, name: &str| -> i64 {
            db::insert_assets_batch(conn, &[db::NewAsset {
                path: format!("/tmp/{}", name), filename: name.into(), format: "jpg".into(),
                kind: "image".into(), size: 1, width: 100, height: 100, duration: 0.0,
                taken_at: None, mtime: 1, sha256: None, phash: None,
                exif_json: "{}".into(), lat: None, lon: None,
            }]).unwrap()[0]
        };
        let a1 = mk_asset(&mut conn, "a1.jpg");
        let a2 = mk_asset(&mut conn, "a2.jpg");
        let a3 = mk_asset(&mut conn, "a3.jpg");
        for name in ["张三", "人物2", "李四"] {
            conn.execute("INSERT INTO persons (name) VALUES (?1)", params![name]).unwrap();
        }
        // 张三 [1,0]、人物2 [0.95,0.31]（余弦约 0.95 相似）、李四 [0,1]（不相似）
        let faces = [
            (a1, 1i64, vec![1.0f32, 0.0]),
            (a2, 2, vec![0.95, 0.31]),
            (a3, 3, vec![0.0, 1.0]),
            (a3, 1, vec![0.99, 0.1]), // 张三第二张（封面候选）
        ];
        for (asset, person, emb) in faces {
            conn.execute(
                "INSERT INTO faces (asset_id, bbox, embedding, person_id, confidence) VALUES (?1, '{}', ?2, ?3, 0.9)",
                params![asset, emb_blob(&emb), person],
            ).unwrap();
        }
        drop(conn);

        let sugg = list_person_suggestions_impl(&state).unwrap();
        assert_eq!(sugg.len(), 1, "only similar pair suggested");
        assert_eq!((sugg[0].person_a, sugg[0].person_b), (1, 2));
        assert!(sugg[0].similarity > 0.9);

        // 忽略后持久化不再提示
        dismiss_person_suggestion_impl(&state, 2, 1).unwrap();
        assert!(list_person_suggestions_impl(&state).unwrap().is_empty());

        // 手动封面：张三选 a3；选不含其人脸的 a2 报错
        assert!(set_person_cover_impl(&state, 1, a2).is_err());
        set_person_cover_impl(&state, 1, a3).unwrap();
        let persons = crate::commands::list_persons_blocking(&state).unwrap();
        let zhang = persons.iter().find(|p| p.id == 1).unwrap();
        assert_eq!(zhang.cover_asset_id, Some(a3), "manual cover wins in list");
        let _ = std::fs::remove_dir_all(&base);
    }
}
