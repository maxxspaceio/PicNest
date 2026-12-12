//! 缩略图：rayon 线程池（线程数 = CPU 核数 - 1，最少 1），
//! 生成 256px small + 1024px large 两档 JPEG 到 thumbs/。

use rayon::prelude::*;
use std::path::{Path, PathBuf};

/// 线程池大小：CPU 核数 - 1，最少 1。
pub fn pool_size() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1).max(1))
        .unwrap_or(1)
}

pub fn small_path(library_dir: &Path, asset_id: i64) -> PathBuf {
    library_dir.join("thumbs").join("small").join(format!("{}.jpg", asset_id))
}

pub fn large_path(library_dir: &Path, asset_id: i64) -> PathBuf {
    library_dir.join("thumbs").join("large").join(format!("{}.jpg", asset_id))
}

pub fn thumb_exists(library_dir: &Path, asset_id: i64) -> bool {
    small_path(library_dir, asset_id).exists()
}

/// 为单个 asset 生成两档缩略图。
/// 图片：image crate 直接解码缩放（HEIC/HEIF 经 heifer hook 真解码）；
/// 视频：ffmpeg 抽首帧再缩放。
/// 生成失败返回 Err 并清除残留/旧缩略图（不留错误图冒充预览，
/// 查看器走降级占位+系统查看器入口），调用方记录错误但不中断导入。
pub fn generate_thumb(library_dir: &Path, asset_id: i64, path: &Path, kind: &str) -> Result<(), String> {
    let result = generate_thumb_inner(library_dir, asset_id, path, kind);
    if result.is_err() {
        let _ = std::fs::remove_file(small_path(library_dir, asset_id));
        let _ = std::fs::remove_file(large_path(library_dir, asset_id));
    }
    result
}

fn generate_thumb_inner(library_dir: &Path, asset_id: i64, path: &Path, kind: &str) -> Result<(), String> {
    let small = small_path(library_dir, asset_id);
    let large = large_path(library_dir, asset_id);
    if let Some(p) = small.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if let Some(p) = large.parent() {
        let _ = std::fs::create_dir_all(p);
    }

    let img = if kind == "video" {
        let frame = crate::video::first_frame_jpeg(path, library_dir)?;
        let decoded = image::ImageReader::open(&frame)
            .map_err(|e| e.to_string())?
            .with_guessed_format()
            .map_err(|e| e.to_string())?
            .decode()
            .map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&frame);
        decoded
    } else {
        // 按 EXIF Orientation 摆正后再缩放：small/large 两档方向都正确
        crate::orientation::decode_oriented(path)?
    };

    // thumbnail() 按长边等比缩放，不放大
    let small_img = img.thumbnail(256, 256);
    small_img
        .save(&small)
        .map_err(|e| format!("保存 small 缩略图失败: {}", e))?;
    let large_img = img.thumbnail(1024, 1024);
    large_img
        .save(&large)
        .map_err(|e| format!("保存 large 缩略图失败: {}", e))?;
    Ok(())
}

/// 批量生成缩略图（rayon 并行）。返回 (成功 asset id 列表, 失败列表)。
/// jobs: (asset_id, 原文件路径, kind)。
pub fn generate_batch(library_dir: &Path, jobs: &[(i64, PathBuf, String)]) -> (Vec<i64>, Vec<String>) {
    let (ok, errors, _) =
        generate_batch_ctx(library_dir, jobs, &crate::tasks::TaskContext::none());
    (ok, errors)
}

/// 可取消版：取消后未开始的 job 直接跳过（不算失败），
/// 已生成的保留；缺失的缩略图下轮扫描/watcher 会补。
/// 返回 (成功 id, 失败列表, 因取消跳过数)。
pub fn generate_batch_ctx(
    library_dir: &Path,
    jobs: &[(i64, PathBuf, String)],
    ctx: &crate::tasks::TaskContext,
) -> (Vec<i64>, Vec<String>, u64) {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(pool_size())
        .build()
        .unwrap_or_else(|_| rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap());
    let results: Vec<Option<Result<(), String>>> = pool.install(|| {
        jobs.par_iter()
            .map(|(id, path, kind)| {
                if ctx.is_cancelled() {
                    None
                } else {
                    Some(generate_thumb(library_dir, *id, path, kind))
                }
            })
            .collect()
    });
    let mut ok_ids = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_cancelled = 0u64;
    for (job, r) in jobs.iter().zip(results) {
        match r {
            Some(Ok(())) => ok_ids.push(job.0),
            Some(Err(e)) => errors.push(format!("{}: {}", job.1.display(), e)),
            None => skipped_cancelled += 1,
        }
    }
    (ok_ids, errors, skipped_cancelled)
}
