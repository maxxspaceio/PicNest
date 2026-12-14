//! EXIF Orientation 处理：手机照片常以横向像素存储、靠 Orientation 标记
//! 显示方向。不处理时缩略图/大图预览会躺倒，入库宽高也是存储尺寸而非
//! 显示尺寸（全景判定、网格宽高比都会错）。
//!
//! 约定：assets.width/height 一律存**显示尺寸**（orientation 5..=8 时宽高
//! 互换）；缩略图与 pHash 都基于摆正后的图像。
//!
//! HEIC/HEIF 例外：heifer 解码时已应用容器内的 clap/irot/imir 变换，
//! 返回的就是显示方向像素与显示尺寸；HEIF 内的 EXIF Orientation 仅供
//! 参考（heifer 文档明确），再叠加 EXIF 旋转会双重旋转。故 HEIF 路径
//! 一律不再做 EXIF 摆正/宽高互换。

use image::DynamicImage;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::Once;

/// 解码像素数上限（防恶意/损坏大图 OOM）：1 亿像素覆盖 48MP 手机与
/// 100MP 中画幅；RGBA8 约 400MB，再叠加 image crate 默认 512MiB
/// max_alloc 与缩略图并行，超限明确报错走降级占位，不硬解。
pub const MAX_DECODE_PIXELS: u64 = 100_000_000;

/// 注册 heifer 的 image crate decoder hook（幂等，进程内只注册一次）：
/// 注册后全链路 `image::ImageReader`（缩略图/pHash/AI 预处理/OCR/语义/
/// 人脸）都能直接解 HEIC/HEIF。app 启动（lib::run）调用一次，
/// decode_oriented / image_display_dimensions 也会兜底调用，
/// 保证 watcher/索引队列等入口不依赖调用顺序。
/// max_threads=4：缩略图已有 rayon 外层并行，HEIC grid 内层再全核
/// 并行会过度订阅；单图 AI 预处理 4 线程也足够。
pub fn ensure_heic_decoder() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        heifer::image_crate::register_image_decoder_hooks_with_options(
            heifer::Options::new()
                .with_max_pixels(MAX_DECODE_PIXELS)
                .with_max_threads(4),
        );
    });
}

/// 是否 HEIF 容器（按 ftyp major/compatible brand 嗅探内容，不只看
/// 扩展名：改名文件也判得对）。读不到文件时退回扩展名判断。
pub fn is_heif_file(path: &Path) -> bool {
    const BRANDS: &[[u8; 4]] = &[
        *b"heic", *b"heix", *b"heim", *b"heis", *b"hevc", *b"hevx", *b"mif1", *b"mif2",
        *b"msf1",
    ];
    if let Ok(mut f) = File::open(path) {
        let mut head = [0u8; 64];
        if let Ok(n) = f.read(&mut head) {
            if n >= 12 && &head[4..8] == b"ftyp" {
                let box_size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
                let end = box_size.clamp(12, n);
                // major brand 在 8..12，compatible brands 从 16 起每 4 字节一个
                let mut off = 8;
                while off + 4 <= end {
                    if BRANDS.contains(&[head[off], head[off + 1], head[off + 2], head[off + 3]]) {
                        return true;
                    }
                    off += 4;
                    if off == 12 {
                        off = 16; // 跳过 minor_version
                    }
                }
                return false;
            }
        }
    }
    matches!(
        path.extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .as_deref(),
        Some("heic" | "heif" | "hif")
    )
}

/// 像素数是否超解码上限。
pub fn exceeds_decode_limit(width: u32, height: u32) -> bool {
    u64::from(width).saturating_mul(u64::from(height)) > MAX_DECODE_PIXELS
}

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

/// 读取显示尺寸（只读容器头、不解像素；入库用）。
pub fn image_display_dimensions(path: &Path) -> Option<(u32, u32)> {
    image_dimensions_detailed(path).ok()
}

