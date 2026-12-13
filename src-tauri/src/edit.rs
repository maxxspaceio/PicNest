//! 非破坏编辑：参数 JSON 存 assets.edit_json，原图永不动。
//! 管线顺序（前后端预览与导出一致）：旋转/翻转 -> 水平校正（小角度，
//! 中心内切裁剪去黑边）-> 裁剪（归一化坐标，相对于校正后画面）-> 色彩
//! （曝光/对比/饱和/色温 + 滤镜预设叠加）。缩略图与查看器预览由后端按
//! 同一函数重渲染；前端滑杆用 CSS filter 近似实时预览，保存后以本模块
//! 渲染为准（色温/校正的 CSS 近似与后端可能有细微差异）。

use crate::db;
use crate::AppState;
use image::{DynamicImage, GenericImageView, ImageBuffer, Rgba};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::State;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CropRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EditParams {
    /// 顺时针旋转角度，只允许 0/90/180/270。
    pub rotate: i32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub crop: Option<CropRect>,
    /// 水平校正角度（度，-15..=15，正值顺时针）。
    pub straighten: f64,
    /// 曝光 EV（-2..=2）。
    pub exposure: f64,
    /// 对比度（-1..=1，0 为原样）。
    pub contrast: f64,
    /// 饱和度（-1..=1，-1 为黑白，0 为原样）。
    pub saturation: f64,
    /// 色温（-1 冷 ..= 1 暖）。
    pub temperature: f64,
    /// 滤镜预设：none|vivid|warm|cool|mono|fade|dramatic。
    pub filter: String,
}

impl Default for EditParams {
    fn default() -> Self {
        Self {
            rotate: 0,
            flip_h: false,
            flip_v: false,
            crop: None,
            straighten: 0.0,
            exposure: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            temperature: 0.0,
            filter: "none".into(),
        }
    }
}

pub const FILTERS: &[&str] = &["none", "vivid", "warm", "cool", "mono", "fade", "dramatic"];

impl EditParams {
    /// 钳制到合法范围；非法滤镜名回退 none，旋转吸附到 90° 倍数。
    pub fn sanitized(mut self) -> Self {
        self.rotate = ((self.rotate.rem_euclid(360) + 45) / 90 * 90) % 360;
        self.straighten = self.straighten.clamp(-15.0, 15.0);
        self.exposure = self.exposure.clamp(-2.0, 2.0);
        self.contrast = self.contrast.clamp(-1.0, 1.0);
        self.saturation = self.saturation.clamp(-1.0, 1.0);
        self.temperature = self.temperature.clamp(-1.0, 1.0);
        if !FILTERS.contains(&self.filter.as_str()) {
            self.filter = "none".into();
        }
        if let Some(c) = self.crop {
            let x = c.x.clamp(0.0, 0.99);
            let y = c.y.clamp(0.0, 0.99);
            let w = c.w.clamp(0.01, 1.0 - x);
            let h = c.h.clamp(0.01, 1.0 - y);
            // 全幅裁剪等同于无裁剪，归一化掉，避免无谓重渲染差异
            self.crop = if x <= 0.001 && y <= 0.001 && w >= 0.999 && h >= 0.999 {
                None
            } else {
                Some(CropRect { x, y, w, h })
            };
        }
        self
    }

    pub fn is_identity(&self) -> bool {
        *self == EditParams::default()
    }

