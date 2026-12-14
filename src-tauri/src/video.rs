//! 视频：ffprobe 取时长/宽高，ffmpeg 抽帧做缩略图与关键帧 pHash。
//!
//! ffprobe/ffmpeg 不可用或解析失败时优雅降级：duration=0、宽高 0，
//! 调用方把错误写进扫描 errors，不中断整批导入。

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct VideoMeta {
    pub width: i64,
    pub height: i64,
    pub duration: f64,
}

#[derive(Deserialize)]
struct FfprobeOut {
    streams: Option<Vec<FfprobeStream>>,
    format: Option<FfprobeFormat>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    width: Option<i64>,
    height: Option<i64>,
    codec_type: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
}

/// ffprobe 取视频元数据；失败返回 Err(原因字符串)。
pub fn probe(path: &Path) -> Result<VideoMeta, String> {
    let out = crate::proc::command("ffprobe")
        .args([
            "-v", "quiet",
            "-print_format", "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("ffprobe 启动失败: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe 退出码 {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let parsed: FfprobeOut = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("ffprobe JSON 解析失败: {}", e))?;
    let mut meta = VideoMeta::default();
    if let Some(streams) = parsed.streams {
        if let Some(v) = streams
            .iter()
            .find(|s| s.codec_type.as_deref() == Some("video"))
            .or_else(|| streams.first())
        {
            meta.width = v.width.unwrap_or(0);
            meta.height = v.height.unwrap_or(0);
        }
    }
    if let Some(fmt) = parsed.format {
        if let Some(d) = fmt.duration {
            meta.duration = d.parse::<f64>().unwrap_or(0.0);
        }
    }
    Ok(meta)
}

/// ffmpeg 抽一帧到 out（JPEG）。seconds 为取帧时间点。
pub fn extract_frame(path: &Path, seconds: f64, out: &Path) -> Result<(), String> {
    if let Some(parent) = out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let status = crate::proc::command("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-ss", &format!("{}", seconds),
            "-i",
        ])
        .arg(path)
        .args(["-frames:v", "1", "-q:v", "4"])
        .arg(out)
        .status()
        .map_err(|e| format!("ffmpeg 启动失败: {}", e))?;
    if !status.success() {
        return Err(format!("ffmpeg 抽帧失败，退出码 {:?}", status.code()));
    }
    if !out.exists() {
        return Err("ffmpeg 未生成帧文件".to_string());
    }
    Ok(())
}

/// 关键帧 pHash：首帧与中间帧各算一个，返回 (首帧 phash, 中间帧 phash)。
/// 任一帧失败则该项为 None；两帧都失败返回 (None, None)。
pub fn keyframe_phashes(path: &Path, duration: f64) -> (Option<String>, Option<String>) {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!(
        "picnest-frame-{}-{}-{}",
        std::process::id(),
        seq,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&tmp);
    let first = tmp.join("first.jpg");
    let mid = tmp.join("mid.jpg");
    let first_phash = extract_frame(path, 0.5, &first)
        .ok()
        .and_then(|_| crate::hash::phash_file(&first));
    let mid_t = if duration > 2.0 { duration / 2.0 } else { 1.0 };
    let mid_phash = extract_frame(path, mid_t, &mid)
        .ok()
        .and_then(|_| crate::hash::phash_file(&mid));
    let _ = std::fs::remove_dir_all(&tmp);
    (first_phash, mid_phash)
}

/// 首帧缩略图源文件路径（供 thumbs.rs 使用）：抽到库 thumbs/tmp 下。
pub fn first_frame_jpeg(path: &Path, library_dir: &Path) -> Result<PathBuf, String> {
    let tmp_dir = library_dir.join("thumbs").join("tmp");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let out = tmp_dir.join(format!(
        "vf-{}.jpg",
        crate::hash::sha256_file(path)
            .map(|h| h[..16].to_string())
            .unwrap_or_else(|_| format!("{}", std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)))
    ));
    extract_frame(path, 0.5, &out)?;
    Ok(out)
}
