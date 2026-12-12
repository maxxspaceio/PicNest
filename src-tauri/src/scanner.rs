//! 扫描器：遍历文件夹，增量 + 断点续扫，批量事务写库。
//!
//! 增量规则：已入库且 mtime/size 未变的文件跳过哈希与重算（只补缩略图）；
//! 改动过的文件重新算 SHA256/pHash/EXIF。批量事务每 500 条提交。

use crate::db::{self, NewAsset};
use crate::{AppState, ScanProgress};
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "tiff", "tif", "heic", "heif",
];
pub const VIDEO_EXTS: &[&str] = &["mp4", "mov", "mkv", "webm", "avi", "m4v"];

#[derive(Clone, Debug, Default, Serialize)]
pub struct ScanOutcome {
    pub scanned: u64,
    pub added: u64,
    pub updated: u64,
    pub skipped: u64,
    pub errors: Vec<String>,
}

pub fn ext_of(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

pub fn kind_of(ext: &str) -> Option<&'static str> {
    if IMAGE_EXTS.contains(&ext) {
        Some("image")
    } else if VIDEO_EXTS.contains(&ext) {
        Some("video")
    } else {
        None
    }
}

pub fn is_supported(path: &Path) -> bool {
    kind_of(&ext_of(path)).is_some()
}

/// 读取 EXIF：返回 (taken_at, 其它字段 map)。
/// taken_at 归一化为 "YYYY-MM-DDTHH:MM:SS"；无 EXIF 时返回 (None, 空 map)。
pub fn read_exif(path: &Path) -> (Option<String>, HashMap<String, String>) {
    let mut out: HashMap<String, String> = HashMap::new();
    let file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return (None, out),
    };
    let mut reader = BufReader::new(file);
    let exif = match exif::Reader::new().read_from_container(&mut reader) {
        Ok(e) => e,
        Err(_) => return (None, out),
    };
    let mut taken_at: Option<String> = None;
    for field in exif.fields() {
        let name = format!("{}", field.tag);
        let value = field.display_value().to_string();
        if name == "DateTimeOriginal" || name == "DateTime" {
            if taken_at.is_none() {
                if let Some(t) = normalize_exif_datetime(&value) {
                    taken_at = Some(t);
                }
            }
        }
        // 只保留有用的键，避免 exif JSON 过大
        if matches!(
            name.as_str(),
            "Make" | "Model" | "FNumber" | "ExposureTime" | "ISOSpeedRatings"
                | "FocalLength" | "GPSLatitude" | "GPSLongitude" | "Software"
                | "ImageWidth" | "ImageLength" | "Orientation" | "DateTimeOriginal" | "DateTime"
                | "LensModel" | "LensMake" | "UserComment" | "ImageDescription"
        ) {
            out.insert(name, value);
        }
    }
    (taken_at, out)
}

