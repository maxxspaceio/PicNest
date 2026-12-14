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
    /// 用户取消：已入库的保留，未扫描的不处理；调用方不得据此标 missing。
    pub cancelled: bool,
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

/// 读取 EXIF：返回 (taken_at, 其它字段 map, GPS (lat, lon))。
/// taken_at 归一化为 "YYYY-MM-DDTHH:MM:SS"；无 EXIF 时返回 (None, 空 map, None)。
/// GPS 度分秒 Rational + N/S/E/W 参考方向换算十进制度（南/西为负），
/// 校验范围（|lat|<=90、|lon|<=180、非 0,0 空岛）后才返回。
pub fn read_exif(path: &Path) -> (Option<String>, HashMap<String, String>, Option<(f64, f64)>) {
    let mut out: HashMap<String, String> = HashMap::new();
    let file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return (None, out, None),
    };
    let mut reader = BufReader::new(file);
    let exif = match exif::Reader::new().read_from_container(&mut reader) {
        Ok(e) => e,
        Err(_) => return (None, out, None),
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
                | "FocalLength" | "GPSLatitude" | "GPSLongitude" | "GPSLatitudeRef"
                | "GPSLongitudeRef" | "Software"
                | "ImageWidth" | "ImageLength" | "Orientation" | "DateTimeOriginal" | "DateTime"
                | "LensModel" | "LensMake" | "UserComment" | "ImageDescription"
        ) {
            out.insert(name, value);
        }
    }
    (taken_at, out, gps_from_exif(&exif))
}

/// 度分秒 -> 十进制度。
fn dms_to_degrees(parts: &[exif::Rational]) -> Option<f64> {
    if parts.len() < 3 {
        return None;
    }
    let d = parts[0].to_f64();
    let m = parts[1].to_f64();
    let s = parts[2].to_f64();
    if !(d.is_finite() && m.is_finite() && s.is_finite()) || m >= 60.0 || s >= 60.0 {
        return None;
    }
    Some(d + m / 60.0 + s / 3600.0)
}

