//! 导出：选格式（JPEG/PNG/原图）、尺寸上限、质量、去 EXIF 位置、
//! 应用非破坏编辑、冲突自动改名或跳过并报告。安全规则：
//! - 目标在库目录内直接拒绝；绝不覆盖原文件（同名走改名/跳过）；
//! - 隐藏项默认不导出（仅已隐藏视图明确操作时 include_hidden）；
//! - 已删除项永不导出；视频仅原图复制（转码不在本期范围，选 JPEG/PNG
//!   时逐项报错跳过并在报告中说明）。
//! EXIF 说明：JPEG/PNG 重编码不保留任何 EXIF（天然去位置）；只有
//! 「原图 + 不去位置」保留完整 EXIF。原图+去位置时对 JPEG/PNG 重编码
//! 去除，无法保证去除的格式逐项跳过报错，不假装已去。

use crate::db;
use crate::edit::EditParams;
use crate::AppState;
use image::DynamicImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::State;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    /// jpeg | png | original
    pub format: String,
    /// 长边上限像素；None/0 = 原尺寸
    pub max_dimension: Option<u32>,
    /// JPEG 质量 1..=100
    pub quality: u8,
    pub strip_location: bool,
    pub apply_edit: bool,
    /// rename | skip
    pub conflict: String,
    /// 仅已隐藏视图明确导出时为 true
    pub include_hidden: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: "jpeg".into(),
            max_dimension: None,
            quality: 90,
            strip_location: true,
            apply_edit: true,
            conflict: "rename".into(),
            include_hidden: false,
        }
    }
}

#[derive(Default, Serialize)]
pub struct ExportReport {
    pub exported: i64,
    pub skipped: i64,
    pub renamed: i64,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
    pub dest_dir: String,
}

fn is_within(child: &Path, parent: &Path) -> bool {
    let norm = |p: &Path| -> PathBuf {
        std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
    };
    let (c, par) = (norm(child), norm(parent));
    c == par || c.starts_with(&par)
}

/// 冲突处理：返回 (目标路径, 是否改名)；skip 策略冲突返回 None。
fn resolve_target(dest: &Path, stem: &str, ext: &str, conflict: &str) -> Option<(PathBuf, bool)> {
    let first = dest.join(format!("{}.{}", stem, ext));
    if !first.exists() {
        return Some((first, false));
    }
    if conflict == "skip" {
        return None;
    }
    for n in 1..10000 {
        let cand = dest.join(format!("{}-{}.{}", stem, n, ext));
        if !cand.exists() {
            return Some((cand, true));
        }
    }
    None
}

fn encode_image(img: &DynamicImage, target: &Path, format: &str, quality: u8) -> Result<(), String> {
    let tmp = target.with_extension(format!("{}.tmp", target.extension().and_then(|e| e.to_str()).unwrap_or("jpg")));
    let result = (|| -> Result<(), String> {
        let file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut writer = std::io::BufWriter::new(file);
        match format {
            "png" => img
                .write_to(&mut writer, image::ImageFormat::Png)
                .map_err(|e| format!("PNG 编码失败: {}", e))?,
            _ => {
                let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                    &mut writer,
                    quality.clamp(1, 100),
                );
                img.to_rgb8()
                    .write_with_encoder(encoder)
                    .map_err(|e| format!("JPEG 编码失败: {}", e))?;
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return result;
    }
    // 落位前再次确认目标不存在，绝不覆盖（并发/竞态下宁可报错）
    if target.exists() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("目标已存在，未覆盖: {}", target.display()));
    }
    std::fs::rename(&tmp, target).map_err(|e| format!("保存导出文件失败: {}", e))
}

