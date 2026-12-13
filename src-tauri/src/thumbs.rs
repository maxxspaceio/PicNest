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

    // 非破坏编辑：重扫/补缩略图时按库中 edit_json 渲染，编辑不因
    // 重扫丢失；同时刷新查看器编辑预览（原图外部变更后预览不 stale）。
    let img = if kind == "image" {
        match stored_edit(library_dir, asset_id) {
            Some(params) => {
                let edited = crate::edit::apply_edit(img, &params);
                let preview = crate::edit::edited_preview_path(library_dir, asset_id);
                if let Some(parent) = preview.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let (ew, eh) = (edited.width(), edited.height());
                let _ = edited
                    .thumbnail(2048.min(ew), 2048.min(eh))
                    .to_rgb8()
                    .save(&preview);
                edited
            }
            None => img,
        }
    } else {
        img
    };

    // image crate 的 thumbnail() 会把小图放大到目标尺寸（256x192 源图
    // large 档被放大成 1024x768，编码成本占导入约 84%），故目标尺寸
    // cap 到源图尺寸：只缩小、不放大。查看器主图用原图、large 缺失时
    // 前端回退 small/原图（api.ts thumbUrl），不放大不破显示。
    let (w, h) = (img.width(), img.height());
    let small_img = img.thumbnail(256.min(w), 256.min(h));
    small_img
        .save(&small)
        .map_err(|e| format!("保存 small 缩略图失败: {}", e))?;
    if w <= 256 && h <= 256 {
        // 源图不大于 small 档：large 与 small 同尺寸，直接复用文件，
        // 省一次同尺寸 JPEG 编码。
        std::fs::copy(&small, &large)
            .map_err(|e| format!("复用 small 为 large 缩略图失败: {}", e))?;
    } else {
        let large_img = img.thumbnail(1024.min(w), 1024.min(h));
        large_img
            .save(&large)
            .map_err(|e| format!("保存 large 缩略图失败: {}", e))?;
    }
    Ok(())
}

/// 读库中该素材的编辑参数（无库/无编辑/解析失败均返回 None，
/// 缩略图按原图生成，不因编辑数据问题阻断导入）。
fn stored_edit(library_dir: &Path, asset_id: i64) -> Option<crate::edit::EditParams> {
    let conn = crate::db::connect_path(&library_dir.join("library.db")).ok()?;
    let json: Option<String> = conn
        .query_row(
            "SELECT edit_json FROM assets WHERE id = ?1",
            rusqlite::params![asset_id],
            |r| r.get(0),
        )
        .ok()?;
    crate::edit::EditParams::from_json(json.as_deref())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_png(path: &Path, w: u32, h: u32) {
        let mut img = image::RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([(x % 256) as u8, (y % 256) as u8, 128]);
        }
        img.save(path).expect("save test png");
    }

    #[test]
    fn small_source_never_upscaled() {
        let base = std::env::temp_dir().join(format!("picnest-thumb-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // 200x150：small/large 都不得超过源图，且 large 复用 small
        let src = base.join("small.png");
        make_png(&src, 200, 150);
        generate_thumb(&base, 1, &src, "image").unwrap();
        assert_eq!(image::image_dimensions(small_path(&base, 1)).unwrap(), (200, 150));
        assert_eq!(image::image_dimensions(large_path(&base, 1)).unwrap(), (200, 150));
        assert_eq!(
            std::fs::read(small_path(&base, 1)).unwrap(),
            std::fs::read(large_path(&base, 1)).unwrap(),
            "large should reuse small file for tiny sources"
        );
        // 800x600：small 缩到 256 长边，large 保持源图尺寸不放大到 1024
        let src2 = base.join("mid.png");
        make_png(&src2, 800, 600);
        generate_thumb(&base, 2, &src2, "image").unwrap();
        assert_eq!(image::image_dimensions(small_path(&base, 2)).unwrap(), (256, 192));
        assert_eq!(image::image_dimensions(large_path(&base, 2)).unwrap(), (800, 600));
        // 2000x1000 大图：两档正常缩小
        let src3 = base.join("big.png");
        make_png(&src3, 2000, 1000);
        generate_thumb(&base, 3, &src3, "image").unwrap();
        assert_eq!(image::image_dimensions(small_path(&base, 3)).unwrap(), (256, 128));
        assert_eq!(image::image_dimensions(large_path(&base, 3)).unwrap(), (1024, 512));
        let _ = std::fs::remove_dir_all(&base);
    }
}
