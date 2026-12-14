//! 图片尺寸手动探测（主解码器失败时的回退链）。
//!
//! 背景：`image::image_dimensions(path)` 按**扩展名**选解码器、不嗅探
//! 内容，PNG/WebP 等改扩展名为 .jpg 时必然失败并被误报「文件损坏」；
//! 算术编码/12-bit JPEG、文件头带垃圾字节等合法或可恢复文件，
//! image crate（zune-jpeg）也读不出尺寸，但 Windows 资源管理器能显示。
//! 这里按文件头魔数手动解析尺寸：只读头、不解像素，拿到尺寸即算
//! 导入成功，缩略图/预览解码失败另行降级占位，不误报损坏。
//!
//! 错误分类：魔数可识别但结构截断/无 SOF 等 -> Corrupt（文件损坏或
//! 不完整）；魔数不可识别 -> Unsupported（格式不受支持）。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeError {
    /// 文件头不是可识别的图片格式。
    Unsupported,
    /// 格式可识别，但结构损坏/截断，读不到尺寸。
    Corrupt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe {
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
}

fn ok(width: u32, height: u32, format: &'static str) -> Result<Probe, ProbeError> {
    if width == 0 || height == 0 {
        return Err(ProbeError::Corrupt);
    }
    Ok(Probe { width, height, format })
}

/// 探测图片尺寸（按内容魔数，不看扩展名）。
pub fn probe_dimensions(path: &Path) -> Result<Probe, ProbeError> {
    let mut file = File::open(path).map_err(|_| ProbeError::Corrupt)?;
    probe_reader(&mut file)
}

/// JPEG SOI 在文件中的偏移（正常文件为 0；文件头有垃圾/填充字节时 >0）。
/// 解码回退用：从该偏移起把字节交给 JPEG 解码器。找不到返回 None。
pub fn jpeg_soi_offset(path: &Path) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let head = read_head(&mut file, JUNK_SEARCH_LIMIT).ok()?;
    find_jpeg_soi(&head).map(|off| off as u64)
}

/// 文件头垃圾字节搜索上限：超过此范围仍找不到 SOI 视为不可识别，
/// 避免对大文件做无界扫描（回退链只在主解码失败时走）。
const JUNK_SEARCH_LIMIT: usize = 1024 * 1024;

fn read_head(file: &mut File, limit: usize) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; limit];
    let mut filled = 0;
    while filled < limit {
        match file.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    buf.truncate(filled);
    Ok(buf)
}

/// 在字节中找 JPEG SOI（FF D8 后紧跟一个标记 FF xx，xx 非 00/D8）。
fn find_jpeg_soi(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 4 {
        return None;
    }
    (0..=bytes.len() - 4).find(|&i| {
        bytes[i] == 0xFF
            && bytes[i + 1] == 0xD8
            && bytes[i + 2] == 0xFF
            && bytes[i + 3] != 0x00
            && bytes[i + 3] != 0xD8
    })
}

fn probe_reader(file: &mut File) -> Result<Probe, ProbeError> {
    let head = read_head(file, 32).map_err(|_| ProbeError::Corrupt)?;
    if head.len() < 4 {
        // 空文件/极短文件：无魔数可言，按损坏处理（有扩展名却没内容）
        return Err(ProbeError::Corrupt);
    }
    // JPEG（含 CMYK/Adobe APP14、渐进、算术编码、12-bit：SOF 段格式一致）
    if head[0] == 0xFF && head[1] == 0xD8 {
        return probe_jpeg(file, 0);
    }
    // PNG
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return probe_png(&head);
    }
    // GIF
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return probe_gif(&head);
    }
    // WebP (RIFF....WEBP)
    if head.len() >= 16 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return probe_webp(file);
    }
    // BMP
    if head.starts_with(b"BM") {
        return probe_bmp(&head);
    }
    // TIFF（小端 II*\0 / 大端 MM\0*）
    if head.starts_with(b"II\x2a\x00") || head.starts_with(b"MM\x00\x2a") {
        return probe_tiff(file, &head);
    }
    // 文件头有垃圾/填充字节的 JPEG：搜索 SOI 后再解析标记段
    let wide = read_head(file, JUNK_SEARCH_LIMIT).map_err(|_| ProbeError::Corrupt)?;
    if let Some(off) = find_jpeg_soi(&wide) {
        if off > 0 {
            return probe_jpeg(file, off as u64);
        }
    }
    Err(ProbeError::Unsupported)
}

