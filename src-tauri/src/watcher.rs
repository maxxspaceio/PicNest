//! 文件监听：notify 监听已导入文件夹，新增/删除/改名更新 missing 标志与索引。
//!
//! 监听失败不崩溃：watch 失败记日志并继续；线程每 60 秒重建一次监听器，
//! 以便拾取新加入的导入文件夹。

use crate::db;
use crate::scanner;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

/// 启动后台监听线程（fire-and-forget）。内部吞掉全部错误，绝不 panic。
pub fn start_watcher(library_dir: PathBuf, db_path: PathBuf) {
    std::thread::Builder::new()
        .name("picnest-watcher".into())
        .spawn(move || watcher_loop(library_dir, db_path))
        .ok();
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

fn watcher_loop(library_dir: PathBuf, db_path: PathBuf) {
    loop {
        let folders = load_folders(&db_path);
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
        for f in &folders {
            if let Err(e) = watcher.watch(Path::new(f), RecursiveMode::Recursive) {
                eprintln!("[picnest watcher] 监听 {} 失败: {}（可能已拔盘/不存在）", f, e);
            }
        }
        // 本轮监听最多 60 秒，之后重建以拾取新增文件夹
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(event)) => handle_event(&library_dir, &db_path, &event),
                Ok(Err(e)) => eprintln!("[picnest watcher] 事件错误: {}", e),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        // watcher 在此作用域结束时释放，下一轮重建
    }
}

fn handle_event(library_dir: &Path, db_path: &Path, event: &Event) {
    for path in &event.paths {
        if !scanner::is_supported(path) {
            continue;
        }
        match event.kind {
            EventKind::Create(_) | EventKind::Modify(_) => {
                if path.exists() {
                    // AppState::new 由 library_dir 推出 db_path（= library_dir/library.db），
                    // 与 watcher 传入的 db_path 一致。
                    let state = crate::AppState::new(library_dir.to_path_buf());
                    match scanner::scan_single_file(&state, path) {
                        Ok(_) => crate::index_queue::enqueue(library_dir.to_path_buf()),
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