/// 同上，但失败时区分「格式不受支持」与「文件损坏或不完整」，
/// 供导入警告给出准确文案。
///
/// 回退链（任一成功即返回，不误报损坏）：
/// 1. image crate 按**内容嗅探**格式读头（旧实现用
///    `image::image_dimensions`，它按扩展名选解码器，PNG/WebP 改名
///    .jpg 必失败——Maxx 实机反馈的误报即此类）；
/// 2. imgprobe 按魔数手动解析文件头（算术编码/12-bit JPEG、文件头
///    垃圾字节、SOF 靠后等主解码器读不出的合法文件）。
/// HEIF：heifer hook 返回的已是 irot/imir 后的显示尺寸，不再互换；
/// hook 因超像素上限拒绝时用 heifer::read_info 兜底拿尺寸（仍入库，
/// 解码阶段再明确报超限）；HEIF 读头全失败按损坏处理。
/// 其它格式：存储尺寸按 EXIF Orientation 互换为显示尺寸。
pub fn image_dimensions_detailed(
    path: &Path,
) -> Result<(u32, u32), crate::imgprobe::ProbeError> {
    ensure_heic_decoder();
    if is_heif_file(path) {
        if let Ok(dims) = guessed_dimensions(path) {
            return Ok(dims);
        }
        // 超限/hook 拒绝：读容器头兜底（文件过大则放弃，避免整读入内存）
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
        if size <= 256 * 1024 * 1024 {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(info) = heifer::read_info(&bytes) {
                    if info.width > 0 && info.height > 0 {
                        return Ok((info.width, info.height));
                    }
                }
            }
        }
        return Err(crate::imgprobe::ProbeError::Corrupt);
    }
    if let Ok((w, h)) = guessed_dimensions(path) {
        return Ok(display_dimensions(w, h, read_orientation(path)));
    }
    let probe = crate::imgprobe::probe_dimensions(path)?;
    Ok(display_dimensions(
        probe.width,
        probe.height,
        read_orientation(path),
    ))
}

/// image crate 按内容魔数嗅探格式后只读头拿尺寸。
fn guessed_dimensions(path: &Path) -> Result<(u32, u32), String> {
    let dims = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| e.to_string())?;
    if dims.0 == 0 || dims.1 == 0 {
        return Err("尺寸为 0".to_string());
    }
    Ok(dims)
}

/// 解码图片并按 EXIF Orientation 摆正（缩略图/pHash 共用）。
/// HEIC/HEIF 由 heifer 解码且已应用 irot/imir，不再叠加 EXIF 旋转
/// （防双重旋转）。解码前先读头查像素上限，超限/失败明确报错，
/// 调用方降级占位（无缩略图 + 查看器系统查看器入口）。
pub fn decode_oriented(path: &Path) -> Result<DynamicImage, String> {
    ensure_heic_decoder();
    let heif = is_heif_file(path);
    let label = if heif { "HEIC/HEIF " } else { "" };
    // 先读头拿尺寸查上限（heifer 只解析容器头，不解像素；超限 HEIC
    // hook 读头即拒绝，image_display_dimensions 有 read_info 兜底）
    if let Some((w, h)) = image_display_dimensions(path) {
        if exceeds_decode_limit(w, h) {
            return Err(format!(
                "{}图片像素数超限: {}x{} = {} 像素 > 上限 {}，已降级占位（可用系统查看器打开原图）",
                label,
                w,
                h,
                u64::from(w) * u64::from(h),
                MAX_DECODE_PIXELS
            ));
        }
    }
    let decoded = image::ImageReader::open(path)
        .map_err(|e| e.to_string())
        .and_then(|r| r.with_guessed_format().map_err(|e| e.to_string()))
        .and_then(|r| r.decode().map_err(|e| e.to_string()));
    let img = match decoded {
        Ok(img) => img,
        Err(e) => {
            // 备用解码：文件头有垃圾/填充字节的 JPEG，内容嗅探认不出
            // 格式，从 SOI 偏移处截取字节流再喂 JPEG 解码器。
            match decode_jpeg_from_soi(path) {
                Some(img) => img,
                None => {
                    return Err(format!(
                        "{}解码失败: {}（已降级占位，可用系统查看器打开原图）",
                        label, e
                    ))
                }
            }
        }
    };
    if heif {
        Ok(img)
    } else {
        Ok(apply_orientation(img, read_orientation(path)))
    }
}

