//! OCR 文字搜索：PP-OCRv4 mobile（DBNet 检测 + CRNN/CTC 识别）ONNX 本地推理。
//!
//! 选型依据：
//! - PP-OCRv4 中文 mobile 模型是 RapidOCR/PaddleOCR 的标准中文 OCR 组合，
//!   检测 4.7MB + 识别 10.8MB + 字典 26KB，体积小、CPU 可跑、中文+英文+数字覆盖。
//! - 模型不进安装包：设置页按需下载到 models/（来源 HuggingFace webnn/PP-OCRv4-ONNX，
//!   为 PaddleOCR 官方模型的 ONNX 转换）。模型缺失时如实返回 model_missing，绝不编造文字。
//! - 管线：检测概率图 -> 阈值 0.3 -> 连通域取文本行框 -> unclip 外扩 ->
//!   原图裁切 -> 识别（高 48）-> CTC 贪心解码。已用真实模型对中文测试图验证。
//!
//! 隐私：识别文本入库前脱敏——连续数字串（含空格/连字符分组的卡号）长度 >= 9 时
//! 只保留前 4 位与后 4 位，中间以 * 代替；完整银行卡号/身份证号不进索引。

use crate::db;
use crate::AppState;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const OCR_DET_FILE: &str = "ocr-det.onnx";
pub const OCR_REC_FILE: &str = "ocr-rec.onnx";
pub const OCR_KEYS_FILE: &str = "ocr-keys.txt";

pub const OCR_DET_URL: &str =
    "https://huggingface.co/webnn/PP-OCRv4-ONNX/resolve/main/ch_PP-OCRv4_det.onnx";
pub const OCR_REC_URL: &str =
    "https://huggingface.co/webnn/PP-OCRv4-ONNX/resolve/main/ch_PP-OCRv4_rec.onnx";
pub const OCR_KEYS_URL: &str =
    "https://huggingface.co/webnn/PP-OCRv4-ONNX/resolve/main/ch_PP-OCR_keys_v1.txt";

