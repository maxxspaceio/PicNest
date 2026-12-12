//! 自动后台索引队列：导入/扫描完成后自动增量跑 OCR、语义、人脸、AI 分类。
//!
//! - 只处理未索引项（ocr_text/clip_embedding 为 NULL、faces_checked=0、
//!   ai_tags 为空），靠已有增量标记断点续跑，不重复跑。
//! - 对应模型未下载的任务跳过并在状态里说明，不假装完成。
//! - 分块执行（每块 20 张），块间检查暂停标记，可暂停/恢复。
//! - 全局单 worker 线程；重复 enqueue 只合并为一轮待跑。

use crate::db;
use crate::AppState;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const CHUNK: usize = 20;

#[derive(Clone, Debug, Default, Serialize)]
pub struct IndexQueueStatus {
    /// idle | running | paused
    pub state: String,
    pub current: String,
    pub done: u64,
    pub total: u64,
    pub pending_ocr: i64,
    pub pending_semantic: i64,
    pub pending_faces: i64,
    pub pending_classify: i64,
    pub last_message: String,
}

#[derive(Default)]
struct QueueInner {
    running: bool,
    rerun_requested: bool,
    current: String,
    done: u64,
    total: u64,
    last_message: String,
}

static INNER: Mutex<QueueInner> = Mutex::new(QueueInner {
    running: false,
    rerun_requested: false,
    current: String::new(),
    done: 0,
    total: 0,
    last_message: String::new(),
});
static PAUSED: AtomicBool = AtomicBool::new(false);

pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::SeqCst);
}
pub fn is_paused() -> bool {
    PAUSED.load(Ordering::SeqCst)
}

fn pending_ids(state: &AppState, kind: &str) -> Vec<i64> {
    let conn = match db::connect(state) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let sql = match kind {
        "ocr" => "SELECT id FROM assets WHERE kind='image' AND deleted_at IS NULL AND hidden=0 AND ocr_text IS NULL ORDER BY id",
        "semantic" => "SELECT id FROM assets WHERE kind='image' AND deleted_at IS NULL AND hidden=0 AND clip_embedding IS NULL ORDER BY id",
        "faces" => "SELECT id FROM assets WHERE kind='image' AND deleted_at IS NULL AND hidden=0 AND faces_checked=0 ORDER BY id",
        "classify" => "SELECT id FROM assets WHERE deleted_at IS NULL AND hidden=0 AND (ai_tags='[]' OR ai_tags='' OR ai_tags IS NULL) ORDER BY id",
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(sql) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
            out = rows.flatten().collect();
        }
    }
    out
}

fn model_available(state: &AppState, kind: &str) -> bool {
    match kind {
        "ocr" => {
            let (a, b, c) = crate::ocr::ocr_model_paths(state);
            a.exists() && b.exists() && c.exists()
        }
        "semantic" => {
            let (a, b) = crate::semantic::cnclip_paths(state);
            a.exists() && b.exists()
        }
        "faces" => crate::ai::face_det_model_path(state).exists(),
        "classify" => crate::ai::clip_model_path(state).exists(),
        _ => false,
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "ocr" => "OCR 文字索引",
        "semantic" => "语义索引",
        "faces" => "人脸检测",
        "classify" => "AI 分类",
        _ => "索引",
    }
}

pub fn status(state: &AppState) -> IndexQueueStatus {
    let inner = INNER.lock().unwrap();
    IndexQueueStatus {
        state: if inner.running {
            if is_paused() { "paused".into() } else { "running".into() }
        } else {
            "idle".into()
        },
        current: inner.current.clone(),
        done: inner.done,
        total: inner.total,
        pending_ocr: pending_ids(state, "ocr").len() as i64,
        pending_semantic: pending_ids(state, "semantic").len() as i64,
        pending_faces: pending_ids(state, "faces").len() as i64,
        pending_classify: pending_ids(state, "classify").len() as i64,
        last_message: inner.last_message.clone(),
    }
}