fn gps_from_exif(exif: &exif::Exif) -> Option<(f64, f64)> {
    let coord = |tag: exif::Tag, ref_tag: exif::Tag, negative: u8| -> Option<f64> {
        let field = exif.get_field(tag, exif::In::PRIMARY)?;
        let parts = match &field.value {
            exif::Value::Rational(v) => v,
            _ => return None,
        };
        let mut deg = dms_to_degrees(parts)?;
        if let Some(rf) = exif.get_field(ref_tag, exif::In::PRIMARY) {
            if let exif::Value::Ascii(v) = &rf.value {
                if v.first().and_then(|b| b.first()) == Some(&negative) {
                    deg = -deg;
                }
            }
        }
        Some(deg)
    };
    let lat = coord(exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef, b'S')?;
    let lon = coord(exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef, b'W')?;
    if lat.abs() > 90.0 || lon.abs() > 180.0 || (lat == 0.0 && lon == 0.0) {
        return None;
    }
    Some((lat, lon))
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

    let (width, height, duration, taken_at, phash, exif_json, warning, gps) = if kind == "image" {
        // 入库宽高为显示尺寸：普通格式 orientation 5..=8 时互换；
        // HEIC/HEIF 由 heifer 返回 irot/imir 后的显示尺寸，不再互换。
        // 尺寸走回退链（内容嗅探 -> 魔数手动解析），改扩展名/算术编码
        // 等合法文件不再误报损坏。
        let dims = crate::orientation::image_dimensions_detailed(path);
        let (w, h) = dims.unwrap_or((0, 0));
        let (taken, exif_map, gps) = read_exif(path);
        let exif_json =
            serde_json::to_string(&exif_map).unwrap_or_else(|_| "{}".to_string());
        let phash = crate::hash::phash_file(path);
        // 失败/超限明确标识：仍入库（查看器降级占位+系统查看器入口），
        // 警告进扫描 errors，不静默当正常图。文案区分格式不受支持与
        // 文件损坏；尺寸可读但解码失败（如算术编码 JPEG）不报损坏。
        let warning = match dims {
            Err(crate::imgprobe::ProbeError::Unsupported) => Some(format!(
                "{}: 格式不受支持（文件头不是可识别的图片格式），已入库，可用系统查看器打开",
                path.display()
            )),
            Err(crate::imgprobe::ProbeError::Corrupt) => Some(format!(
                "{}: 文件损坏或不完整，无法读取图片尺寸，已入库，可用系统查看器打开",
                path.display()
            )),
            Ok(_) if crate::orientation::exceeds_decode_limit(w, h) => Some(format!(
                "{}: 图片像素数超限 ({}x{} > {} 像素)，不生成缩略图/pHash，已降级占位，可用系统查看器打开",
                path.display(),
                w,
                h,
                crate::orientation::MAX_DECODE_PIXELS
            )),
            Ok(_) if phash.is_none() => Some(if crate::orientation::is_heif_file(path) {
                format!(
                    "{}: HEIC/HEIF 解码失败，不生成缩略图/pHash，已降级占位，可用系统查看器打开",
                    path.display()
                )
            } else {
                format!(
                    "{}: 已入库（{}x{}），但无法解码生成缩略图/预览，已降级占位，可用系统查看器打开",
                    path.display(),
                    w,
                    h
                )
            }),
            Ok(_) => None,
        };
        (w as i64, h as i64, 0.0, taken, phash, exif_json, warning, gps)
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
                    None,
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
            lat: gps.map(|g| g.0),
            lon: gps.map(|g| g.1),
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
    let mut orientation_checked_before = false;
    {
        let conn = db::connect(state).map_err(|e| e.to_string())?;
        if let Ok(Some(existing)) = db::get_existing(&conn, &path.to_string_lossy()) {
            if existing.deleted_at.is_some() {
                return Ok(existing.id);
            }
            orientation_checked_before = existing.orientation_checked;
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
    // 缩略图缺失则补；旧库未检查方向且 orientation!=1 时重生（旧缩略图
    // 可能横躺/倒置）。重生成功（或方向正常）才置 orientation_checked。
    // HEIF 解码已应用 irot/imir，EXIF Orientation 不再参与摆正判断
    let orientation = if asset.kind == "image" && !crate::orientation::is_heif_file(path) {
        crate::orientation::read_orientation(path)
    } else {
        1
    };
    let thumb_stale = orientation != 1 && !orientation_checked_before;
    if thumb_stale || !crate::thumbs::thumb_exists(&state.library_dir, id) {
        if crate::thumbs::generate_thumb(&state.library_dir, id, path, &asset.kind).is_ok() {
            let _ = conn.execute(
                "UPDATE assets SET orientation_checked = 1 WHERE id = ?1",
                rusqlite::params![id],
            );
        }
    } else if orientation == 1 {
        let _ = conn.execute(
            "UPDATE assets SET orientation_checked = 1 WHERE id = ?1",
            rusqlite::params![id],
        );
    }
    Ok(id)
}

/// 全量/增量扫描一组文件夹。同步执行；进度写进 state.progress。
pub fn scan_folders(state: &AppState, paths: &[String]) -> ScanOutcome {
    scan_folders_ctx(state, paths, &crate::tasks::TaskContext::none())
}

pub fn scan_folders_ctx(
    state: &AppState,
    paths: &[String],
    ctx: &crate::tasks::TaskContext,
) -> ScanOutcome {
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

    // 注册导入文件夹（记录本次新注册的：取消时注销，避免用户取消了
    // 导入、watcher 却把该文件夹当已导入继续自动收录）
    let mut newly_registered: Vec<String> = Vec::new();
    for root in paths {
        // 拖放导入可传单文件：只有目录注册为库文件夹（被 watcher 监听），
        // 单个图片/视频文件只入库、不注册，避免 folders 表混入文件路径。
        if !Path::new(root).is_dir() {
            continue;
        }
        if let Ok(1) = conn.execute(
            "INSERT OR IGNORE INTO folders (path) VALUES (?1)",
            rusqlite::params![root],
        ) {
            newly_registered.push(root.clone());
        }
    }
    let unregister_new = |conn: &rusqlite::Connection, newly: &[String]| {
        for root in newly {
            let _ = conn.execute(
                "DELETE FROM folders WHERE path = ?1",
                rusqlite::params![root],
            );
        }
    };

    // 先收集候选文件（便于报 total）
    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in paths {
        let root_path = Path::new(root);
        if !root_path.exists() {
            outcome.errors.push(format!("路径不存在: {}", root));
            continue;
        }
        if root_path.is_file() && !is_supported(root_path) {
            outcome
                .errors
                .push(format!("不支持的文件类型（只接受图片/视频文件或文件夹）: {}", root));
            continue;
        }
        for entry in WalkDir::new(root_path).follow_links(false) {
            if ctx.checkpoint() {
                outcome.cancelled = true;
                break;
            }
            let entry = match entry {
                Ok(e) => e,
                Err(err) => {
                    outcome.errors.push(format!("遍历失败: {}", err));
                    continue;
                }
            };
            // 排除库内部生成目录（缩略图/模型），导入库目录或其父目录不产生反馈资产
            if entry.path().starts_with(state.library_dir.join("thumbs"))
                || entry.path().starts_with(state.library_dir.join("models"))
            {
                continue;
            }
            if entry.file_type().is_file() && is_supported(entry.path()) {
                candidates.push(entry.path().to_path_buf());
            }
        }
    }
    if outcome.cancelled {
        unregister_new(&conn, &newly_registered);
        outcome
            .errors
            .push("扫描已取消：未导入任何新文件，本次新注册的文件夹已注销。".into());
        let mut p = state.progress.lock().unwrap();
        p.phase = "已取消".into();
        p.running = false;
        ctx.report(0, candidates.len() as u64, "已取消");
        return outcome;
    }
    {
        let mut p = state.progress.lock().unwrap();
        p.total = candidates.len() as u64;
        p.phase = "导入".into();
    }
    ctx.report(0, candidates.len() as u64, "导入");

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

    // 增量预载：path -> 已入库信息一次读入内存，逐文件 SELECT 是
    // 30000 次往返（增量扫描 8.47s 的主因之一）；缩略图存在性同样
    // 一次 readdir 代替逐文件 stat。missing/orientation 回写攒批
    // 事务提交，不再逐行 autocommit。
    let existing_map = db::load_existing_map(&conn).unwrap_or_default();
    let thumb_ids: std::collections::HashSet<i64> =
        std::fs::read_dir(state.library_dir.join("thumbs").join("small"))
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|e| {
                        e.path()
                            .file_stem()
                            .and_then(|stem| stem.to_string_lossy().parse::<i64>().ok())
                    })
                    .collect()
            })
            .unwrap_or_default();
    let mut pending_missing_clear: Vec<i64> = Vec::new();
    let mut pending_orientation_checked: Vec<i64> = Vec::new();
    // 本轮已处理路径：重叠导入根目录会让同一文件出现两次，第二次
    // 必须看到本轮刚入库的状态，故回退逐条查库（保持旧语义）。
    let mut processed_paths: std::collections::HashSet<String> = std::collections::HashSet::new();
    let flush_pending = |conn: &rusqlite::Connection,
                         missing_clear: &mut Vec<i64>,
                         orientation_checked: &mut Vec<i64>| {
        if missing_clear.is_empty() && orientation_checked.is_empty() {
            return;
        }
        if let Ok(tx) = conn.unchecked_transaction() {
            for id in missing_clear.drain(..) {
                let _ = tx.execute(
                    "UPDATE assets SET missing = 0 WHERE id = ?1 AND missing = 1",
                    rusqlite::params![id],
                );
            }
            for id in orientation_checked.drain(..) {
                let _ = tx.execute(
                    "UPDATE assets SET orientation_checked = 1 WHERE id = ?1",
                    rusqlite::params![id],
                );
            }
            let _ = tx.commit();
        } else {
            missing_clear.clear();
            orientation_checked.clear();
        }
    };

    // 待处理队列：分类（查库/跳过判定）串行保持语义，process_file
    // （SHA256+EXIF+pHash 解码）攒批 rayon 并行，结果按候选顺序
    // 串行应用（计数/警告/入库顺序与串行版一致）。旧实现全串行，
    // 30000 张 process 段约占导入三成且只用一核。
    let mut to_process: Vec<(PathBuf, bool)> = Vec::new(); // (path, is_update)
    let mut process_pool: Option<rayon::ThreadPool> = None;
    macro_rules! flush_process {
        () => {{
            if !to_process.is_empty() {
                use rayon::prelude::*;
                if process_pool.is_none() {
                    process_pool = rayon::ThreadPoolBuilder::new()
                        .num_threads(crate::thumbs::pool_size())
                        .thread_name(|i| format!("picnest-scan-{}", i))
                        .build()
                        .ok();
                }
                let queue = std::mem::take(&mut to_process);
                let results: Vec<Result<(NewAsset, Option<String>), String>> =
                    match &process_pool {
                        Some(pool) if queue.len() > 1 => pool.install(|| {
                            queue.par_iter().map(|(path, _)| process_file(path)).collect()
                        }),
                        _ => queue.iter().map(|(path, _)| process_file(path)).collect(),
                    };
                for ((_, is_update), result) in queue.iter().zip(results) {
                    match result {
                        Ok((asset, warning)) => {
                            if let Some(w) = warning {
                                outcome.errors.push(w);
                            }
                            if *is_update {
                                outcome.updated += 1;
                            } else {
                                outcome.added += 1;
                            }
                            batch.push(asset);
                            if batch.len() >= 500 {
                                flush(&mut conn, &mut batch, &mut outcome, &mut thumb_jobs);
                            }
                        }
                        Err(e) => outcome.errors.push(e),
                    }
                }
            }
        }};
    }

    for path in &candidates {
        if ctx.checkpoint() {
            outcome.cancelled = true;
            break;
        }
        outcome.scanned += 1;
        let path_str = path.to_string_lossy().to_string();
        // 重叠根目录的重复路径：先把队列处理入库，第二次出现才能
        // 经 get_existing 看到本轮状态（保持旧语义：计 skipped）
        if processed_paths.contains(&path_str) {
            flush_process!();
            flush(&mut conn, &mut batch, &mut outcome, &mut thumb_jobs);
        }
        let existing_lookup = if processed_paths.contains(&path_str) {
            db::get_existing(&conn, &path_str)
        } else {
            Ok(existing_map.get(&path_str).cloned())
        };
        processed_paths.insert(path_str.clone());
        // 增量跳过：已存在且 mtime/size 未变 -> 跳过哈希与重算
        match existing_lookup {
            Ok(Some(existing)) => {
                // 最近删除中的文件：不重新导入、不复活、不补缩略图
                if existing.deleted_at.is_some() {
                    outcome.skipped += 1;
                    continue;
                }
                // 一次 metadata 同时取 size+mtime（旧实现两次 stat）
                let (size, mtime) = match std::fs::metadata(path) {
                    Ok(m) => (
                        m.len() as i64,
                        m.modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs() as i64)
                            .unwrap_or(0),
                    ),
                    Err(_) => (-1, 0),
                };
                // 旧库自愈（仅 orientation_checked=0 时查一次）：入库尺寸不是
                // 显示尺寸 -> 落到下面重新处理（upsert 修正尺寸+pHash 并重生
                // 缩略图）；orientation!=1 时旧缩略图可能横躺/倒置/镜像
                // （aspect 查不出倒置），一律重生一次，成功后置 checked。
                let mut thumb_stale = false;
                let mut dims_stale = false;
                let mut orientation_normal = false;
                // 旧版 HEIC 入库尺寸为 0x0（当时无解码器）：即使已置
                // orientation_checked 也要自愈重处理，否则尺寸永远为 0。
                let dims_zero = existing.width == 0 || existing.height == 0;
                if existing.mtime == mtime
                    && existing.size == size
                    && (!existing.orientation_checked || dims_zero)
                    && kind_of(&ext_of(path)) == Some("image")
                {
                    // HEIF 已由 heifer 摆正，EXIF Orientation 不参与判断
                    let orientation = if crate::orientation::is_heif_file(path) {
                        1
                    } else {
                        crate::orientation::read_orientation(path)
                    };
                    orientation_normal = orientation == 1;
                    if orientation != 1 {
                        thumb_stale = true;
                    }
                    if orientation != 1 || dims_zero {
                        if let Some((dw, dh)) =
                            crate::orientation::image_display_dimensions(path)
                        {
                            dims_stale = existing.width != dw as i64
                                || existing.height != dh as i64;
                        }
                    }
                }
                if existing.mtime == mtime
                    && existing.size == size
                    && existing.sha256.is_some()
                    && !dims_stale
                {
                    // 文件已恢复可达：清除 missing 标记（攒批事务提交；
                    // 未标记的不发 UPDATE，旧实现每文件一次 autocommit 写事务）
                    if existing.missing {
                        pending_missing_clear.push(existing.id);
                    }
                    outcome.skipped += 1;
                    // 缩略图缺失则补；方向未检查的旧缩略图重生（成功后置
                    // orientation_checked，失败下轮重试）
                    let kind = kind_of(&ext_of(path)).unwrap_or("image").to_string();
                    if thumb_stale || !thumb_ids.contains(&existing.id) {
                        thumb_jobs.push((existing.id, path.clone(), kind));
                    }
                    // 方向正常可立即置 checked；orientation!=1 的等缩略图
                    // 重生成功后在下方统一置（失败下轮重试）
                    if !existing.orientation_checked && orientation_normal {
                        pending_orientation_checked.push(existing.id);
                    }
                    {
                        let mut p = state.progress.lock().unwrap();
                        p.done = outcome.scanned;
                        p.skipped = outcome.skipped;
                    }
                    continue;
                }
                // 改动过：入队并行处理，记为 updated
                to_process.push((path.clone(), true));
            }
            Ok(None) => to_process.push((path.clone(), false)),
            Err(e) => outcome.errors.push(format!("查询 {} 失败: {}", path_str, e)),
        }
        if to_process.len() >= 256 {
            flush_process!();
        }
        if batch.len() >= 500 {
            flush(&mut conn, &mut batch, &mut outcome, &mut thumb_jobs);
        }
        if pending_missing_clear.len() + pending_orientation_checked.len() >= 500 {
            flush_pending(&conn, &mut pending_missing_clear, &mut pending_orientation_checked);
        }
        if outcome.scanned % 50 == 0 {
            let mut p = state.progress.lock().unwrap();
            p.done = outcome.scanned;
            p.added = outcome.added;
            p.updated = outcome.updated;
            p.skipped = outcome.skipped;
            ctx.report(outcome.scanned, candidates.len() as u64, "导入");
        }
    }
    // 已分类入队的候选即使取消也处理完（与旧串行版「已扫描的
    // 已入库保留」一致）；未分类的候选不处理。
    flush_process!();
    flush(&mut conn, &mut batch, &mut outcome, &mut thumb_jobs);
    // 取消时已扫部分的状态回写也提交（与旧逐行提交语义一致）
    flush_pending(&conn, &mut pending_missing_clear, &mut pending_orientation_checked);

    if outcome.cancelled {
        unregister_new(&conn, &newly_registered);
        outcome.errors.push(format!(
            "扫描已取消：已扫描 {}/{}，已入库的保留，未扫描的不处理，本次新注册的文件夹已注销；缩略图下轮扫描补齐。",
            outcome.scanned,
            candidates.len()
        ));
    }
    // 缩略图：rayon 线程池并行生成（取消后跳过，下轮扫描补）
    if !thumb_jobs.is_empty() && !outcome.cancelled {
        {
            let mut p = state.progress.lock().unwrap();
            p.phase = "缩略图".into();
        }
        ctx.set_phase("缩略图");
        let (ok_ids, errors, skipped_cancelled) =
            crate::thumbs::generate_batch_ctx(&state.library_dir, &thumb_jobs, ctx);
        outcome.errors.extend(errors);
        if skipped_cancelled > 0 {
            outcome.cancelled = true;
            unregister_new(&conn, &newly_registered);
            outcome.errors.push(format!(
                "扫描已取消：{} 张缩略图未生成，下轮扫描补齐；已入库的保留。",
                skipped_cancelled
            ));
        }
        // 缩略图已按显示方向生成：置 orientation_checked，避免下轮重查
        // EXIF（单事务批量，旧实现逐行 autocommit，导入后 30000 次）
        if let Ok(tx) = conn.unchecked_transaction() {
            for id in &ok_ids {
                let _ = tx.execute(
                    "UPDATE assets SET orientation_checked = 1 WHERE id = ?1",
                    rusqlite::params![id],
                );
            }
            let _ = tx.commit();
        }
    }

    // 大批量导入后刷新规划统计，否则排序索引可能不被选用
    if outcome.added + outcome.updated > 0 {
        db::analyze(&conn);
    }

    // missing 标志由 watcher 实时维护（文件删除/改名时更新），
    // 扫描本身不按路径前缀批量标记，避免误删离线移动盘上的记录。

    {
        let mut p = state.progress.lock().unwrap();
        *p = ScanProgress {
            phase: if outcome.cancelled {
                "已取消".into()
            } else {
                "完成".into()
            },
            done: outcome.scanned,
            total: if outcome.cancelled {
                candidates.len() as u64
            } else {
                outcome.scanned
            },
            added: outcome.added,
            updated: outcome.updated,
            skipped: outcome.skipped,
            running: false,
        };
    }
    ctx.report(
        outcome.scanned,
        candidates.len() as u64,
        if outcome.cancelled { "已取消" } else { "完成" },
    );
    outcome
}

