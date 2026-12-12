//! AI：CLIP 自动分类 + 人脸检测/识别（ONNX Runtime，ort 2.x）。
//!
//! 诚实原则：
//! - 模型文件不存在 -> 返回明确的 model_missing / used_model=false，绝不编造结果。
//! - CLIP：models/clip-vit-b32.onnx 若为单图像编码器（常见的 Xenova/ONNX 导出），
//!   无法做 zero-shot 文本匹配（没有文本编码器输入），此时先用 ort 真跑一次图像编码
//!   做模型可用性验证，再用启发式 fallback 分类，并明确标注 fallback=true。
//!   只有模型同时暴露图像与文本输入时才做真正的 zero-shot 余弦相似分类。
//! - 人脸：检测模型缺失 -> faces=0；识别模型缺失 -> 只做检测框分组，不做向量聚类。

use crate::db::{self, Asset};
use crate::AppState;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_LABELS: &[&str] = &[
    "风景", "人像", "美食", "建筑", "截图", "文档", "动物", "夜景", "植物", "车辆",
];

pub const CLIP_MODEL_FILE: &str = "clip-vit-b32.onnx";
pub const FACE_DET_MODEL_FILE: &str = "face-det.onnx";
pub const FACE_REC_MODEL_FILE: &str = "face-rec.onnx";

#[derive(Clone, Debug, Serialize)]
pub struct ClassifyResult {
    pub classified: i64,
    pub used_clip: bool,
    pub fallback: bool,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DetectResult {
    pub faces: i64,
    pub used_model: bool,
    pub message: String,
}

pub fn clip_model_path(state: &AppState) -> PathBuf {
    state.models_dir().join(CLIP_MODEL_FILE)
}

pub fn face_det_model_path(state: &AppState) -> PathBuf {
    state.models_dir().join(FACE_DET_MODEL_FILE)
}

pub fn face_rec_model_path(state: &AppState) -> PathBuf {
    state.models_dir().join(FACE_REC_MODEL_FILE)
}

/// AI 状态：模型是否存在 + ffmpeg 是否可用。
pub fn ai_status(state: &AppState) -> db::AiStatus {
    let clip = clip_model_path(state);
    let face_det = face_det_model_path(state);
    let face_rec = face_rec_model_path(state);
    let ffmpeg_available = std::process::Command::new("ffprobe")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let clip_available = clip.exists();
    let face_available = face_det.exists();
    let mut note = String::new();
    if !clip_available {
        note.push_str("CLIP 模型未下载（models/clip-vit-b32.onnx）；分类将使用启发式 fallback。");
    }
    if !face_available {
        if !note.is_empty() {
            note.push(' ');
        }
        note.push_str("人脸检测模型未下载（models/face-det.onnx）。");
    }
    if !face_rec.exists() {
        if !note.is_empty() {
            note.push(' ');
        }
        note.push_str("人脸识别模型未下载（models/face-rec.onnx）；有人脸检测时只做检测框分组。");
    }
    if !ffmpeg_available {
        if !note.is_empty() {
            note.push(' ');
        }
        note.push_str("未找到 ffprobe/ffmpeg，视频元数据与首帧缩略图不可用。");
    }
    if note.is_empty() {
        note.push_str("模型齐全。");
    }
    db::AiStatus {
        clip_available,
        face_available,
        clip_path: clip_available.then(|| clip.to_string_lossy().to_string()),
        face_path: face_available.then(|| face_det.to_string_lossy().to_string()),
        ffmpeg_available,
        models_dir: state.models_dir().to_string_lossy().to_string(),
        note,
    }
}

/// 读自定义词表 models/ai_labels.json；不存在则用内置词表。
pub fn load_ai_labels(state: &AppState) -> Vec<String> {
    let path = state.models_dir().join("ai_labels.json");
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(labels) = serde_json::from_str::<Vec<String>>(&text) {
            if !labels.is_empty() {
                return labels;
            }
        }
    }
    DEFAULT_LABELS.iter().map(|s| s.to_string()).collect()
}

pub fn save_ai_labels(state: &AppState, labels: &[String]) -> Result<(), String> {
    let dir = state.models_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(labels).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("ai_labels.json"), json).map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// ort 推理
// ---------------------------------------------------------------------------

