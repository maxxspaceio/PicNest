//! 宠物集合：CN-CLIP 语义判定（猫/狗/兔子/鸟/宠物提示词对已有
//! 语义向量 zero-shot 打分）+ AI 标签（猫/狗/宠物）辅助，标注
//! 「AI 判定，可纠正」。不是人脸级个体识别——只判断画面里有没有
//! 宠物，不区分是哪一只。
//!
//! 成员 = (AI 判定 ∪ 手动加入) − 纠正移除；纠正存 pet_corrections，
//! 重跑判定/分类不回加被移除的误判。无语义模型时 AI 判定为空
//! （不拿启发式冒充），手动加入的仍显示并明示。隐藏/已删除排除。

use crate::db::{self, Asset};
use crate::AppState;
use rusqlite::params;
use serde::Serialize;
use std::collections::HashMap;
use tauri::State;

/// 判定提示词（zero-shot 标签）。「宠物」兜底其它小动物。
pub const PET_LABELS: [&str; 5] = ["猫", "狗", "兔子", "鸟", "宠物"];
/// 判定阈值：CN-CLIP 图文余弦相关图典型 0.35+、无关约 0.15–0.25，
/// 取 0.31 偏保守，宁缺毋滥（误判可纠正，漏判可手动加入）。
pub const PET_THRESHOLD: f32 = 0.31;

/// 成员谓词（assets 表上下文，未加别名时用 assets.id）。
pub const PET_PREDICATE: &str = "((EXISTS (SELECT 1 FROM pet_ai_assets p WHERE p.asset_id = assets.id) \
     OR EXISTS (SELECT 1 FROM pet_corrections c WHERE c.asset_id = assets.id AND c.action = 'include')) \
     AND NOT EXISTS (SELECT 1 FROM pet_corrections c WHERE c.asset_id = assets.id AND c.action = 'exclude'))";

#[derive(Clone, Debug, Serialize)]
pub struct PetStatus {
    pub model_available: bool,
    /// 可见成员总数（隐藏/删除排除）
    pub count: i64,
    /// AI 判定且未被纠正移除的可见数
    pub ai_count: i64,
    /// 手动加入的可见数
    pub manual_count: i64,
    /// 已纠正移除的误判数
    pub excluded_count: i64,
    /// 已有语义向量可判定的图片数 / 图片总数
    pub indexed: i64,
    pub total_images: i64,
    pub note: String,
}

pub fn pet_status_impl(state: &AppState) -> Result<PetStatus, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let sem = crate::semantic::semantic_status(state);
    let count: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND {}",
                PET_PREDICATE
            ),
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let ai_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 \
             AND EXISTS (SELECT 1 FROM pet_ai_assets p WHERE p.asset_id = assets.id) \
             AND NOT EXISTS (SELECT 1 FROM pet_corrections c WHERE c.asset_id = assets.id AND c.action = 'exclude')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let manual_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 \
             AND EXISTS (SELECT 1 FROM pet_corrections c WHERE c.asset_id = assets.id AND c.action = 'include')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let excluded_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pet_corrections WHERE action = 'exclude'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let note = if !sem.model_available {
        "AI 判定需要语义模型：请在设置中下载 Chinese-CLIP 语义模型并运行语义索引。未下载时 AI 判定为空（不拿文件名猜测冒充），手动加入的照片仍会显示。".to_string()
    } else if sem.indexed < sem.total_images {
        format!(
            "AI 判定基于已索引的 {} / {} 张图片的语义向量；未索引图片暂未判定，可在设置中补跑语义索引后点「重新判定」。",
            sem.indexed, sem.total_images
        )
    } else {
        "AI 判定，可纠正：基于 Chinese-CLIP 语义相似度，只判断画面里有没有猫/狗等宠物，不区分个体。误判可移出（重跑判定不会回加），漏判可手动加入。".to_string()
    };
    Ok(PetStatus {
        model_available: sem.model_available,
        count,
        ai_count,
        manual_count,
        excluded_count,
        indexed: sem.indexed,
        total_images: sem.total_images,
        note,
    })
}