/// 启动/补扫对账结果：关机期间文件夹里的新增/修改/删除在此收敛。
#[derive(Clone, Debug, Default, Serialize)]
pub struct ReconcileOutcome {
    pub scanned: u64,
    pub added: u64,
    pub updated: u64,
    pub skipped: u64,
    pub marked_missing: u64,
    pub errors: Vec<String>,
    pub cancelled: bool,
}

/// 把某文件夹下已不存在的资产标记 missing（最近删除中的不碰）。
/// 只对**存在**的文件夹调用：文件夹整体不存在多半是移动盘未挂载，
/// 此时标记会把整盘照片误报丢失，故调用方必须先确认文件夹可达。
pub fn mark_missing_under(conn: &rusqlite::Connection, folder: &str) -> u64 {
    let folder_path = Path::new(folder);
    let rows: Vec<(i64, String)> = {
        let mut stmt = match conn.prepare(
            "SELECT id, path FROM assets WHERE missing = 0 AND deleted_at IS NULL",
        ) {
            Ok(s) => s,
            Err(_) => return 0,
        };
        let mapped = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)));
        match mapped {
            Ok(m) => m.filter_map(|r| r.ok()).collect(),
            Err(_) => return 0,
        }
    };
    let to_mark: Vec<i64> = rows
        .iter()
        .filter(|(_, path)| {
            let p = Path::new(path);
            // 组件级前缀匹配：/photos2 不会被 /photos 误伤
            p.starts_with(folder_path) && p != folder_path && !p.exists()
        })
        .map(|(id, _)| *id)
        .collect();
    // 单事务批量标记，不逐行 autocommit
    let mut marked = 0u64;
    if let Ok(tx) = conn.unchecked_transaction() {
        for id in &to_mark {
            if let Ok(n) = tx.execute(
                "UPDATE assets SET missing = 1 WHERE id = ?1 AND missing = 0",
                rusqlite::params![id],
            ) {
                marked += n as u64;
            }
        }
        let _ = tx.commit();
    }
    marked
}