/// 文件头垃圾字节 JPEG 的备用解码：定位 SOI 后从该偏移解码。
/// SOI 在 0 处说明不是此类问题（主解码已试过），直接放弃；
/// 文件过大不整读入内存。
fn decode_jpeg_from_soi(path: &Path) -> Option<DynamicImage> {
    let offset = crate::imgprobe::jpeg_soi_offset(path)?;
    if offset == 0 {
        return None;
    }
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
    if size > 256 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let cursor = std::io::Cursor::new(&bytes[offset as usize..]);
    image::ImageReader::with_format(cursor, image::ImageFormat::Jpeg)
        .decode()
        .ok()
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

    #[test]
    fn heif_brand_sniffing_and_pixel_limit() {
        let dir = std::env::temp_dir().join(format!("picnest-heif-sniff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // ftyp: size=24, major=mif1, minor=0, compatible=[mif1, heic]
        let mut heic = Vec::new();
        heic.extend_from_slice(&24u32.to_be_bytes());
        heic.extend_from_slice(b"ftypmif1");
        heic.extend_from_slice(&0u32.to_be_bytes());
        heic.extend_from_slice(b"mif1heic");
        let p = dir.join("photo.bin"); // 扩展名无关，靠内容嗅探
        std::fs::write(&p, &heic).unwrap();
        assert!(is_heif_file(&p));
        // MP4 ftyp 不是 HEIF
        let mut mp4 = Vec::new();
        mp4.extend_from_slice(&24u32.to_be_bytes());
        mp4.extend_from_slice(b"ftypisom");
        mp4.extend_from_slice(&0u32.to_be_bytes());
        mp4.extend_from_slice(b"isomiso2");
        let p = dir.join("clip.heic"); // 内容优先于扩展名
        std::fs::write(&p, &mp4).unwrap();
        assert!(!is_heif_file(&p));
        // JPEG 内容不是 HEIF；不存在的文件退回扩展名
        let p = dir.join("a.jpg");
        left_red_right_blue().save(&p).unwrap();
        assert!(!is_heif_file(&p));
        assert!(is_heif_file(&dir.join("missing.heic")));
        assert!(!is_heif_file(&dir.join("missing.jpg")));
        // 像素上限边界：48MP 通过，>100MP 拒绝
        assert!(!exceeds_decode_limit(8064, 6048));
        assert!(!exceeds_decode_limit(10000, 10000));
        assert!(exceeds_decode_limit(10001, 10000));
        assert!(exceeds_decode_limit(u32::MAX, u32::MAX));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_heic_decode_fails_with_clear_error() {
        let dir = std::env::temp_dir().join(format!("picnest-heic-corrupt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut bad = Vec::new();
        bad.extend_from_slice(&24u32.to_be_bytes());
        bad.extend_from_slice(b"ftypheic");
        bad.extend_from_slice(&0u32.to_be_bytes());
        bad.extend_from_slice(b"mif1heic");
        bad.extend_from_slice(&[0xFF; 256]);
        let p = dir.join("bad.heic");
        std::fs::write(&p, &bad).unwrap();
        assert!(is_heif_file(&p));
        assert_eq!(image_display_dimensions(&p), None);
        let err = decode_oriented(&p).unwrap_err();
        assert!(err.contains("HEIC/HEIF"), "error should identify HEIC: {}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 真实 HEIC 样本集成测试（样本不进仓库）：
    /// PICNEST_HEIC_SAMPLE=/path/sample.heic cargo test --lib heic_sample -- --ignored --nocapture
    #[test]
    #[ignore]
    fn heic_sample_decode_dimensions_and_timing() {
        let sample = std::env::var("PICNEST_HEIC_SAMPLE")
            .expect("set PICNEST_HEIC_SAMPLE to a real .heic file");
        let path = Path::new(&sample);
        assert!(is_heif_file(path));
        let dims = image_display_dimensions(path).expect("HEIC dimensions");
        println!("HEIC display dimensions: {}x{}", dims.0, dims.1);
        let t = std::time::Instant::now();
        let img = decode_oriented(path).expect("HEIC decode");
        println!("HEIC decode_oriented: {:?}, {}x{}", t.elapsed(), img.width(), img.height());
        assert_eq!((img.width(), img.height()), dims);
        // AI/OCR/语义预处理的读图方式：裸 ImageReader 也必须能解（hook）
        ensure_heic_decoder();
        let t = std::time::Instant::now();
        let img2 = image::ImageReader::open(path)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .decode()
            .expect("ImageReader HEIC decode");
        println!("HEIC ImageReader decode: {:?}", t.elapsed());
        assert_eq!((img2.width(), img2.height()), dims);
        // pHash 链路
        assert!(crate::hash::phash_file(path).is_some());
    }
}
