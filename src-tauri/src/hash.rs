//! 文件指纹：SHA256 + pHash（64 bit）。
//!
//! pHash 实现：32x32 灰度图 -> DCT-II -> 取左上 8x8 低频（去掉 DC 分量）
//! 与中位数比较得到 64 bit。返回 16 位 hex 字符串。

use image::DynamicImage;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// 流式计算文件 SHA256（64KB 分块，大文件不占内存）。
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// 对已解码图像计算 pHash，返回 16 字符 hex。
pub fn phash_from_image(img: &DynamicImage) -> String {
    // 32x32 灰度
    let gray = img.to_luma8();
    let small = image::imageops::resize(&gray, 32, 32, image::imageops::FilterType::Triangle);
    let mut vals = [[0f64; 32]; 32];
    for y in 0..32 {
        for x in 0..32 {
            vals[y][x] = small.get_pixel(x as u32, y as u32)[0] as f64;
        }
    }
    let dct = dct_2d(&vals);
    // 左上 8x8，去掉 DC (0,0)，共 63 个系数；用中位数做阈值
    let mut coeffs: Vec<f64> = Vec::with_capacity(63);
    for y in 0..8 {
        for x in 0..8 {
            if x == 0 && y == 0 {
                continue;
            }
            coeffs.push(dct[y][x]);
        }
    }
    let mut sorted = coeffs.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    let mut hash: u64 = 0;
    for (i, c) in coeffs.iter().enumerate() {
        if *c > median {
            hash |= 1u64 << (63 - i);
        }
    }
    format!("{:016x}", hash)
}

/// 直接对图片文件算 pHash；解码失败返回 None（调用方优雅降级）。
/// 先按 EXIF Orientation 摆正：同一照片旋转标记不同时 pHash 一致，
/// 近似去重不会因方向标记漏检。
pub fn phash_file(path: &Path) -> Option<String> {
    crate::orientation::decode_oriented(path)
        .ok()
        .map(|img| phash_from_image(&img))
}

/// 朴素 DCT-II（32x32，扫描时每张图一次，足够快）。
fn dct_2d(input: &[[f64; 32]; 32]) -> [[f64; 32]; 32] {
    let n = 32usize;
    let mut cos = [[0f64; 32]; 32];
    for u in 0..n {
        for x in 0..n {
            cos[u][x] = ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / (2.0 * n as f64))
                .cos();
        }
    }
    // 先对行做 DCT，再对列做 DCT
    let mut tmp = [[0f64; 32]; 32];
    for y in 0..n {
        for u in 0..n {
            let mut sum = 0f64;
            for x in 0..n {
                sum += input[y][x] * cos[u][x];
            }
            let cu = if u == 0 { (1.0 / n as f64).sqrt() } else { (2.0 / n as f64).sqrt() };
            tmp[y][u] = cu * sum;
        }
    }
    let mut out = [[0f64; 32]; 32];
    for u in 0..n {
        for v in 0..n {
            let mut sum = 0f64;
            for y in 0..n {
                sum += tmp[y][u] * cos[v][y];
            }
            let cv = if v == 0 { (1.0 / n as f64).sqrt() } else { (2.0 / n as f64).sqrt() };
            out[v][u] = cv * sum;
        }
    }
    out
}

/// 两个 64bit pHash 的汉明距离。
pub fn hamming_distance_u64(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// 两个 hex pHash 的汉明距离；解析失败返回 64（最大距离）。
pub fn hamming_distance_hex(a: &str, b: &str) -> u32 {
    match (
        u64::from_str_radix(a.trim(), 16),
        u64::from_str_radix(b.trim(), 16),
    ) {
        (Ok(x), Ok(y)) => hamming_distance_u64(x, y),
        _ => 64,
    }
}

/// 0..1 相似度：1 - 汉明距离/64。
pub fn phash_similarity(a: &str, b: &str) -> f64 {
    1.0 - hamming_distance_hex(a, b) as f64 / 64.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hamming_distance_known_values() {
        assert_eq!(hamming_distance_u64(0, 0), 0);
        assert_eq!(hamming_distance_u64(0, u64::MAX), 64);
        assert_eq!(hamming_distance_u64(0b1010, 0b1000), 1);
        assert_eq!(hamming_distance_hex("0000000000000000", "ffffffffffffffff"), 64);
        assert_eq!(hamming_distance_hex("aaaaaaaaaaaaaaaa", "aaaaaaaaaaaaaaaa"), 0);
        // 单 bit 翻转
        assert_eq!(hamming_distance_hex("0000000000000001", "0000000000000000"), 1);
        // 非法 hex -> 最大距离
        assert_eq!(hamming_distance_hex("not-a-hash", "0000000000000000"), 64);
    }

    #[test]
    fn phash_is_stable_and_64bit_hex() {
        let img = DynamicImage::new_rgb8(64, 64);
        let h1 = phash_from_image(&img);
        let h2 = phash_from_image(&img);
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 16);
        assert!(u64::from_str_radix(&h1, 16).is_ok());
    }

    #[test]
    fn phash_similarity_bounds() {
        assert!((phash_similarity("0000000000000000", "0000000000000000") - 1.0).abs() < 1e-9);
        assert!((phash_similarity("0000000000000000", "ffffffffffffffff") - 0.0).abs() < 1e-9);
    }
}