    pub fn from_json(s: Option<&str>) -> Option<EditParams> {
        let raw = s?;
        let p: EditParams = serde_json::from_str(raw).ok()?;
        let p = p.sanitized();
        if p.is_identity() {
            None
        } else {
            Some(p)
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

/// 滤镜预设叠加的色彩增量 (exposure, contrast, saturation, temperature)。
fn filter_delta(filter: &str) -> (f64, f64, f64, f64) {
    match filter {
        "vivid" => (0.0, 0.10, 0.35, 0.0),
        "warm" => (0.05, 0.0, 0.10, 0.45),
        "cool" => (0.0, 0.05, 0.05, -0.45),
        "mono" => (0.0, 0.10, -1.0, 0.0),
        "fade" => (0.15, -0.25, -0.30, 0.10),
        "dramatic" => (-0.10, 0.35, 0.15, 0.0),
        _ => (0.0, 0.0, 0.0, 0.0),
    }
}

/// 小角度旋转 + 中心内切裁剪：输出为原图内切矩形，无黑边。
/// 正角度 = 画面顺时针转（校正向左倾斜的地平线时用负角，UI 已标注）。
fn straighten_image(img: &DynamicImage, degrees: f64) -> DynamicImage {
    if degrees.abs() < 0.01 {
        return img.clone();
    }
    let (w, h) = img.dimensions();
    let theta = degrees.to_radians();
    let (sin, cos) = theta.sin_cos();
    let (sin, cos) = (sin.abs(), cos.abs());
    // 内切矩形缩放因子：旋转后矩形恰好被原图覆盖
    let scale = ((w as f64) / (w as f64 * cos + h as f64 * sin))
        .min((h as f64) / (w as f64 * sin + h as f64 * cos));
    let out_w = ((w as f64 * scale).round() as u32).max(1);
    let out_h = ((h as f64 * scale).round() as u32).max(1);
    let src = img.to_rgba8();
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let (ocx, ocy) = (out_w as f64 / 2.0, out_h as f64 / 2.0);
    // 顺时针旋转 theta：输出点 p 对应源点 R(-theta) * p
    let (s, c) = theta.sin_cos();
    let out = ImageBuffer::from_fn(out_w, out_h, |x, y| {
        let dx = x as f64 - ocx;
        let dy = y as f64 - ocy;
        let sx = cx + dx * c + dy * s;
        let sy = cy - dx * s + dy * c;
        sample_bilinear(&src, sx, sy)
    });
    DynamicImage::ImageRgba8(out)
}

fn sample_bilinear(src: &image::RgbaImage, x: f64, y: f64) -> Rgba<u8> {
    let (w, h) = src.dimensions();
    let x = x.clamp(0.0, (w - 1) as f64);
    let y = y.clamp(0.0, (h - 1) as f64);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f64, y - y0 as f64);
    let mut px = [0u8; 4];
    for i in 0..4 {
        let v = src.get_pixel(x0, y0)[i] as f64 * (1.0 - fx) * (1.0 - fy)
            + src.get_pixel(x1, y0)[i] as f64 * fx * (1.0 - fy)
            + src.get_pixel(x0, y1)[i] as f64 * (1.0 - fx) * fy
            + src.get_pixel(x1, y1)[i] as f64 * fx * fy;
        px[i] = v.round().clamp(0.0, 255.0) as u8;
    }
    Rgba(px)
}

/// 色彩调整（逐像素）：曝光 -> 对比 -> 饱和 -> 色温。
fn apply_color(img: &DynamicImage, p: &EditParams) -> DynamicImage {
    let (fe, fc, fs, ft) = filter_delta(&p.filter);
    let exposure = p.exposure + fe;
    let contrast = (p.contrast + fc).clamp(-1.0, 1.0);
    // mono 预设饱和增量 -1 与滑杆叠加后钳到 -1 即纯黑白
    let saturation = (p.saturation + fs).clamp(-1.0, 1.0);
    let temperature = (p.temperature + ft).clamp(-1.0, 1.0);
    if exposure == 0.0 && contrast == 0.0 && saturation == 0.0 && temperature == 0.0 {
        return img.clone();
    }
    let gain = 2f64.powf(exposure);
    let mut rgba = img.to_rgba8();
    for px in rgba.pixels_mut() {
        let mut rgb = [0f64; 3];
        for i in 0..3 {
            let mut v = px[i] as f64 * gain;
            v = ((v / 255.0 - 0.5) * (1.0 + contrast) + 0.5) * 255.0;
            rgb[i] = v;
        }
        let luma = 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2];
        for i in 0..3 {
            rgb[i] = luma + (rgb[i] - luma) * (1.0 + saturation);
        }
        rgb[0] *= 1.0 + 0.15 * temperature;
        rgb[2] *= 1.0 - 0.15 * temperature;
        for i in 0..3 {
            px[i] = rgb[i].round().clamp(0.0, 255.0) as u8;
        }
    }
    DynamicImage::ImageRgba8(rgba)
}

/// 把编辑参数应用到已摆正方向的图像。导出与缩略图共用同一函数。
pub fn apply_edit(img: DynamicImage, p: &EditParams) -> DynamicImage {
    let p = p.clone().sanitized();
    let mut img = match p.rotate {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img,
    };
    if p.flip_h {
        img = img.fliph();
    }
    if p.flip_v {
        img = img.flipv();
    }
    img = straighten_image(&img, p.straighten);
    if let Some(c) = p.crop {
        let (w, h) = img.dimensions();
        let x = (c.x * w as f64).round() as u32;
        let y = (c.y * h as f64).round() as u32;
        let cw = ((c.w * w as f64).round() as u32).clamp(1, w - x.min(w - 1));
        let ch = ((c.h * h as f64).round() as u32).clamp(1, h - y.min(h - 1));
        img = img.crop_imm(x.min(w - 1), y.min(h - 1), cw, ch);
    }
    apply_color(&img, &p)
}

/// 解码原图（EXIF 摆正）并应用编辑；无编辑时返回摆正原图。
pub fn render_edited(path: &Path, p: Option<&EditParams>) -> Result<DynamicImage, String> {
    let img = crate::orientation::decode_oriented(path)?;
    Ok(match p {
        Some(params) => apply_edit(img, params),
        None => img,
    })
}

/// 查看器编辑预览图路径（2048px 上限 JPEG）；无编辑时不生成。
pub fn edited_preview_path(library_dir: &Path, asset_id: i64) -> PathBuf {
    library_dir
        .join("thumbs")
        .join("edited")
        .join(format!("{}.jpg", asset_id))
}

/// 按当前编辑参数重渲染缩略图两档 + 编辑预览（无编辑则恢复原图缩略图
/// 并删预览）。先写临时文件再改名，渲染失败不毁旧缩略图。
pub fn regenerate_previews(
    state: &AppState,
    asset_id: i64,
    path: &Path,
    kind: &str,
    edit: Option<&EditParams>,
) -> Result<(), String> {
    if kind != "image" {
        return Err("只有图片可以编辑，视频不支持非破坏编辑".into());
    }
    let img = render_edited(path, edit)?;
    let (w, h) = img.dimensions();
    let write_jpeg = |target: &Path, max: u32| -> Result<(), String> {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let scaled = img.thumbnail(max.min(w), max.min(h));
        let tmp = target.with_extension("tmp.jpg");
        scaled
            .to_rgb8()
            .save(&tmp)
            .map_err(|e| format!("保存预览失败: {}", e))?;
        std::fs::rename(&tmp, target).map_err(|e| format!("落位预览失败: {}", e))
    };
    write_jpeg(&crate::thumbs::small_path(&state.library_dir, asset_id), 256)?;
    write_jpeg(&crate::thumbs::large_path(&state.library_dir, asset_id), 1024)?;
    let preview = edited_preview_path(&state.library_dir, asset_id);
    match edit {
        Some(_) => write_jpeg(&preview, 2048)?,
        None => {
            let _ = std::fs::remove_file(&preview);
        }
    }
    Ok(())
}

#[derive(Serialize)]
pub struct BatchEditResult {
    pub updated: i64,
    pub errors: Vec<String>,
}

/// 保存/清除单个素材编辑（edit=None 或恒等参数 = 还原原图）。
/// 先渲染预览成功才落库；原文件永不修改。
pub fn set_asset_edit_impl(
    state: &AppState,
    id: i64,
    edit: Option<EditParams>,
) -> Result<bool, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let asset = db::get_asset_by_id(&conn, id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("资产不存在: {}", id))?;
    if asset.kind != "image" {
        return Err("只有图片可以编辑".into());
    }
    let edit = edit.map(|p| p.sanitized()).filter(|p| !p.is_identity());
    regenerate_previews(state, id, Path::new(&asset.path), &asset.kind, edit.as_ref())?;
    let json = edit.as_ref().map(|p| p.to_json());
    conn.execute(
        "UPDATE assets SET edit_json = ?1 WHERE id = ?2",
        params![json, id],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn batch_set_asset_edit_impl(
    state: &AppState,
    ids: &[i64],
    edit: Option<EditParams>,
) -> Result<BatchEditResult, String> {
    let mut updated = 0i64;
    let mut errors = Vec::new();
    for id in ids {
        match set_asset_edit_impl(state, *id, edit.clone()) {
            Ok(_) => updated += 1,
            Err(e) => errors.push(format!("#{}: {}", id, e)),
        }
    }
    Ok(BatchEditResult { updated, errors })
}

#[tauri::command]
pub async fn set_asset_edit(
    state: State<'_, AppState>,
    id: i64,
    edit: Option<EditParams>,
) -> Result<bool, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || set_asset_edit_impl(&state, id, edit)).await
}