#[derive(Clone, Debug, Serialize)]
pub struct OcrStatus {
    pub model_available: bool,
    pub indexed: i64,
    pub total_images: i64,
    pub note: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct OcrIndexResult {
    pub indexed: i64,
    pub with_text: i64,
    pub skipped: i64,
    pub errors: Vec<String>,
    pub message: String,
}

pub fn ocr_model_paths(state: &AppState) -> (PathBuf, PathBuf, PathBuf) {
    let dir = state.models_dir();
    (
        dir.join(OCR_DET_FILE),
        dir.join(OCR_REC_FILE),
        dir.join(OCR_KEYS_FILE),
    )
}

pub fn ocr_status(state: &AppState) -> OcrStatus {
    let (det, rec, keys) = ocr_model_paths(state);
    let model_available = det.exists() && rec.exists() && keys.exists();
    let (indexed, total_images) = match db::connect(state) {
        Ok(conn) => {
            let indexed: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM assets WHERE kind='image' AND deleted_at IS NULL AND ocr_text IS NOT NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let total: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM assets WHERE kind='image' AND deleted_at IS NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            (indexed, total)
        }
        Err(_) => (0, 0),
    };
    let note = if model_available {
        "PP-OCRv4 中文模型已下载（检测+识别+字典，约 15.6MB）。".to_string()
    } else {
        "OCR 模型未下载（PP-OCRv4 中文，约 15.6MB，来源 HuggingFace webnn/PP-OCRv4-ONNX）；未下载时不识别、不编造文字。".to_string()
    };
    OcrStatus {
        model_available,
        indexed,
        total_images,
        note,
    }
}

/// 长数字串脱敏：连续数字（允许空格/连字符分组，如卡号 6222 0212 3456 7890）
/// 中数字个数 >= 9 时，只保留前 4 位与后 4 位数字，其余数字替换为 *。
/// 短数字（年份、金额、日期等 <9 位）原样保留。

fn is_digit_char(c: char) -> bool {
    c.is_ascii_digit() || ('０'..='９').contains(&c)
}

pub fn mask_long_numbers(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if is_digit_char(chars[i]) {
            // 收集数字串：数字 + 内部的单个空格/连字符（后面仍是数字）
            let mut j = i;
            let mut digit_positions: Vec<usize> = Vec::new();
            while j < chars.len() {
                if is_digit_char(chars[j]) {
                    digit_positions.push(j);
                    j += 1;
                } else if matches!(chars[j], ' ' | '-' | '.' | '/' | '\n' | '\t' | '　')
                    && !digit_positions.is_empty()
                    && {
                        // 分隔符串之后仍是数字才算同一串（卡号换行/点号分组）
                        let mut k = j;
                        while k < chars.len() && matches!(chars[k], ' ' | '-' | '.' | '/' | '\n' | '\t' | '　') { k += 1; }
                        k < chars.len() && is_digit_char(chars[k])
                    }
                {
                    j += 1;
                } else {
                    break;
                }
            }
            if digit_positions.len() >= 9 {
                let keep_head: std::collections::HashSet<usize> =
                    digit_positions.iter().take(4).cloned().collect();
                let keep_tail: std::collections::HashSet<usize> =
                    digit_positions.iter().rev().take(4).cloned().collect();
                for k in i..j {
                    if is_digit_char(chars[k])
                        && !keep_head.contains(&k)
                        && !keep_tail.contains(&k)
                    {
                        out.push('*');
                    } else {
                        out.push(chars[k]);
                    }
                }
            } else {
                out.extend_from_slice(&chars[i..j]);
            }
            i = j;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out.into_iter().collect()
}

/// 检测概率图后处理：阈值 -> 8 连通域 -> 文本行框（原图坐标，已 unclip 外扩）。
/// 返回 (x0, y0, x1, y1, score)，按 y 再 x 排序。
pub fn boxes_from_prob_map(
    prob: &[f32],
    map_w: usize,
    map_h: usize,
    orig_w: u32,
    orig_h: u32,
) -> Vec<(u32, u32, u32, u32, f32)> {
    const THRESH: f32 = 0.3;
    if map_w == 0 || map_h == 0 || prob.len() < map_w * map_h {
        return Vec::new();
    }
    let mut seen = vec![false; map_w * map_h];
    let mut boxes = Vec::new();
    for start in 0..map_w * map_h {
        if seen[start] || prob[start] <= THRESH {
            continue;
        }
        // BFS 连通域
        let mut stack = vec![start];
        seen[start] = true;
        let (mut min_x, mut min_y) = (usize::MAX, usize::MAX);
        let (mut max_x, mut max_y) = (0usize, 0usize);
        let mut score_sum = 0f64;
        let mut count = 0usize;
        while let Some(p) = stack.pop() {
            let (x, y) = (p % map_w, p / map_w);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            score_sum += prob[p] as f64;
            count += 1;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= map_w as i32 || ny >= map_h as i32 {
                        continue;
                    }
                    let np = ny as usize * map_w + nx as usize;
                    if !seen[np] && prob[np] > THRESH {
                        seen[np] = true;
                        stack.push(np);
                    }
                }
            }
        }
        let bw = (max_x - min_x + 1) as f32;
        let bh = (max_y - min_y + 1) as f32;
        if bw < 4.0 || bh < 4.0 || count == 0 {
            continue;
        }
        let score = (score_sum / count as f64) as f32;
        if score < 0.5 {
            continue;
        }
        // DB unclip：外扩距离 = 面积 * 1.5 / 周长（矩形近似）
        let dist = bw * bh * 1.5 / (2.0 * (bw + bh));
        let x0 = ((min_x as f32 - dist).max(0.0) / map_w as f32 * orig_w as f32) as u32;
        let y0 = ((min_y as f32 - dist).max(0.0) / map_h as f32 * orig_h as f32) as u32;
        let x1 = (((max_x as f32 + dist).min(map_w as f32 - 1.0)) / map_w as f32
            * orig_w as f32) as u32;
        let y1 = (((max_y as f32 + dist).min(map_h as f32 - 1.0)) / map_h as f32
            * orig_h as f32) as u32;
        boxes.push((
            x0.min(orig_w.saturating_sub(1)),
            y0.min(orig_h.saturating_sub(1)),
            x1.min(orig_w.saturating_sub(1)),
            y1.min(orig_h.saturating_sub(1)),
            score,
        ));
    }
    boxes.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    boxes
}