/// 对一组已导入文件夹做增量对账：新增入库、修改重扫、删除标 missing、
/// 恢复的文件清 missing（scan_folders 增量逻辑内）。文件夹不存在
/// （离线盘）整组跳过且不标 missing，只记一条 error。
pub fn reconcile_folders(state: &AppState, folders: &[String]) -> ReconcileOutcome {
    reconcile_folders_ctx(state, folders, &crate::tasks::TaskContext::none())
}

pub fn reconcile_folders_ctx(
    state: &AppState,
    folders: &[String],
    ctx: &crate::tasks::TaskContext,
) -> ReconcileOutcome {
    let mut outcome = ReconcileOutcome::default();
    let mut reachable: Vec<String> = Vec::new();
    for folder in folders {
        if Path::new(folder).is_dir() {
            reachable.push(folder.clone());
        } else {
            outcome
                .errors
                .push(format!("文件夹不可达（离线盘？），跳过对账不标 missing: {}", folder));
        }
    }
    if !reachable.is_empty() {
        let scan = scan_folders_ctx(state, &reachable, ctx);
        outcome.scanned = scan.scanned;
        outcome.added = scan.added;
        outcome.updated = scan.updated;
        outcome.skipped = scan.skipped;
        outcome.cancelled = scan.cancelled;
        outcome.errors.extend(scan.errors);
        // 扫描被取消时绝不标 missing：未扫到的文件不等于已删除
        if !outcome.cancelled {
            if let Ok(conn) = db::connect(state) {
                for folder in &reachable {
                    outcome.marked_missing += mark_missing_under(&conn, folder);
                }
            }
        }
    }
    outcome
}

