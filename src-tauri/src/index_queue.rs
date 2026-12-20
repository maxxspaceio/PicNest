//! 自动后台索引队列：导入/扫描完成后自动增量跑 OCR、语义、人脸、AI 分类。
//!
//! - 只处理未索引项（ocr_text 为 NULL、embeddings 无向量、faces_checked=0、
//!   ai_tags 为空），靠已有增量标记断点续跑，不重复跑。
//! - 对应模型未下载的任务跳过并在状态里说明，不假装完成；
//!   模型下载完成后由 download_model 重新入队自动补跑。
//! - 分块执行（每块 32 张），块间让出 CPU；暂停/取消经 TaskContext
//!   在单张粒度生效，不等整块跑完。取消后已处理保留、未处理不标记。
//! - 全局单 worker 线程；重复 enqueue 只合并为一轮待跑。
//! - 与手动任务同类互斥（tasks 注册表）：手动同类任务在跑时队列等待，
//!   不双跑；手动任务点击时若队列在跑同类则直接返回「已在运行」。
//! - 触发时机：启动、导入完成、watcher 新文件/对账、模型下载完成、
//!   设置页手动入队。

use crate::db;
use crate::tasks::{kind, TaskContext};
use crate::AppState;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// 队列分块：各索引内部已批处理（推理批 4/预处理批 8）并在批
/// 边界响应暂停/取消，队列块主要控制让步与进度粒度。32 张/块
/// 块间 sleep 5ms 让出 UI 查询；旧值 20/10ms 收益已 negligible。
const CHUNK: usize = 32;

#[derive(Clone, Debug, Default, Serialize)]
pub struct IndexQueueStatus {
    /// idle | running | paused
    pub state: String,
    pub current: String,
    /// 当前任务 kind（ocr|semantic|faces|classify），空闲时为空串
    pub current_kind: String,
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
    /// 当前 kind 的任务是否由队列自己持有（等待手动任务时为 false，
    /// 取消队列不得误取消手动任务）
    owns_current: bool,
    current: String,
    current_kind: String,
    done: u64,
    total: u64,
    last_message: String,
}

static INNER: Mutex<QueueInner> = Mutex::new(QueueInner {
    running: false,
    rerun_requested: false,
    owns_current: false,
    current: String::new(),
    current_kind: String::new(),
    done: 0,
    total: 0,
    last_message: String::new(),
});
static PAUSED: AtomicBool = AtomicBool::new(false);
/// 本轮取消标记：cancel_queue 置位，worker 在块/类边界停下并清除。
/// 只在 running 时置位，空闲时取消不会误杀下一轮入队。
static CANCELLED: AtomicBool = AtomicBool::new(false);

pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::SeqCst);
}
pub fn is_paused() -> bool {
    PAUSED.load(Ordering::SeqCst)
}

/// 取消当前自动索引轮次：置队列取消标记 + 取消正在跑的那类任务，
/// 使其在下一张图前停下。无轮次在跑时返回 false。
pub fn cancel_queue(state: &AppState) -> bool {
    let current_kind = {
        let mut inner = INNER.lock().unwrap();
        if !inner.running {
            return false;
        }
        // 用户取消优先于此前排队的 rerun，不立即自动重启
        inner.rerun_requested = false;
        if inner.owns_current {
            inner.current_kind.clone()
        } else {
            String::new()
        }
    };
    CANCELLED.store(true, Ordering::SeqCst);
    PAUSED.store(false, Ordering::SeqCst);
    if !current_kind.is_empty() {
        state.tasks.cancel(&current_kind);
    }
    true
}

fn pending_sql(kind_name: &str) -> Option<&'static str> {
    match kind_name {
        "ocr" => Some("SELECT id FROM assets WHERE kind='image' AND deleted_at IS NULL AND hidden=0 AND ocr_text IS NULL ORDER BY id"),
        "semantic" => Some("SELECT a.id FROM assets a LEFT JOIN embeddings e ON e.asset_id = a.id WHERE a.kind='image' AND a.deleted_at IS NULL AND a.hidden=0 AND e.asset_id IS NULL ORDER BY a.id"),
        "faces" => Some("SELECT id FROM assets WHERE kind='image' AND deleted_at IS NULL AND hidden=0 AND faces_checked=0 ORDER BY id"),
        // 已处理但未分类（zero_shot 空标签）/人工纠正/启发式定稿
        // 不再入队；只有从未分类或模型下载后待重跑的启发式入队
        "classify" => Some("SELECT id FROM assets WHERE deleted_at IS NULL AND hidden=0 AND ((kind='image' AND ai_tag_source='heuristic') OR ((ai_tags='[]' OR ai_tags='' OR ai_tags IS NULL) AND ai_tag_source NOT IN ('zero_shot','manual','heuristic_final'))) ORDER BY id"),
        _ => None,
    }
}

fn pending_ids(state: &AppState, kind_name: &str) -> Vec<i64> {
    let conn = match db::connect(state) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let Some(sql) = pending_sql(kind_name) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(sql) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
            out = rows.flatten().collect();
        }
    }
    out
}