/// 把一轮 AI 判定结果落库（整表替换 pet_ai_assets）。
/// 纠正表不动：被移除的误判即使再次被判定也不会回加（成员谓词排除）。
pub fn store_ai_pets(state: &AppState, judged: &[(i64, String, f64)]) -> Result<(), String> {
    let mut conn = db::connect(state).map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM pet_ai_assets", [])
        .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare("INSERT OR REPLACE INTO pet_ai_assets (asset_id, label, score) VALUES (?1, ?2, ?3)")
            .map_err(|e| e.to_string())?;
        for (id, label, score) in judged {
            stmt.execute(params![id, label, score])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// 重新判定：对已有语义向量的可见图片用宠物提示词打分，
/// 最高分 >= 阈值入选；AI 标签含猫/狗/宠物的也入选（标签来自
/// 同一 CN-CLIP 分类或用户词表）。无模型时清空 AI 判定并说明。
pub fn refresh_pets_impl(state: &AppState) -> Result<PetStatus, String> {
    let sem = crate::semantic::semantic_status(state);
    if !sem.model_available {
        store_ai_pets(state, &[])?;
        return pet_status_impl(state);
    }
    let labels: Vec<String> = PET_LABELS.iter().map(|s| s.to_string()).collect();
    let classifier = crate::semantic::ZeroShotClassifier::new(state, &labels)
        .map_err(|e| format!("语义模型加载失败，未判定：{}", e))?;
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut judged: HashMap<i64, (String, f64)> = HashMap::new();
    // 语义向量打分
    {
        let mut stmt = conn
            .prepare(
                "SELECT e.asset_id, e.vec FROM embeddings e JOIN assets a ON a.id = e.asset_id \
                 WHERE a.kind = 'image' AND a.deleted_at IS NULL AND a.hidden = 0",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let emb = crate::semantic::blob_to_embedding(&row.1);
            if emb.is_empty() {
                continue;
            }
            let scored = classifier.score_embedding(&emb);
            if let Some((label, score)) = scored.first() {
                if *score >= PET_THRESHOLD {
                    judged.insert(row.0, (label.clone(), *score as f64));
                }
            }
        }
    }
    // AI 标签辅助（猫/狗/宠物精确标签；「动物」太宽不算宠物）
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, ai_tags FROM assets WHERE kind = 'image' \
                 AND deleted_at IS NULL AND hidden = 0 AND ai_tags != '[]'",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let tags: Vec<String> = serde_json::from_str(&row.1).unwrap_or_default();
            if let Some(label) = tags
                .iter()
                .find(|t| matches!(t.as_str(), "猫" | "狗" | "宠物" | "兔子" | "鸟"))
            {
                judged
                    .entry(row.0)
                    .or_insert_with(|| (label.clone(), 0.0));
            }
        }
    }
    let list: Vec<(i64, String, f64)> = judged
        .into_iter()
        .map(|(id, (label, score))| (id, label, score))
        .collect();
    store_ai_pets(state, &list)?;
    pet_status_impl(state)
}

/// 手动加入（member=true）/ 移出误判（member=false），持久化纠正。
/// 返回实际变更数；不存在/已删除的 id 跳过。
pub fn set_pet_membership_impl(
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
                "SELECT COUNT(*) FROM assets WHERE id = ?1 AND deleted_at IS NULL",
                params![id],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if !exists {
            continue;
        }
        conn.execute(
            "INSERT INTO pet_corrections (asset_id, action) VALUES (?1, ?2) \
             ON CONFLICT(asset_id) DO UPDATE SET action = excluded.action",
            params![id, action],
        )
        .map_err(|e| e.to_string())?;
        changed += 1;
    }
    Ok(changed)
}

/// 给一批 Asset 补 is_pet / pet_label（成员谓词同口径）。
pub fn fill_pet_info_batch(conn: &rusqlite::Connection, items: &mut [Asset]) {
    if items.is_empty() {
        return;
    }
    let in_list = items
        .iter()
        .map(|a| a.id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut info: HashMap<i64, Option<String>> = HashMap::new();
    let sql = format!(
        "SELECT assets.id, (SELECT p.label FROM pet_ai_assets p WHERE p.asset_id = assets.id) \
         FROM assets WHERE assets.id IN ({}) AND {}",
        in_list, PET_PREDICATE
    );
    if let Ok(mut stmt) = conn.prepare(&sql) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        }) {
            for row in rows.flatten() {
                info.insert(row.0, row.1);
            }
        }
    }
    for a in items.iter_mut() {
        if let Some(label) = info.get(&a.id) {
            a.is_pet = true;
            a.pet_label = label.clone();
        }
    }
}