/// 图像预处理：resize 到 size x size，CHW，ImageNet 归一化。
fn preprocess_image(path: &Path, size: u32) -> Result<Vec<f32>, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let rgb = img
        .resize_exact(size, size, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];
    let mut data = Vec::with_capacity(3 * size as usize * size as usize);
    for c in 0..3 {
        for y in 0..size {
            for x in 0..size {
                let v = rgb.get_pixel(x, y)[c] as f32 / 255.0;
                data.push((v - mean[c]) / std[c]);
            }
        }
    }
    Ok(data)
}

/// 用 ort 跑一次图像编码：返回输出 embedding（展平）。
/// 输入名取模型的第一个输入；输出取第一个输出张量。
fn run_image_encoder(
    session: &mut ort::session::Session,
    img_path: &Path,
    size: u32,
) -> Result<Vec<f32>, String> {
    let data = preprocess_image(img_path, size)?;
    let n = size as usize;
    let array = ndarray::Array::from_shape_vec((1, 3, n, n), data)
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
    let (_shape, data) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("提取输出失败: {}", e))?;
    Ok(data.to_vec())
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na * nb)
    }
}

fn l2_normalize(v: &mut [f32]) {
    let n: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
}

// ---------------------------------------------------------------------------
// 启发式 fallback 分类（明确标注 fallback=true，不冒充 CLIP）
// ---------------------------------------------------------------------------