/// CTC 贪心解码：logits 为 [T, C] 展平；0=blank，1..=keys.len() 对应字典，
/// 最后一个类别（C-1）为空格。返回 (文本, 平均置信度)。
pub fn ctc_decode(logits: &[f32], classes: usize, keys: &[String]) -> (String, f32) {
    if classes == 0 {
        return (String::new(), 0.0);
    }
    let mut text = String::new();
    let mut conf_sum = 0f32;
    let mut conf_n = 0usize;
    let mut prev: i64 = -1;
    for row in logits.chunks_exact(classes) {
        let (mut best_i, mut best_v) = (0usize, f32::MIN);
        for (i, v) in row.iter().enumerate() {
            if *v > best_v {
                best_v = *v;
                best_i = i;
            }
        }
        if best_i as i64 != prev && best_i != 0 {
            if best_i == classes - 1 {
                text.push(' ');
            } else if best_i >= 1 && best_i <= keys.len() {
                text.push_str(&keys[best_i - 1]);
            }
            conf_sum += best_v;
            conf_n += 1;
        }
        prev = best_i as i64;
    }
    let conf = if conf_n > 0 {
        conf_sum / conf_n as f32
    } else {
        0.0
    };
    (text.trim().to_string(), conf)
}

struct OcrEngine {
    det: ort::session::Session,
    rec: ort::session::Session,
    keys: Vec<String>,
}

fn load_engine(state: &AppState) -> Result<OcrEngine, String> {
    let (det_path, rec_path, keys_path) = ocr_model_paths(state);
    for p in [&det_path, &rec_path, &keys_path] {
        if !p.exists() {
            return Err(format!(
                "OCR 模型未下载（model_missing：{}），请在设置页下载 PP-OCRv4 模型。",
                p.display()
            ));
        }
    }
    let keys_text =
        std::fs::read_to_string(&keys_path).map_err(|e| format!("读 OCR 字典失败: {}", e))?;
    // 字典每行一个字；末行可能无换行。split('\n') 保留全部条目，去掉可能的尾部空串
    let mut keys: Vec<String> = keys_text
        .split('\n')
        .map(|s| s.trim_end_matches('\r').to_string())
        .collect();
    while keys.last().map(|s| s.is_empty()).unwrap_or(false) {
        keys.pop();
    }
    let det = crate::ort_session(&det_path)
        .map_err(|e| format!("OCR 检测模型加载失败: {}", e))?;
    let rec = crate::ort_session(&rec_path)
        .map_err(|e| format!("OCR 识别模型加载失败: {}", e))?;
    Ok(OcrEngine { det, rec, keys })
}

/// 引擎会话缓存：检测+识别两个 Session 全进程只保留一份，
/// 模型文件指纹变化或下载完成后显式失效才重载。
/// 旧实现每次索引（自动队列每块 20 张）都重载两个模型。
/// 按单张图粒度取锁，长索引不长时间挡住其它任务。
static ENGINE_CACHE: std::sync::Mutex<
    Option<((crate::ModelFingerprint, crate::ModelFingerprint), OcrEngine)>,
> = std::sync::Mutex::new(None);

pub fn invalidate_engine_cache() {
    *crate::lock_poison(&ENGINE_CACHE) = None;
}

fn with_engine<T>(
    state: &AppState,
    f: impl FnOnce(&mut OcrEngine) -> Result<T, String>,
) -> Result<T, String> {
    let (det_path, rec_path, _) = ocr_model_paths(state);
    let fingerprint = (
        crate::model_fingerprint(&det_path),
        crate::model_fingerprint(&rec_path),
    );
    let mut guard = crate::lock_poison(&ENGINE_CACHE);
    // 模型文件运行中被删时继续用已加载会话，不把剩余项误标失败
    let stale = guard
        .as_ref()
        .map(|(fp, _)| *fp != fingerprint && fingerprint.0 .1 > 0 && fingerprint.1 .1 > 0)
        .unwrap_or(true);
    if stale {
        *guard = Some((fingerprint, load_engine(state)?));
    }
    let (_, engine) = guard.as_mut().expect("engine just loaded");
    f(engine)
}

