//! 文件监听：notify 监听已导入文件夹，新增/删除/改名更新 missing 标志与索引。
//!
//! 关机期间变化与监听间隙的收敛策略：
//! - 启动顺序：先建监听并 watch 全部文件夹，再做增量对账
//!   （scanner::reconcile_library）——对账期间发生的事件进 channel 排队，
//!   对账后逐个处理，不丢事件；关机期间的新增/修改/删除由对账收敛。
//! - 监听器常驻不重建：每 60 秒只 diff 文件夹列表，新增的 watch 并补
//!   对账该文件夹（拾取 watch 建立前刚放入的文件），移除的 unwatch。
//!   旧实现每 60 秒整体重建监听器，重建间隙的事件直接丢失。
//! - 监听失败不崩溃：watch 失败记日志并继续；创建失败 30 秒后重试，
//!   重试成功后先对账再处理事件，间隙变化同样被对账收敛。

use crate::db;
use crate::scanner;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

/// 文件夹列表刷新间隔（拾取新导入/已移除的文件夹）。
const FOLDER_REFRESH_SECS: u64 = 60;

/// 启动后台监听线程（fire-and-forget）。内部吞掉全部错误，绝不 panic。
/// 传 AppState 克隆：与 UI/队列共享进度与任务注册表。
pub fn start_watcher(state: crate::AppState) {
    std::thread::Builder::new()
        .name("picnest-watcher".into())
        .spawn(move || watcher_loop(state))
        .ok();
}

/// 对账扫描与手动导入互斥（同为 scan 任务）：导入在跑时等待其结束
/// 再对账（事件在 channel 里排队不丢失），避免两路扫描并发入库/
/// 生成同一缩略图。等待期间用户取消导入后对账照常进行；
/// 对账本身也可被取消按钮取消（scan kind），取消后不标 missing。
fn reconcile_with_task(
    state: &crate::AppState,
    folders: Option<&[String]>,
) -> scanner::ReconcileOutcome {
    let handle = loop {
        if let Some(h) = state.tasks.begin(crate::tasks::kind::SCAN, "扫描") {
            break h;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    let ctx = handle.context();
    let outcome = match folders {
        Some(f) => scanner::reconcile_folders_ctx(state, f, &ctx),
        None => scanner::reconcile_library_ctx(state, &ctx),
    };
    handle.finish(if outcome.cancelled {
        "对账扫描已取消"
    } else {
        "对账扫描完成"
    });
    outcome
}

fn load_folders(db_path: &Path) -> Vec<String> {
    let conn = match db::connect_path(db_path) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let mut stmt = match conn.prepare("SELECT path FROM folders") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = stmt.query_map([], |r| r.get::<_, String>(0));
    match rows {
        Ok(mapped) => mapped.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    }
}

/// 已监听集合 vs 最新文件夹列表的差集：(需新增 watch, 需 unwatch)。
pub fn folder_diff(
    watched: &HashSet<String>,
    current: &[String],
) -> (Vec<String>, Vec<String>) {
    let current_set: HashSet<&String> = current.iter().collect();
    let to_watch: Vec<String> = current
        .iter()
        .filter(|f| !watched.contains(*f))
        .cloned()
        .collect();
    let to_unwatch: Vec<String> = watched
        .iter()
        .filter(|f| !current_set.contains(f))
        .cloned()
        .collect();
    (to_watch, to_unwatch)
}

fn watcher_loop(state: crate::AppState) {
    let db_path = state.db_path.clone();
    loop {
        let (tx, rx) = channel();
        let mut watcher = match RecommendedWatcher::new(
            move |res| {
                let _ = tx.send(res);
            },
            Config::default(),
        ) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("[picnest watcher] 创建监听器失败: {}，30 秒后重试", e);
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
        };
        // 先 watch 全部文件夹（事件开始排队），再对账收敛关机/间隙期间
        // 的变化；对账在监听线程内同步跑，事件不会丢、只是延后处理。
        let mut watched: HashSet<String> = HashSet::new();
        for f in load_folders(&db_path) {
            match watcher.watch(Path::new(&f), RecursiveMode::Recursive) {
                Ok(()) => {
                    watched.insert(f);
                }
                Err(e) => {
                    eprintln!("[picnest watcher] 监听 {} 失败: {}（可能已拔盘/不存在）", f, e);
                    // 仍记入 watched：文件夹恢复后靠下轮对账/导入收敛，
                    // 避免每 60 秒重复报错；对账会跳过不可达文件夹。
                    watched.insert(f);
                }
            }
        }
        // 监听已建立、事件在 channel 排队不丢失；对账（30000 条增量
        // 约 0.5-0.9s CPU）延迟 3 秒，不与首屏查询抢 CPU。
        std::thread::sleep(Duration::from_secs(3));
        reconcile_and_log(&state);
        let mut next_refresh = Instant::now() + Duration::from_secs(FOLDER_REFRESH_SECS);
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(event)) => handle_event(&state, &db_path, &event),
                Ok(Err(e)) => eprintln!("[picnest watcher] 事件错误: {}", e),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if Instant::now() >= next_refresh {
                next_refresh = Instant::now() + Duration::from_secs(FOLDER_REFRESH_SECS);
                refresh_folders(&mut watcher, &mut watched, &state, &db_path);
            }
        }
        // channel 断开（监听器内部故障）：外层重建，重建后先对账补间隙
        eprintln!("[picnest watcher] 事件通道断开，重建监听器并对账");
    }
}