/// 按文件名/EXIF/尺寸/长宽比给弱标签。只返回词表内的标签。
pub fn heuristic_labels(asset: &Asset, labels: &[String]) -> Vec<String> {
    let name = asset.filename.to_lowercase();
    let exif_text = asset
        .exif
        .values()
        .map(|v| v.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let hay = format!("{} {}", name, exif_text);
    let aspect = if asset.height > 0 {
        asset.width as f64 / asset.height as f64
    } else {
        1.0
    };
    let has = |label: &str| labels.iter().any(|l| l == label);
    let mut out: Vec<String> = Vec::new();
    let push = |label: &str, out: &mut Vec<String>| {
        if has(label) && !out.iter().any(|l| l == label) {
            out.push(label.to_string());
        }
    };
    let contains_any = |keys: &[&str]| keys.iter().any(|k| hay.contains(k));
    if contains_any(&["screenshot", "screen", "截图", "截屏", "capture"]) {
        push("截图", &mut out);
    }
    if contains_any(&["food", "美食", "菜", "饭", "吃", "coffee", "咖啡", "餐厅", "eat"]) {
        push("美食", &mut out);
    }
    if contains_any(&["cat", "dog", "猫", "狗", "bird", "鸟", "animal", "动物", "pet", "宠物"]) {
        push("动物", &mut out);
    }
    if contains_any(&["building", "建筑", "楼", "tower", "桥", "bridge", "house", "房"]) {
        push("建筑", &mut out);
    }
    if contains_any(&["flower", "花", "plant", "植物", "tree", "树", "leaf", "叶", "草"]) {
        push("植物", &mut out);
    }
    if contains_any(&["car", "车", "bus", "train", "bike", "自行车", "汽车"]) {
        push("车辆", &mut out);
    }
    if contains_any(&["night", "夜", "moon", "月", "灯", "neon"]) {
        push("夜景", &mut out);
    }
    if contains_any(&["portrait", "人像", "selfie", "自拍", "人", "face", "people"]) {
        push("人像", &mut out);
    }
    if contains_any(&["doc", "文档", "paper", "pdf", "slide", "ppt", "合同", "票"]) {
        push("文档", &mut out);
    }
    if out.is_empty() {
        // 无任何关键词：按长宽比给最弱的默认标签
        if aspect >= 1.4 {
            push("风景", &mut out);
        } else if aspect <= 0.7 {
            push("人像", &mut out);
        } else if has("风景") {
            push("风景", &mut out);
        } else if let Some(first) = labels.first() {
            out.push(first.clone());
        }
    }
    out.truncate(2);
    out
}

/// 分类入口：有 CLIP 且能做 zero-shot 时真跑，否则启发式 fallback。
pub fn classify_assets(state: &AppState, ids: Option<Vec<i64>>) -> ClassifyResult {
    let labels = load_ai_labels(state);
    let conn = match db::connect(state) {
        Ok(c) => c,
        Err(e) => {
            return ClassifyResult {
                classified: 0,
                used_clip: false,
                fallback: true,
                message: format!("打开数据库失败: {}", e),
            }
        }
    };
    // 取目标资产（图片优先；视频也参与启发式分类）
    let assets: Vec<Asset> = match &ids {
        Some(list) if !list.is_empty() => {
            let mut out = Vec::new();
            for id in list {
                if let Ok(Some(a)) = db::get_asset_by_id(&conn, *id) {
                    if a.deleted_at.is_none() { out.push(a); }
                }
            }
            out
        }
        _ => {
            let mut stmt = match conn.prepare(&format!(
                "SELECT {} FROM assets WHERE deleted_at IS NULL ORDER BY id LIMIT 10000",
                db::ASSET_COLUMNS
            )) {
                Ok(s) => s,
                Err(e) => {
                    return ClassifyResult {
                        classified: 0,
                        used_clip: false,
                        fallback: true,
                        message: format!("查询资产失败: {}", e),
                    }
                }
            };
            let out = match stmt.query_map([], db::asset_from_row) {
                Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
                Err(e) => {
                    return ClassifyResult {
                        classified: 0,
                        used_clip: false,
                        fallback: true,
                        message: format!("查询资产失败: {}", e),
                    }
                }
            };
            out
        }
    };

    // CLIP 可用性验证：模型存在时用 ort 真加载并跑一次图像编码。
    // 单图像编码器模型没有文本输入，做不了 zero-shot -> 仍走 fallback 并如实说明。
    let clip_path = clip_model_path(state);
    let mut clip_verified = false;
    let mut clip_note = String::new();
    if clip_path.exists() {
        match crate::ort_env() {
            Ok(env) => match ort::session::Session::builder(env) {
                Ok(mut builder) => match builder.commit_from_file(&clip_path) {
                    Ok(mut session) => {
                        let has_text_input = session.inputs().iter().any(|o| {
                            let n = o.name().to_lowercase();
                            n.contains("text") || n.contains("input_ids") || n.contains("token")
                        });
                    if has_text_input {
                        clip_note = "CLIP 模型含文本输入，但本版本未内置 CLIP 分词器，无法做可信的 zero-shot 文本编码；已用启发式分类。".to_string();
                    } else if let Some(first) = assets.first() {
                        match run_image_encoder(&mut session, Path::new(&first.path), 224) {
                            Ok(emb) => {
                                clip_verified = true;
                                clip_note = format!(
                                    "CLIP 模型已加载并完成一次图像编码验证（embedding 维数 {}），但该模型为单图像编码器、无文本编码器，无法做 zero-shot 文本匹配；已用启发式分类。",
                                    emb.len()
                                );
                            }
                            Err(e) => {
                                clip_note = format!("CLIP 模型加载成功但推理失败（{}）；已用启发式分类。", e);
                            }
                        }
                    } else {
                        clip_note = "CLIP 模型已加载，但库中没有可分类的资产。".to_string();
                    }
                    }
                    Err(e) => {
                        clip_note = format!("CLIP 模型加载失败（{}）；已用启发式分类。", e);
                    }
                },
                Err(e) => {
                    clip_note = format!("创建 ONNX 会话失败（{}）；已用启发式分类。", e);
                }
            },
            Err(e) => {
                clip_note = format!("创建 ONNX 环境失败（{}）；已用启发式分类。", e);
            }
        }
    }
    let _ = clip_verified;

    // 启发式分类并写回 ai_tags
    let mut classified = 0i64;
    for asset in &assets {
        let tags = heuristic_labels(asset, &labels);
        if tags.is_empty() {
            continue;
        }
        let json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into());
        if conn
            .execute(
                "UPDATE assets SET ai_tags = ?1 WHERE id = ?2",
                rusqlite::params![json, asset.id],
            )
            .is_ok()
        {
            classified += 1;
        }
    }
    let message = if clip_path.exists() {
        clip_note
    } else {
        format!(
            "CLIP 模型未下载（model_missing：{}），已用启发式分类（文件名/EXIF/尺寸/长宽比），fallback=true。",
            clip_path.display()
        )
    };
    ClassifyResult {
        classified,
        used_clip: false,
        fallback: true,
        message,
    }
}

// ---------------------------------------------------------------------------
// 人脸检测 + 识别 + 聚类
// ---------------------------------------------------------------------------