#[tauri::command]
pub async fn get_pet_status(state: State<'_, AppState>) -> Result<PetStatus, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || pet_status_impl(&state)).await
}

#[tauri::command]
pub async fn refresh_pets(state: State<'_, AppState>) -> Result<PetStatus, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || refresh_pets_impl(&state)).await
}

#[tauri::command]
pub async fn set_pet_membership(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    member: bool,
) -> Result<i64, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || set_pet_membership_impl(&state, &ids, member)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (AppState, std::path::PathBuf) {
        let base =
            std::env::temp_dir().join(format!("picnest-pets-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        (AppState::new(lib), base)
    }

    fn add(state: &AppState, name: &str) -> i64 {
        let mut conn = db::connect(state).unwrap();
        let ids = db::insert_assets_batch(
            &mut conn,
            &[db::NewAsset {
                path: format!("/tmp/{}", name),
                filename: name.into(),
                format: "jpg".into(),
                kind: "image".into(),
                size: 1,
                width: 4000,
                height: 3000,
                duration: 0.0,
                taken_at: None,
                mtime: 1,
                sha256: None,
                phash: None,
                exif_json: "{}".into(),
                lat: None,
                lon: None,
            }],
        )
        .unwrap();
        ids[0]
    }

    #[test]
    fn correction_persists_across_rejudge_and_manual_include() {
        let (state, base) = setup("correct");
        let cat = add(&state, "cat.jpg");
        let wrong = add(&state, "not-pet.jpg");
        let manual = add(&state, "manual.jpg");
        let hidden = add(&state, "hidden-cat.jpg");
        let conn = db::connect(&state).unwrap();
        conn.execute("UPDATE assets SET hidden = 1 WHERE id = ?1", params![hidden])
            .unwrap();
        drop(conn);

        // 无语义模型：AI 判定为空并说明需下载模型
        let status = refresh_pets_impl(&state).unwrap();
        assert!(!status.model_available);
        assert_eq!(status.count, 0);
        assert!(status.note.contains("语义模型"), "{}", status.note);

        // 模拟一轮 AI 判定（猫 + 误判 + 隐藏项）
        store_ai_pets(
            &state,
            &[
                (cat, "猫".into(), 0.42),
                (wrong, "狗".into(), 0.33),
                (hidden, "猫".into(), 0.45),
            ],
        )
        .unwrap();
        let status = pet_status_impl(&state).unwrap();
        assert_eq!(status.count, 2, "hidden excluded from count");
        assert_eq!(status.ai_count, 2);

        // 移出误判 + 手动加入
        assert_eq!(set_pet_membership_impl(&state, &[wrong], false).unwrap(), 1);
        assert_eq!(set_pet_membership_impl(&state, &[manual], true).unwrap(), 1);
        let status = pet_status_impl(&state).unwrap();
        assert_eq!(status.count, 2, "cat + manual");
        assert_eq!(status.manual_count, 1);
        assert_eq!(status.excluded_count, 1);

        // 重跑判定（AI 仍判误判为狗）：纠正不回加
        store_ai_pets(
            &state,
            &[(cat, "猫".into(), 0.42), (wrong, "狗".into(), 0.35)],
        )
        .unwrap();
        let status = pet_status_impl(&state).unwrap();
        assert_eq!(status.count, 2, "correction survives re-judge");
        assert_eq!(status.ai_count, 1);

        // 成员谓词与 is_pet 填充一致
        let conn = db::connect(&state).unwrap();
        let mut items: Vec<Asset> = [cat, wrong, manual, hidden]
            .iter()
            .map(|id| db::get_asset_by_id(&conn, *id).unwrap().unwrap())
            .collect();
        fill_pet_info_batch(&conn, &mut items);
        assert!(items[0].is_pet && items[0].pet_label.as_deref() == Some("猫"));
        assert!(!items[1].is_pet, "excluded");
        assert!(items[2].is_pet && items[2].pet_label.is_none(), "manual");
        // 隐藏项成员谓词本身为真，但集合/计数靠 hidden=0 排除（上方 count 已断言）
        let _ = std::fs::remove_dir_all(&base);
    }
}