fn run_session(
    session: &mut ort::session::Session,
    data: Vec<f32>,
    shape: (usize, usize, usize, usize),
) -> Result<(Vec<usize>, Vec<f32>), String> {
    let array = ndarray::Array::from_shape_vec(shape, data)
        .map_err(|e| format!("构造输入张量失败: {}", e))?;
    let input_name = session
        .inputs()
        .first()
        .map(|o| o.name().to_string())
        .ok_or("模型没有输入")?;
    let tensor =
        ort::value::Tensor::from_array(array).map_err(|e| format!("Tensor 构造失败: {}", e))?;
    let outputs = session
        .run(ort::inputs![input_name.as_str() => tensor])
        .map_err(|e| format!("ONNX 推理失败: {}", e))?;
    let (out_shape, out_data) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("提取输出失败: {}", e))?;
    Ok((
        out_shape.iter().map(|d| *d as usize).collect(),
        out_data.to_vec(),
    ))
}

/// OCR 预处理结果（解码+检测输入构造），可在引擎锁外并行做。
struct OcrPrepared {
    img: image::RgbImage,
    det_data: Vec<f32>,
    nw: u32,
    nh: u32,
}

fn ocr_prepare(path: &Path) -> Result<Option<OcrPrepared>, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?
        .to_rgb8();
    let (orig_w, orig_h) = (img.width(), img.height());
    if orig_w == 0 || orig_h == 0 {
        return Ok(None);
    }
    // 检测预处理：长边限 960，尺寸取 32 倍数，ImageNet 归一化，RGB CHW
    let scale = (960.0 / orig_w.max(orig_h) as f32).min(1.0);
    let nw = (((orig_w as f32 * scale) / 32.0).round() as u32 * 32).max(32);
    let nh = (((orig_h as f32 * scale) / 32.0).round() as u32 * 32).max(32);
    let resized = image::imageops::resize(
        &img,
        nw,
        nh,
        image::imageops::FilterType::Triangle,
    );
    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];
    let mut data = Vec::with_capacity(3 * nw as usize * nh as usize);
    for c in 0..3 {
        for y in 0..nh {
            for x in 0..nw {
                let v = resized.get_pixel(x, y)[c] as f32 / 255.0;
                data.push((v - mean[c]) / std[c]);
            }
        }
    }
    Ok(Some(OcrPrepared { img, det_data: data, nw, nh }))
}

/// 对预处理结果跑检测+识别。识别保持逐行单张：PP-OCR rec 输入
/// 宽随文本行长变，批处理需 padding 到最宽行且 CTC 解码逐行，
/// 短行多时 padding 浪费大于批收益；检测同理尺寸随图变。
/// 吞吐靠预处理并行 + 写库批事务 + 线程上限，不硬凑批推理。
fn ocr_prepared(engine: &mut OcrEngine, prep: OcrPrepared) -> Result<String, String> {
    let OcrPrepared { img, det_data: data, nw, nh } = prep;
    let (orig_w, orig_h) = (img.width(), img.height());
    let (shape, prob) = run_session(
        &mut engine.det,
        data,
        (1, 3, nh as usize, nw as usize),
    )?;
    // 输出 [1,1,H,W]
    let (map_h, map_w) = if shape.len() == 4 {
        (shape[2], shape[3])
    } else {
        (nh as usize, nw as usize)
    };
    let boxes = boxes_from_prob_map(&prob, map_w, map_h, orig_w, orig_h);
    let mut lines: Vec<String> = Vec::new();
    for (x0, y0, x1, y1, _score) in boxes {
        let cw = x1.saturating_sub(x0) + 1;
        let ch = y1.saturating_sub(y0) + 1;
        if cw < 4 || ch < 4 {
            continue;
        }
        let crop = image::imageops::crop_imm(&img, x0, y0, cw, ch).to_image();
        // 识别预处理：高 48，宽按比例（16..=640），(x/255-0.5)/0.5
        let tw = ((48.0 * cw as f32 / ch as f32) as u32).clamp(16, 640);
        let rcrop = image::imageops::resize(
            &crop,
            tw,
            48,
            image::imageops::FilterType::Triangle,
        );
        let mut rdata = Vec::with_capacity(3 * 48 * tw as usize);
        for c in 0..3 {
            for y in 0..48 {
                for x in 0..tw {
                    let v = rcrop.get_pixel(x, y)[c] as f32 / 255.0;
                    rdata.push((v - 0.5) / 0.5);
                }
            }
        }
        let (rshape, logits) =
            run_session(&mut engine.rec, rdata, (1, 3, 48, tw as usize))?;
        // 输出 [1,T,C]
        let classes = if rshape.len() == 3 { rshape[2] } else { 0 };
        let (text, conf) = ctc_decode(&logits, classes, &engine.keys);
        if !text.is_empty() && conf > 0.4 {
            lines.push(text);
        }
    }
    Ok(mask_long_numbers(&lines.join("\n")))
}