pub fn export_assets_impl(
    state: &AppState,
    ids: &[i64],
    dest_dir: &str,
    options: &ExportOptions,
    ctx: &crate::tasks::TaskContext,
) -> Result<ExportReport, String> {
    if ids.is_empty() {
        return Err("没有要导出的素材".into());
    }
    let dest = PathBuf::from(dest_dir);
    std::fs::create_dir_all(&dest).map_err(|e| format!("目标文件夹不可用: {}", e))?;
    if is_within(&dest, &state.library_dir) {
        return Err("不能导出到 PicNest 库目录内（会污染缩略图/数据库），请换一个文件夹".into());
    }
    let format = options.format.to_ascii_lowercase();
    if !["jpeg", "jpg", "png", "original"].contains(&format.as_str()) {
        return Err(format!("不支持的导出格式: {}", options.format));
    }
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let mut report = ExportReport {
        dest_dir: dest.to_string_lossy().to_string(),
        ..Default::default()
    };
    if format != "original" && !options.strip_location {
        report.notes.push("JPEG/PNG 重编码不保留 EXIF（含位置）；如需保留完整 EXIF 请选「原图」且关闭去位置。".into());
    }
    for (idx, id) in ids.iter().enumerate() {
        if ctx.checkpoint() {
            report.notes.push("导出已取消，已导出的文件保留。".into());
            break;
        }
        ctx.report(idx as u64, ids.len() as u64, "导出");
        let asset = match db::get_asset_by_id(&conn, *id) {
            Ok(Some(a)) => a,
            _ => {
                report.skipped += 1;
                report.errors.push(format!("#{}: 素材不存在", id));
                continue;
            }
        };
        if asset.deleted_at.is_some() {
            report.skipped += 1;
            report.errors.push(format!("{}: 已在最近删除中，不导出", asset.filename));
            continue;
        }
        if asset.hidden && !options.include_hidden {
            report.skipped += 1;
            report.errors.push(format!("{}: 已隐藏，不导出（如需导出请在已隐藏视图操作）", asset.filename));
            continue;
        }
        let src = PathBuf::from(&asset.path);
        if !src.exists() {
            report.skipped += 1;
            report.errors.push(format!("{}: 原文件离线", asset.filename));
            continue;
        }
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("asset-{}", id));
        let edit = if options.apply_edit {
            EditParams::from_json(asset.edit_json.as_deref())
        } else {
            None
        };
        // 决定输出格式：原图+有编辑 -> 按原扩展名渲染（jpg/png），否则 jpeg
        let (out_format, ext): (&str, String) = match format.as_str() {
            "png" => ("png", "png".into()),
            "jpeg" | "jpg" => ("jpeg", "jpg".into()),
            _ => {
                if edit.is_some() && asset.kind == "image" {
                    match asset.format.as_str() {
                        "png" => ("png", "png".into()),
                        _ => ("jpeg", "jpg".into()),
                    }
                } else if options.strip_location && asset.kind != "image" {
                    // 视频位置元数据无法保证剥离：宁可跳过也不静默带出
                    report.skipped += 1;
                    report.errors.push(format!(
                        "{}: 视频无法保证去除位置信息，已跳过（如确需导出请取消勾选「去除位置」）",
                        asset.filename
                    ));
                    continue;
                } else if options.strip_location && asset.kind == "image" {
                    // 不以 DB lat 判断：原文件可能含 GPS 而 DB 为空，一律重编码去元数据
                    match asset.format.as_str() {
                        "png" => ("png", "png".into()),
                        _ => ("jpeg", "jpg".into()),
                    }
                } else if options.max_dimension.filter(|m| *m > 0).is_some() && asset.kind == "image" {
                    // 原图 + 尺寸上限必须重编码，不能静默忽略
                    match asset.format.as_str() {
                        "png" => ("png", "png".into()),
                        _ => ("jpeg", "jpg".into()),
                    }
                } else if options.max_dimension.filter(|m| *m > 0).is_some() && asset.kind != "image" {
                    report.skipped += 1;
                    report.errors.push(format!(
                        "{}: 视频不支持尺寸上限，已跳过（请取消尺寸上限后导出原图）",
                        asset.filename
                    ));
                    continue;
                } else {
                    ("original", asset.format.clone())
                }
            }
        };
        if out_format != "original" && asset.kind != "image" {
            report.skipped += 1;
            report.errors.push(format!("{}: 视频不支持导出为图片格式，请选原图", asset.filename));
            continue;
        }
        let Some((target, renamed)) = resolve_target(&dest, &stem, &ext, &options.conflict) else {
            report.skipped += 1;
            report.errors.push(format!("{}: 目标已存在，按冲突策略跳过", asset.filename));
            continue;
        };
        if renamed {
            report.renamed += 1;
        }
        let result = if out_format == "original" {
            // 原图复制：目标已确认不存在，绝不覆盖原文件
            if is_within(&target, &src) || target == src {
                Err("目标就是原文件本身，已拒绝覆盖".to_string())
            } else {
                std::fs::copy(&src, &target)
                    .map(|_| ())
                    .map_err(|e| format!("复制失败: {}", e))
            }
        } else {
            (|| -> Result<(), String> {
                let mut img = crate::edit::render_edited(&src, edit.as_ref())?;
                if let Some(max) = options.max_dimension.filter(|m| *m > 0) {
                    let (w, h) = (img.width(), img.height());
                    if w.max(h) > max {
                        img = img.thumbnail(max, max);
                    }
                }
                encode_image(&img, &target, out_format, options.quality)
            })()
        };
        match result {
            Ok(()) => report.exported += 1,
            Err(e) => {
                report.skipped += 1;
                report.errors.push(format!("{}: {}", asset.filename, e));
            }
        }
    }
    ctx.report(ids.len() as u64, ids.len() as u64, "导出");
    Ok(report)
}

