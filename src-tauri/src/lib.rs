//! PicNest 图巢 — Rust 后端入口。
//!
//! 只负责后端：Tauri commands、SQLite 索引、扫描/缩略图/哈希/视频/AI/监听。
//! 前端在 `../src/`，后端不得修改前端文件。

pub mod ai;
pub mod backup;
pub mod commands;
pub mod db;
pub mod hash;
pub mod index_queue;
pub mod ocr;
pub mod orientation;
pub mod semantic;
pub mod scanner;
pub mod thumbs;
pub mod video;
pub mod watcher;
pub mod xmp;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::Manager;

/// 全进程共享的 ONNX Runtime 环境：ort 只允许创建一次 environment，
/// AI 分类/人脸/OCR/语义搜索必须共用，否则第二个功能会报
/// "only one environment is allowed per process"。
pub fn ort_env() -> Result<&'static ort::environment::Environment, String> {
    static ENV: std::sync::OnceLock<Result<ort::environment::Environment, String>> =
        std::sync::OnceLock::new();
    ENV.get_or_init(|| {
        ort::init()
            .with_name("picnest")
            .build()
            .map_err(|e| format!("创建 ONNX 环境失败: {}", e))
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// 扫描进度（前端轮询 `get_scan_progress`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScanProgress {
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub added: u64,
    pub updated: u64,
    pub skipped: u64,
    pub running: bool,
}

/// 全局应用状态：库目录 + 数据库路径 + 扫描进度。
pub struct AppState {
    pub library_dir: PathBuf,
    pub db_path: PathBuf,
    pub progress: Mutex<ScanProgress>,
}

impl AppState {
    pub fn new(library_dir: PathBuf) -> Self {
        let db_path = library_dir.join("library.db");
        Self {
            library_dir,
            db_path,
            progress: Mutex::new(ScanProgress::default()),
        }
    }

    pub fn models_dir(&self) -> PathBuf {
        self.library_dir.join("models")
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.library_dir.join("thumbs")
    }

    pub fn exports_dir(&self) -> PathBuf {
        self.library_dir.join("exports")
    }
}

/// 库目录解析：环境变量 PICNEST_DATA_DIR 优先（便于测试），
/// 否则用 Tauri app_data_dir/picnest。
pub fn resolve_library_dir(app: &tauri::AppHandle) -> PathBuf {
    if let Ok(d) = std::env::var("PICNEST_DATA_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    app.path()
        .app_data_dir()
        .map(|p| p.join("picnest"))
        .unwrap_or_else(|_| PathBuf::from("picnest"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // HEIC/HEIF 真解码：启动即注册 heifer hook（幂等），之后全链路
    // image::ImageReader（缩略图/pHash/AI/OCR/语义/人脸）可直接解 HEIC。
    orientation::ensure_heic_decoder();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let library_dir = resolve_library_dir(app.handle());
            for sub in ["", "thumbs/small", "thumbs/large", "models", "exports"] {
                let _ = std::fs::create_dir_all(library_dir.join(sub));
            }
            let db_path = library_dir.join("library.db");
            db::init_db(&db_path).map_err(|e| anyhow_err(&e.to_string()))?;
            let state = AppState::new(library_dir.clone());
            // 启动清理超过30天的最近删除（移入系统回收站；失败保留记录）
            let (purged, purge_errors) = commands::purge_expired_on_startup(&state);
            if purged > 0 || !purge_errors.is_empty() {
                eprintln!("[picnest] 最近删除过期清理 {} 项，错误 {:?}", purged, purge_errors);
            }
            // 文件监听失败不崩溃：watcher 内部自行吞错并重试。
            watcher::start_watcher(library_dir.clone(), db_path);
            // 启动后自动补跑未完成的索引（模型未下载的任务会跳过并说明）
            index_queue::enqueue(library_dir);
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_library_stats,
            commands::list_assets,
            commands::list_asset_ids,
            commands::list_time_buckets,
            commands::get_asset,
            commands::import_folders,
            commands::get_scan_progress,
            commands::list_tags,
            commands::create_tag,
            commands::delete_tag,
            commands::set_rating,
            commands::set_favorite,
            commands::set_color,
            commands::set_hidden,
            commands::set_caption,
            commands::set_taken_at,
            commands::add_tags_to_asset,
            commands::remove_tag_from_asset,
            commands::list_asset_tags,
            commands::batch_tag,
            commands::batch_move,
            commands::batch_rename,
            commands::batch_delete,
            commands::restore_deleted,
            commands::permanent_delete,
            commands::empty_recently_deleted,
            commands::find_duplicates,
            commands::list_ai_tags,
            commands::list_smart_folders,
            commands::create_smart_folder,
            commands::delete_smart_folder,
            commands::get_ai_status,
            commands::download_model,
            commands::classify_assets,
            commands::detect_faces,
            commands::list_persons,
            commands::rename_person,
            commands::merge_persons,
            commands::split_person,
            commands::search_person_assets,
            commands::write_xmp,
            commands::export_library,
            commands::backup_library,
            commands::open_in_folder,
            commands::open_file,
            commands::get_folders,
            commands::add_folder,
            commands::remove_folder,
            commands::list_faces,
            commands::remove_from_person,
            commands::list_asset_persons,
            commands::assign_face_to_person,
            commands::save_ai_labels,
            commands::get_ocr_status,
            commands::run_ocr_index,
            commands::clear_ocr_index,
            commands::list_albums,
            commands::create_album,
            commands::rename_album,
            commands::delete_album,
            commands::add_to_album,
            commands::remove_from_album,
            commands::get_semantic_status,
            commands::run_semantic_index,
            commands::clear_semantic_index,
            commands::get_index_queue_status,
            commands::enqueue_index_queue,
            commands::set_index_queue_paused,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PicNest application");
}

fn anyhow_err(msg: &str) -> Box<dyn std::error::Error> {
    Box::new(std::io::Error::new(std::io::ErrorKind::Other, msg.to_string()))
}