fn ocr_image(engine: &mut OcrEngine, path: &Path) -> Result<String, String> {
    match ocr_prepare(path)? {
        Some(prep) => ocr_prepared(engine, prep),
        None => Ok(String::new()),
    }
}

/// 增量 OCR 索引：只处理 ocr_text IS NULL 的图片（已识别跳过，可断点续跑）。
/// ids 给定时只处理这些素材。进度写入 state.progress（phase="OCR 索引"）。
pub fn run_ocr_index(state: &AppState, ids: Option<Vec<i64>>) -> OcrIndexResult {
    run_ocr_index_ctx(state, ids, &crate::tasks::TaskContext::none())
}

pub fn run_ocr_index_ctx(
    state: &AppState,
    ids: Option<Vec<i64>>,
    ctx: &crate::tasks::TaskContext,
) -> OcrIndexResult {
    // 先验证模型可用（触发缓存加载），不可用时整轮不标记任何项
    if let Err(msg) = with_engine(state, |_| Ok(())) {
        return OcrIndexResult {
            indexed: 0,
            with_text: 0,
            skipped: 0,
            errors: vec![],
            message: msg,
        };
    }
    let conn = match db::connect(state) {
        Ok(c) => c,
        Err(e) => {
            return OcrIndexResult {
                indexed: 0,
                with_text: 0,
                skipped: 0,
                errors: vec![e.to_string()],
                message: "打开数据库失败".into(),
            }
        }
    };
    let targets: Vec<(i64, String)> = {
        let mut out = Vec::new();
        let sql = match &ids {
            Some(list) if list.is_empty() => "SELECT id, path FROM assets WHERE 1 = 0".to_string(),
            Some(list) => format!(
                "SELECT id, path FROM assets WHERE kind='image' AND deleted_at IS NULL AND id IN ({}) ORDER BY id",
                list.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
            ),
            _ => "SELECT id, path FROM assets WHERE kind='image' AND deleted_at IS NULL AND ocr_text IS NULL ORDER BY id".to_string(),
        };
        if let Ok(mut stmt) = conn.prepare(&sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            }) {
                out = rows.flatten().collect();
            }
        }
        out
    };
    let total = targets.len() as u64;
    ctx.report(0, total, "OCR 索引");
    if !ctx.is_chunk() {
        let mut p = state.progress.lock().unwrap();
        *p = crate::ScanProgress {
            phase: "OCR 索引".into(),
            total,
            running: true,
            ..Default::default()
        };
    }
    let (mut indexed, mut with_text) = (0i64, 0i64);
    let mut errors: Vec<String> = Vec::new();
    let mut cancelled = false;
    let mut done = 0usize;
    // 批处理：预处理（解码+检测输入）锁外并行，推理逐张持锁，
    // 结果单事务写回。取消在批边界生效，未处理保持 NULL 可续跑；
    // 已处理（含失败标空串）保留。
    for chunk in targets.chunks(8) {
        if ctx.checkpoint() {
            cancelled = true;
            break;
        }
        let prepared: Vec<Result<Option<OcrPrepared>, String>> = {
            use rayon::prelude::*;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(crate::thumbs::pool_size().clamp(1, 3))
                .build();
            match pool {
                Ok(pool) => pool.install(|| {
                    chunk
                        .par_iter()
                        .map(|(_, path)| ocr_prepare(Path::new(path)))
                        .collect()
                }),
                Err(_) => chunk
                    .iter()
                    .map(|(_, path)| ocr_prepare(Path::new(path)))
                    .collect(),
            }
        };
        let mut writes: Vec<(i64, String)> = Vec::new();
        for ((id, path), prep) in chunk.iter().zip(prepared) {
            let result = match prep {
                Ok(Some(prep)) => with_engine(state, |engine| ocr_prepared(engine, prep)),
                Ok(None) => Ok(String::new()),
                Err(e) => Err(e),
            };
            match result {
                Ok(text) => {
                    if !text.trim().is_empty() {
                        with_text += 1;
                    }
                    writes.push((*id, text));
                }
                Err(e) => {
                    if errors.len() < 20 {
                        errors.push(format!("{}: {}", path, e));
                    }
                    // 识别失败也标记为空串，避免每次全量重试同一张坏图
                    writes.push((*id, String::new()));
                }
            }
        }
        if let Ok(tx) = conn.unchecked_transaction() {
            let mut ok = 0i64;
            {
                if let Ok(mut stmt) =
                    tx.prepare("UPDATE assets SET ocr_text = ?1 WHERE id = ?2")
                {
                    for (id, text) in &writes {
                        if stmt.execute(rusqlite::params![text, id]).is_ok() {
                            ok += 1;
                        }
                    }
                }
            }
            if tx.commit().is_ok() {
                indexed += ok;
            }
        }
        done += chunk.len();
        ctx.report(done as u64, total, "OCR 索引");
        if !ctx.is_chunk() {
            let mut p = state.progress.lock().unwrap();
            p.done = done as u64;
            p.added = indexed as u64;
        }
    }
    if !ctx.is_chunk() {
        let mut p = state.progress.lock().unwrap();
        p.phase = if cancelled { "已取消".into() } else { "完成".into() };
        p.done = if cancelled { indexed as u64 } else { total };
        p.running = false;
    }
    OcrIndexResult {
        indexed,
        with_text,
        skipped: 0,
        errors,
        message: if cancelled {
            format!(
                "OCR 索引已取消：已处理 {} 张（其中 {} 张识别到文字），未处理项未标记，可再次运行续跑。",
                indexed, with_text
            )
        } else {
            format!(
                "OCR 索引完成：处理 {} 张，其中 {} 张识别到文字（长数字串已脱敏）。",
                indexed, with_text
            )
        },
    }
}