#[tauri::command]
pub async fn export_assets(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    dest_dir: String,
    options: ExportOptions,
) -> Result<ExportReport, String> {
    let state = state.inner().clone();
    let handle = state
        .tasks
        .begin(crate::tasks::kind::EXPORT, "导出")
        .ok_or("导出已在运行，请等待完成或先取消后再试")?;
    crate::spawn_blocking(move || {
        let ctx = handle.context();
        let result = export_assets_impl(&state, &ids, &dest_dir, &options, &ctx);
        let message = match &result {
            Ok(r) => format!("导出 {} 项，跳过 {} 项", r.exported, r.skipped),
            Err(e) => e.clone(),
        };
        handle.finish(&message);
        result
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (AppState, PathBuf, Vec<i64>, PathBuf) {
        let base = std::env::temp_dir().join(format!("picnest-export-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        let src_dir = base.join("src");
        let dest = base.join("out");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib);
        // 带 GPS 的真实 JPEG（复用 places 测试构造器）+ 普通 PNG
        let gps_path = src_dir.join("gps.jpg");
        std::fs::write(&gps_path, crate::places::tests::jpeg_with_gps()).unwrap();
        let png_path = src_dir.join("plain.png");
        image::RgbImage::from_pixel(40, 20, image::Rgb([200, 30, 30])).save(&png_path).unwrap();
        let mut conn = db::connect(&state).unwrap();
        let mk = |path: &Path, fmt: &str, lat: Option<f64>| db::NewAsset {
            path: path.to_string_lossy().to_string(),
            filename: path.file_name().unwrap().to_string_lossy().to_string(),
            format: fmt.into(), kind: "image".into(), size: 1, width: 40, height: 20,
            duration: 0.0, taken_at: None, mtime: 1, sha256: None, phash: None,
            exif_json: "{}".into(), lat, lon: lat.map(|_| 121.47),
        };
        let ids = db::insert_assets_batch(&mut conn, &[
            mk(&gps_path, "jpg", Some(31.23)),
            mk(&png_path, "png", None),
        ]).unwrap();
        (state, base, ids, dest)
    }

    #[test]
    fn export_strip_location_conflict_and_edit() {
        let (state, base, ids, dest) = setup("main");
        let ctx = crate::tasks::TaskContext::none();
        // 给 PNG 加旋转编辑，导出应应用（20x40）
        crate::edit::set_asset_edit_impl(&state, ids[1], Some(EditParams { rotate: 90, ..Default::default() })).unwrap();
        let opts = ExportOptions::default(); // jpeg, 去位置, 应用编辑, 改名
        let r = export_assets_impl(&state, &ids, dest.to_str().unwrap(), &opts, &ctx).unwrap();
        assert_eq!(r.exported, 2, "errors: {:?}", r.errors);
        // 去位置：导出图无 GPS
        let (_, _, gps) = crate::scanner::read_exif(&dest.join("gps.jpg"));
        assert!(gps.is_none(), "location stripped");
        // 应用编辑：plain.jpg 竖版
        assert_eq!(image::image_dimensions(dest.join("plain.jpg")).unwrap(), (20, 40));
        // 冲突改名：再导一次生成 -1，不覆盖
        let first_bytes = std::fs::read(dest.join("gps.jpg")).unwrap();
        let r2 = export_assets_impl(&state, &ids, dest.to_str().unwrap(), &opts, &ctx).unwrap();
        assert_eq!(r2.exported, 2);
        assert_eq!(r2.renamed, 2);
        assert!(dest.join("gps-1.jpg").exists());
        assert_eq!(std::fs::read(dest.join("gps.jpg")).unwrap(), first_bytes, "no overwrite");
        // 冲突跳过策略
        let skip_opts = ExportOptions { conflict: "skip".into(), ..Default::default() };
        let r3 = export_assets_impl(&state, &ids, dest.to_str().unwrap(), &skip_opts, &ctx).unwrap();
        assert_eq!((r3.exported, r3.skipped), (0, 2));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn export_guards_hidden_library_and_original() {
        let (state, base, ids, dest) = setup("guards");
        let ctx = crate::tasks::TaskContext::none();
        // 库目录拒绝
        let lib_dest = state.library_dir.to_string_lossy().to_string();
        assert!(export_assets_impl(&state, &ids, &lib_dest, &ExportOptions::default(), &ctx).is_err());
        // 隐藏不导出；include_hidden 明确时可导
        let conn = db::connect(&state).unwrap();
        conn.execute("UPDATE assets SET hidden = 1 WHERE id = ?1", rusqlite::params![ids[0]]).unwrap();
        drop(conn);
        let r = export_assets_impl(&state, &ids, dest.to_str().unwrap(), &ExportOptions::default(), &ctx).unwrap();
        assert_eq!((r.exported, r.skipped), (1, 1));
        let r = export_assets_impl(&state, &ids, dest.to_str().unwrap(),
            &ExportOptions { include_hidden: true, ..Default::default() }, &ctx).unwrap();
        assert_eq!(r.exported, 2);
        // 原图+不去位置：字节一致保留 EXIF
        let dest2 = base.join("out2");
        std::fs::create_dir_all(&dest2).unwrap();
        let r = export_assets_impl(&state, &[ids[0]], dest2.to_str().unwrap(),
            &ExportOptions { format: "original".into(), strip_location: false, include_hidden: true, ..Default::default() }, &ctx).unwrap();
        assert_eq!(r.exported, 1, "errors {:?}", r.errors);
        let (_, _, gps) = crate::scanner::read_exif(&dest2.join("gps.jpg"));
        assert!(gps.is_some(), "original keeps GPS when strip off");
        // 尺寸上限
        let dest3 = base.join("out3");
        std::fs::create_dir_all(&dest3).unwrap();
        let r = export_assets_impl(&state, &[ids[1]], dest3.to_str().unwrap(),
            &ExportOptions { max_dimension: Some(10), ..Default::default() }, &ctx).unwrap();
        assert_eq!(r.exported, 1);
        let (w, h) = image::image_dimensions(dest3.join("plain.jpg")).unwrap();
        assert!(w.max(h) <= 10);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn export_original_strip_location_even_when_db_lat_null() {
        let (state, base, ids, dest) = setup("stripnull");
        let ctx = crate::tasks::TaskContext::none();
        let conn = db::connect(&state).unwrap();
        conn.execute("UPDATE assets SET lat=NULL, lon=NULL WHERE id=?1", rusqlite::params![ids[0]]).unwrap();
        drop(conn);
        let r = export_assets_impl(&state, &[ids[0]], dest.to_str().unwrap(),
            &ExportOptions { format: "original".into(), strip_location: true, ..Default::default() }, &ctx).unwrap();
        assert_eq!(r.exported, 1, "errors {:?}", r.errors);
        let (_, _, gps) = crate::scanner::read_exif(&dest.join("gps.jpg"));
        assert!(gps.is_none(), "GPS must not leak when DB lat is NULL");
        let dest2 = base.join("out-max");
        std::fs::create_dir_all(&dest2).unwrap();
        let r = export_assets_impl(&state, &[ids[1]], dest2.to_str().unwrap(),
            &ExportOptions { format: "original".into(), strip_location: false, max_dimension: Some(10), ..Default::default() }, &ctx).unwrap();
        assert_eq!(r.exported, 1, "errors {:?}", r.errors);
        let (w, h) = image::image_dimensions(dest2.join("plain.png")).unwrap();
        assert!(w.max(h) <= 10, "max_dimension applied in original mode");
        let _ = std::fs::remove_dir_all(&base);
    }
}