/// JPEG：从 SOI 后逐段扫描标记，跳过 APPn/DQT/DHT/DRI 等带长度段，
/// 容忍填充 FF 与无长度标记（RSTn/TEM），找到 SOF 段读宽高。
/// SOF 标记：C0/C1/C2/C3（基线/扩展/渐进/无损）、C5/C6/C7、C9/CA/CB
/// （算术编码）、CD/CE/CF；C4=DHT、C8=JPG 保留、CC=DAC 不是 SOF。
fn probe_jpeg(file: &mut File, soi_offset: u64) -> Result<Probe, ProbeError> {
    file.seek(SeekFrom::Start(soi_offset + 2))
        .map_err(|_| ProbeError::Corrupt)?;
    let mut byte = [0u8; 1];
    // 段数上限防恶意文件死循环（正常 JPEG 头部段数远小于此）
    for _ in 0..4096 {
        // 找标记前缀 FF，跳过段间填充字节
        loop {
            if file.read(&mut byte).map_err(|_| ProbeError::Corrupt)? == 0 {
                return Err(ProbeError::Corrupt); // EOF 前无 SOF：截断
            }
            if byte[0] == 0xFF {
                break;
            }
        }
        // 标记字节：跳过连续填充 FF；FF00 是转义数据字节，不该出现在
        // 头部段区，出现即结构损坏
        let marker = loop {
            if file.read(&mut byte).map_err(|_| ProbeError::Corrupt)? == 0 {
                return Err(ProbeError::Corrupt);
            }
            if byte[0] != 0xFF {
                break byte[0];
            }
        };
        match marker {
            0x00 => return Err(ProbeError::Corrupt),
            // 无长度标记：TEM(01)、RST0-7(D0-D7)、SOI(D8) 重复出现容忍跳过
            0x01 | 0xD0..=0xD8 => continue,
            // EOI(D9)/SOS(DA)：到扫描数据/EOF 仍无 SOF，尺寸不可得
            0xD9 | 0xDA => return Err(ProbeError::Corrupt),
            // SOF：段长(2) + 精度(1) + 高(2) + 宽(2)
            0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD
            | 0xCE | 0xCF => {
                let mut seg = [0u8; 7];
                file.read_exact(&mut seg)
                    .map_err(|_| ProbeError::Corrupt)?;
                let height = u16::from_be_bytes([seg[3], seg[4]]) as u32;
                let width = u16::from_be_bytes([seg[5], seg[6]]) as u32;
                if width == 0 {
                    return Err(ProbeError::Corrupt);
                }
                if height == 0 {
                    // 高度由扫描后的 DNL 段定义（极罕见），尺寸不可预读
                    return Err(ProbeError::Unsupported);
                }
                return ok(width, height, "jpeg");
            }
            // 其余带长度段：读段长（含自身 2 字节）后跳过段体
            _ => {
                let mut len_bytes = [0u8; 2];
                file.read_exact(&mut len_bytes)
                    .map_err(|_| ProbeError::Corrupt)?;
                let seg_len = u16::from_be_bytes(len_bytes) as u64;
                if seg_len < 2 {
                    return Err(ProbeError::Corrupt);
                }
                file.seek(SeekFrom::Current((seg_len - 2) as i64))
                    .map_err(|_| ProbeError::Corrupt)?;
            }
        }
    }
    Err(ProbeError::Corrupt)
}

fn probe_png(head: &[u8]) -> Result<Probe, ProbeError> {
    // 8 签名 + 4 块长 + "IHDR" + 宽(4 BE) + 高(4 BE)
    if head.len() < 24 || &head[12..16] != b"IHDR" {
        return Err(ProbeError::Corrupt);
    }
    let width = u32::from_be_bytes([head[16], head[17], head[18], head[19]]);
    let height = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
    ok(width, height, "png")
}

fn probe_gif(head: &[u8]) -> Result<Probe, ProbeError> {
    // 6 签名 + 逻辑屏宽(2 LE) + 高(2 LE)
    if head.len() < 10 {
        return Err(ProbeError::Corrupt);
    }
    let width = u16::from_le_bytes([head[6], head[7]]) as u32;
    let height = u16::from_le_bytes([head[8], head[9]]) as u32;
    ok(width, height, "gif")
}

