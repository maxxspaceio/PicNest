//! 导出 / 备份：复制 library.db + 导出 metadata.json。
//! 不复制原文件（库不搬家），也不复制全部缩略图（只记录统计信息）。

use crate::db;
use crate::AppState;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Serialize)]
struct LibraryMetadata {
    exported_at: String,
    app: String,
    version: String,
    total: i64,
    images: i64,
    videos: i64,
    total_size: i64,
    tags: i64,
    persons: i64,
    note: String,
}

fn build_metadata_from(db_path: &std::path::Path) -> Result<LibraryMetadata, String> {
    let conn = db::connect_path(db_path).map_err(|e| e.to_string())?;
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL", [], |r| r.get(0))
        .unwrap_or(0);
    let images: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets WHERE kind='image' AND deleted_at IS NULL", [], |r| r.get(0))
        .unwrap_or(0);
    let videos: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets WHERE kind='video' AND deleted_at IS NULL", [], |r| r.get(0))
        .unwrap_or(0);
    let total_size: i64 = conn
        .query_row("SELECT COALESCE(SUM(size),0) FROM assets WHERE deleted_at IS NULL", [], |r| r.get(0))
        .unwrap_or(0);
    let tags: i64 = conn
        .query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0))
        .unwrap_or(0);
    let persons: i64 = conn
        .query_row("SELECT COUNT(*) FROM persons", [], |r| r.get(0))
        .unwrap_or(0);
    Ok(LibraryMetadata {
        exported_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        app: "PicNest".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        total,
        images,
        videos,
        total_size,
        tags,
        persons,
        note: "仅导出数据库与元数据；原文件与缩略图不在导出中，需自行保留原文件。".into(),
    })
}

/// 把 path 当作目标目录：里面写 library.db + metadata.json。
/// 若 path 以 .db 结尾则当作数据库目标文件，metadata.json 写在其同目录。
fn resolve_targets(path: &str) -> (PathBuf, PathBuf) {
    let p = PathBuf::from(path);
    if p.extension().map(|e| e == "db").unwrap_or(false) {
        let meta = p.with_file_name("metadata.json");
        (p, meta)
    } else {
        (p.join("library.db"), p.join("metadata.json"))
    }
}

/// 导出库：复制 library.db（WAL 检查点后复制）+ metadata.json。
pub fn export_library(state: &AppState, path: &str) -> Result<String, String> {
    export_library_ctx(state, path, &crate::tasks::TaskContext::none())
}

pub fn export_library_ctx(
    state: &AppState,
    path: &str,
    ctx: &crate::tasks::TaskContext,
) -> Result<String, String> {
    if ctx.checkpoint() {
        return Err("导出已取消".into());
    }
    let (db_target, meta_target) = resolve_targets(path);
    if let Some(parent) = db_target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // 绝不覆盖正在使用的库文件本身（导出到库目录/原 db 路径会清空原库）
    let same_file = match (std::fs::canonicalize(&state.db_path), db_target.parent().and_then(|d| std::fs::canonicalize(d).ok())) {
        (Ok(src), Some(dir)) => db_target.file_name().map(|n| dir.join(n) == src).unwrap_or(false),
        _ => db_target == state.db_path,
    };
    if same_file {
        return Err("导出目标就是正在使用的数据库文件，已拒绝以免清空原库，请换一个目录".into());
    }
    if db_target.exists() || meta_target.exists() {
        return Err(format!(
            "目标目录已有备份文件（{}），已拒绝覆盖，请换一个空目录",
            db_target.display()
        ));
    }
    // VACUUM INTO 生成一致性快照（不怕 WAL 未合并/并发写），先写临时文件再改名
    let tmp_target = db_target.with_extension("db.exporting");
    let _ = std::fs::remove_file(&tmp_target);
    {
        let conn = db::connect(state).map_err(|e| e.to_string())?;
        let escaped = tmp_target.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!("VACUUM INTO '{}';", escaped))
            .map_err(|e| format!("导出数据库快照失败: {}", e))?;
    }
    // VACUUM 本身不可中断；取消在落位前生效：删临时快照，不动目标
    if ctx.checkpoint() {
        let _ = std::fs::remove_file(&tmp_target);
        return Err("导出已取消（临时快照已删除，目标未改动）".into());
    }
    // metadata 从快照本身生成，与快照计数一致（并发写入不串）
    let meta = build_metadata_from(&tmp_target)?;
    std::fs::rename(&tmp_target, &db_target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_target);
        format!("保存导出数据库失败: {}", e)
    })?;
    let json = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    std::fs::write(&meta_target, json).map_err(|e| format!("写 metadata.json 失败: {}", e))?;
    Ok(format!(
        "已导出到 {}（{} 条记录，{} 张图片，{} 个视频）",
        db_target.display(),
        meta.total,
        meta.images,
        meta.videos
    ))
}

/// 备份库：与导出相同（数据库 + 元数据），默认写到库 exports/ 下带时间戳的目录
/// 除非调用方给了明确路径。
pub fn backup_library(state: &AppState, path: &str) -> Result<String, String> {
    backup_library_ctx(state, path, &crate::tasks::TaskContext::none())
}

pub fn backup_library_ctx(
    state: &AppState,
    path: &str,
    ctx: &crate::tasks::TaskContext,
) -> Result<String, String> {
    let target = if path.trim().is_empty() {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        state
            .exports_dir()
            .join(format!("backup-{}", stamp))
            .to_string_lossy()
            .to_string()
    } else {
        path.to_string()
    };
    export_library_ctx(state, &target, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_refuses_to_overwrite_live_db() {
        let base = std::env::temp_dir().join(format!("picnest-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        db::init_db(&base.join("library.db")).unwrap();
        let state = AppState::new(base.clone());
        // 导出到库目录本身 / 直接指向原 db 都必须拒绝且原库完好
        assert!(export_library(&state, base.to_string_lossy().as_ref()).is_err());
        assert!(export_library(&state, base.join("library.db").to_string_lossy().as_ref()).is_err());
        let conn = db::connect(&state).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        // 正常导出到别处成功
        let out = base.join("out");
        let msg = export_library(&state, out.to_string_lossy().as_ref()).unwrap();
        assert!(msg.contains("已导出"));
        assert!(out.join("library.db").exists());
        assert!(out.join("metadata.json").exists());
    }
}