/// 同步跑完一轮队列（worker 线程与测试共用）。
pub fn run_queue_once(state: &AppState) -> String {
    let mut notes: Vec<String> = Vec::new();
    for kind in ["ocr", "semantic", "faces", "classify"] {
        let ids = pending_ids(state, kind);
        if ids.is_empty() {
            continue;
        }
        if !model_available(state, kind) {
            notes.push(format!(
                "{}：模型未下载，跳过 {} 项（去设置下载后会自动补跑）",
                kind_label(kind),
                ids.len()
            ));
            continue;
        }
        {
            let mut inner = INNER.lock().unwrap();
            inner.current = kind_label(kind).to_string();
            inner.done = 0;
            inner.total = ids.len() as u64;
        }
        let mut done = 0u64;
        for chunk in ids.chunks(CHUNK) {
            while is_paused() {
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            match kind {
                "ocr" => {
                    crate::ocr::run_ocr_index(state, Some(chunk.to_vec()));
                }
                "semantic" => {
                    crate::semantic::run_semantic_index(state, Some(chunk.to_vec()));
                }
                "faces" => {
                    crate::ai::detect_faces(state, Some(chunk.to_vec()));
                }
                "classify" => {
                    crate::ai::classify_assets(state, Some(chunk.to_vec()));
                }
                _ => {}
            }
            done += chunk.len() as u64;
            let mut inner = INNER.lock().unwrap();
            inner.done = done;
        }
        notes.push(format!("{}：处理 {} 项", kind_label(kind), ids.len()));
    }
    if notes.is_empty() {
        "自动索引：没有待处理项".to_string()
    } else {
        notes.join("；")
    }
}

/// 入队：已有 worker 在跑时只标记再跑一轮，不重复开线程。
pub fn enqueue(library_dir: PathBuf) {
    {
        let mut inner = INNER.lock().unwrap();
        if inner.running {
            inner.rerun_requested = true;
            return;
        }
        inner.running = true;
    }
    std::thread::Builder::new()
        .name("picnest-index-queue".into())
        .spawn(move || {
            loop {
                let state = AppState::new(library_dir.clone());
                let message = run_queue_once(&state);
                let mut inner = INNER.lock().unwrap();
                inner.last_message = message;
                inner.current = String::new();
                inner.done = 0;
                inner.total = 0;
                if inner.rerun_requested {
                    inner.rerun_requested = false;
                    continue;
                }
                inner.running = false;
                break;
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewAsset;

    fn setup(name: &str) -> (AppState, Vec<i64>) {
        let base = std::env::temp_dir().join(format!("picnest-queue-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let mut conn = db::connect_path(&lib.join("library.db")).unwrap();
        let assets: Vec<NewAsset> = (0..3)
            .map(|i| NewAsset {
                path: format!("/tmp/queue-{}.jpg", i),
                filename: format!("queue-{}.jpg", i),
                format: "jpg".into(),
                kind: "image".into(),
                size: 100,
                width: 10,
                height: 10,
                duration: 0.0,
                taken_at: None,
                mtime: 1700000000,
                sha256: Some(format!("{:064}", i)),
                phash: None,
                exif_json: "{}".into(),
            })
            .collect();
        let ids = db::insert_assets_batch(&mut conn, &assets).unwrap();
        (AppState::new(lib), ids)
    }

    #[test]
    fn pending_selection_is_incremental_and_models_missing_skip() {
        let (state, ids) = setup("pending");
        // 初始全部待处理
        let st = status(&state);
        assert_eq!(st.pending_ocr, 3);
        assert_eq!(st.pending_semantic, 3);
        assert_eq!(st.pending_faces, 3);
        assert_eq!(st.pending_classify, 3);
        // 标记一项已索引后不再重复
        let conn = db::connect(&state).unwrap();
        conn.execute(
            "UPDATE assets SET ocr_text='x', faces_checked=1, ai_tags='[\"风景\"]' WHERE id=?1",
            rusqlite::params![ids[0]],
        )
        .unwrap();
        drop(conn);
        let st = status(&state);
        assert_eq!(st.pending_ocr, 2);
        assert_eq!(st.pending_faces, 2);
        assert_eq!(st.pending_classify, 2);
        // 无模型时整轮跳过并说明，不假装完成
        let msg = run_queue_once(&state);
        assert!(msg.contains("模型未下载"), "msg={}", msg);
        // 暂停标记可切换
        set_paused(true);
        assert!(is_paused());
        set_paused(false);
        assert!(!is_paused());
    }
}