fn probe_webp(file: &mut File) -> Result<Probe, ProbeError> {
    // RIFF 头 12 字节 + chunk FourCC(4) + chunk 长(4) + chunk 体
    let head = read_head(file, 30).map_err(|_| ProbeError::Corrupt)?;
    if head.len() < 21 {
        return Err(ProbeError::Corrupt);
    }
    match &head[12..16] {
        // VP8 有损：3 帧标记 + 3 同步码(9D 01 2A) + 缩放/宽(2 LE 低14位)
        // + 缩放/高(2 LE 低14位)
        b"VP8 " => {
            if head.len() < 30 || head[23..26] != [0x9D, 0x01, 0x2A] {
                return Err(ProbeError::Corrupt);
            }
            let width = (u16::from_le_bytes([head[26], head[27]]) & 0x3FFF) as u32;
            let height = (u16::from_le_bytes([head[28], head[29]]) & 0x3FFF) as u32;
            ok(width, height, "webp")
        }
        // VP8L 无损：1 签名(0x2F) + 14 位(宽-1) + 14 位(高-1)，小端位流
        b"VP8L" => {
            if head.len() < 25 || head[20] != 0x2F {
                return Err(ProbeError::Corrupt);
            }
            let bits = u32::from_le_bytes([head[21], head[22], head[23], head[24]]);
            let width = (bits & 0x3FFF) + 1;
            let height = ((bits >> 14) & 0x3FFF) + 1;
            ok(width, height, "webp")
        }
        // VP8X 扩展：1 标志 + 3 保留 + 24 位(画布宽-1 LE) + 24 位(高-1)
        b"VP8X" => {
            if head.len() < 30 {
                return Err(ProbeError::Corrupt);
            }
            let width =
                u32::from_le_bytes([head[24], head[25], head[26], 0]) + 1;
            let height =
                u32::from_le_bytes([head[27], head[28], head[29], 0]) + 1;
            ok(width, height, "webp")
        }
        _ => Err(ProbeError::Corrupt),
    }
}

fn probe_bmp(head: &[u8]) -> Result<Probe, ProbeError> {
    // "BM" + 文件头 12 字节 + DIB 头长(4 LE)；>=40 为 BITMAPINFOHEADER
    // （宽/高 i32 LE，高为负表示自上而下），=12 为 BITMAPCOREHEADER(u16)
    if head.len() < 18 {
        return Err(ProbeError::Corrupt);
    }
    let dib_len = u32::from_le_bytes([head[14], head[15], head[16], head[17]]);
    if dib_len >= 40 {
        if head.len() < 26 {
            return Err(ProbeError::Corrupt);
        }
        let width = i32::from_le_bytes([head[18], head[19], head[20], head[21]]);
        let height = i32::from_le_bytes([head[22], head[23], head[24], head[25]]);
        if width <= 0 || height == 0 {
            return Err(ProbeError::Corrupt);
        }
        ok(width as u32, height.unsigned_abs(), "bmp")
    } else if dib_len == 12 {
        if head.len() < 22 {
            return Err(ProbeError::Corrupt);
        }
        let width = u16::from_le_bytes([head[18], head[19]]) as u32;
        let height = u16::from_le_bytes([head[20], head[21]]) as u32;
        ok(width, height, "bmp")
    } else {
        Err(ProbeError::Corrupt)
    }
}