/// "2024:01:02 03:04:05" 或 "2024-01-02 03:04:05" -> "2024-01-02T03:04:05"。
fn normalize_exif_datetime(s: &str) -> Option<String> {
    let s = s.trim();
    for fmt in ["%Y:%m:%d %H:%M:%S", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return Some(dt.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    None
}

fn file_mtime(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 处理单个文件：算 SHA256、尺寸、EXIF/pHash 或视频元数据/关键帧 pHash。
/// 返回 (NewAsset, 警告)：视频 ffprobe 失败时优雅降级（duration=0、宽高 0，
/// 仍入库），警告记入扫描 errors；其它致命失败返回 Err。
pub fn process_file(path: &Path) -> Result<(NewAsset, Option<String>), String> {
    let ext = ext_of(path);
    let kind = kind_of(&ext).ok_or_else(|| format!("不支持的格式: {}", ext))?;
    let meta = std::fs::metadata(path).map_err(|e| format!("读取元数据失败: {}", e))?;
    let size = meta.len() as i64;
    let mtime = file_mtime(path);
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let sha256 = crate::hash::sha256_file(path).map_err(|e| format!("SHA256 失败: {}", e))?;

    let (width, height, duration, taken_at, phash, exif_json, warning) = if kind == "image" {
        let (w, h) = image::image_dimensions(path).unwrap_or((0, 0));
        let (taken, exif_map) = read_exif(path);
        let exif_json =
            serde_json::to_string(&exif_map).unwrap_or_else(|_| "{}".to_string());
        let phash = crate::hash::phash_file(path);
        (w as i64, h as i64, 0.0, taken, phash, exif_json, None)
    } else {
        match crate::video::probe(path) {
            Ok(vm) => {
                let (first, _mid) = crate::video::keyframe_phashes(path, vm.duration);
                (
                    vm.width,
                    vm.height,
                    vm.duration,
                    None,
                    first,
                    "{}".to_string(),
                    None,
                )
            }
            Err(e) => {
                // ffprobe 失败优雅降级：duration=0、宽高 0，仍入库，错误记为警告
                (
                    0,
                    0,
                    0.0,
                    None,
                    None,
                    "{}".to_string(),
                    Some(format!(
                        "{}: ffprobe 失败 ({})，已按 duration=0 入库",
                        path.display(),
                        e
                    )),
                )
            }
        }
    };

    Ok((
        NewAsset {
            path: path.to_string_lossy().to_string(),
            filename,
            format: ext,
            kind: kind.to_string(),
            size,
            width,
            height,
            duration,
            taken_at,
            mtime,
            sha256: Some(sha256),
            phash,
            exif_json,
        },
        warning,
    ))
}

/// 单文件重扫（供 watcher 调用）：upsert + 补缩略图。
pub fn scan_single_file(state: &AppState, path: &Path) -> Result<i64, String> {
    if !is_supported(path) || !path.exists() {
        return Err("不支持或不存在".to_string());
    }
    // 最近删除中的文件被 watcher 触发时不复活
    {
        let conn = db::connect(state).map_err(|e| e.to_string())?;
        if let Ok(Some(existing)) = db::get_existing(&conn, &path.to_string_lossy()) {
            if existing.deleted_at.is_some() {
                return Ok(existing.id);
            }
        }
    }
    let (asset, warning) = process_file(path)?;
    if let Some(w) = warning {
        eprintln!("[picnest watcher] {}", w);
    }
    let mut conn = db::connect(state).map_err(|e| e.to_string())?;
    let ids = db::insert_assets_batch(&mut conn, std::slice::from_ref(&asset))
        .map_err(|e| e.to_string())?;
    let id = ids.into_iter().next().ok_or("入库失败")?;
    if !crate::thumbs::thumb_exists(&state.library_dir, id) {
        let _ = crate::thumbs::generate_thumb(&state.library_dir, id, path, &asset.kind);
    }
    Ok(id)
}

/// 全量/增量扫描一组文件夹。同步执行；进度写进 state.progress。
pub fn scan_folders(state: &AppState, paths: &[String]) -> ScanOutcome {
    let mut outcome = ScanOutcome::default();
    {
        let mut p = state.progress.lock().unwrap();
        *p = ScanProgress {
            phase: "扫描".into(),
            running: true,
            ..Default::default()
        };
    }

    let mut conn = match db::connect(state) {
        Ok(c) => c,
        Err(e) => {
            outcome.errors.push(format!("打开数据库失败: {}", e));
            let mut p = state.progress.lock().unwrap();
            p.running = false;
            p.phase = "失败".into();
            return outcome;
        }
    };

    // 注册导入文件夹
    for root in paths {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO folders (path) VALUES (?1)",
            rusqlite::params![root],
        );
    }

    // 先收集候选文件（便于报 total）
    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in paths {
        let root_path = Path::new(root);
        if !root_path.exists() {
            outcome.errors.push(format!("文件夹不存在: {}", root));
            continue;
        }
        for entry in WalkDir::new(root_path).follow_links(false) {
            let entry = match entry {
                Ok(e) => e,
                Err(err) => {
                    outcome.errors.push(format!("遍历失败: {}", err));
                    continue;
                }
            };
            if entry.file_type().is_file() && is_supported(entry.path()) {
                candidates.push(entry.path().to_path_buf());
            }
        }
    }
    {
        let mut p = state.progress.lock().unwrap();
        p.total = candidates.len() as u64;
        p.phase = "导入".into();
    }

    let mut batch: Vec<NewAsset> = Vec::new();
    let mut thumb_jobs: Vec<(i64, PathBuf, String)> = Vec::new();

    // 每 500 条提交一批：flush 时把已入库的 id 对应到 thumb 任务
    let flush = |conn: &mut rusqlite::Connection,
                     batch: &mut Vec<NewAsset>,
                     outcome: &mut ScanOutcome,
                     thumb_jobs: &mut Vec<(i64, PathBuf, String)>| {
        if batch.is_empty() {
            return;
        }
        match db::insert_assets_batch(conn, batch) {
            Ok(ids) => {
                for (asset, id) in batch.iter().zip(ids.iter()) {
                    thumb_jobs.push((
                        *id,
                        PathBuf::from(&asset.path),
                        asset.kind.clone(),
                    ));
                }
            }
            Err(e) => {
                outcome
                    .errors
                    .push(format!("批量入库失败 ({} 条): {}", batch.len(), e));
            }
        }
        batch.clear();
    };

    for path in &candidates {
        outcome.scanned += 1;
        let path_str = path.to_string_lossy().to_string();
        // 增量跳过：已存在且 mtime/size 未变 -> 跳过哈希与重算
        match db::get_existing(&conn, &path_str) {
            Ok(Some(existing)) => {
                // 最近删除中的文件：不重新导入、不复活、不补缩略图
                if existing.deleted_at.is_some() {
                    outcome.skipped += 1;
                    continue;
                }
                let mtime = file_mtime(path);
                let size = std::fs::metadata(path).map(|m| m.len() as i64).unwrap_or(-1);
                if existing.mtime == mtime
                    && existing.size == size
                    && existing.sha256.is_some()
                {
                    // 文件已恢复可达：清除 missing 标记
                    let _ = conn.execute("UPDATE assets SET missing = 0 WHERE id = ?1 AND missing = 1", rusqlite::params![existing.id]);
                    outcome.skipped += 1;
                    // 缩略图缺失则补
                    // kind 需再查一次（get_existing 未返回 kind 时用扩展名推断）
                    let kind = kind_of(&ext_of(path)).unwrap_or("image").to_string();
                    if !crate::thumbs::thumb_exists(&state.library_dir, existing.id) {
                        thumb_jobs.push((existing.id, path.clone(), kind));
                    }
                    {
                        let mut p = state.progress.lock().unwrap();
                        p.done = outcome.scanned;
                        p.skipped = outcome.skipped;
                    }
                    continue;
                }
                // 改动过：重新处理，记为 updated
                match process_file(path) {
                    Ok((asset, warning)) => {
                        if let Some(w) = warning {
                            outcome.errors.push(w);
                        }
                        outcome.updated += 1;
                        batch.push(asset);
                    }
                    Err(e) => outcome.errors.push(e),
                }
            }
            Ok(None) => match process_file(path) {
                Ok((asset, warning)) => {
                    if let Some(w) = warning {
                        outcome.errors.push(w);
                    }
                    outcome.added += 1;
                    batch.push(asset);
                }
                Err(e) => outcome.errors.push(e),
            },
            Err(e) => outcome.errors.push(format!("查询 {} 失败: {}", path_str, e)),
        }
        if batch.len() >= 500 {
            flush(&mut conn, &mut batch, &mut outcome, &mut thumb_jobs);
        }
        if outcome.scanned % 50 == 0 {
            let mut p = state.progress.lock().unwrap();
            p.done = outcome.scanned;
            p.added = outcome.added;
            p.updated = outcome.updated;
            p.skipped = outcome.skipped;
        }
    }
    flush(&mut conn, &mut batch, &mut outcome, &mut thumb_jobs);

    // 缩略图：rayon 线程池并行生成
    if !thumb_jobs.is_empty() {
        {
            let mut p = state.progress.lock().unwrap();
            p.phase = "缩略图".into();
        }
        let (_ok, errors) = crate::thumbs::generate_batch(&state.library_dir, &thumb_jobs);
        outcome.errors.extend(errors);
    }

    // missing 标志由 watcher 实时维护（文件删除/改名时更新），
    // 扫描本身不按路径前缀批量标记，避免误删离线移动盘上的记录。

    {
        let mut p = state.progress.lock().unwrap();
        *p = ScanProgress {
            phase: "完成".into(),
            done: outcome.scanned,
            total: outcome.scanned,
            added: outcome.added,
            updated: outcome.updated,
            skipped: outcome.skipped,
            running: false,
        };
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn make_png(path: &Path, r: u8, g: u8, b: u8) {
        let img = image::RgbImage::from_pixel(32, 32, image::Rgb([r, g, b]));
        img.save(path).expect("save test png");
    }

    #[test]
    fn incremental_scan_skips_unchanged_files() {
        let base = std::env::temp_dir()
            .join(format!("picnest-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        make_png(&src.join("a.png"), 200, 30, 30);
        make_png(&src.join("b.png"), 30, 200, 30);

        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib.clone());

        let first = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(first.added, 2, "first scan should add 2: {:?}", first);
        assert_eq!(first.skipped, 0);

        let second = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(second.added, 0, "second scan should add 0: {:?}", second);
        assert_eq!(second.skipped, 2, "second scan should skip 2: {:?}", second);

        // 改动一个文件：mtime/size 变化 -> 重新处理
        std::thread::sleep(std::time::Duration::from_millis(1100));
        make_png(&src.join("a.png"), 30, 30, 200);
        let third = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(third.updated, 1, "changed file should update: {:?}", third);
        assert_eq!(third.skipped, 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
