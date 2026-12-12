//! EXIF Orientation 处理：手机照片常以横向像素存储、靠 Orientation 标记
//! 显示方向。不处理时缩略图/大图预览会躺倒，入库宽高也是存储尺寸而非
//! 显示尺寸（全景判定、网格宽高比都会错）。
//!
//! 约定：assets.width/height 一律存**显示尺寸**（orientation 5..=8 时宽高
//! 互换）；缩略图与 pHash 都基于摆正后的图像。

use image::DynamicImage;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

/// 读取 EXIF Orientation（1..=8）；无 EXIF/无该字段/解析失败返回 1（正常）。
pub fn read_orientation(path: &Path) -> u16 {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return 1,
    };
    let mut reader = BufReader::new(file);
    let exif = match exif::Reader::new().read_from_container(&mut reader) {
        Ok(e) => e,
        Err(_) => return 1,
    };
    match exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY) {
        Some(field) => field
            .value
            .get_uint(0)
            .filter(|v| (1..=8).contains(v))
            .map(|v| v as u16)
            .unwrap_or(1),
        None => 1,
    }
}

/// orientation 是否使显示宽高互换（5/6/7/8 为竖向显示）。
pub fn swaps_dimensions(orientation: u16) -> bool {
    matches!(orientation, 5..=8)
}

/// 存储尺寸 -> 显示尺寸。
pub fn display_dimensions(width: u32, height: u32, orientation: u16) -> (u32, u32) {
    if swaps_dimensions(orientation) {
        (height, width)
    } else {
        (width, height)
    }
}

/// 按 EXIF Orientation 把存储图像摆正为显示方向。
/// 1 正常 / 2 水平镜像 / 3 旋转180 / 4 垂直镜像 /
/// 5 主对角转置 / 6 顺时针90 / 7 副对角转置 / 8 逆时针90。
pub fn apply_orientation(img: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        // 转置：存储 (x,y) -> 显示 (y,x)
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        // 副对角转置：存储 (x,y) -> 显示 (H-1-y, W-1-x)
        7 => img.rotate90().flipv(),
        8 => img.rotate270(),
        _ => img,
    }
}

/// 解码图片并按 EXIF Orientation 摆正（缩略图/pHash 共用）。
pub fn decode_oriented(path: &Path) -> Result<DynamicImage, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    Ok(apply_orientation(img, read_orientation(path)))
}

#[cfg(test)]
pub(crate) mod test_support {
    /// 构造带指定 EXIF Orientation 的 JPEG 字节：在 image crate 编码的
    /// JPEG 的 SOI 后插入 APP1(Exif) 段（小端 TIFF，单条 Orientation）。
    pub fn jpeg_with_orientation(img: &image::RgbImage, orientation: u16) -> Vec<u8> {
        let mut jpeg: Vec<u8> = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .expect("encode jpeg");
        assert_eq!(&jpeg[0..2], &[0xFF, 0xD8], "JPEG SOI");
        // TIFF: "II" 42 IFD偏移=8 | IFD: 条目数=1, (tag=0x0112, type=SHORT,
        // count=1, value=orientation+填充), 下一IFD=0
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut app1: Vec<u8> = Vec::new();
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);
        let seg_len = (app1.len() + 2) as u16; // 长度字段含自身 2 字节
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(&jpeg[0..2]);
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&seg_len.to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    /// 40x20 左红右蓝测试图（JPEG 压缩后取远离分界的像素仍可判色）。
    pub fn left_red_right_blue() -> image::RgbImage {
        let mut img = image::RgbImage::new(40, 20);
        for (x, _y, px) in img.enumerate_pixels_mut() {
            *px = if x < 20 {
                image::Rgb([220, 30, 30])
            } else {
                image::Rgb([30, 30, 220])
            };
        }
        img
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn is_red(img: &DynamicImage, x: u32, y: u32) -> bool {
        let px = img.to_rgb8();
        let p = px.get_pixel(x, y);
        p[0] > 150 && p[2] < 100
    }

    #[test]
    fn orientation_1_3_6_8_transform_and_dimensions() {
        // 存储 40x20 左红右蓝
        let base = DynamicImage::ImageRgb8(left_red_right_blue());
        // 1: 不变，左红
        let img = apply_orientation(base.clone(), 1);
        assert_eq!((img.width(), img.height()), (40, 20));
        assert!(is_red(&img, 5, 10) && !is_red(&img, 35, 10));
        // 3: 旋转180，右红，尺寸不变
        let img = apply_orientation(base.clone(), 3);
        assert_eq!((img.width(), img.height()), (40, 20));
        assert!(!is_red(&img, 5, 10) && is_red(&img, 35, 10));
        // 6: 顺时针90，尺寸互换，存储左半 -> 显示上半红
        let img = apply_orientation(base.clone(), 6);
        assert_eq!((img.width(), img.height()), (20, 40));
        assert!(is_red(&img, 10, 5) && !is_red(&img, 10, 35));
        // 8: 逆时针90，尺寸互换，存储左半 -> 显示下半红
        let img = apply_orientation(base.clone(), 8);
        assert_eq!((img.width(), img.height()), (20, 40));
        assert!(!is_red(&img, 10, 5) && is_red(&img, 10, 35));
        // 2/4/5/7 尺寸规则
        assert_eq!(display_dimensions(40, 20, 2), (40, 20));
        assert_eq!(display_dimensions(40, 20, 4), (40, 20));
        assert_eq!(display_dimensions(40, 20, 5), (20, 40));
        assert_eq!(display_dimensions(40, 20, 7), (20, 40));
        assert_eq!(display_dimensions(40, 20, 0), (40, 20));
        assert_eq!(display_dimensions(40, 20, 9), (40, 20));
    }

    #[test]
    fn read_orientation_from_jpeg_exif() {
        let dir = std::env::temp_dir().join(format!("picnest-orient-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for o in [1u16, 3, 6, 8] {
            let path = dir.join(format!("o{}.jpg", o));
            std::fs::write(&path, jpeg_with_orientation(&left_red_right_blue(), o)).unwrap();
            assert_eq!(read_orientation(&path), o);
            // decode_oriented 一并摆正
            let img = decode_oriented(&path).unwrap();
            let expect = display_dimensions(40, 20, o);
            assert_eq!((img.width(), img.height()), expect, "orientation {}", o);
        }
        // 无 EXIF 的普通 JPEG/PNG -> 1
        let plain = dir.join("plain.jpg");
        left_red_right_blue().save(&plain).unwrap();
        assert_eq!(read_orientation(&plain), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