/// 待处理计数（COUNT 查询）：状态轮询每秒调用，
/// 不再把全部待处理 id 拉回内存只为数长度。
fn pending_count(state: &AppState, kind_name: &str) -> i64 {
    let conn = match db::connect(state) {
        Ok(c) => c,
        Err(_) => return 0,
    };
    let Some(sql) = pending_sql(kind_name) else {
        return 0;
    };
    let count_sql = format!("SELECT COUNT(*) FROM ({})", sql);
    conn.query_row(&count_sql, [], |r| r.get(0)).unwrap_or(0)
}

fn model_available(state: &AppState, kind_name: &str) -> bool {
    match kind_name {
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

fn kind_label(kind_name: &str) -> &'static str {
    match kind_name {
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
        current_kind: inner.current_kind.clone(),
        done: inner.done,
        total: inner.total,
        pending_ocr: pending_count(state, "ocr"),
        pending_semantic: pending_count(state, "semantic"),
        pending_faces: pending_count(state, "faces"),
        pending_classify: pending_count(state, "classify"),
        last_message: inner.last_message.clone(),
    }
}

/// 同步跑完一轮队列（worker 线程与测试共用）。
pub fn run_queue_once(state: &AppState) -> String {
    let mut notes: Vec<String> = Vec::new();
    for kind_name in [kind::OCR, kind::SEMANTIC, kind::FACES, kind::CLASSIFY] {
        if CANCELLED.load(Ordering::SeqCst) {
            notes.push("自动索引已取消：已处理项保留，未处理项未标记".to_string());
            break;
        }
        let ids = pending_ids(state, kind_name);
        if ids.is_empty() {
            continue;
        }
        if !model_available(state, kind_name) {
            notes.push(format!(
                "{}：模型未下载，跳过 {} 项（去设置下载后会自动补跑）",
                kind_label(kind_name),
                ids.len()
            ));
            continue;
        }
        // 同类互斥：手动任务在跑时等待其结束，不双跑。
        // 等待期间暂停/取消照常生效（取消直接结束本轮）。
        let handle = loop {
            if CANCELLED.load(Ordering::SeqCst) {
                break None;
            }
            // 模型下载中不启动索引：避免读到替换一半的模型文件
            if !state.tasks.is_running(kind::DOWNLOAD) {
                if let Some(h) = state.tasks.begin(kind_name, kind_label(kind_name)) {
                    break Some(h);
                }
            }
            {
                let mut inner = INNER.lock().unwrap();
                inner.current = format!("{}（等待手动任务完成）", kind_label(kind_name));
                inner.current_kind = kind_name.to_string();
                inner.owns_current = false;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        };
        let Some(handle) = handle else {
            notes.push("自动索引已取消：已处理项保留，未处理项未标记".to_string());
            break;
        };
        {
            let mut inner = INNER.lock().unwrap();
            inner.current = kind_label(kind_name).to_string();
            inner.current_kind = kind_name.to_string();
            inner.owns_current = true;
            inner.done = 0;
            inner.total = ids.len() as u64;
        }
        handle.report(0, ids.len() as u64, kind_label(kind_name));
        // 上下文带队列暂停标记：暂停/取消在单张粒度生效
        let base_ctx = handle.context().with_pause(&PAUSED);
        let mut done = 0u64;
        let mut cancelled = false;
        for chunk in ids.chunks(CHUNK) {
            if CANCELLED.load(Ordering::SeqCst) || handle.is_cancelled() {
                cancelled = true;
                break;
            }
            let ctx: TaskContext = base_ctx.chunk(done, ids.len() as u64);
            match kind_name {
                kind::OCR => {
                    crate::ocr::run_ocr_index_ctx(state, Some(chunk.to_vec()), &ctx);
                }
                kind::SEMANTIC => {
                    crate::semantic::run_semantic_index_ctx(state, Some(chunk.to_vec()), &ctx);
                }
                kind::FACES => {
                    crate::ai::detect_faces_ctx(state, Some(chunk.to_vec()), &ctx);
                }
                kind::CLASSIFY => {
                    crate::ai::classify_assets_ctx(state, Some(chunk.to_vec()), &ctx);
                }
                _ => {}
            }
            if handle.is_cancelled() {
                cancelled = true;
                break;
            }
            done += chunk.len() as u64;
            {
                let mut inner = INNER.lock().unwrap();
                inner.done = done;
            }
            // 分块让出：给 UI 查询/手动任务留出 DB 与 CPU 间隙
            std::thread::yield_now();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        handle.finish(if cancelled {
            "自动索引已取消"
        } else {
            "自动索引完成"
        });
        if cancelled {
            // 直接 cancel_task(某类) 也停整轮，而不是跳到下一类继续跑
            CANCELLED.store(true, Ordering::SeqCst);
            notes.push(format!(
                "{}：已取消（已处理项保留，未处理项未标记，可再次运行续跑）",
                kind_label(kind_name)
            ));
            break;
        }
        notes.push(format!("{}：处理 {} 项", kind_label(kind_name), ids.len()));
    }
    if notes.is_empty() {
        "自动索引：没有待处理项".to_string()
    } else {
        notes.join("；")
    }
}

/// 延迟入队（启动用）：首屏渲染/首屏查询先行，后台索引晚几秒
/// 再抢 CPU；期间手动入队/导入完成入队照常立即跑（合并为一轮）。
pub fn enqueue_delayed(state: AppState, delay: std::time::Duration) {
    std::thread::Builder::new()
        .name("picnest-index-queue-delay".into())
        .spawn(move || {
            std::thread::sleep(delay);
            enqueue(state);
        })
        .ok();
}

/// 入队：已有 worker 在跑时只标记再跑一轮，不重复开线程。
/// 传 AppState 克隆（共享进度/任务注册表），不再按 library_dir 新建。
pub fn enqueue(state: AppState) {
    {
        let mut inner = INNER.lock().unwrap();
        if inner.running {
            inner.rerun_requested = true;
            return;
        }
        inner.running = true;
    }
    let spawned = std::thread::Builder::new()
        .name("picnest-index-queue".into())
        .spawn(move || loop {
            let message = run_queue_once(&state);
            let mut inner = INNER.lock().unwrap();
            inner.last_message = message;
            inner.current = String::new();
            inner.current_kind = String::new();
            inner.owns_current = false;
            inner.done = 0;
            inner.total = 0;
            if inner.rerun_requested {
                // 取消期间又有新文件入队：新一轮照常跑，清除旧取消标记
                inner.rerun_requested = false;
                CANCELLED.store(false, Ordering::SeqCst);
                drop(inner);
                continue;
            }
            CANCELLED.store(false, Ordering::SeqCst);
            inner.running = false;
            break;
        });
    if spawned.is_err() {
        // 线程启动失败：回滚 running，否则队列永久卡死
        let mut inner = INNER.lock().unwrap();
        inner.running = false;
        inner.last_message = "自动索引启动失败（系统线程不足），可稍后重试".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewAsset;

    /// 队列全局状态（PAUSED/CANCELLED/INNER）跨测试共享，串行化本模块测试。
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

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
                exif_json: "{}".into(), lat: None, lon: None,
            })
            .collect();
        let ids = db::insert_assets_batch(&mut conn, &assets).unwrap();
        (AppState::new(lib), ids)
    }

    #[test]
    fn pending_selection_is_incremental_and_models_missing_skip() {
        let _guard = test_guard();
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

    #[test]
    fn cancel_queue_when_idle_does_not_poison_next_round() {
        let _guard = test_guard();
        let (state, _ids) = setup("cancel-idle");
        // 空闲时取消返回 false，且不置取消标记误杀下一轮
        assert!(!cancel_queue(&state));
        let msg = run_queue_once(&state);
        assert!(msg.contains("模型未下载"), "msg={}", msg);
        assert!(!CANCELLED.load(Ordering::SeqCst));
    }

    #[test]
    fn queue_waits_for_manual_task_of_same_kind() {
        let _guard = test_guard();
        let (state, _ids) = setup("mutex");
        // 只放分类模型文件（无词表）：语义跳过，分类走启发式 fallback 真跑
        std::fs::create_dir_all(state.models_dir()).unwrap();
        std::fs::write(state.models_dir().join(crate::ai::CLIP_MODEL_FILE), b"fake").unwrap();
        // 手动分类占住 classify：队列应等待而不是双跑
        let manual = state.tasks.begin(kind::CLASSIFY, "AI 分类").unwrap();
        let queue_state = state.clone();
        let worker = std::thread::spawn(move || run_queue_once(&queue_state));
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert!(!worker.is_finished(), "手动同类任务在跑时队列应等待");
        assert_eq!(status(&state).pending_classify, 3, "等待期间不应偷跑分类");
        manual.finish("done");
        let msg = worker.join().unwrap();
        assert!(msg.contains("AI 分类：处理 3 项"), "msg={}", msg);
        assert_eq!(status(&state).pending_classify, 0, "队列跑完后分类待处理应清零");
    }

    #[test]
    fn cancelled_round_stops_and_unprocessed_stay_pending() {
        let _guard = test_guard();
        let (state, _ids) = setup("cancel-round");
        std::fs::create_dir_all(state.models_dir()).unwrap();
        std::fs::write(state.models_dir().join(crate::ai::CLIP_MODEL_FILE), b"fake").unwrap();
        // 预置取消标记模拟 cancel_queue 已触发：本轮立即停、不处理任何项
        CANCELLED.store(true, Ordering::SeqCst);
        let msg = run_queue_once(&state);
        CANCELLED.store(false, Ordering::SeqCst);
        assert!(msg.contains("已取消"), "msg={}", msg);
        assert_eq!(status(&state).pending_classify, 3, "取消后未处理项保持待处理");
    }
}