#[tauri::command]
pub async fn batch_set_asset_edit(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    edit: Option<EditParams>,
) -> Result<BatchEditResult, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || batch_set_asset_edit_impl(&state, &ids, edit)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_img() -> DynamicImage {
        // 4x2：左红右蓝，上亮下暗
        let mut img = image::RgbaImage::new(4, 2);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let base = if x < 2 { [200, 40, 40] } else { [40, 40, 200] };
            let f = if y == 0 { 1.0 } else { 0.5 };
            *px = Rgba([
                (base[0] as f64 * f) as u8,
                (base[1] as f64 * f) as u8,
                (base[2] as f64 * f) as u8,
                255,
            ]);
        }
        DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn rotate_flip_crop_pixels() {
        let img = test_img();
        let p = EditParams { rotate: 90, ..Default::default() };
        let out = apply_edit(img.clone(), &p);
        assert_eq!(out.dimensions(), (2, 4), "rotate90 swaps dims");
        // 顺时针 90：原左上红 -> 右上
        let px = out.to_rgba8().get_pixel(1, 0).0;
        assert!(px[0] > 150 && px[2] < 80, "top-right should be red: {:?}", px);

        let p = EditParams { flip_h: true, ..Default::default() };
        let out = apply_edit(img.clone(), &p).to_rgba8();
        assert!(out.get_pixel(0, 0)[2] > 150, "flip_h: left becomes blue");

        let p = EditParams {
            crop: Some(CropRect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }),
            ..Default::default()
        };
        let out = apply_edit(img.clone(), &p);
        assert_eq!(out.dimensions(), (2, 2));
        assert!(out.to_rgba8().get_pixel(0, 0)[2] > 150, "crop right half is blue");
    }

    #[test]
    fn color_adjustments_pixels() {
        let img = test_img();
        // 曝光 +1EV：40 -> 80
        let p = EditParams { exposure: 1.0, ..Default::default() };
        let out = apply_edit(img.clone(), &p).to_rgba8();
        assert_eq!(out.get_pixel(0, 0)[1], 80);
        // 饱和 -1：r=g=b=luma
        let p = EditParams { saturation: -1.0, ..Default::default() };
        let out = apply_edit(img.clone(), &p).to_rgba8();
        let px = out.get_pixel(0, 0).0;
        assert_eq!(px[0], px[1]);
        assert_eq!(px[1], px[2]);
        // mono 滤镜同样黑白；色温 +1 红升蓝降
        let p = EditParams { filter: "mono".into(), ..Default::default() };
        let out = apply_edit(img.clone(), &p).to_rgba8();
        assert_eq!(out.get_pixel(3, 0)[0], out.get_pixel(3, 0)[2]);
        let p = EditParams { temperature: 1.0, ..Default::default() };
        let out = apply_edit(img.clone(), &p).to_rgba8();
        assert!(out.get_pixel(0, 0)[0] > 200, "warm boosts red");
        assert!(out.get_pixel(3, 0)[2] < 200, "warm cuts blue");
        // 对比 +1：亮更亮暗更暗（200->255 钳制，20->更低）
        let p = EditParams { contrast: 1.0, ..Default::default() };
        let out = apply_edit(img.clone(), &p).to_rgba8();
        assert_eq!(out.get_pixel(0, 0)[0], 255);
        assert!(out.get_pixel(0, 1)[1] < 20);
    }

    #[test]
    fn straighten_crops_inside_and_sanitize() {
        let big = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(100, 60, Rgba([9, 9, 9, 255])));
        let p = EditParams { straighten: 10.0, ..Default::default() };
        let out = apply_edit(big, &p);
        let (w, h) = out.dimensions();
        assert!(w < 100 && h < 60 && w > 70 && h > 40, "inscribed crop: {}x{}", w, h);
        // 钳制与归一化
        let p = EditParams {
            rotate: 100,
            exposure: 99.0,
            filter: "nope".into(),
            crop: Some(CropRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(p.rotate, 90);
        assert_eq!(p.exposure, 2.0);
        assert_eq!(p.filter, "none");
        assert!(p.crop.is_none(), "full crop normalized away");
        assert!(EditParams::from_json(Some("{}")).is_none());
        assert!(EditParams::from_json(None).is_none());
    }

    #[test]
    fn set_edit_persists_regenerates_and_restores() {
        let base = std::env::temp_dir().join(format!("picnest-edit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib.clone());
        // 真实小文件：40x20 左红右蓝 PNG
        let src = base.join("photo.png");
        let mut img = image::RgbImage::new(40, 20);
        for (x, _y, px) in img.enumerate_pixels_mut() {
            *px = if x < 20 { image::Rgb([220, 30, 30]) } else { image::Rgb([30, 30, 220]) };
        }
        img.save(&src).unwrap();
        let orig_bytes = std::fs::read(&src).unwrap();
        let mut conn = db::connect(&state).unwrap();
        let ids = db::insert_assets_batch(&mut conn, &[db::NewAsset {
            path: src.to_string_lossy().to_string(), filename: "photo.png".into(),
            format: "png".into(), kind: "image".into(), size: orig_bytes.len() as i64,
            width: 40, height: 20, duration: 0.0, taken_at: None, mtime: 1,
            sha256: None, phash: None, exif_json: "{}".into(), lat: None, lon: None,
        }]).unwrap();
        drop(conn);
        let id = ids[0];
        // 旋转 90 保存：DB 有 JSON、缩略图变竖、预览存在、原图不动
        set_asset_edit_impl(&state, id, Some(EditParams { rotate: 90, ..Default::default() })).unwrap();
        let conn = db::connect(&state).unwrap();
        let a = db::get_asset_by_id(&conn, id).unwrap().unwrap();
        assert!(a.edit_json.as_deref().unwrap().contains("\"rotate\":90"));
        drop(conn);
        assert_eq!(image::image_dimensions(crate::thumbs::small_path(&lib, id)).unwrap(), (20, 40));
        assert!(edited_preview_path(&lib, id).exists());
        assert_eq!(std::fs::read(&src).unwrap(), orig_bytes, "original untouched");
        // 还原：JSON 清空、缩略图恢复横、预览删除
        set_asset_edit_impl(&state, id, None).unwrap();
        let conn = db::connect(&state).unwrap();
        assert!(db::get_asset_by_id(&conn, id).unwrap().unwrap().edit_json.is_none());
        assert_eq!(image::image_dimensions(crate::thumbs::small_path(&lib, id)).unwrap(), (40, 20));
        assert!(!edited_preview_path(&lib, id).exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