/// 清除全部 OCR 索引（ocr_text 置 NULL，之后可重新索引）。返回清除条数。
pub fn clear_ocr_index(state: &AppState) -> Result<i64, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "UPDATE assets SET ocr_text = NULL WHERE ocr_text IS NOT NULL",
            [],
        )
        .map_err(|e| e.to_string())?;
    Ok(n as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_card_and_id_numbers() {
        // 全角数字、点号/换行分组也必须脱敏
        let fw = mask_long_numbers("卡号 ６２２２.０２１２\n３４５６ ７８９０");
        assert!(!fw.contains("０２１２"), "fullwidth grouped card must be masked: {}", fw);
        assert_eq!(
            mask_long_numbers("6222 0212 3456 7890"),
            "6222 **** **** 7890"
        );
        assert_eq!(
            mask_long_numbers("卡号6222021234567890尾"),
            "卡号6222********7890尾"
        );
        assert_eq!(
            mask_long_numbers("身份证 110101199001011234"),
            "身份证 1101**********1234"
        );
        // 短数字不脱敏：年份/金额/日期
        assert_eq!(mask_long_numbers("2026年 128.50元"), "2026年 128.50元");
        assert_eq!(mask_long_numbers("电话 13800138000"), "电话 1380***8000");
        assert_eq!(mask_long_numbers("中国建设银行 银行卡"), "中国建设银行 银行卡");
    }

    #[test]
    fn ctc_decode_greedy() {
        // classes: 0 blank, 1..=3 keys, 4 space
        let keys = vec!["银".to_string(), "行".to_string(), "卡".to_string()];
        let mut logits = vec![0f32; 6 * 5];
        // T: 银 银 blank 行 卡 space -> "银行卡 "
        for (t, idx) in [1usize, 1, 0, 2, 3, 4].iter().enumerate() {
            logits[t * 5 + idx] = 0.99;
        }
        let (text, conf) = ctc_decode(&logits, 5, &keys);
        assert_eq!(text, "银行卡");
        assert!(conf > 0.9);
    }

    #[test]
    fn boxes_from_prob_map_finds_line() {
        // 100x50 概率图，中间一条高概率横条
        let (w, h) = (100usize, 50usize);
        let mut prob = vec![0f32; w * h];
        for y in 20..30 {
            for x in 10..90 {
                prob[y * w + x] = 0.99;
            }
        }
        let boxes = boxes_from_prob_map(&prob, w, h, 1000, 500);
        assert_eq!(boxes.len(), 1);
        let (x0, y0, x1, y1, score) = boxes[0];
        assert!(score > 0.9);
        assert!(x0 < 100 && x1 > 900 && y0 < 200 && y1 > 300);
        // 全低概率 -> 无框
        assert!(boxes_from_prob_map(&vec![0.1; w * h], w, h, 1000, 500).is_empty());
    }
    #[test]
    fn ocr_text_searchable_via_list_assets() {
        let dir = std::env::temp_dir().join(format!("picnest-ocr-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir.clone());
        db::init_db(&state.db_path).unwrap();
        let mut conn = db::connect(&state).unwrap();
        let ids = db::insert_assets_batch(&mut conn, &[db::NewAsset {
            path: "/tmp/card-photo.jpg".into(), filename: "card-photo.jpg".into(),
            format: "jpg".into(), kind: "image".into(), size: 100, width: 10, height: 10,
            duration: 0.0, taken_at: None, mtime: 1, sha256: None, phash: None,
            exif_json: "{}".into(), lat: None, lon: None,
        }]).unwrap();
        conn.execute("UPDATE assets SET ocr_text = ?1 WHERE id = ?2",
            rusqlite::params!["中国建设银行\n银行卡 6222 **** **** 7890", ids[0]]).unwrap();
        drop(conn);
        let filter = crate::commands::AssetFilter {
            query: Some("银行卡".into()), ..Default::default()
        };
        let out = crate::commands::list_assets_impl(&state, filter, 1000).unwrap();
        assert_eq!(out.total, 1);
        assert_eq!(out.items[0].id, ids[0]);
        assert!(out.items[0].ocr_text.as_deref().unwrap().contains("银行卡"));
    }

    /// 真实模型验证（需本地模型+测试图，默认忽略）：
    /// PICNEST_OCR_TEST_DIR=<含 ocr_det.onnx/ocr_rec.onnx/ocr_keys.txt/test_card.png 的目录>
    /// cargo test real_ocr -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_ocr_bank_card() {
        let src = std::env::var("PICNEST_OCR_TEST_DIR").expect("set PICNEST_OCR_TEST_DIR");
        let src = Path::new(&src);
        let dir = std::env::temp_dir().join(format!("picnest-ocr-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = AppState::new(dir.clone());
        std::fs::create_dir_all(state.models_dir()).unwrap();
        for (from, to) in [("ocr_det.onnx", OCR_DET_FILE), ("ocr_rec.onnx", OCR_REC_FILE), ("ocr_keys.txt", OCR_KEYS_FILE)] {
            std::fs::copy(src.join(from), state.models_dir().join(to)).unwrap();
        }
        let mut engine = load_engine(&state).expect("load ocr engine");
        let text = ocr_image(&mut engine, &src.join("test_card.png")).expect("ocr");
        println!("OCR result: {:?}", text);
        assert!(text.contains("银行卡"), "应识别出银行卡: {}", text);
        assert!(text.contains("中国银行"), "应识别出中国银行: {}", text);
        assert!(text.contains("持卡人") && text.contains("有效期"));
        assert!(!text.contains("6222021234567890") && !text.contains("3456"), "卡号必须脱敏: {}", text);
    }
}