fn probe_tiff(file: &mut File, head: &[u8]) -> Result<Probe, ProbeError> {
    let little = &head[0..2] == b"II";
    let u16_at = |b: &[u8]| -> u16 {
        if little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    };
    let u32_at = |b: &[u8]| -> u32 {
        if little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        }
    };
    if head.len() < 8 {
        return Err(ProbeError::Corrupt);
    }
    let ifd_offset = u32_at(&head[4..8]) as u64;
    // IFD：条目数(2) + 每条 12 字节(tag/type/count/value)；找
    // ImageWidth(256)/ImageLength(257)，type SHORT(3) 或 LONG(4)
    file.seek(SeekFrom::Start(ifd_offset))
        .map_err(|_| ProbeError::Corrupt)?;
    let mut count_bytes = [0u8; 2];
    file.read_exact(&mut count_bytes)
        .map_err(|_| ProbeError::Corrupt)?;
    let count = u16_at(&count_bytes) as usize;
    if count > 512 {
        return Err(ProbeError::Corrupt);
    }
    let (mut width, mut height) = (0u32, 0u32);
    for _ in 0..count {
        let mut entry = [0u8; 12];
        file.read_exact(&mut entry)
            .map_err(|_| ProbeError::Corrupt)?;
        let tag = u16_at(&entry[0..2]);
        if tag != 256 && tag != 257 {
            continue;
        }
        let ty = u16_at(&entry[2..4]);
        let value = match ty {
            3 => u16_at(&entry[8..10]) as u32, // SHORT 内联在 value 前 2 字节
            4 => u32_at(&entry[8..12]),
            _ => continue,
        };
        if tag == 256 {
            width = value;
        } else {
            height = value;
        }
    }
    ok(width, height, "tiff")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn probe_bytes(name: &str, bytes: &[u8]) -> Result<Probe, ProbeError> {
        // 并行测试各用独立目录，避免互相删除文件
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir()
            .join(format!("picnest-imgprobe-{}-{}", std::process::id(), seq));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let mut f = File::create(&path).unwrap();
        f.write_all(bytes).unwrap();
        drop(f);
        let result = probe_dimensions(&path);
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    /// 构造 JPEG 头：SOI + 若干段 + 指定 SOF 标记/精度/分量数。
    fn jpeg_head(sof: u8, precision: u8, components: u8, width: u16, height: u16) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8];
        // APP0 JFIF
        b.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        b.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        // SOF：段长 = 8 + 3*分量数
        let seg_len = 8 + 3 * components as u16;
        b.extend_from_slice(&[0xFF, sof]);
        b.extend_from_slice(&seg_len.to_be_bytes());
        b.push(precision);
        b.extend_from_slice(&height.to_be_bytes());
        b.extend_from_slice(&width.to_be_bytes());
        b.push(components);
        for i in 0..components {
            b.extend_from_slice(&[i + 1, 0x11, 0]);
        }
        b.extend_from_slice(&[0xFF, 0xD9]);
        b
    }

    #[test]
    fn jpeg_variants_dimensions() {
        // 基线 / 渐进(SOF2) / 算术编码(SOF9) / 无损(SOF3)
        for sof in [0xC0u8, 0xC2, 0xC9, 0xC3, 0xCD] {
            let p = probe_bytes("a.jpg", &jpeg_head(sof, 8, 3, 150, 100)).unwrap();
            assert_eq!((p.width, p.height, p.format), (150, 100, "jpeg"), "SOF {:#x}", sof);
        }
        // 12-bit 精度
        let p = probe_bytes("a.jpg", &jpeg_head(0xC0, 12, 1, 640, 480)).unwrap();
        assert_eq!((p.width, p.height), (640, 480));
        // CMYK 4 分量 + Adobe APP14（transform=2）
        let mut cmyk = vec![0xFF, 0xD8, 0xFF, 0xEE, 0x00, 0x0E];
        cmyk.extend_from_slice(b"Adobe");
        cmyk.extend_from_slice(&[0x00, 0x64, 0x00, 0x00, 0x00, 0x00, 0x02]);
        cmyk.extend_from_slice(&jpeg_head(0xC0, 8, 4, 150, 150)[2..]);
        let p = probe_bytes("cmyk.jpg", &cmyk).unwrap();
        assert_eq!((p.width, p.height), (150, 150));
    }

    #[test]
    fn jpeg_big_app_segments_and_padding() {
        // 大 EXIF APP1（约 60KB）+ 多个 APPn/DQT 段后 SOF 靠后；
        // 段间填充 FF 与 RST 标记容忍
        let mut b = vec![0xFF, 0xD8];
        let payload = vec![0u8; 60000];
        b.extend_from_slice(&[0xFF, 0xE1]);
        b.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        b.extend_from_slice(&payload);
        b.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xDB, 0x00, 0x43]); // 填充 FF + DQT
        b.extend_from_slice(&[0u8; 65]);
        b.extend_from_slice(&[0xFF, 0xD0]); // RST0 无长度标记
        b.extend_from_slice(&jpeg_head(0xC0, 8, 3, 320, 240)[2..]);
        let p = probe_bytes("big.jpg", &b).unwrap();
        assert_eq!((p.width, p.height), (320, 240));
    }

    #[test]
    fn jpeg_junk_prefix_and_truncated() {
        let mut junk = vec![0u8; 100];
        junk.extend_from_slice(&jpeg_head(0xC0, 8, 3, 150, 150));
        let p = probe_bytes("junk.jpg", &junk).unwrap();
        assert_eq!((p.width, p.height), (150, 150));
        // 截断：只有 SOI+APP0，无 SOF
        let truncated = &jpeg_head(0xC0, 8, 3, 150, 150)[..20];
        assert_eq!(probe_bytes("t.jpg", truncated), Err(ProbeError::Corrupt));
        // SOS 前无 SOF
        assert_eq!(
            probe_bytes("t.jpg", &[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x08, 1, 1, 0, 0, 63, 0]),
            Err(ProbeError::Corrupt)
        );
        // 空文件
        assert_eq!(probe_bytes("t.jpg", &[]), Err(ProbeError::Corrupt));
        // 未知魔数（文本改名 .jpg）
        assert_eq!(
            probe_bytes("t.jpg", b"hello world, not an image at all"),
            Err(ProbeError::Unsupported)
        );
    }

    #[test]
    fn png_gif_bmp_dimensions() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&150u32.to_be_bytes());
        png.extend_from_slice(&90u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        let p = probe_bytes("a.jpg", &png).unwrap(); // 改扩展名靠魔数
        assert_eq!((p.width, p.height, p.format), (150, 90, "png"));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&150u16.to_le_bytes());
        gif.extend_from_slice(&150u16.to_le_bytes());
        gif.extend_from_slice(&[0x81, 0, 0]);
        let p = probe_bytes("a.jpg", &gif).unwrap();
        assert_eq!((p.width, p.height, p.format), (150, 150, "gif"));

        // BMP BITMAPINFOHEADER，高为负（自上而下）
        let mut bmp = vec![0u8; 54];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&150i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-150i32).to_le_bytes());
        let p = probe_bytes("a.jpg", &bmp).unwrap();
        assert_eq!((p.width, p.height, p.format), (150, 150, "bmp"));
    }

    #[test]
    fn webp_variants_dimensions() {
        let riff = |fourcc: &[u8; 4], body: &[u8]| -> Vec<u8> {
            let mut b = b"RIFF".to_vec();
            b.extend_from_slice(&((4 + 8 + body.len()) as u32).to_le_bytes());
            b.extend_from_slice(b"WEBP");
            b.extend_from_slice(fourcc);
            b.extend_from_slice(&(body.len() as u32).to_le_bytes());
            b.extend_from_slice(body);
            b
        };
        // VP8 有损 150x100
        let mut vp8 = vec![0u8; 10];
        vp8[3..6].copy_from_slice(&[0x9D, 0x01, 0x2A]);
        vp8[6..8].copy_from_slice(&150u16.to_le_bytes());
        vp8[8..10].copy_from_slice(&100u16.to_le_bytes());
        let p = probe_bytes("a.jpg", &riff(b"VP8 ", &vp8)).unwrap();
        assert_eq!((p.width, p.height, p.format), (150, 100, "webp"));
        // VP8L 无损 150x100：签名 + 14位(宽-1) + 14位(高-1)
        let bits: u32 = (149) | (99 << 14);
        let mut vp8l = vec![0x2F];
        vp8l.extend_from_slice(&bits.to_le_bytes());
        let p = probe_bytes("a.jpg", &riff(b"VP8L", &vp8l)).unwrap();
        assert_eq!((p.width, p.height), (150, 100));
        // VP8X 扩展画布 150x100
        let mut vp8x = vec![0u8; 10];
        vp8x[4..7].copy_from_slice(&149u32.to_le_bytes()[..3]);
        vp8x[7..10].copy_from_slice(&99u32.to_le_bytes()[..3]);
        let p = probe_bytes("a.jpg", &riff(b"VP8X", &vp8x)).unwrap();
        assert_eq!((p.width, p.height), (150, 100));
    }

    #[test]
    fn tiff_dimensions_both_endians() {
        // 小端：II, 42, IFD@8；条目 Width LONG=150 / Length SHORT=100
        let mut t = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        t.extend_from_slice(&2u16.to_le_bytes());
        t.extend_from_slice(&256u16.to_le_bytes());
        t.extend_from_slice(&4u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&150u32.to_le_bytes());
        t.extend_from_slice(&257u16.to_le_bytes());
        t.extend_from_slice(&3u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&100u16.to_le_bytes());
        t.extend_from_slice(&[0, 0]);
        t.extend_from_slice(&0u32.to_le_bytes());
        let p = probe_bytes("a.jpg", &t).unwrap();
        assert_eq!((p.width, p.height, p.format), (150, 100, "tiff"));
        // 大端：MM, 42, IFD@8；Width SHORT=150 / Length LONG=100
        let mut t = b"MM\x00\x2a\x00\x00\x00\x08".to_vec();
        t.extend_from_slice(&2u16.to_be_bytes());
        t.extend_from_slice(&256u16.to_be_bytes());
        t.extend_from_slice(&3u16.to_be_bytes());
        t.extend_from_slice(&1u32.to_be_bytes());
        t.extend_from_slice(&150u16.to_be_bytes());
        t.extend_from_slice(&[0, 0]);
        t.extend_from_slice(&257u16.to_be_bytes());
        t.extend_from_slice(&4u16.to_be_bytes());
        t.extend_from_slice(&1u32.to_be_bytes());
        t.extend_from_slice(&100u32.to_be_bytes());
        t.extend_from_slice(&0u32.to_be_bytes());
        let p = probe_bytes("a.jpg", &t).unwrap();
        assert_eq!((p.width, p.height), (150, 100));
    }
}