/// 对库中全部已导入文件夹对账（启动时调用，收敛关机期间的变化）。
pub fn reconcile_library(state: &AppState) -> ReconcileOutcome {
    reconcile_library_ctx(state, &crate::tasks::TaskContext::none())
}

pub fn reconcile_library_ctx(
    state: &AppState,
    ctx: &crate::tasks::TaskContext,
) -> ReconcileOutcome {
    let folders: Vec<String> = match db::connect(state) {
        Ok(conn) => {
            let mut stmt = match conn.prepare("SELECT path FROM folders") {
                Ok(s) => s,
                Err(_) => return ReconcileOutcome::default(),
            };
            let mapped = stmt.query_map([], |r| r.get::<_, String>(0));
            match mapped {
                Ok(m) => m.filter_map(|r| r.ok()).collect(),
                Err(_) => Vec::new(),
            }
        }
        Err(e) => {
            return ReconcileOutcome {
                errors: vec![format!("对账打开数据库失败: {}", e)],
                ..Default::default()
            }
        }
    };
    reconcile_folders_ctx(state, &folders, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn make_png(path: &Path, r: u8, g: u8, b: u8) {
        let img = image::RgbImage::from_pixel(32, 32, image::Rgb([r, g, b]));
        img.save(path).expect("save test png");
    }

    /// 尺寸回退链（Maxx 实机误报回归）：改扩展名/大 EXIF/文件头垃圾
    /// 字节的合法图必须读出尺寸且不报损坏；真截断/未知格式文案区分。
    #[test]
    fn dimension_fallback_chain_and_error_wording() {
        let base = std::env::temp_dir()
            .join(format!("picnest-dims-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let img = image::RgbImage::from_pixel(150, 150, image::Rgb([10, 20, 30]));
        let encode = |fmt: image::ImageFormat| -> Vec<u8> {
            let mut buf = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut buf), fmt)
                .expect("encode sample");
            buf
        };
        let jpeg = encode(image::ImageFormat::Jpeg);

        // PNG/WebP 内容改名 .jpg：旧实现按扩展名读尺寸必失败误报损坏
        for (name, bytes) in [
            ("png_as.jpg", encode(image::ImageFormat::Png)),
            ("webp_as.jpg", encode(image::ImageFormat::WebP)),
        ] {
            let p = base.join(name);
            std::fs::write(&p, &bytes).unwrap();
            let (asset, warning) = process_file(&p).unwrap();
            assert_eq!((asset.width, asset.height), (150, 150), "{}", name);
            assert!(asset.phash.is_some(), "{} phash", name);
            assert!(warning.is_none(), "{} warning: {:?}", name, warning);
        }

        // 大 EXIF APP1（约 60KB）后 SOF 靠后
        let mut big = jpeg[..2].to_vec();
        let payload = vec![0u8; 60000];
        big.extend_from_slice(&[0xFF, 0xE1]);
        big.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        big.extend_from_slice(&payload);
        big.extend_from_slice(&jpeg[2..]);
        let p = base.join("big_exif.jpg");
        std::fs::write(&p, &big).unwrap();
        let (asset, warning) = process_file(&p).unwrap();
        assert_eq!((asset.width, asset.height), (150, 150));
        assert!(warning.is_none(), "big exif warning: {:?}", warning);

        // 文件头垃圾字节：尺寸靠 SOI 搜索，解码靠 SOI 偏移备用路径
        let mut junk = vec![0u8; 100];
        junk.extend_from_slice(&jpeg);
        let p = base.join("junk_prefix.jpg");
        std::fs::write(&p, &junk).unwrap();
        let (asset, warning) = process_file(&p).unwrap();
        assert_eq!((asset.width, asset.height), (150, 150));
        assert!(asset.phash.is_some(), "junk prefix phash via SOI decode");
        assert!(warning.is_none(), "junk warning: {:?}", warning);

        // 算术编码 JPEG（仅构造 SOF9 头）：尺寸可读、不报损坏，
        // 解码失败只报无法生成缩略图/预览
        let mut arith = vec![0xFF, 0xD8, 0xFF, 0xC9, 0x00, 0x0B, 8];
        arith.extend_from_slice(&150u16.to_be_bytes());
        arith.extend_from_slice(&150u16.to_be_bytes());
        arith.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xD9]);
        let p = base.join("arithmetic.jpg");
        std::fs::write(&p, &arith).unwrap();
        let (asset, warning) = process_file(&p).unwrap();
        assert_eq!((asset.width, asset.height), (150, 150));
        let warning = warning.expect("decode-failure warning");
        assert!(warning.contains("无法解码"), "{}", warning);
        assert!(!warning.contains("损坏"), "{}", warning);

        // 真截断（SOF 前截断）：报文件损坏，尺寸 0，仍入库
        let p = base.join("truncated.jpg");
        std::fs::write(&p, &jpeg[..20]).unwrap();
        let (asset, warning) = process_file(&p).unwrap();
        assert_eq!((asset.width, asset.height), (0, 0));
        let warning = warning.expect("corrupt warning");
        assert!(warning.contains("文件损坏"), "{}", warning);
        assert!(warning.contains("已入库"), "{}", warning);

        // 未知魔数（文本改名 .jpg）：报格式不受支持
        let p = base.join("not_image.jpg");
        std::fs::write(&p, b"hello world, not an image at all").unwrap();
        let (asset, warning) = process_file(&p).unwrap();
        assert_eq!((asset.width, asset.height), (0, 0));
        let warning = warning.expect("unsupported warning");
        assert!(warning.contains("格式不受支持"), "{}", warning);
        assert!(warning.contains("已入库"), "{}", warning);

        let _ = std::fs::remove_dir_all(&base);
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

    #[test]
    fn incremental_scan_batch_state_writeback() {
        let base = std::env::temp_dir()
            .join(format!("picnest-scan-batch-{}", std::process::id()));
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
        assert_eq!(first.added, 2, "{:?}", first.errors);
        // 模拟旧状态：a 被标 missing 且方向未检查，b 缩略图丢失
        let conn = db::connect(&state).unwrap();
        let a = db::get_asset_by_path(&conn, &src.join("a.png").to_string_lossy()).unwrap().unwrap();
        let b = db::get_asset_by_path(&conn, &src.join("b.png").to_string_lossy()).unwrap().unwrap();
        conn.execute("UPDATE assets SET missing = 1, orientation_checked = 0 WHERE id = ?1",
            rusqlite::params![a.id]).unwrap();
        std::fs::remove_file(crate::thumbs::small_path(&lib, b.id)).unwrap();
        drop(conn);
        let second = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(second.skipped, 2, "{:?}", second);
        let conn = db::connect(&state).unwrap();
        let a2 = db::get_asset_by_id(&conn, a.id).unwrap().unwrap();
        assert!(!a2.missing, "missing cleared on rescan");
        let checked: i64 = conn.query_row(
            "SELECT orientation_checked FROM assets WHERE id = ?1",
            rusqlite::params![a.id], |r| r.get(0)).unwrap();
        assert_eq!(checked, 1, "orientation_checked written back");
        assert!(crate::thumbs::small_path(&lib, b.id).exists(), "thumb regenerated");
        drop(conn);
        // 重叠导入根目录：同一文件出现两次不重复入库
        let root = src.to_string_lossy().to_string();
        let third = scan_folders(&state, &[root.clone(), root]);
        let conn = db::connect(&state).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2, "duplicate roots must not duplicate rows: {:?}", third);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn exif_orientation_display_dimensions_and_thumb() {
        use crate::orientation::test_support::*;
        let base = std::env::temp_dir()
            .join(format!("picnest-orient-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        // 存储 40x20；orientation 1/3 显示 40x20，6/8 显示 20x40
        for o in [1u16, 3, 6, 8] {
            std::fs::write(
                src.join(format!("o{}.jpg", o)),
                jpeg_with_orientation(&left_red_right_blue(), o),
            )
            .unwrap();
            let (asset, _) = process_file(&src.join(format!("o{}.jpg", o))).unwrap();
            let expect = if o >= 6 { (20, 40) } else { (40, 20) };
            assert_eq!((asset.width, asset.height), expect, "orientation {}", o);
        }
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib.clone());
        let out = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(out.added, 4, "{:?}", out.errors);
        let conn = db::connect(&state).unwrap();
        for o in [1u16, 3, 6, 8] {
            let a = db::get_asset_by_path(
                &conn,
                &src.join(format!("o{}.jpg", o)).to_string_lossy(),
            )
            .unwrap()
            .unwrap();
            let expect = if o >= 6 { (20, 40) } else { (40, 20) };
            assert_eq!((a.width, a.height), expect, "db orientation {}", o);
            // small/large 缩略图方向与显示尺寸一致（小图不放大，保持源图尺寸）
            let (sw, sh) = image::image_dimensions(crate::thumbs::small_path(&lib, a.id)).unwrap();
            assert_eq!((sw as i64, sh as i64), expect, "small thumb o{}", o);
            let (lw, lh) = image::image_dimensions(crate::thumbs::large_path(&lib, a.id)).unwrap();
            assert_eq!((lw as i64, lh as i64), expect, "large thumb o{}", o);
        }
        // 旧库自愈：把 o6 记录改回旧版状态（存储尺寸+横躺缩略图+未检查），
        // 文件本身未变，增量扫描应修正尺寸并重生缩略图
        let a6 = db::get_asset_by_path(&conn, &src.join("o6.jpg").to_string_lossy())
            .unwrap()
            .unwrap();
        conn.execute(
            "UPDATE assets SET width=40, height=20, orientation_checked=0 WHERE id=?1",
            rusqlite::params![a6.id],
        )
        .unwrap();
        left_red_right_blue()
            .save(crate::thumbs::small_path(&lib, a6.id))
            .unwrap();
        drop(conn);
        let out = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(out.updated, 1, "stale orientation dims should reprocess: {:?}", out);
        let conn = db::connect(&state).unwrap();
        let a6 = db::get_asset_by_id(&conn, a6.id).unwrap().unwrap();
        assert_eq!((a6.width, a6.height), (20, 40));
        let (tw, th) = image::image_dimensions(crate::thumbs::small_path(&lib, a6.id)).unwrap();
        assert_eq!((tw, th), (20, 40), "thumb regenerated upright");
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn reconcile_converges_offline_changes() {
        let base = std::env::temp_dir()
            .join(format!("picnest-reconcile-test-{}", std::process::id()));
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
        assert_eq!(first.added, 2);

        // 模拟关机期间变化：新增 c、修改 a（尺寸变）、删除 b
        let mut big = image::RgbImage::new(64, 48);
        for px in big.pixels_mut() { *px = image::Rgb([10, 10, 200]); }
        big.save(src.join("a.png")).unwrap();
        make_png(&src.join("c.png"), 30, 30, 200);
        std::fs::remove_file(src.join("b.png")).unwrap();

        let out = reconcile_library(&state);
        assert_eq!(out.added, 1, "c added: {:?}", out);
        assert_eq!(out.updated, 1, "a updated: {:?}", out);
        assert_eq!(out.marked_missing, 1, "b marked missing: {:?}", out);
        let conn = db::connect(&state).unwrap();
        let missing: Vec<String> = {
            let mut stmt = conn.prepare("SELECT filename FROM assets WHERE missing=1").unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(missing, vec!["b.png".to_string()]);
        let a = db::get_asset_by_path(&conn, &src.join("a.png").to_string_lossy())
            .unwrap().unwrap();
        assert_eq!((a.width, a.height), (64, 48), "a re-scanned with new size");
        drop(conn);

        // 文件恢复：missing 清除
        make_png(&src.join("b.png"), 30, 200, 30);
        let out = reconcile_library(&state);
        assert_eq!(out.marked_missing, 0);
        let conn = db::connect(&state).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM assets WHERE missing=1", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "restored file clears missing");
        drop(conn);

        // 整个文件夹离线（改名模拟拔盘）：不标 missing、只记 error
        let offline = base.join("src-offline");
        std::fs::rename(&src, &offline).unwrap();
        let out = reconcile_library(&state);
        assert_eq!(out.marked_missing, 0, "offline folder must not mark missing: {:?}", out);
        assert!(!out.errors.is_empty());
        let conn = db::connect(&state).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM assets WHERE missing=1", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        drop(conn);
        std::fs::rename(&offline, &src).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_heic_ingests_with_warning_and_no_thumb() {
        let base = std::env::temp_dir()
            .join(format!("picnest-heic-corrupt-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        let mut bad = Vec::new();
        bad.extend_from_slice(&24u32.to_be_bytes());
        bad.extend_from_slice(b"ftypheic");
        bad.extend_from_slice(&0u32.to_be_bytes());
        bad.extend_from_slice(b"mif1heic");
        bad.extend_from_slice(&[0xAB; 512]);
        let p = src.join("bad.heic");
        std::fs::write(&p, &bad).unwrap();
        // 入库但明确警告、尺寸 0、pHash 无
        let (asset, warning) = process_file(&p).unwrap();
        assert_eq!((asset.width, asset.height), (0, 0));
        assert!(asset.phash.is_none());
        assert!(warning.is_some(), "corrupt HEIC must be flagged");
        // 缩略图失败且清除预置的旧图，不留错误图
        let small = crate::thumbs::small_path(&lib, 42);
        std::fs::create_dir_all(small.parent().unwrap()).unwrap();
        std::fs::write(&small, b"stale").unwrap();
        assert!(crate::thumbs::generate_thumb(&lib, 42, &p, "image").is_err());
        assert!(!small.exists(), "stale thumb must be removed on failure");
        assert!(!crate::thumbs::large_path(&lib, 42).exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_zero_dimensions_self_heal_on_rescan() {
        // 旧版 HEIC 以 0x0 入库且 orientation_checked=1：增量扫描须自愈
        let base = std::env::temp_dir()
            .join(format!("picnest-zero-dims-heal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        make_png(&src.join("a.png"), 200, 30, 30);
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib.clone());
        let first = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(first.added, 1);
        let conn = db::connect(&state).unwrap();
        conn.execute(
            "UPDATE assets SET width=0, height=0, orientation_checked=1",
            [],
        )
        .unwrap();
        drop(conn);
        let second = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert_eq!(second.updated, 1, "zero dims should reprocess: {:?}", second);
        let conn = db::connect(&state).unwrap();
        let a = db::get_asset_by_path(&conn, &src.join("a.png").to_string_lossy())
            .unwrap()
            .unwrap();
        assert_eq!((a.width, a.height), (32, 32));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 真实 HEIC 样本全链路（样本不进仓库）：
    /// PICNEST_HEIC_SAMPLE=/path/sample.heic cargo test --lib heic_sample -- --ignored --nocapture
    #[test]
    #[ignore]
    fn heic_sample_full_pipeline() {
        let sample = std::env::var("PICNEST_HEIC_SAMPLE")
            .expect("set PICNEST_HEIC_SAMPLE to a real .heic file");
        let path = Path::new(&sample);
        let (asset, warning) = process_file(path).unwrap();
        println!(
            "HEIC process_file: {}x{} phash={:?} taken_at={:?} warning={:?}",
            asset.width, asset.height, asset.phash, asset.taken_at, warning
        );
        assert!(asset.width > 0 && asset.height > 0, "HEIC dims must not be 0x0");
        assert!(asset.phash.is_some(), "HEIC pHash must compute");
        assert!(warning.is_none(), "valid HEIC should not warn: {:?}", warning);
        let lib = std::env::temp_dir().join(format!("picnest-heic-sample-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib);
        std::fs::create_dir_all(&lib).unwrap();
        let t = std::time::Instant::now();
        crate::thumbs::generate_thumb(&lib, 7, path, "image").expect("HEIC thumbs");
        println!("HEIC generate_thumb (decode+2档): {:?}", t.elapsed());
        let (sw, sh) = image::image_dimensions(crate::thumbs::small_path(&lib, 7)).unwrap();
        let (lw, lh) = image::image_dimensions(crate::thumbs::large_path(&lib, 7)).unwrap();
        println!("HEIC thumbs: small {}x{} large {}x{}", sw, sh, lw, lh);
        assert!(sw <= 256 && sh <= 256 && lw <= 1024 && lh <= 1024);
        let _ = std::fs::remove_dir_all(&lib);
    }

    #[test]
    fn cancelled_scan_imports_nothing_and_unregisters_folder() {
        let base = std::env::temp_dir()
            .join(format!("picnest-scan-cancel-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        make_png(&src.join("a.png"), 200, 30, 30);
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib.clone());

        // 预取消：遍历阶段即停，不入库、不注册文件夹（watcher 不会接管）
        let handle = state.tasks.begin(crate::tasks::kind::SCAN, "扫描").unwrap();
        state.tasks.cancel(crate::tasks::kind::SCAN);
        let outcome = scan_folders_ctx(
            &state,
            &[src.to_string_lossy().to_string()],
            &handle.context(),
        );
        assert!(outcome.cancelled, "outcome={:?}", outcome);
        assert_eq!(outcome.added, 0);
        let conn = db::connect(&state).unwrap();
        let assets: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .unwrap();
        let folders: i64 = conn
            .query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0))
            .unwrap();
        assert_eq!((assets, folders), (0, 0));
        handle.finish("已取消");

        // 取消后正常扫描仍可导入（令牌不跨轮污染）
        let outcome = scan_folders(&state, &[src.to_string_lossy().to_string()]);
        assert!(!outcome.cancelled && outcome.added == 1, "outcome={:?}", outcome);
    }

    #[test]
    fn cancelled_reconcile_does_not_mark_missing() {
        let base = std::env::temp_dir()
            .join(format!("picnest-reconcile-cancel-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        make_png(&src.join("a.png"), 30, 200, 30);
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib.clone());
        let folders = vec![src.to_string_lossy().to_string()];
        assert_eq!(scan_folders(&state, &folders).added, 1);
        // 文件被删后取消对账：未扫完不等于已删除，绝不能标 missing
        std::fs::remove_file(src.join("a.png")).unwrap();
        let handle = state.tasks.begin(crate::tasks::kind::SCAN, "扫描").unwrap();
        state.tasks.cancel(crate::tasks::kind::SCAN);
        let outcome = reconcile_folders_ctx(&state, &folders, &handle.context());
        assert!(outcome.cancelled);
        assert_eq!(outcome.marked_missing, 0);
        let conn = db::connect(&state).unwrap();
        let missing: i64 = conn
            .query_row("SELECT missing FROM assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(missing, 0);
        handle.finish("已取消");
    }

    #[test]
    fn drag_drop_import_single_files_and_unsupported() {
        // 拖放导入：单图片文件入库但不注册库文件夹；不支持类型报错；
        // 目录照常注册+递归；混合传入互不影响。
        let base = std::env::temp_dir()
            .join(format!("picnest-drag-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let lib = base.join("lib");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        make_png(&src.join("in-dir.png"), 200, 30, 30);
        let single = base.join("single.png");
        make_png(&single, 30, 200, 30);
        let doc = base.join("notes.txt");
        std::fs::write(&doc, b"hello").unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib.clone());

        let outcome = scan_folders(&state, &[
            single.to_string_lossy().to_string(),
            doc.to_string_lossy().to_string(),
            src.to_string_lossy().to_string(),
            base.join("missing-dir").to_string_lossy().to_string(),
        ]);
        assert_eq!(outcome.added, 2, "{:?}", outcome);
        assert_eq!(outcome.errors.len(), 2, "{:?}", outcome.errors);
        assert!(outcome.errors.iter().any(|e| e.contains("不支持的文件类型")), "{:?}", outcome.errors);
        assert!(outcome.errors.iter().any(|e| e.contains("路径不存在")), "{:?}", outcome.errors);
        // folders 表只有目录，没有单文件
        let conn = db::connect(&state).unwrap();
        let mut stmt = conn.prepare("SELECT path FROM folders").unwrap();
        let folders: Vec<String> = stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(folders, vec![src.to_string_lossy().to_string()]);
        // 单文件重复导入走增量跳过，不重复入库
        let again = scan_folders(&state, &[single.to_string_lossy().to_string()]);
        assert_eq!(again.added, 0);
        assert_eq!(again.skipped, 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
