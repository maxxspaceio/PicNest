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

fn build_metadata(state: &AppState) -> Result<LibraryMetadata, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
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
    let (db_target, meta_target) = resolve_targets(path);
    if let Some(parent) = db_target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // 先做 WAL checkpoint，保证 db 文件完整
    {
        let conn = db::connect(state).map_err(|e| e.to_string())?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    std::fs::copy(&state.db_path, &db_target).map_err(|e| format!("复制数据库失败: {}", e))?;
    let meta = build_metadata(state)?;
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
    export_library(state, &target)
}
