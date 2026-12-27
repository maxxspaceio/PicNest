//! PicNest 图巢 — Rust 后端入口。
//!
//! 只负责后端：Tauri commands、SQLite 索引、扫描/缩略图/哈希/视频/AI/监听。
//! 前端在 `../src/`，后端不得修改前端文件。

pub mod ai;
pub mod backup;
pub mod commands;
pub mod db;
pub mod dupmerge;
pub mod edit;
pub mod export;
pub mod pets;
pub mod hash;
pub mod imgprobe;
pub mod index_queue;
pub mod memories;
pub mod ocr;
pub mod orientation;
pub mod persons_extra;
pub mod places;
pub mod proc;
pub mod semantic;
pub mod tasks;
pub mod scanner;
pub mod thumbs;
pub mod video;
pub mod watcher;
pub mod xmp;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::Manager;

/// 全进程共享的 ONNX Runtime 环境：ort 只允许创建一次 environment，
/// AI 分类/人脸/OCR/语义搜索必须共用，否则第二个功能会报
/// "only one environment is allowed per process"。
/// 后台索引推理的 ORT intra-op 线程上限：留一核给 UI/系统，
/// 上限 4 避免大核数机器上索引把整机吃满（吞吐在 4 线程后
/// 边际递减，实测见 perf_stage）。单张搜索也走同一会话，
/// 延迟仍以模型计算为主。
pub fn index_intra_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1).clamp(1, 4))
        .unwrap_or(1)
}

/// 建 ORT 会话（统一线程上限）：后台索引不压垮 UI。
pub fn ort_session(path: &std::path::Path) -> Result<ort::session::Session, String> {
    let env = ort_env()?;
    let builder = ort::session::Session::builder(env)
        .map_err(|e| e.to_string())?
        .with_intra_threads(index_intra_threads())
        .map_err(|e| e.to_string())?;
    let mut builder = builder;
    builder
        .commit_from_file(path)
        .map_err(|e| format!("模型加载失败（{}）: {}", path.display(), e))
}

pub fn ort_env() -> Result<&'static ort::environment::Environment, String> {
    static ENV: std::sync::OnceLock<Result<ort::environment::Environment, String>> =
        std::sync::OnceLock::new();
    ENV.get_or_init(|| {
        // 微软预编译 ORT 用 OpenMP 并行，intra_threads 不生效，
        // 需在环境创建前用 OMP_NUM_THREADS 限线程（用户已设则尊重）。
        if std::env::var_os("OMP_NUM_THREADS").is_none() {
            std::env::set_var("OMP_NUM_THREADS", index_intra_threads().to_string());
        }
        ort::init()
            .with_name("picnest")
            .build()
            .map_err(|e| format!("创建 ONNX 环境失败: {}", e))
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// 模型文件指纹（路径+大小+修改时间）：引擎会话缓存据此判断
/// 模型是否被重新下载/替换，指纹变了才重载 Session。
pub type ModelFingerprint = (std::path::PathBuf, u64, i64);
pub fn model_fingerprint(path: &std::path::Path) -> ModelFingerprint {
    let (len, mtime_nanos) = std::fs::metadata(path)
        .map(|m| {
            let nanos = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0);
            (m.len(), nanos)
        })
        .unwrap_or((0, 0));
    (path.to_path_buf(), len, mtime_nanos)
}

/// 长任务/大查询统一走 spawn_blocking（各功能模块 command 共用，
/// 与 commands::blocking 同语义）：async command 只做参数搬运。
pub async fn spawn_blocking<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("后台任务执行失败: {}", e))?
}

/// 毒锁容忍的 Mutex 锁定：推理 panic 不应让引擎缓存永久砖化。
pub fn lock_poison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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

/// 全局应用状态：库目录 + 数据库路径 + 扫描进度 + 长任务注册表。
/// Clone 廉价且共享内部状态（Arc）：async command 把克隆移进
/// spawn_blocking，watcher/自动索引队列也持有克隆，
/// 三方看到的进度与取消状态是同一份（旧实现各建 AppState，
/// 队列写入的进度 UI 永远看不到）。
#[derive(Clone)]
pub struct AppState {
    pub library_dir: PathBuf,
    pub db_path: PathBuf,
    pub progress: Arc<Mutex<ScanProgress>>,
    pub tasks: Arc<tasks::TaskRegistry>,
}

impl AppState {
    pub fn new(library_dir: PathBuf) -> Self {
        let db_path = library_dir.join("library.db");
        Self {
            library_dir,
            db_path,
            progress: Arc::new(Mutex::new(ScanProgress::default())),
            tasks: Arc::new(tasks::TaskRegistry::new()),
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
            // 启动清理超过30天的最近删除（移入系统回收站；失败保留记录）。
            // 放后台线程：过期项很多时逐个移回收站不阻塞窗口出现。
            {
                let purge_state = state.clone();
                std::thread::Builder::new()
                    .name("picnest-purge-expired".into())
                    .spawn(move || {
                        let (purged, purge_errors) =
                            commands::purge_expired_on_startup(&purge_state);
                        if purged > 0 || !purge_errors.is_empty() {
                            eprintln!(
                                "[picnest] 最近删除过期清理 {} 项，错误 {:?}",
                                purged, purge_errors
                            );
                        }
                    })
                    .ok();
            }
            // 文件监听失败不崩溃：watcher 内部自行吞错并重试。
            // 传 AppState 克隆（共享进度/任务注册表），不再各建一份。
            watcher::start_watcher(state.clone());
            // 启动后自动补跑未完成的索引（模型未下载的任务会跳过并说明）；
            // 延迟 4 秒让首屏先渲染，不与首屏查询抢 CPU。
            index_queue::enqueue_delayed(state.clone(), std::time::Duration::from_secs(4));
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
            commands::classify_import_paths,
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
            commands::update_smart_folder,
            commands::get_asset_paths,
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
            commands::list_asset_albums,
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
            commands::get_task_progress,
            commands::cancel_task,
            edit::set_asset_edit,
            edit::batch_set_asset_edit,
            places::list_places,
            memories::list_memories,
            memories::hide_memory,
            memories::unhide_all_memories,
            dupmerge::duplicate_recommendation,
            dupmerge::merge_duplicates,
            persons_extra::list_person_suggestions,
            persons_extra::dismiss_person_suggestion,
            persons_extra::set_person_cover,
            export::export_assets,
            pets::get_pet_status,
            pets::refresh_pets,
            pets::set_pet_membership,
            commands::set_screenshot_membership,
            commands::set_ai_tags,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PicNest application");
}

fn anyhow_err(msg: &str) -> Box<dyn std::error::Error> {
    Box::new(std::io::Error::new(std::io::ErrorKind::Other, msg.to_string()))
}
