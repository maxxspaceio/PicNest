//! 长任务注册表：进度上报 + 协作式取消 + 同类任务互斥。
//!
//! 背景：长任务 command 改为 async + spawn_blocking 后不再天然串行，
//! 同类任务并发会互相踩（同文件下载、人脸聚类状态、扫描入库），
//! 故每类任务（kind）同一时刻只允许一个运行：`begin` 拿不到句柄
//! 说明已有同类任务在跑，调用方应直接返回「已在运行」而不是排队硬跑。
//! 不同 kind 之间可并发（OCR 与语义、分类与人脸互不踩数据，
//! 模型会话由各引擎缓存的 Mutex 串行化推理）。
//!
//! 取消是协作式的：循环每处理一项前调 `TaskContext::checkpoint()`，
//! 已处理项保留落库，未处理项不标记已索引，之后可断点续跑。
//! 自动索引队列的上下文还带暂停标记，暂停同样在项粒度生效
//! （不再等一整块 20 张跑完），且暂停期间取消能立即打断等待。

use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// 任务种类（前端 cancel_task / get_task_progress 的 kind 取值）。
pub mod kind {
    pub const SCAN: &str = "scan";
    pub const DOWNLOAD: &str = "download";
    pub const CLASSIFY: &str = "classify";
    pub const FACES: &str = "faces";
    pub const OCR: &str = "ocr";
    pub const SEMANTIC: &str = "semantic";
    pub const DUPLICATES: &str = "duplicates";
    pub const BATCH: &str = "batch";
    pub const XMP: &str = "xmp";
    pub const EXPORT: &str = "export";
    /// 伪 kind：取消整个自动索引轮次（由 index_queue 处理，不进注册表）。
    pub const INDEX_QUEUE: &str = "index_queue";
}

/// 毒锁容忍：某任务 panic 不应让进度/取消功能永久砖化。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 可克隆的取消令牌。
#[derive(Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// 前端可见的任务进度快照。
#[derive(Clone, Debug, Serialize)]
pub struct TaskProgress {
    pub kind: String,
    pub label: String,
    pub phase: String,
    pub done: u64,
    /// 0 = 总量未知（如下载未拿到 Content-Length）。
    pub total: u64,
    pub running: bool,
    pub cancelled: bool,
    pub message: String,
}

struct TaskEntry {
    token: CancelToken,
    progress: Arc<Mutex<TaskProgress>>,
}

/// 运行中任务的句柄：上报进度、结束时标记完成。
/// 克隆共享同一进度；`finish` 应只由任务本体调用一次。
#[derive(Clone)]
pub struct TaskHandle {
    kind: String,
    token: CancelToken,
    progress: Arc<Mutex<TaskProgress>>,
}

impl TaskHandle {
    pub fn kind(&self) -> &str {
        &self.kind
    }
    pub fn token(&self) -> CancelToken {
        self.token.clone()
    }
    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
    pub fn report(&self, done: u64, total: u64, phase: &str) {
        let mut p = lock(&self.progress);
        p.done = done;
        p.total = total;
        if !phase.is_empty() {
            p.phase = phase.to_string();
        }
    }
    pub fn set_phase(&self, phase: &str) {
        lock(&self.progress).phase = phase.to_string();
    }
    /// 标记结束（running=false，保留快照供前端读最终状态；
    /// 下次同类 begin 会替换）。cancelled 以令牌实际状态为准。
    pub fn finish(&self, message: &str) {
        let mut p = lock(&self.progress);
        p.running = false;
        p.cancelled = self.token.is_cancelled();
        if p.cancelled && p.phase != "已取消" {
            p.phase = "已取消".to_string();
        }
        p.message = message.to_string();
    }
    /// 生成传给实现函数的上下文（base/overall 供队列分块时
    /// 把块内进度映射为整类进度）。
    pub fn context(&self) -> TaskContext {
        TaskContext {
            token: self.token.clone(),
            handle: Some(self.clone()),
            base_done: 0,
            overall_total: None,
            pause: None,
        }
    }
}

/// 传给长任务实现函数的执行上下文：取消检查 + 进度上报。
/// `none()` 为无任务上下文（旧调用路径/测试）：永不取消、不上报。
#[derive(Clone)]
pub struct TaskContext {
    token: CancelToken,
    handle: Option<TaskHandle>,
    base_done: u64,
    overall_total: Option<u64>,
    pause: Option<&'static AtomicBool>,
}

impl TaskContext {
    pub fn none() -> Self {
        Self {
            token: CancelToken::new(),
            handle: None,
            base_done: 0,
            overall_total: None,
            pause: None,
        }
    }

    /// 队列分块上下文：块内 done 加 base，total 用整类总数。
    pub fn chunk(&self, base_done: u64, overall_total: u64) -> Self {
        Self {
            base_done,
            overall_total: Some(overall_total),
            ..self.clone()
        }
    }