/// 解析检测输出：按行长 15（YuNet）/ 7 / 5 尝试，每行 [x, y, w, h, score, ...]。
/// 坐标可能是像素或归一化值；统一归一化为 0..1 的 {x,y,w,h}。
fn parse_boxes(data: &[f32], img_w: i64, img_h: i64) -> Vec<(String, f64)> {
    let row_len = if !data.is_empty() && data.len() % 15 == 0 {
        15
    } else if !data.is_empty() && data.len() % 7 == 0 {
        7
    } else if !data.is_empty() && data.len() % 5 == 0 {
        5
    } else {
        return Vec::new();
    };
    let w = img_w.max(1) as f32;
    let h = img_h.max(1) as f32;
    let mut out = Vec::new();
    for row in data.chunks_exact(row_len) {
        let score = row[4] as f64;
        if score < 0.5 {
            continue;
        }
        let (mut x, mut y, mut bw, mut bh) = (row[0], row[1], row[2], row[3]);
        // 若 w/h 看起来像右下角坐标（x2>x 且 y2>y），转为宽高
        if bw > x && bh > y && bw <= w.max(1.0) * 2.0 && bh <= h.max(1.0) * 2.0 && row_len != 15 {
            bw -= x;
            bh -= y;
        }
        // 像素 -> 归一化
        if x > 1.0 || y > 1.0 || bw > 1.0 || bh > 1.0 {
            x /= w;
            y /= h;
            bw /= w;
            bh /= h;
        }
        if bw <= 0.0 || bh <= 0.0 || x < 0.0 || y < 0.0 || x >= 1.0 || y >= 1.0 {
            continue;
        }
        let bbox = serde_json::json!({
            "x": x, "y": y, "w": bw, "h": bh,
        })
        .to_string();
        out.push((bbox, score));
    }
    out
}

fn embedding_to_blob(emb: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(emb.len() * 4);
    for v in emb {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

fn blob_to_embedding(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}


/// 用户人工移除（ignored）的人脸记录：重跑检测时用于防复活。
#[derive(Clone, Debug)]
pub struct IgnoredFace {
    pub bbox: String,
    pub embedding: Vec<f32>,
    pub removed_person_id: Option<i64>,
}

fn bbox_xywh(s: &str) -> Option<(f64, f64, f64, f64)> {
    let v: serde_json::Value = serde_json::from_str(s).ok()?;
    Some((v.get("x")?.as_f64()?, v.get("y")?.as_f64()?, v.get("w")?.as_f64()?, v.get("h")?.as_f64()?))
}

pub fn bbox_iou(a: &str, b: &str) -> f64 {
    let (Some((ax, ay, aw, ah)), Some((bx, by, bw, bh))) = (bbox_xywh(a), bbox_xywh(b)) else {
        return 0.0;
    };
    let x1 = ax.max(bx); let y1 = ay.max(by);
    let x2 = (ax + aw).min(bx + bw); let y2 = (ay + ah).min(by + bh);
    if x2 <= x1 || y2 <= y1 { return 0.0; }
    let inter = (x2 - x1) * (y2 - y1);
    let union = aw * ah + bw * bh - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// 新检测到的人脸是否应跳过（用户已人工移除过同一张脸）：
/// - 与 ignored 人脸 bbox IoU > 0.5（同一位置同一张脸）-> 跳过，不重新入库/聚类；
/// - 或 embedding 与 ignored 高度相似（>=0.9）且聚类目标正是被移除的人物 -> 跳过。
pub fn should_skip_ignored(
    bbox: &str,
    embedding: &[f32],
    best_person: Option<i64>,
    ignored: &[IgnoredFace],
) -> bool {
    for ig in ignored {
        if bbox_iou(bbox, &ig.bbox) > 0.5 {
            return true;
        }
        if !embedding.is_empty()
            && !ig.embedding.is_empty()
            && best_person.is_some()
            && best_person == ig.removed_person_id
            && cosine(embedding, &ig.embedding) >= 0.9
        {
            return true;
        }
    }
    false
}

pub fn load_ignored_faces(conn: &rusqlite::Connection, asset_id: i64) -> Vec<IgnoredFace> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT bbox, embedding, removed_person_id FROM faces WHERE asset_id = ?1 AND ignored = 1",
    ) {
        if let Ok(rows) = stmt.query_map(rusqlite::params![asset_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<Vec<u8>>>(1)?, r.get::<_, Option<i64>>(2)?))
        }) {
            for row in rows.flatten() {
                out.push(IgnoredFace {
                    bbox: row.0,
                    embedding: row.1.map(|b| blob_to_embedding(&b)).unwrap_or_default(),
                    removed_person_id: row.2,
                });
            }
        }
    }
    out
}