/// 周期刷新：新增文件夹 watch 后立即对该文件夹对账（补 watch 建立前
/// 的变化），移除的文件夹 unwatch。不重建监听器，无事件间隙。
fn refresh_folders(
    watcher: &mut RecommendedWatcher,
    watched: &mut HashSet<String>,
    state: &crate::AppState,
    db_path: &Path,
) {
    let current = load_folders(db_path);
    let (to_watch, to_unwatch) = folder_diff(watched, &current);
    for f in to_unwatch {
        let _ = watcher.unwatch(Path::new(&f));
        watched.remove(&f);
    }
    let mut added: Vec<String> = Vec::new();
    for f in to_watch {
        match watcher.watch(Path::new(&f), RecursiveMode::Recursive) {
            Ok(()) => added.push(f.clone()),
            Err(e) => eprintln!("[picnest watcher] 监听 {} 失败: {}", f, e),
        }
        watched.insert(f);
    }
    if !added.is_empty() {
        let outcome = reconcile_with_task(state, Some(&added));
        if outcome.added > 0 || outcome.updated > 0 || outcome.marked_missing > 0 {
            eprintln!(
                "[picnest watcher] 新文件夹补扫: 新增 {} 修改 {} 标记缺失 {}",
                outcome.added, outcome.updated, outcome.marked_missing
            );
            crate::index_queue::enqueue(state.clone());
        }
    }
}

fn reconcile_and_log(state: &crate::AppState) {
    let outcome = reconcile_with_task(state, None);
    if outcome.added > 0 || outcome.updated > 0 || outcome.marked_missing > 0 {
        eprintln!(
            "[picnest watcher] 启动对账: 新增 {} 修改 {} 标记缺失 {} 错误 {}",
            outcome.added,
            outcome.updated,
            outcome.marked_missing,
            outcome.errors.len()
        );
        crate::index_queue::enqueue(state.clone());
    }
    for e in &outcome.errors {
        eprintln!("[picnest watcher] 对账: {}", e);
    }
}

fn handle_event(state: &crate::AppState, db_path: &Path, event: &Event) {
    for path in &event.paths {
        if !scanner::is_supported(path) {
            continue;
        }
        match event.kind {
            EventKind::Create(_) | EventKind::Modify(_) => {
                if path.exists() {
                    match scanner::scan_single_file(state, path) {
                        // watcher 新文件触发自动索引（队列内部合并重复入队）
                        Ok(_) => crate::index_queue::enqueue(state.clone()),
                        Err(e) => eprintln!("[picnest watcher] 重扫 {} 失败: {}", path.display(), e),
                    }
                }
            }
            EventKind::Remove(_) => {
                mark_missing(db_path, path);
            }
            EventKind::Any => {}
            _ => {
                // Rename 在 notify 里表现为 Remove(From)+Create(To) 两条事件，
                // 分别走上面的分支：旧路径标 missing，新路径重扫。
                if !path.exists() {
                    mark_missing(db_path, path);
                }
            }
        }
    }
}

fn mark_missing(db_path: &Path, path: &Path) {
    if let Ok(conn) = db::connect_path(db_path) {
        let _ = conn.execute(
            "UPDATE assets SET missing = 1 WHERE path = ?1 AND deleted_at IS NULL",
            rusqlite::params![path.to_string_lossy().to_string()],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_diff_watch_and_unwatch() {
        let watched: HashSet<String> = ["a".to_string(), "b".to_string()].into_iter().collect();
        let (to_watch, to_unwatch) =
            folder_diff(&watched, &["b".to_string(), "c".to_string()]);
        assert_eq!(to_watch, vec!["c".to_string()]);
        assert_eq!(to_unwatch, vec!["a".to_string()]);
        // 无变化时不重建、不重复 watch
        let (to_watch, to_unwatch) =
            folder_diff(&watched, &["a".to_string(), "b".to_string()]);
        assert!(to_watch.is_empty() && to_unwatch.is_empty());
    }
}