    /// 挂上队列暂停标记（手动任务不挂，暂停队列不影响手动任务）。
    pub fn with_pause(mut self, pause: &'static AtomicBool) -> Self {
        self.pause = Some(pause);
        self
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// 是否为队列分块上下文（旧版 state.progress 只由手动任务维护，
    /// 队列分块写它会让横幅进度每块归零闪烁）。
    pub fn is_chunk(&self) -> bool {
        self.overall_total.is_some()
    }

    pub fn token(&self) -> CancelToken {
        self.token.clone()
    }

    /// 项粒度检查点：暂停时阻塞等待（取消可打断），
    /// 返回 true 表示已取消、应停止处理剩余项。
    pub fn checkpoint(&self) -> bool {
        if let Some(pause) = self.pause {
            while pause.load(Ordering::SeqCst) && !self.token.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        self.token.is_cancelled()
    }

    /// 上报本段进度（done/total 为本段口径，队列分块时自动映射）。
    pub fn report(&self, done: u64, total: u64, phase: &str) {
        if let Some(h) = &self.handle {
            h.report(
                self.base_done + done,
                self.overall_total.unwrap_or(total),
                phase,
            );
        }
    }

    pub fn set_phase(&self, phase: &str) {
        if let Some(h) = &self.handle {
            h.set_phase(phase);
        }
    }
}

/// 全局（每 AppState 一份，克隆共享）任务注册表。
#[derive(Default)]
pub struct TaskRegistry {
    inner: Mutex<HashMap<String, TaskEntry>>,
}

impl TaskRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 开始一类任务；同类已在运行时返回 None（互斥）。
    /// 已结束的旧快照会被替换。
    pub fn begin(&self, kind: &str, label: &str) -> Option<TaskHandle> {
        let mut map = lock(&self.inner);
        if let Some(entry) = map.get(kind) {
            if lock(&entry.progress).running {
                return None;
            }
        }
        let token = CancelToken::new();
        let progress = Arc::new(Mutex::new(TaskProgress {
            kind: kind.to_string(),
            label: label.to_string(),
            phase: label.to_string(),
            done: 0,
            total: 0,
            running: true,
            cancelled: false,
            message: String::new(),
        }));
        map.insert(
            kind.to_string(),
            TaskEntry {
                token: token.clone(),
                progress: progress.clone(),
            },
        );
        Some(TaskHandle {
            kind: kind.to_string(),
            token,
            progress,
        })
    }

    /// 取消指定 kind 的运行中任务；无此任务/已结束返回 false。
    pub fn cancel(&self, kind: &str) -> bool {
        let map = lock(&self.inner);
        match map.get(kind) {
            Some(entry) if lock(&entry.progress).running => {
                entry.token.cancel();
                true
            }
            _ => false,
        }
    }

    pub fn is_running(&self, kind: &str) -> bool {
        let map = lock(&self.inner);
        map.get(kind)
            .map(|e| lock(&e.progress).running)
            .unwrap_or(false)
    }

    /// 全部任务快照（运行中在前，其余按 kind 排序，保证前端顺序稳定）。
    pub fn snapshot(&self) -> Vec<TaskProgress> {
        let map = lock(&self.inner);
        let mut out: Vec<TaskProgress> = map
            .values()
            .map(|e| lock(&e.progress).clone())
            .collect();
        out.sort_by(|a, b| {
            b.running
                .cmp(&a.running)
                .then_with(|| a.kind.cmp(&b.kind))
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_kind_is_exclusive_until_finished() {
        let reg = TaskRegistry::new();
        let h = reg.begin(kind::OCR, "OCR 索引").expect("first begin");
        // 同类并发被拒，不同类可并发
        assert!(reg.begin(kind::OCR, "OCR 索引").is_none());
        assert!(reg.begin(kind::SEMANTIC, "语义索引").is_some());
        assert!(reg.is_running(kind::OCR));
        h.finish("done");
        assert!(!reg.is_running(kind::OCR));
        // 结束后可再次开始（替换旧快照）
        assert!(reg.begin(kind::OCR, "OCR 索引").is_some());
    }

    #[test]
    fn cancel_only_affects_running_task_and_is_visible_in_snapshot() {
        let reg = TaskRegistry::new();
        assert!(!reg.cancel(kind::FACES), "无任务时取消返回 false");
        let h = reg.begin(kind::FACES, "人脸检测").unwrap();
        let ctx = h.context();
        assert!(!ctx.checkpoint());
        assert!(reg.cancel(kind::FACES));
        assert!(ctx.checkpoint(), "取消后检查点应报告已取消");
        ctx.report(3, 10, "人脸检测");
        h.finish("已取消");
        let snap = reg.snapshot();
        let faces = snap.iter().find(|t| t.kind == kind::FACES).unwrap();
        assert!(!faces.running && faces.cancelled);
        assert_eq!((faces.done, faces.total), (3, 10));
        assert_eq!(faces.phase, "已取消");
        // 已结束的任务再取消返回 false，不误伤下一轮
        assert!(!reg.cancel(kind::FACES));
        let h2 = reg.begin(kind::FACES, "人脸检测").unwrap();
        assert!(!h2.is_cancelled(), "新一轮令牌不应继承旧取消");
    }

    #[test]
    fn chunk_context_maps_progress_to_overall() {
        let reg = TaskRegistry::new();
        let h = reg.begin(kind::OCR, "OCR 索引").unwrap();
        // 队列第 2 块：已完成 20、整类共 55，块内完成 5 -> 25/55
        let ctx = h.context().chunk(20, 55);
        ctx.report(5, 20, "OCR 索引");
        let snap = reg.snapshot();
        assert_eq!((snap[0].done, snap[0].total), (25, 55));
    }

    #[test]
    fn paused_checkpoint_waits_and_cancel_breaks_wait() {
        static PAUSE: AtomicBool = AtomicBool::new(true);
        let reg = TaskRegistry::new();
        let h = reg.begin(kind::CLASSIFY, "AI 分类").unwrap();
        let ctx = h.context().with_pause(&PAUSE);
        let waiter = std::thread::spawn(move || ctx.checkpoint());
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!waiter.is_finished(), "暂停期间检查点应阻塞");
        // 暂停中取消：等待被打断并报告已取消（不死等恢复）
        assert!(reg.cancel(kind::CLASSIFY));
        assert!(waiter.join().unwrap());
        PAUSE.store(false, Ordering::SeqCst);
    }

    #[test]
    fn none_context_never_cancels() {
        let ctx = TaskContext::none();
        assert!(!ctx.checkpoint());
        ctx.report(1, 2, "x"); // 无句柄上报是 no-op，不 panic
    }
}