pub fn detect_faces(state: &AppState, ids: Option<Vec<i64>>) -> DetectResult {
    let det_path = face_det_model_path(state);
    if !det_path.exists() {
        return DetectResult {
            faces: 0,
            used_model: false,
            message: format!(
                "人脸检测模型未下载（model_missing：{}），请在设置页下载；未编造任何人脸。",
                det_path.display()
            ),
        };
    }
    let rec_path = face_rec_model_path(state);
    let has_rec = rec_path.exists();

    let conn = match db::connect(state) {
        Ok(c) => c,
        Err(e) => {
            return DetectResult {
                faces: 0,
                used_model: false,
                message: format!("打开数据库失败: {}", e),
            }
        }
    };
    let assets: Vec<Asset> = match &ids {
        Some(list) if !list.is_empty() => {
            let mut out = Vec::new();
            for id in list {
                if let Ok(Some(a)) = db::get_asset_by_id(&conn, *id) {
                    if a.kind == "image" && a.deleted_at.is_none() {
                        out.push(a);
                    }
                }
            }
            out
        }
        _ => {
            let mut stmt = match conn.prepare(&format!(
                "SELECT {} FROM assets WHERE kind='image' AND deleted_at IS NULL ORDER BY id LIMIT 2000",
                db::ASSET_COLUMNS
            )) {
                Ok(s) => s,
                Err(e) => {
                    return DetectResult {
                        faces: 0,
                        used_model: false,
                        message: format!("查询资产失败: {}", e),
                    }
                }
            };
            let out = match stmt.query_map([], db::asset_from_row) {
                Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
                Err(e) => {
                    return DetectResult {
                        faces: 0,
                        used_model: false,
                        message: format!("查询资产失败: {}", e),
                    }
                }
            };
            out
        }
    };

    let env = match crate::ort_env() {
        Ok(e) => e,
        Err(e) => {
            return DetectResult {
                faces: 0,
                used_model: false,
                message: format!("创建 ONNX 环境失败（{}）；未编造任何人脸。", e),
            }
        }
    };
    let mut det_session = match ort::session::Session::builder(env)
        .and_then(|mut b| b.commit_from_file(&det_path))
    {
        Ok(s) => s,
        Err(e) => {
            return DetectResult {
                faces: 0,
                used_model: false,
                message: format!("人脸检测模型加载失败（{}）；未编造任何人脸。", e),
            }
        }
    };
    let mut rec_session = if has_rec {
        ort::session::Session::builder(env)
            .and_then(|mut b| b.commit_from_file(&rec_path))
            .ok()
    } else {
        None
    };

    // 现有人物的代表向量（每人取第一张脸的 embedding）
    let mut person_reps: Vec<(i64, Vec<f32>)> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.person_id, f.embedding FROM faces f JOIN assets a ON a.id = f.asset_id \
                 WHERE f.person_id IS NOT NULL AND f.embedding IS NOT NULL AND f.ignored = 0 AND a.deleted_at IS NULL",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        });
        if let Ok(mapped) = rows {
            for row in mapped.flatten() {
                let (pid, blob) = row;
                if !person_reps.iter().any(|(p, _)| *p == pid) {
                    person_reps.push((pid, blob_to_embedding(&blob)));
                }
            }
        }
    }
    let mut next_person_no: i64 = conn
        .query_row("SELECT COUNT(*) FROM persons", [], |r| r.get(0))
        .unwrap_or(0)
        + 1;

    let mut total_faces = 0i64;
    let mut errors: Vec<String> = Vec::new();
    for asset in &assets {
        // 重新检测前清掉该资产旧的人脸记录，避免重复；
        // 但保留用户人工移除的 ignored 记录，防止被重新聚类加回。
        let ignored_faces = load_ignored_faces(&conn, asset.id);
        let _ = conn.execute(
            "DELETE FROM faces WHERE asset_id = ?1 AND ignored = 0",
            rusqlite::params![asset.id],
        );
        let emb = match run_image_encoder(&mut det_session, Path::new(&asset.path), 640) {
            Ok(e) => e,
            Err(e) => {
                errors.push(format!("{}: {}", asset.filename, e));
                continue;
            }
        };
        // 注意：run_image_encoder 返回的是首个输出张量的展平数据；
        // YuNet/RetinaFace 类模型的首个输出即检测框张量，parse_boxes 按行解析。
        let boxes = parse_boxes(&emb, asset.width, asset.height);
        for (bbox, confidence) in boxes {
            // 用户已移除的同一张脸（bbox 重叠）：直接跳过，不重新入库
            if should_skip_ignored(&bbox, &[], None, &ignored_faces) {
                continue;
            }
            // 识别向量（有 rec 模型时才算）
            let mut embedding: Vec<f32> = Vec::new();
            if let Some(rec) = rec_session.as_mut() {
                if let Ok(v) = run_image_encoder(rec, Path::new(&asset.path), 112) {
                    embedding = v;
                    l2_normalize(&mut embedding);
                }
            }
            // 聚类：余弦相似度 >= 0.5 归入现有人物，否则新建人物
            let person_id: Option<i64> = if embedding.len() == 512 || !embedding.is_empty() {
                let mut best: Option<(i64, f32)> = None;
                for (pid, rep) in &person_reps {
                    let sim = cosine(&embedding, rep);
                    if sim >= 0.5 && best.map(|(_, s)| sim > s).unwrap_or(true) {
                        best = Some((*pid, sim));
                    }
                }
                match best {
                    Some((pid, _)) => Some(pid),
                    None => {
                        let name = format!("人物{}", next_person_no);
                        next_person_no += 1;
                        match conn.execute(
                            "INSERT INTO persons (name) VALUES (?1)",
                            rusqlite::params![name],
                        ) {
                            Ok(_) => {
                                let pid = conn.last_insert_rowid();
                                person_reps.push((pid, embedding.clone()));
                                Some(pid)
                            }
                            Err(_) => None,
                        }
                    }
                }
            } else {
                // 无识别模型：每个检测框暂为独立人物（不做向量聚类，如实说明）
                let name = format!("人物{}", next_person_no);
                next_person_no += 1;
                match conn.execute(
                    "INSERT INTO persons (name) VALUES (?1)",
                    rusqlite::params![name],
                ) {
                    Ok(_) => Some(conn.last_insert_rowid()),
                    Err(_) => None,
                }
            };
            if should_skip_ignored(&bbox, &embedding, person_id, &ignored_faces) {
                continue;
            }
            let blob: Option<Vec<u8>> = if embedding.is_empty() {
                None
            } else {
                Some(embedding_to_blob(&embedding))
            };
            if conn
                .execute(
                    "INSERT INTO faces (asset_id, bbox, embedding, person_id, confidence) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![asset.id, bbox, blob, person_id, confidence],
                )
                .is_ok()
            {
                total_faces += 1;
            }
        }
    }
    // 标记已检测（无脸也算），自动索引队列据此增量跳过
    for asset in &assets {
        let _ = conn.execute(
            "UPDATE assets SET faces_checked = 1 WHERE id = ?1",
            rusqlite::params![asset.id],
        );
    }
    let mut message = if has_rec {
        format!("检测完成，共 {} 张人脸（余弦阈值 0.5 聚类）。", total_faces)
    } else {
        format!(
            "检测完成，共 {} 张人脸；人脸识别模型未下载，未做向量聚类，每个检测框暂为独立人物。",
            total_faces
        )
    };
    if !errors.is_empty() {
        message.push_str(&format!(" {} 张图推理失败。", errors.len()));
    }
    DetectResult {
        faces: total_faces,
        used_model: true,
        message,
    }
}


#[cfg(test)]
mod ignored_face_tests {
    use super::*;

    #[test]
    fn ignored_face_not_resurrected_by_redetection() {
        let ig = vec![IgnoredFace {
            bbox: r#"{"x":0.1,"y":0.1,"w":0.2,"h":0.2}"#.into(),
            embedding: vec![1.0, 0.0],
            removed_person_id: Some(7),
        }];
        // 同位置重检 -> 跳过
        assert!(should_skip_ignored(r#"{"x":0.11,"y":0.1,"w":0.2,"h":0.2}"#, &[], None, &ig));
        // 不同位置、不同人物 -> 不跳过
        assert!(!should_skip_ignored(r#"{"x":0.7,"y":0.7,"w":0.2,"h":0.2}"#, &[0.0, 1.0], Some(8), &ig));
        // 位置漂移但向量高度相似且聚类回被移除人物 -> 跳过
        assert!(should_skip_ignored(r#"{"x":0.7,"y":0.7,"w":0.2,"h":0.2}"#, &[1.0, 0.0], Some(7), &ig));
        // 向量相似但聚类到其他人物 -> 允许（用户可改派）
        assert!(!should_skip_ignored(r#"{"x":0.7,"y":0.7,"w":0.2,"h":0.2}"#, &[1.0, 0.0], Some(9), &ig));
    }
}
