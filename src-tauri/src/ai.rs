//! AI：自动分类（Chinese-CLIP 真 zero-shot）+ 人脸检测/识别（YuNet + SFace，ort 2.x）。
//!
//! 诚实原则：
//! - 模型文件不存在 -> 返回明确的 model_missing / used_model=false，绝不编造结果。
//! - 分类复用语义搜索的 Chinese-CLIP 双塔（中文标签原生 zero-shot），不再下载英文
//!   CLIP：其 ONNX 导出只有图像塔、没有文本塔，根本做不了文本匹配，旧实现只能
//!   启发式冒充。CN-CLIP 未下载时才走启发式 fallback 并明确标注 fallback=true。
//! - 人脸：YuNet 检测（640x640 letterbox，BGR 原始像素）+ SFace 识别
//!   （5 点相似变换对齐 112x112，RGB 原始像素，128 维）。参数按 OpenCV Zoo
//!   官方实现实测（见 docs/feature-audit 与 ignored 真实模型测试）。
//! - 重检不破坏人工整理：新检测框与已有的人脸按 IoU 匹配，命中的保留原
//!   person_id（已命名/合并/拆分/改派都不动），ignored 记录防复活；
//!   只有全新的人脸才走质心聚类。检测失败不标 faces_checked、不动旧记录。

use crate::db::{self, Asset};
use crate::AppState;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 内置标签词表。扩充原则：常见类补齐（合影/儿童/运动/室内/
/// 海滩/山川/城市），但不收「商品」这类与美食/室内大面积重叠、
/// 实测会吸走人像/美食图的类；风景与海滩/山川、人像与合影/儿童
/// 有包含关系，靠 top2 一并给出，不硬分。
pub const DEFAULT_LABELS: &[&str] = &[
    "风景", "人像", "美食", "建筑", "截图", "文档", "动物", "夜景", "植物", "车辆",
    "合影", "儿童", "运动", "室内", "海滩", "山川", "城市",
];

/// 分类模型文件 = Chinese-CLIP（与语义搜索共用同一文件）。
/// index_queue 用 clip_model_path 判断分类模型是否就绪，故此常量指向 cnclip。
pub const CLIP_MODEL_FILE: &str = crate::semantic::CNCLIP_MODEL_FILE;
/// 旧英文 CLIP 单塔模型（已退役，仅用于状态文案提示可删除）。
pub const LEGACY_CLIP_MODEL_FILE: &str = "clip-vit-b32.onnx";
pub const FACE_DET_MODEL_FILE: &str = "face-det.onnx";
pub const FACE_REC_MODEL_FILE: &str = "face-rec-sface.onnx";

pub const YUNET_INPUT_SIZE: u32 = 640;
pub const YUNET_CONF_THRESHOLD: f32 = 0.6;
pub const YUNET_NMS_IOU: f32 = 0.3;
/// SFace 余弦聚类阈值：官方同人判定 0.363，取 0.4 略严，减少误合并。
pub const FACE_CLUSTER_THRESHOLD: f32 = 0.4;
pub const SFACE_EMBEDDING_DIM: usize = 128;
/// SFace 112x112 对齐模板（右眼/左眼/鼻/右嘴/左嘴），OpenCV FaceRecognizerSF 同款。
pub const SFACE_TEMPLATE: [(f32, f32); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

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
/// clip_available = Chinese-CLIP 模型+词表齐全（分类 zero-shot 就绪）；
/// face_available = YuNet 检测 + SFace 识别两件套齐全。
pub fn ai_status(state: &AppState) -> db::AiStatus {
    let (cnclip, vocab) = crate::semantic::cnclip_paths(state);
    let face_det = face_det_model_path(state);
    let face_rec = face_rec_model_path(state);
    let ffmpeg_available = crate::proc::command("ffprobe")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let clip_available = cnclip.exists() && vocab.exists();
    let face_available = face_det.exists() && face_rec.exists();
    let mut note = String::new();
    let mut push_note = |s: &str| {
        if !note.is_empty() {
            note.push(' ');
        }
        note.push_str(s);
    };
    if !clip_available {
        push_note("Chinese-CLIP 模型未下载（分类与语义搜索共用，约 190.8MB）；分类将使用启发式 fallback。");
    }
    if state.models_dir().join(LEGACY_CLIP_MODEL_FILE).exists() {
        push_note("检测到旧英文 CLIP 模型 clip-vit-b32.onnx（单图像塔、无法 zero-shot），已不再使用，可手动删除释放空间。");
    }
    if !face_det.exists() {
        push_note("人脸检测模型未下载（models/face-det.onnx，YuNet）。");
    } else if !face_rec.exists() {
        push_note("人脸识别模型未下载（models/face-rec-sface.onnx，SFace）；只能检测人脸框、无法按人物聚类，点「下载」补齐两件套。");
    }
    if !ffmpeg_available {
        push_note("未找到 ffprobe/ffmpeg，视频元数据与首帧缩略图不可用。");
    }
    if note.is_empty() {
        note.push_str("模型齐全。");
    }
    db::AiStatus {
        clip_available,
        face_available,
        clip_path: clip_available.then(|| cnclip.to_string_lossy().to_string()),
        face_path: face_det.exists().then(|| face_det.to_string_lossy().to_string()),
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

fn load_session(path: &Path) -> Result<ort::session::Session, String> {
    crate::ort_session(path)
}

/// 单输入模型推理：返回全部输出（name -> 展平数据）。
/// 人脸模型会话缓存：YuNet+SFace 两个 Session 全进程只保留一份，
/// 模型文件指纹变化或下载完成后显式失效才重载。
/// 旧实现每次检测（自动队列每块 20 张）都重载两个模型。
/// 按单张图粒度取锁。识别模型缺失/加载失败时缓存「只检测」状态
/// 与说明文案，文件补齐后指纹变化自动重载。
struct FaceSessions {
    det: ort::session::Session,
    rec: Option<ort::session::Session>,
    rec_note: String,
}

static FACE_CACHE: std::sync::Mutex<
    Option<(
        (crate::ModelFingerprint, Option<crate::ModelFingerprint>),
        FaceSessions,
    )>,
> = std::sync::Mutex::new(None);

pub fn invalidate_face_cache() {
    *crate::lock_poison(&FACE_CACHE) = None;
}

fn with_face_sessions<T>(
    state: &AppState,
    f: impl FnOnce(&mut ort::session::Session, Option<&mut ort::session::Session>, &str) -> Result<T, String>,
) -> Result<T, String> {
    let det_path = face_det_model_path(state);
    let rec_path = face_rec_model_path(state);
    let fingerprint = (
        crate::model_fingerprint(&det_path),
        if rec_path.exists() {
            Some(crate::model_fingerprint(&rec_path))
        } else {
            None
        },
    );
    let mut guard = crate::lock_poison(&FACE_CACHE);
    // 模型文件运行中被删时继续用已加载会话
    let stale = guard
        .as_ref()
        .map(|(fp, _)| *fp != fingerprint && fingerprint.0 .1 > 0)
        .unwrap_or(true);
    if stale {
        // 检测模型加载失败不缓存：修好文件后下次调用直接重试
        let det = load_session(&det_path)?;
        let (rec, rec_note) = if rec_path.exists() {
            match load_session(&rec_path) {
                Ok(s) => (Some(s), String::new()),
                Err(e) => (None, format!("识别模型加载失败（{}），本次只检测不聚类。", e)),
            }
        } else {
            (
                None,
                "人脸识别模型未下载（face-rec-sface.onnx），本次只检测人脸框、未按人物聚类；下载后重跑检测即可聚类。".to_string(),
            )
        };
        *guard = Some((fingerprint, FaceSessions { det, rec, rec_note }));
    }
    let (_, sessions) = guard.as_mut().expect("sessions just loaded");
    f(&mut sessions.det, sessions.rec.as_mut(), &sessions.rec_note)
}

fn run_session(
    session: &mut ort::session::Session,
    shape: (usize, usize, usize, usize),
    data: Vec<f32>,
) -> Result<HashMap<String, Vec<f32>>, String> {
    let array = ndarray::Array::from_shape_vec(shape, data)
        .map_err(|e| format!("构造输入张量失败: {}", e))?;
    let input_name = session
        .inputs()
        .first()
        .map(|o| o.name().to_string())
        .ok_or("模型没有输入")?;
    let out_names: Vec<String> = session.outputs().iter().map(|o| o.name().to_string()).collect();
    let tensor =
        ort::value::Tensor::from_array(array).map_err(|e| format!("Tensor 构造失败: {}", e))?;
    let outputs = session
        .run(ort::inputs![input_name.as_str() => tensor])
        .map_err(|e| format!("ONNX 推理失败: {}", e))?;
    let mut map = HashMap::new();
    for (i, name) in out_names.iter().enumerate() {
        let (_shape, data) = outputs[i]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("提取输出 {} 失败: {}", name, e))?;
        map.insert(name.clone(), data.to_vec());
    }
    Ok(map)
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
    if contains_any(&["food", "美食", "菜肴", "coffee", "咖啡", "餐厅", "eat"]) {
        push("美食", &mut out);
    }
    if contains_any(&["cat", "dog", "猫", "狗", "bird", "鸟", "animal", "动物", "pet", "宠物"]) {
        push("动物", &mut out);
    }
    if contains_any(&["building", "建筑", "tower", "bridge", "house", "楼房"]) {
        push("建筑", &mut out);
    }
    if contains_any(&["flower", "花朵", "plant", "植物", "tree", "树木", "leaf", "草地"]) {
        push("植物", &mut out);
    }
    if contains_any(&["car", "bus", "train", "bike", "自行车", "汽车", "车辆"]) {
        push("车辆", &mut out);
    }
    if contains_any(&["night", "夜景", "moon", "月亮", "neon", "夜晚"]) {
        push("夜景", &mut out);
    }
    if contains_any(&["portrait", "人像", "selfie", "自拍", "face", "people"]) {
        push("人像", &mut out);
    }
    if contains_any(&["doc", "文档", "paper", "pdf", "slide", "ppt", "合同", "票据", "发票"]) {
        push("文档", &mut out);
    }
    // 无强信号就不给标签（宁缺毋滥）：旧实现按长宽比硬给
    // 「风景/人像」纯属乱猜，是误判主因之一，已删除。
    let _ = aspect;
    out.truncate(2);
    out
}

/// zero-shot 置信门槛。CN-CLIP 标签分数绝对值区分度差：本地实测
/// （量化模型 + 描述句提示词）真实感/合成样本 top1 多在 0.37–0.42，
/// 噪声/纯色图 top1 也能到 0.39–0.43，单看绝对分拦不住误判；
/// 但 top1 相对全标签分布的突出度 z=(top1-mean)/std 区分明显：
/// 有明确类别的样本 z≈1.9–2.5，噪声 1.34、纯色 1.60、无明确
/// 类别的合成图 1.39。故门槛 = 绝对下限 0.34（语义搜索实测
/// 无关带上沿）+ z>=1.7；不达标不给标签（界面显示「未分类」），
/// 宁缺毋滥。top2 与 top1 分差 <=0.015 且自身过下限时一并给出。
pub const LABEL_SCORE_FLOOR: f32 = 0.34;
pub const LABEL_Z_MIN: f32 = 1.7;

fn pick_zero_shot_labels(scored: &[(String, f32)]) -> Vec<String> {
    let Some((label, top)) = scored.first() else {
        return Vec::new();
    };
    if *top < LABEL_SCORE_FLOOR {
        return Vec::new();
    }
    if scored.len() >= 3 {
        let n = scored.len() as f32;
        let mean = scored.iter().map(|(_, s)| s).sum::<f32>() / n;
        let var = scored.iter().map(|(_, s)| (s - mean) * (s - mean)).sum::<f32>() / n;
        let std = var.sqrt();
        if std > 0.0 && (top - mean) / std < LABEL_Z_MIN {
            return Vec::new();
        }
    }
    let mut out = vec![label.clone()];
    if let Some((label2, score2)) = scored.get(1) {
        if top - score2 <= 0.015 && *score2 >= LABEL_SCORE_FLOOR {
            out.push(label2.clone());
        }
    }
    out
}

/// 分类入口：Chinese-CLIP 可用时真 zero-shot（中文标签提示词匹配），
/// 否则启发式 fallback 并如实说明。视频无图像塔输入，始终启发式。
pub fn classify_assets(state: &AppState, ids: Option<Vec<i64>>) -> ClassifyResult {
    classify_assets_ctx(state, ids, &crate::tasks::TaskContext::none())
}

pub fn classify_assets_ctx(
    state: &AppState,
    ids: Option<Vec<i64>>,
    ctx: &crate::tasks::TaskContext,
) -> ClassifyResult {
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
    let assets: Vec<Asset> = match &ids {
        Some(list) => {
            // 整批 IN 查询（旧实现逐 id 查询）；按 id 序与队列一致
            let mut out = Vec::new();
            for chunk in list.chunks(5000) {
                let in_list = chunk.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
                if let Ok(mut stmt) = conn.prepare(&format!(
                    "SELECT {} FROM assets WHERE id IN ({}) AND deleted_at IS NULL ORDER BY id",
                    db::ASSET_COLUMNS, in_list
                )) {
                    if let Ok(rows) = stmt.query_map([], db::asset_from_row) {
                        out.extend(rows.flatten());
                    }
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

    let mut classifier = match crate::semantic::ZeroShotClassifier::new(state, &labels) {
        Ok(c) => Some(c),
        Err(_) => None,
    };
    let model_ready = classifier.is_some();

    // 已有语义索引向量可直接复用打分，免重复跑图像塔；只加载
    // 本批目标的向量（旧实现整库加载，30000 条约 61MB/块，
    // 自动队列每块 20 张也全量加载）。无模型时不预加载。
    let mut existing_emb: HashMap<i64, Vec<f32>> = HashMap::new();
    if model_ready {
        let target_ids: Vec<i64> = assets.iter().map(|a| a.id).collect();
        for chunk in target_ids.chunks(5000) {
            let in_list = chunk.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
            if let Ok(mut stmt) = conn.prepare(&format!(
                "SELECT asset_id, vec FROM embeddings WHERE asset_id IN ({})",
                in_list
            )) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
                }) {
                    for row in rows.flatten() {
                        existing_emb.insert(row.0, crate::semantic::blob_to_embedding(&row.1));
                    }
                }
            }
        }
    }

    let mut classified = 0i64;
    let mut zero_shot_count = 0i64;
    let mut heuristic_count = 0i64;
    let mut unclassified_count = 0i64;
    let total = assets.len() as u64;
    ctx.report(0, total, "AI 分类");
    let mut cancelled = false;
    // 待写结果：(asset_id, ai_tags_json, 回填向量 blob)
    let mut writes: Vec<(i64, String, Option<Vec<u8>>, &'static str)> = Vec::new();
    let flush_writes = |conn: &rusqlite::Connection,
                            writes: &mut Vec<(i64, String, Option<Vec<u8>>, &'static str)>,
                            classified: &mut i64| {
        if writes.is_empty() {
            return;
        }
        if let Ok(tx) = conn.unchecked_transaction() {
            let mut ok = 0i64;
            {
                if let Ok(mut upd) = tx.prepare("UPDATE assets SET ai_tags = ?1, ai_tag_source = ?3 WHERE id = ?2") {
                    if let Ok(mut ins) = tx.prepare(
                        "INSERT OR IGNORE INTO embeddings (asset_id, vec) VALUES (?2, ?1)",
                    ) {
                        for (id, json, emb_blob, source) in writes.iter() {
                            if let Some(blob) = emb_blob {
                                let _ = ins.execute(rusqlite::params![blob, id]);
                            }
                            if upd.execute(rusqlite::params![json, id, source]).is_ok() {
                                ok += 1;
                            }
                        }
                    }
                }
            }
            if tx.commit().is_ok() {
                *classified += ok;
            }
        }
        writes.clear();
    };
    let mut done = 0usize;
    'outer: for chunk in assets.chunks(crate::semantic::ENCODE_BATCH) {
        // 取消检查在批处理前：已分类保留，未处理项 ai_tags 不动
        if ctx.checkpoint() {
            cancelled = true;
            break 'outer;
        }
        // 本批需编码的图片（无现成向量）：一次批推理
        let mut encoded: HashMap<i64, Vec<f32>> = HashMap::new();
        if let Some(clf) = classifier.as_mut() {
            let need: Vec<&Asset> = chunk
                .iter()
                .filter(|a| {
                    a.kind == "image"
                        && !matches!(existing_emb.get(&a.id), Some(e) if !e.is_empty())
                })
                .collect();
            if !need.is_empty() {
                let paths: Vec<&Path> = need.iter().map(|a| Path::new(&a.path)).collect();
                for (asset, result) in need.iter().zip(clf.encode_images_batch(&paths)) {
                    if let Ok(emb) = result {
                        encoded.insert(asset.id, emb);
                    }
                }
            }
        }
        for asset in chunk {
            // 人工纠正过的标签重跑分类不覆盖
            if asset.ai_tag_source == "manual" {
                continue;
            }
            let mut tags: Vec<String> = Vec::new();
            let mut backfill: Option<Vec<u8>> = None;
            let mut scored_by_model = false;
            if asset.kind == "image" {
                if let Some(clf) = classifier.as_ref() {
                    let emb = match existing_emb.get(&asset.id) {
                        Some(e) if !e.is_empty() => Some(e.clone()),
                        _ => encoded.get(&asset.id).cloned(),
                    };
                    if let Some(emb) = emb {
                        if !existing_emb.contains_key(&asset.id) {
                            // 顺手回填语义索引，语义搜索可直接用
                            backfill = Some(crate::semantic::embedding_to_blob(&emb));
                        }
                        scored_by_model = true;
                        tags = pick_zero_shot_labels(&clf.score_embedding(&emb));
                        if tags.is_empty() {
                            // 置信不足：明确未分类，不再启发式硬凑标签
                            unclassified_count += 1;
                        } else {
                            zero_shot_count += 1;
                        }
                    }
                }
            }
            let mut source = "zero_shot";
            if !scored_by_model {
                // 无模型/视频/解码失败才启发式；无强信号返回空
                tags = heuristic_labels(asset, &labels);
                // 启发式结果本轮不再反复入队；模型下载成功时会把
                // heuristic_final 图片重置为待重分类（见 download_model）
                source = "heuristic_final";
                if !tags.is_empty() {
                    heuristic_count += 1;
                }
            }
            // 空标签也落库（ai_tags='[]' + 来源），标记已处理，
            // 避免待分类队列反复重跑；界面据来源显示「未分类」。
            let json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into());
            writes.push((asset.id, json, backfill, source));
        }
        done += chunk.len();
        if writes.len() >= 64 {
            flush_writes(&conn, &mut writes, &mut classified);
        }
        ctx.report(done as u64, total, "AI 分类");
    }
    flush_writes(&conn, &mut writes, &mut classified);
    if zero_shot_count > 0 {
        crate::semantic::invalidate_embedding_cache();
    }
    let legacy = state.models_dir().join(LEGACY_CLIP_MODEL_FILE).exists();
    let (used_clip, fallback, message) = if zero_shot_count > 0 {
        (
            true,
            false,
            format!(
                "Chinese-CLIP zero-shot 分类 {} 张{}{}。",
                zero_shot_count,
                if unclassified_count > 0 {
                    format!("，{} 张置信不足未分类（不硬给标签）", unclassified_count)
                } else {
                    String::new()
                },
                if heuristic_count > 0 {
                    format!("，另 {} 项为启发式（视频或图片解码失败）", heuristic_count)
                } else {
                    String::new()
                }
            ),
        )
    } else if model_ready {
        (
            false,
            true,
            "Chinese-CLIP 模型可用，但没有可 zero-shot 分类的图片（可能全是视频或解码失败）；已用启发式分类。".to_string(),
        )
    } else if legacy {
        (
            false,
            true,
            "Chinese-CLIP 模型未下载（model_missing）；旧英文 CLIP 为单图像塔、无文本塔，无法 zero-shot，已用启发式分类（fallback=true）。下载 Chinese-CLIP 后可真 zero-shot 分类。".to_string(),
        )
    } else {
        (
            false,
            true,
            "Chinese-CLIP 模型未下载（model_missing），已用启发式分类（仅文件名/EXIF 强关键词，无信号不给标签），fallback=true。".to_string(),
        )
    };
    ClassifyResult {
        classified,
        used_clip,
        fallback,
        message: if cancelled {
            format!(
                "AI 分类已取消：已分类 {} 项，未处理项未标记，可再次运行续跑。",
                classified
            )
        } else {
            message
        },
    }
}

// ---------------------------------------------------------------------------
// YuNet 人脸检测
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DetectedFace {
    /// 原图（EXIF 摆正后）像素坐标
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub score: f32,
    /// 右眼/左眼/鼻/右嘴/左嘴，原图坐标
    pub landmarks: [(f32, f32); 5],
}

/// YuNet 预处理：等比缩放 + 黑边 letterbox 到 640x640，BGR、原始 0-255 f32、无归一化。
/// 返回 (CHW 数据, scale, pad_x, pad_y)，坐标映射回原图：(v - pad) / scale。
fn yunet_letterbox(img: &image::RgbImage) -> (Vec<f32>, f32, f32, f32) {
    let size = YUNET_INPUT_SIZE;
    let (w, h) = (img.width(), img.height());
    let scale = (size as f32 / w as f32).min(size as f32 / h as f32);
    let nw = ((w as f32 * scale).round() as u32).clamp(1, size);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, size);
    let resized = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle);
    let pad_x = (size - nw) / 2;
    let pad_y = (size - nh) / 2;
    let n = size as usize;
    let mut data = vec![0f32; 3 * n * n];
    for y in 0..nh {
        for x in 0..nw {
            let px = resized.get_pixel(x, y);
            let dx = (x + pad_x) as usize;
            let dy = (y + pad_y) as usize;
            // BGR 通道序
            data[dy * n + dx] = px[2] as f32;
            data[n * n + dy * n + dx] = px[1] as f32;
            data[2 * n * n + dy * n + dx] = px[0] as f32;
        }
    }
    (data, scale, pad_x as f32, pad_y as f32)
}

fn box_iou(a: &DetectedFace, b: &DetectedFace) -> f32 {
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    let x2 = (a.x + a.w).min(b.x + b.w);
    let y2 = (a.y + a.h).min(b.y + b.h);
    if x2 <= x1 || y2 <= y1 {
        return 0.0;
    }
    let inter = (x2 - x1) * (y2 - y1);
    let union = a.w * a.h + b.w * b.h - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn nms(mut faces: Vec<DetectedFace>, iou_threshold: f32) -> Vec<DetectedFace> {
    faces.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    let mut kept: Vec<DetectedFace> = Vec::new();
    for face in faces {
        if kept.iter().all(|k| box_iou(k, &face) <= iou_threshold) {
            kept.push(face);
        }
    }
    kept
}

/// 解码 YuNet 12 输出（cls/obj/bbox/kps × stride 8/16/32），公式同 OpenCV face_detect.cpp：
/// score = sqrt(clamp(cls) * clamp(obj))；cx = (col + bbox0) * s；w = exp(bbox2) * s；
/// 关键点 (col + kps[2i]) * s。坐标经 letterbox 逆映射回原图。
fn decode_yunet(
    outputs: &HashMap<String, Vec<f32>>,
    scale: f32,
    pad_x: f32,
    pad_y: f32,
    img_w: u32,
    img_h: u32,
) -> Result<Vec<DetectedFace>, String> {
    let mut faces = Vec::new();
    for stride in [8usize, 16, 32] {
        let get = |kind: &str| -> Result<&Vec<f32>, String> {
            outputs
                .get(&format!("{}_{}", kind, stride))
                .ok_or_else(|| format!("YuNet 输出缺失 {}_{}（模型文件可能不对）", kind, stride))
        };
        let cls = get("cls")?;
        let obj = get("obj")?;
        let bbox = get("bbox")?;
        let kps = get("kps")?;
        let cols = YUNET_INPUT_SIZE as usize / stride;
        let cells = cols * cols;
        if cls.len() < cells || obj.len() < cells || bbox.len() < cells * 4 || kps.len() < cells * 10 {
            return Err(format!("YuNet stride {} 输出尺寸异常", stride));
        }
        let s = stride as f32;
        for idx in 0..cells {
            let score = (cls[idx].clamp(0.0, 1.0) * obj[idx].clamp(0.0, 1.0)).sqrt();
            if score < YUNET_CONF_THRESHOLD {
                continue;
            }
            let col = (idx % cols) as f32;
            let row = (idx / cols) as f32;
            let b = &bbox[idx * 4..idx * 4 + 4];
            let cx = (col + b[0]) * s;
            let cy = (row + b[1]) * s;
            let w = b[2].exp() * s;
            let h = b[3].exp() * s;
            let mut landmarks = [(0f32, 0f32); 5];
            for i in 0..5 {
                let kx = (col + kps[idx * 10 + i * 2]) * s;
                let ky = (row + kps[idx * 10 + i * 2 + 1]) * s;
                landmarks[i] = ((kx - pad_x) / scale, (ky - pad_y) / scale);
            }
            let x = ((cx - w / 2.0) - pad_x) / scale;
            let y = ((cy - h / 2.0) - pad_y) / scale;
            let w = w / scale;
            let h = h / scale;
            if w <= 1.0 || h <= 1.0 {
                continue;
            }
            // 裁到图像范围内（框可部分出界，关键点保留原值供对齐）
            let x0 = x.clamp(0.0, img_w as f32);
            let y0 = y.clamp(0.0, img_h as f32);
            let x1 = (x + w).clamp(0.0, img_w as f32);
            let y1 = (y + h).clamp(0.0, img_h as f32);
            if x1 - x0 <= 1.0 || y1 - y0 <= 1.0 {
                continue;
            }
            faces.push(DetectedFace {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
                score,
                landmarks,
            });
        }
    }
    Ok(nms(faces, YUNET_NMS_IOU))
}

fn detect_in_image(
    session: &mut ort::session::Session,
    img: &image::RgbImage,
) -> Result<Vec<DetectedFace>, String> {
    let (data, scale, pad_x, pad_y) = yunet_letterbox(img);
    let n = YUNET_INPUT_SIZE as usize;
    let outputs = run_session(session, (1, 3, n, n), data)?;
    decode_yunet(&outputs, scale, pad_x, pad_y, img.width(), img.height())
}

// ---------------------------------------------------------------------------
// SFace 人脸识别：5 点相似变换对齐 + 128 维向量
// ---------------------------------------------------------------------------

/// 相似变换（Umeyama / estimateAffinePartial2D 等效）：
/// x' = a*x - b*y + tx；y' = b*x + a*y + ty。返回 [a, b, tx, ty]。
fn similarity_transform(src: &[(f32, f32); 5], dst: &[(f32, f32); 5]) -> Option<[f32; 4]> {
    let n = 5.0f32;
    let (mut msx, mut msy, mut mdx, mut mdy) = (0f32, 0f32, 0f32, 0f32);
    for i in 0..5 {
        msx += src[i].0;
        msy += src[i].1;
        mdx += dst[i].0;
        mdy += dst[i].1;
    }
    msx /= n;
    msy /= n;
    mdx /= n;
    mdy /= n;
    // a + i*b = Σ (dst-cd)·conj(src-cs) / Σ |src-cs|²
    let (mut num_re, mut num_im, mut den) = (0f32, 0f32, 0f32);
    for i in 0..5 {
        let (sx, sy) = (src[i].0 - msx, src[i].1 - msy);
        let (dx, dy) = (dst[i].0 - mdx, dst[i].1 - mdy);
        num_re += dx * sx + dy * sy;
        num_im += dy * sx - dx * sy;
        den += sx * sx + sy * sy;
    }
    if den <= f32::EPSILON {
        return None;
    }
    let a = num_re / den;
    let b = num_im / den;
    let tx = mdx - (a * msx - b * msy);
    let ty = mdy - (b * msx + a * msy);
    Some([a, b, tx, ty])
}

/// 按关键点对齐裁剪到 112x112：逆映射 + 双线性采样，RGB 原始 0-255，CHW。
fn align_face(img: &image::RgbImage, landmarks: &[(f32, f32); 5]) -> Result<Vec<f32>, String> {
    let [a, b, tx, ty] = similarity_transform(landmarks, &SFACE_TEMPLATE)
        .ok_or("人脸关键点退化，无法对齐")?;
    let det = a * a + b * b;
    if det <= f32::EPSILON {
        return Err("人脸对齐变换退化".into());
    }
    // 逆变换：src = R^T (dst - t) / det，其中 R = [[a,-b],[b,a]]
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let size = 112usize;
    let mut data = vec![0f32; 3 * size * size];
    for dy in 0..size {
        for dx in 0..size {
            let (ux, uy) = (dx as f32 - tx, dy as f32 - ty);
            let sx = (a * ux + b * uy) / det;
            let sy = (-b * ux + a * uy) / det;
            if sx < 0.0 || sy < 0.0 || sx > iw - 1.0 || sy > ih - 1.0 {
                continue; // 界外填 0
            }
            let x0 = sx.floor();
            let y0 = sy.floor();
            let x1 = (x0 + 1.0).min(iw - 1.0);
            let y1 = (y0 + 1.0).min(ih - 1.0);
            let fx = sx - x0;
            let fy = sy - y0;
            for c in 0..3 {
                let p00 = img.get_pixel(x0 as u32, y0 as u32)[c] as f32;
                let p10 = img.get_pixel(x1 as u32, y0 as u32)[c] as f32;
                let p01 = img.get_pixel(x0 as u32, y1 as u32)[c] as f32;
                let p11 = img.get_pixel(x1 as u32, y1 as u32)[c] as f32;
                let v = p00 * (1.0 - fx) * (1.0 - fy)
                    + p10 * fx * (1.0 - fy)
                    + p01 * (1.0 - fx) * fy
                    + p11 * fx * fy;
                data[c * size * size + dy * size + dx] = v;
            }
        }
    }
    Ok(data)
}

fn sface_embedding(
    session: &mut ort::session::Session,
    img: &image::RgbImage,
    landmarks: &[(f32, f32); 5],
) -> Result<Vec<f32>, String> {
    let data = align_face(img, landmarks)?;
    let outputs = run_session(session, (1, 3, 112, 112), data)?;
    let mut emb = outputs
        .into_values()
        .next()
        .ok_or("SFace 无输出")?;
    if emb.len() != SFACE_EMBEDDING_DIM {
        return Err(format!(
            "SFace 输出维数 {} != {}（模型文件可能不对）",
            emb.len(),
            SFACE_EMBEDDING_DIM
        ));
    }
    l2_normalize(&mut emb);
    Ok(emb)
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

// ---------------------------------------------------------------------------
// 人工整理保护：ignored 防复活 + 匹配式重检 + 质心聚类
// ---------------------------------------------------------------------------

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
    let x1 = ax.max(bx);
    let y1 = ay.max(by);
    let x2 = (ax + aw).min(bx + bw);
    let y2 = (ay + ah).min(by + bh);
    if x2 <= x1 || y2 <= y1 {
        return 0.0;
    }
    let inter = (x2 - x1) * (y2 - y1);
    let union = aw * ah + bw * bh - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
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

/// 一张新检测到的人脸（bbox 为归一化 JSON；embedding 为空 = 无识别模型/识别失败）。
#[derive(Clone, Debug)]
pub struct NewFace {
    pub bbox: String,
    pub confidence: f64,
    pub embedding: Vec<f32>,
}

struct PersonCluster {
    person_id: i64,
    /// 成员向量之和；质心方向 = sum 归一化（余弦与归一化质心等价）
    sum: Vec<f32>,
    count: usize,
}

/// 聚类状态：现有人物的质心（仅 128 维 SFace 向量参与；旧整图向量维数不符自动排除）。
pub struct ClusterState {
    persons: Vec<PersonCluster>,
    next_person_no: i64,
}

impl ClusterState {
    pub fn load(conn: &rusqlite::Connection) -> Self {
        let mut persons: Vec<PersonCluster> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT f.person_id, f.embedding FROM faces f JOIN assets a ON a.id = f.asset_id \
             WHERE f.person_id IS NOT NULL AND f.embedding IS NOT NULL AND f.ignored = 0 \
             AND a.deleted_at IS NULL AND a.hidden = 0",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            }) {
                for row in rows.flatten() {
                    let emb = blob_to_embedding(&row.1);
                    if emb.len() != SFACE_EMBEDDING_DIM {
                        continue;
                    }
                    match persons.iter_mut().find(|p| p.person_id == row.0) {
                        Some(p) => {
                            for (s, v) in p.sum.iter_mut().zip(emb.iter()) {
                                *s += v;
                            }
                            p.count += 1;
                        }
                        None => persons.push(PersonCluster {
                            person_id: row.0,
                            sum: emb,
                            count: 1,
                        }),
                    }
                }
            }
        }
        let next_person_no = conn
            .query_row("SELECT COUNT(*) FROM persons", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            + 1;
        Self {
            persons,
            next_person_no,
        }
    }

    /// 与各人物质心的最佳余弦（不落库、不新建）。
    fn best_match(&self, emb: &[f32]) -> Option<(i64, f32)> {
        if emb.len() != SFACE_EMBEDDING_DIM {
            return None;
        }
        let mut best: Option<(i64, f32)> = None;
        for p in &self.persons {
            let sim = cosine(emb, &p.sum);
            if best.map(|(_, s)| sim > s).unwrap_or(true) {
                best = Some((p.person_id, sim));
            }
        }
        best
    }

    /// 把向量计入某人物质心（新建人物时先建行）。
    fn absorb(&mut self, conn: &rusqlite::Connection, person_id: Option<i64>, emb: &[f32]) -> Option<i64> {
        let pid = match person_id {
            Some(pid) => pid,
            None => {
                let name = format!("人物{}", self.next_person_no);
                self.next_person_no += 1;
                conn.execute("INSERT INTO persons (name) VALUES (?1)", rusqlite::params![name])
                    .ok()?;
                conn.last_insert_rowid()
            }
        };
        if emb.len() == SFACE_EMBEDDING_DIM {
            match self.persons.iter_mut().find(|p| p.person_id == pid) {
                Some(p) => {
                    for (s, v) in p.sum.iter_mut().zip(emb.iter()) {
                        *s += v;
                    }
                    p.count += 1;
                }
                None => self.persons.push(PersonCluster {
                    person_id: pid,
                    sum: emb.to_vec(),
                    count: 1,
                }),
            }
        }
        Some(pid)
    }

    /// 质心向量替换：已有的人脸向量更新时 sum += new - old，避免重复计数。
    fn replace(&mut self, person_id: i64, old: &[f32], new: &[f32]) {
        if new.len() != SFACE_EMBEDDING_DIM {
            return;
        }
        match self.persons.iter_mut().find(|p| p.person_id == person_id) {
            Some(p) => {
                for (i, s) in p.sum.iter_mut().enumerate() {
                    *s += new[i] - old.get(i).cloned().unwrap_or(0.0);
                }
                if old.len() != SFACE_EMBEDDING_DIM {
                    p.count += 1;
                }
            }
            None => self.persons.push(PersonCluster {
                person_id,
                sum: new.to_vec(),
                count: 1,
            }),
        }
    }
}

/// 把一次检测结果写入某资产，保护人工整理：
/// - 与已有非 ignored 人脸 IoU>0.5 匹配的：原地更新框/置信度/向量，person_id 不动
///   （已命名/合并/拆分/改派全部保持）；原本未归属的借此机会聚类。
/// - 已有但本次未检出的：删除该人脸行（人物行保留，名字不丢）。
/// - 全新的人脸：先过 ignored 防复活，再按质心余弦 >= 阈值聚类，无识别向量则未归属。
/// 返回本次确认的人脸数（匹配 + 新增，不含被 ignored 跳过的）。
pub fn apply_detections(
    conn: &rusqlite::Connection,
    asset_id: i64,
    dets: &[NewFace],
    clusters: &mut ClusterState,
) -> i64 {
    let ignored = load_ignored_faces(conn, asset_id);
    let mut existing: Vec<(i64, String, Option<i64>, Vec<f32>)> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT id, bbox, person_id, embedding FROM faces WHERE asset_id = ?1 AND ignored = 0",
    ) {
        if let Ok(rows) = stmt.query_map(rusqlite::params![asset_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?,
            ))
        }) {
            for row in rows.flatten() {
                existing.push((
                    row.0,
                    row.1,
                    row.2,
                    row.3.map(|b| blob_to_embedding(&b)).unwrap_or_default(),
                ));
            }
        }
    }
    // 贪心匹配：IoU 降序逐对锁定
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (di, det) in dets.iter().enumerate() {
        for (ei, ex) in existing.iter().enumerate() {
            let iou = bbox_iou(&det.bbox, &ex.1);
            if iou > 0.5 {
                pairs.push((iou, di, ei));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut det_matched = vec![false; dets.len()];
    let mut ex_matched = vec![false; existing.len()];
    let mut confirmed = 0i64;
    for (_, di, ei) in pairs {
        if det_matched[di] || ex_matched[ei] {
            continue;
        }
        det_matched[di] = true;
        ex_matched[ei] = true;
        let det = &dets[di];
        let (face_id, _, person_id, old_emb) = &existing[ei];
        let blob: Option<Vec<u8>> = if det.embedding.is_empty() {
            None
        } else {
            Some(embedding_to_blob(&det.embedding))
        };
        // 向量缺失时保留旧向量，不清掉已有识别信息
        let _ = conn.execute(
            "UPDATE faces SET bbox = ?1, confidence = ?2, \
             embedding = COALESCE(?3, embedding) WHERE id = ?4",
            rusqlite::params![det.bbox, det.confidence, blob, face_id],
        );
        match person_id {
            Some(pid) => clusters.replace(*pid, old_emb, &det.embedding),
            None => {
                // 未归属的旧脸：现在有向量了就聚类（仍受 ignored 防复活约束）
                if det.embedding.len() == SFACE_EMBEDDING_DIM {
                    let best = clusters.best_match(&det.embedding);
                    let target = best
                        .filter(|(_, sim)| *sim >= FACE_CLUSTER_THRESHOLD)
                        .map(|(pid, _)| pid);
                    if !should_skip_ignored(&det.bbox, &det.embedding, target, &ignored) {
                        if let Some(pid) = clusters.absorb(conn, target, &det.embedding) {
                            let _ = conn.execute(
                                "UPDATE faces SET person_id = ?1 WHERE id = ?2",
                                rusqlite::params![pid, face_id],
                            );
                        }
                    }
                }
            }
        }
        confirmed += 1;
    }
    // 本次未检出的旧脸：已归属人物的保留（人工整理不因漏检/框偏移消失），
    // 未归属的删除（人物行保留；空人物在列表查询中被 HAVING 过滤）
    for (ei, ex) in existing.iter().enumerate() {
        if !ex_matched[ei] && ex.2.is_none() {
            let _ = conn.execute("DELETE FROM faces WHERE id = ?1", rusqlite::params![ex.0]);
        }
    }
    // 全新的人脸
    for (di, det) in dets.iter().enumerate() {
        if det_matched[di] {
            continue;
        }
        if should_skip_ignored(&det.bbox, &[], None, &ignored) {
            continue;
        }
        let person_id = if det.embedding.len() == SFACE_EMBEDDING_DIM {
            let best = clusters.best_match(&det.embedding);
            let target = best
                .filter(|(_, sim)| *sim >= FACE_CLUSTER_THRESHOLD)
                .map(|(pid, _)| pid);
            if should_skip_ignored(&det.bbox, &det.embedding, target, &ignored) {
                continue;
            }
            clusters.absorb(conn, target, &det.embedding)
        } else {
            None // 无识别向量：未归属，不编造人物
        };
        let blob: Option<Vec<u8>> = if det.embedding.is_empty() {
            None
        } else {
            Some(embedding_to_blob(&det.embedding))
        };
        if conn
            .execute(
                "INSERT INTO faces (asset_id, bbox, embedding, person_id, confidence) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![asset_id, det.bbox, blob, person_id, det.confidence],
            )
            .is_ok()
        {
            confirmed += 1;
        }
    }
    confirmed
}

pub fn detect_faces(state: &AppState, ids: Option<Vec<i64>>) -> DetectResult {
    detect_faces_ctx(state, ids, &crate::tasks::TaskContext::none())
}

pub fn detect_faces_ctx(
    state: &AppState,
    ids: Option<Vec<i64>>,
    ctx: &crate::tasks::TaskContext,
) -> DetectResult {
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
        Some(list) => {
            let mut out = Vec::new();
            for chunk in list.chunks(5000) {
                let in_list = chunk.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
                if let Ok(mut stmt) = conn.prepare(&format!(
                    "SELECT {} FROM assets WHERE id IN ({}) AND kind = 'image' AND deleted_at IS NULL ORDER BY id",
                    db::ASSET_COLUMNS, in_list
                )) {
                    if let Ok(rows) = stmt.query_map([], db::asset_from_row) {
                        out.extend(rows.flatten());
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

    // 模型加载失败直接返回：不标 faces_checked、不动已有人脸，修好模型后可重跑。
    // 会话走全进程缓存（with_face_sessions），此处先验证可用并取识别说明。
    let _ = &rec_path;
    let (rec_available, rec_note) = match with_face_sessions(state, |_, rec, note| {
        Ok((rec.is_some(), note.to_string()))
    }) {
        Ok(v) => v,
        Err(e) => {
            return DetectResult {
                faces: 0,
                used_model: false,
                message: format!("{}；未编造任何人脸。", e),
            }
        }
    };

    let mut clusters = ClusterState::load(&conn);
    let mut total_faces = 0i64;
    let mut errors: Vec<String> = Vec::new();
    let total = assets.len() as u64;
    ctx.report(0, total, "人脸检测");
    let mut cancelled = false;
    let mut done = 0usize;
    // 批处理：解码锁外并行，检测/识别/聚类串行（聚类有顺序依赖），
    // faces_checked 整批单事务回写。取消在批边界生效。
    'outer: for chunk in assets.chunks(8) {
        if ctx.checkpoint() {
            cancelled = true;
            break 'outer;
        }
        let decoded: Vec<Result<image::RgbImage, String>> = {
            use rayon::prelude::*;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(crate::thumbs::pool_size().clamp(1, 3))
                .build();
            match pool {
                Ok(pool) => pool.install(|| {
                    chunk
                        .par_iter()
                        .map(|a| {
                            crate::orientation::decode_oriented(Path::new(&a.path))
                                .map(|i| i.to_rgb8())
                        })
                        .collect()
                }),
                Err(_) => chunk
                    .iter()
                    .map(|a| {
                        crate::orientation::decode_oriented(Path::new(&a.path))
                            .map(|i| i.to_rgb8())
                    })
                    .collect(),
            }
        };
        let mut checked_ids: Vec<i64> = Vec::new();
        for (asset, img_result) in chunk.iter().zip(decoded) {
        // 解码/检测失败：旧人脸原样保留，不标 faces_checked，下轮可重试
        let img = match img_result {
            Ok(i) => i,
            Err(e) => {
                errors.push(format!("{}: {}", asset.filename, e));
                continue;
            }
        };
        let (iw, ih) = (img.width() as f64, img.height() as f64);
        // 检测+识别在会话缓存锁内完成（单张粒度）；解码在锁外
        let inference = with_face_sessions(state, |det_session, mut rec_session, _| {
            let detected = detect_in_image(det_session, &img)?;
            let mut dets: Vec<NewFace> = Vec::with_capacity(detected.len());
            let mut rec_errors: Vec<String> = Vec::new();
            for face in &detected {
                let embedding = match rec_session.as_mut() {
                    Some(rec) => match sface_embedding(rec, &img, &face.landmarks) {
                        Ok(e) => e,
                        Err(e) => {
                            rec_errors.push(format!("{}: 识别失败 {}", asset.filename, e));
                            Vec::new()
                        }
                    },
                    None => Vec::new(),
                };
                dets.push(NewFace {
                    bbox: serde_json::json!({
                        "x": face.x as f64 / iw,
                        "y": face.y as f64 / ih,
                        "w": face.w as f64 / iw,
                        "h": face.h as f64 / ih,
                    })
                    .to_string(),
                    confidence: face.score as f64,
                    embedding,
                });
            }
            Ok((dets, rec_errors))
        });
        let dets = match inference {
            Ok((dets, rec_errors)) => {
                errors.extend(rec_errors);
                dets
            }
            Err(e) => {
                errors.push(format!("{}: {}", asset.filename, e));
                continue;
            }
        };
        total_faces += apply_detections(&conn, asset.id, &dets, &mut clusters);
        // 识别模型不可用时不标记已检测：下载 SFace 后自动队列会重跑聚类
        if rec_available {
            checked_ids.push(asset.id);
        }
        }
        if !checked_ids.is_empty() {
            if let Ok(tx) = conn.unchecked_transaction() {
                if let Ok(mut stmt) =
                    tx.prepare("UPDATE assets SET faces_checked = 1 WHERE id = ?1")
                {
                    for id in &checked_ids {
                        let _ = stmt.execute(rusqlite::params![id]);
                    }
                }
                let _ = tx.commit();
            }
        }
        done += chunk.len();
        ctx.report(done as u64, total, "人脸检测");
    }
    let mut message = if cancelled {
        format!(
            "人脸检测已取消：已确认 {} 张人脸，未处理项未标记已检测，可再次运行续跑。",
            total_faces
        )
    } else if rec_available {
        format!(
            "检测完成，共 {} 张人脸（SFace 质心聚类，余弦阈值 {}）。",
            total_faces, FACE_CLUSTER_THRESHOLD
        )
    } else {
        format!("检测完成，共 {} 张人脸。{}", total_faces, rec_note)
    };
    if !errors.is_empty() {
        message.push_str(&format!(
            " {} 项失败（未标记已检测，可重试）：{}",
            errors.len(),
            errors.iter().take(3).cloned().collect::<Vec<_>>().join("；")
        ));
    }
    DetectResult {
        faces: total_faces,
        used_model: true,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_emb(seed: usize) -> Vec<f32> {
        // 确定性伪随机 128 维单位向量，不同 seed 近似正交
        let mut v: Vec<f32> = (0..SFACE_EMBEDDING_DIM)
            .map(|i| (((seed * 131 + i * 17) % 997) as f32 / 997.0) - 0.5)
            .collect();
        l2_normalize(&mut v);
        v
    }

    fn blend(a: &[f32], b: &[f32], wa: f32) -> Vec<f32> {
        let mut v: Vec<f32> = a
            .iter()
            .zip(b.iter())
            .map(|(x, y)| wa * x + (1.0 - wa) * y)
            .collect();
        l2_normalize(&mut v);
        v
    }

    #[test]
    fn ignored_face_not_resurrected_by_redetection() {
        let ig = vec![IgnoredFace {
            bbox: r#"{"x":0.1,"y":0.1,"w":0.2,"h":0.2}"#.into(),
            embedding: vec![1.0, 0.0],
            removed_person_id: Some(7),
        }];
        assert!(should_skip_ignored(r#"{"x":0.11,"y":0.1,"w":0.2,"h":0.2}"#, &[], None, &ig));
        assert!(!should_skip_ignored(r#"{"x":0.7,"y":0.7,"w":0.2,"h":0.2}"#, &[0.0, 1.0], Some(8), &ig));
        assert!(should_skip_ignored(r#"{"x":0.7,"y":0.7,"w":0.2,"h":0.2}"#, &[1.0, 0.0], Some(7), &ig));
        assert!(!should_skip_ignored(r#"{"x":0.7,"y":0.7,"w":0.2,"h":0.2}"#, &[1.0, 0.0], Some(9), &ig));
    }

    #[test]
    fn similarity_transform_recovers_known() {
        // 已知变换 a=1.2,b=0.5,tx=10,ty=-7 作用于模板，应能反解
        let src = SFACE_TEMPLATE;
        let dst: [(f32, f32); 5] = src.map(|(x, y)| (1.2 * x - 0.5 * y + 10.0, 0.5 * x + 1.2 * y - 7.0));
        let [a, b, tx, ty] = similarity_transform(&src, &dst).unwrap();
        assert!((a - 1.2).abs() < 1e-4 && (b - 0.5).abs() < 1e-4);
        assert!((tx - 10.0).abs() < 1e-3 && (ty + 7.0).abs() < 1e-3);
        // 模板对齐到自身应为恒等
        let [a, b, tx, ty] = similarity_transform(&SFACE_TEMPLATE, &SFACE_TEMPLATE).unwrap();
        assert!((a - 1.0).abs() < 1e-5 && b.abs() < 1e-5 && tx.abs() < 1e-4 && ty.abs() < 1e-4);
    }

    #[test]
    fn letterbox_geometry() {
        let img = image::RgbImage::new(1000, 500);
        let (data, scale, pad_x, pad_y) = yunet_letterbox(&img);
        assert_eq!(data.len(), 3 * 640 * 640);
        assert!((scale - 0.64).abs() < 1e-6);
        assert_eq!(pad_x, 0.0);
        assert_eq!(pad_y, 160.0);
    }

    #[test]
    fn decode_yunet_synthetic_cell() {
        // stride 8，cell (row=10,col=20)：score=sqrt(0.81*0.81)=0.81
        let mut outputs: HashMap<String, Vec<f32>> = HashMap::new();
        for stride in [8usize, 16, 32] {
            let cells = (640 / stride) * (640 / stride);
            outputs.insert(format!("cls_{}", stride), vec![0.0; cells]);
            outputs.insert(format!("obj_{}", stride), vec![0.0; cells]);
            outputs.insert(format!("bbox_{}", stride), vec![0.0; cells * 4]);
            outputs.insert(format!("kps_{}", stride), vec![0.0; cells * 10]);
        }
        let idx = 10 * 80 + 20;
        outputs.get_mut("cls_8").unwrap()[idx] = 0.81;
        outputs.get_mut("obj_8").unwrap()[idx] = 0.81;
        // cx=(20+0.5)*8=164, cy=(10+0.5)*8=84, w=exp(ln2)*8=16, h=exp(0)*8=8
        outputs.get_mut("bbox_8").unwrap()[idx * 4..idx * 4 + 4]
            .copy_from_slice(&[0.5, 0.5, 2.0f32.ln(), 0.0]);
        // 右眼关键点偏移 (0.25, 0.75) -> ((20.25)*8, (10.75)*8) = (162, 86)
        outputs.get_mut("kps_8").unwrap()[idx * 10] = 0.25;
        outputs.get_mut("kps_8").unwrap()[idx * 10 + 1] = 0.75;
        // letterbox: scale=0.5, pad=(10,20)；原图 1240x1200
        let faces = decode_yunet(&outputs, 0.5, 10.0, 20.0, 1240, 1200).unwrap();
        assert_eq!(faces.len(), 1);
        let f = &faces[0];
        assert!((f.score - 0.81).abs() < 1e-6);
        assert!((f.x - ((164.0 - 8.0 - 10.0) / 0.5)).abs() < 1e-3, "x={}", f.x);
        assert!((f.y - ((84.0 - 4.0 - 20.0) / 0.5)).abs() < 1e-3, "y={}", f.y);
        assert!((f.w - 32.0).abs() < 1e-3 && (f.h - 16.0).abs() < 1e-3);
        assert!((f.landmarks[0].0 - 304.0).abs() < 1e-3);
        assert!((f.landmarks[0].1 - 132.0).abs() < 1e-3);
    }

    #[test]
    fn nms_suppresses_overlap() {
        let mk = |x: f32, score: f32| DetectedFace {
            x,
            y: 0.0,
            w: 100.0,
            h: 100.0,
            score,
            landmarks: [(0.0, 0.0); 5],
        };
        let kept = nms(vec![mk(0.0, 0.9), mk(5.0, 0.8), mk(300.0, 0.7)], YUNET_NMS_IOU);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].score, 0.9);
    }

    #[test]
    fn pick_labels_top1_and_close_top2() {
        // 明确类别：top1 突出（z 高），top2 接近一并给出
        let mut scored = vec![
            ("风景".to_string(), 0.42),
            ("植物".to_string(), 0.41),
        ];
        // 其余 15 类低分（真实词表 17 类，z 突出度才有意义）
        for i in 0..15 {
            scored.push((format!("其它{}", i), 0.30 - i as f32 * 0.005));
        }
        assert_eq!(pick_zero_shot_labels(&scored), vec!["风景", "植物"]);
        let scored2 = vec![("文档".to_string(), 0.40), ("截图".to_string(), 0.35)];
        assert_eq!(pick_zero_shot_labels(&scored2), vec!["文档"]);
        assert!(pick_zero_shot_labels(&[]).is_empty());
        // 分数全挤在一起（噪声图实测形态）：不给标签
        let flat: Vec<(String, f32)> = (0..17)
            .map(|i| (format!("类{}", i), 0.40 - i as f32 * 0.002))
            .collect();
        assert!(pick_zero_shot_labels(&flat).is_empty(), "无突出类别应未分类");
        // top1 低于绝对下限：不给标签
        let low = vec![
            ("风景".to_string(), 0.30),
            ("植物".to_string(), 0.25),
            ("夜景".to_string(), 0.20),
        ];
        assert!(pick_zero_shot_labels(&low).is_empty());
    }

    #[test]
    fn heuristic_no_keyword_no_label() {
        let labels: Vec<String> = DEFAULT_LABELS.iter().map(|s| s.to_string()).collect();
        let mk = |filename: &str, w: i64, h: i64| Asset {
            id: 1,
            path: format!("/photos/{}", filename),
            filename: filename.into(),
            format: "jpg".into(),
            kind: "image".into(),
            size: 1,
            width: w,
            height: h,
            duration: 0.0,
            taken_at: None,
            created_at: String::new(),
            rating: 0,
            favorite: false,
            color: None,
            sha256: None,
            phash: None,
            ai_tags: vec![],
            ai_tag_source: String::new(),
            exif: Default::default(),
            thumb_small: None,
            thumb_large: None,
            missing: false,
            deleted_at: None,
            ocr_text: None,
            semantic_score: None,
            hidden: false,
            caption: None,
            edit_json: None,
            edited_preview: None,
            lat: None,
            lon: None,
            place_name: None,
            is_screenshot: false,
            is_pet: false,
            pet_label: None,
        };
        // 横图/竖图无关键词：不再按长宽比乱给风景/人像
        assert!(heuristic_labels(&mk("IMG_0001.jpg", 4000, 2000), &labels).is_empty());
        assert!(heuristic_labels(&mk("IMG_0002.jpg", 2000, 4000), &labels).is_empty());
        // 强关键词仍给
        assert_eq!(heuristic_labels(&mk("Screenshot_1.png", 1080, 2400), &labels), vec!["截图"]);
        assert_eq!(heuristic_labels(&mk("my-cat.jpg", 100, 100), &labels), vec!["动物"]);
    }

    fn test_state(tag: &str) -> AppState {
        let dir = std::env::temp_dir().join(format!("picnest-ai-test-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir);
        db::init_db(&state.db_path).unwrap();
        state
    }

    fn insert_asset(conn: &mut rusqlite::Connection, path: &str) -> i64 {
        let assets = vec![db::NewAsset {
            path: path.to_string(),
            filename: path.rsplit('/').next().unwrap_or(path).to_string(),
            format: "jpg".into(),
            kind: "image".into(),
            size: 1,
            width: 100,
            height: 100,
            duration: 0.0,
            taken_at: None,
            mtime: 1,
            sha256: None,
            phash: None,
            exif_json: "{}".into(), lat: None, lon: None,
        }];
        db::insert_assets_batch(conn, &assets).unwrap()[0]
    }

    /// 重检保护人工整理：已命名/拆分/移除误认在重跑检测后全部保持，
    /// 全新的人脸按质心聚类，未再检出的旧脸被清掉但人物名保留。
    #[test]
    fn redetection_preserves_manual_organization() {
        let state = test_state("preserve");
        let mut conn = db::connect(&state).unwrap();
        let asset_id = insert_asset(&mut conn, "/tmp/fake/group.jpg");
        let emb_a = unit_emb(1);
        let emb_b = unit_emb(2);
        let emb_c = unit_emb(3);
        // 人物：张三（已命名）、拆分出来的人物、被移除误认的目标人物
        conn.execute("INSERT INTO persons (name) VALUES ('张三')", []).unwrap();
        let zhang = conn.last_insert_rowid();
        conn.execute("INSERT INTO persons (name) VALUES ('李四')", []).unwrap();
        let li = conn.last_insert_rowid();
        let bbox = |x: f64| format!(r#"{{"x":{},"y":0.1,"w":0.15,"h":0.2}}"#, x);
        let ins = |conn: &rusqlite::Connection, x: f64, emb: &[f32], pid: Option<i64>, ignored: i64, removed: Option<i64>| {
            conn.execute(
                "INSERT INTO faces (asset_id, bbox, embedding, person_id, confidence, ignored, removed_person_id) \
                 VALUES (?1, ?2, ?3, ?4, 0.9, ?5, ?6)",
                rusqlite::params![asset_id, bbox(x), embedding_to_blob(emb), pid, ignored, removed],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let face_zhang = ins(&conn, 0.05, &emb_a, Some(zhang), 0, None);
        let face_li = ins(&conn, 0.30, &emb_b, Some(li), 0, None);
        // 用户把一张误认脸从张三移除（ignored）
        ins(&conn, 0.55, &emb_c, None, 1, Some(zhang));
        // 一张旧脸本次不再检出
        let face_stale = ins(&conn, 0.80, &unit_emb(4), Some(li), 0, None);

        let mut clusters = ClusterState::load(&conn);
        // 重检：张三/李四同位置（向量略变）、误认脸同位置复现、一张与张三高度相似的新脸
        let dets = vec![
            NewFace { bbox: bbox(0.06), confidence: 0.91, embedding: blend(&emb_a, &emb_b, 0.95) },
            NewFace { bbox: bbox(0.31), confidence: 0.92, embedding: blend(&emb_b, &emb_a, 0.95) },
            NewFace { bbox: bbox(0.55), confidence: 0.93, embedding: emb_c.clone() },
            NewFace { bbox: bbox(0.80), confidence: 0.90, embedding: blend(&emb_a, &emb_c, 0.9) },
        ];
        // 注意新脸与 stale 旧脸同 bbox 会被匹配保留李四——改到空位验证聚类
        let mut dets = dets;
        dets[3].bbox = bbox(0.82);
        dets[3].bbox = format!(r#"{{"x":0.82,"y":0.6,"w":0.15,"h":0.2}}"#);
        let confirmed = apply_detections(&conn, asset_id, &dets, &mut clusters);
        assert_eq!(confirmed, 3, "误认脸不应复活计数");

        let person_of = |face_id: i64| -> Option<i64> {
            conn.query_row(
                "SELECT person_id FROM faces WHERE id = ?1",
                rusqlite::params![face_id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(person_of(face_zhang), Some(zhang), "已命名人物归属被重检破坏");
        assert_eq!(person_of(face_li), Some(li), "拆分人物归属被重检破坏");
        // stale 旧脸已归属人物：漏检不删，人工整理保留
        let stale_left: i64 = conn
            .query_row("SELECT COUNT(*) FROM faces WHERE id = ?1", rusqlite::params![face_stale], |r| r.get(0))
            .unwrap();
        assert_eq!(stale_left, 1);
        // ignored 仍只有一条且未被加回
        let ignored_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM faces WHERE asset_id = ?1 AND ignored = 1", rusqlite::params![asset_id], |r| r.get(0))
            .unwrap();
        assert_eq!(ignored_count, 1);
        // 新脸聚类到张三（质心余弦 >= 0.4）
        let new_person: Option<i64> = conn
            .query_row(
                "SELECT person_id FROM faces WHERE asset_id = ?1 AND ignored = 0 AND bbox LIKE '%0.82%'",
                rusqlite::params![asset_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(new_person, Some(zhang));
        // 张三名字未被改动
        let name: String = conn
            .query_row("SELECT name FROM persons WHERE id = ?1", rusqlite::params![zhang], |r| r.get(0))
            .unwrap();
        assert_eq!(name, "张三");
    }

    /// 检测模型缺失/损坏：不标 faces_checked、不动已有人脸。
    #[test]
    fn failed_detection_does_not_mark_checked() {
        let state = test_state("failmark");
        let mut conn = db::connect(&state).unwrap();
        let asset_id = insert_asset(&mut conn, "/tmp/fake/a.jpg");
        drop(conn);
        // 模型缺失
        let r = detect_faces(&state, None);
        assert!(!r.used_model);
        // 模型损坏
        std::fs::create_dir_all(state.models_dir()).unwrap();
        std::fs::write(face_det_model_path(&state), b"not an onnx model").unwrap();
        let r = detect_faces(&state, None);
        assert!(!r.used_model, "损坏模型不应报成功: {}", r.message);
        let conn = db::connect(&state).unwrap();
        let checked: i64 = conn
            .query_row("SELECT faces_checked FROM assets WHERE id = ?1", rusqlite::params![asset_id], |r| r.get(0))
            .unwrap();
        assert_eq!(checked, 0, "检测失败却标了 faces_checked");
    }

    // -----------------------------------------------------------------------
    // 真实模型验证（默认忽略）：
    // PICNEST_MODELS_DIR=/tmp/picnest-models PICNEST_SAMPLES_DIR=/tmp/picnest-samples \
    // cargo test real_ -- --ignored --nocapture
    // -----------------------------------------------------------------------

    fn real_dirs() -> (PathBuf, PathBuf) {
        let models = std::env::var("PICNEST_MODELS_DIR").unwrap_or_else(|_| "/tmp/picnest-models".into());
        let samples = std::env::var("PICNEST_SAMPLES_DIR").unwrap_or_else(|_| "/tmp/picnest-samples".into());
        (PathBuf::from(models), PathBuf::from(samples))
    }

    #[test]
    #[ignore]
    fn real_yunet_sface() {
        let (models, samples) = real_dirs();
        let mut det = load_session(&models.join("face-det.onnx")).unwrap();
        let mut rec = load_session(&models.join("face-rec-sface.onnx")).unwrap();
        let lena = crate::orientation::decode_oriented(&samples.join("lena.jpg")).unwrap().to_rgb8();
        let faces = detect_in_image(&mut det, &lena).unwrap();
        println!("lena faces: {:?}", faces.iter().map(|f| (f.x, f.y, f.w, f.h, f.score)).collect::<Vec<_>>());
        assert_eq!(faces.len(), 1);
        let f = &faces[0];
        assert!((f.x - 209.6).abs() < 8.0 && (f.y - 181.6).abs() < 8.0, "lena 框偏离实测值: {:?}", f);
        assert!((f.w - 142.0).abs() < 12.0 && (f.h - 205.6).abs() < 12.0);
        assert!(f.score > 0.85, "score={}", f.score);
        let emb_lena = sface_embedding(&mut rec, &lena, &f.landmarks).unwrap();
        assert_eq!(emb_lena.len(), SFACE_EMBEDDING_DIM);

        // 同人变体 vs 异人
        let variant = crate::orientation::decode_oriented(&samples.join("lena_variant.jpg")).unwrap().to_rgb8();
        let vf = detect_in_image(&mut det, &variant).unwrap();
        assert!(!vf.is_empty(), "lena_variant 未检出人脸");
        let emb_variant = sface_embedding(&mut rec, &variant, &vf[0].landmarks).unwrap();
        let same = cosine(&emb_lena, &emb_variant);
        println!("SFace 同人余弦 lena vs variant: {:.4}", same);

        let other = crate::orientation::decode_oriented(&samples.join("face1.jpg")).unwrap().to_rgb8();
        let of = detect_in_image(&mut det, &other).unwrap();
        println!("face1 faces: {}", of.len());
        assert!(!of.is_empty(), "face1 未检出人脸");
        let emb_other = sface_embedding(&mut rec, &other, &of[0].landmarks).unwrap();
        let diff = cosine(&emb_lena, &emb_other);
        println!("SFace 异人余弦 lena vs face1: {:.4}", diff);
        assert!(same > FACE_CLUSTER_THRESHOLD, "同人余弦 {} 应高于聚类阈值", same);
        assert!(diff < FACE_CLUSTER_THRESHOLD, "异人余弦 {} 应低于聚类阈值", diff);

        // group.jpg 实为水果图：应 0 人脸（无误检）
        let group = crate::orientation::decode_oriented(&samples.join("group.jpg")).unwrap().to_rgb8();
        let gf = detect_in_image(&mut det, &group).unwrap();
        println!("group(水果) faces: {}", gf.len());
        assert_eq!(gf.len(), 0, "水果图不应检出人脸");
    }

    #[test]
    #[ignore]
    fn real_cnclip_zero_shot_classify() {
        let (models, samples) = real_dirs();
        let state = test_state("realclassify");
        std::fs::create_dir_all(state.models_dir()).unwrap();
        for (src, dst) in [
            ("cnclip.onnx", crate::semantic::CNCLIP_MODEL_FILE),
            ("cnclip-vocab.txt", crate::semantic::CNCLIP_VOCAB_FILE),
        ] {
            #[cfg(unix)]
            std::os::unix::fs::symlink(models.join(src), state.models_dir().join(dst)).unwrap();
            #[cfg(not(unix))]
            std::fs::copy(models.join(src), state.models_dir().join(dst)).unwrap();
        }
        let labels: Vec<String> = DEFAULT_LABELS.iter().map(|s| s.to_string()).collect();
        let mut clf = crate::semantic::ZeroShotClassifier::new(&state, &labels).unwrap();
        for (file, expect_any) in [
            ("bankcard.png", &["文档", "截图"][..]),
            ("sunset.png", &["风景", "夜景"][..]),
            ("document.png", &["文档", "截图"][..]),
            ("forest.png", &["植物", "风景"][..]),
            ("lena.jpg", &["人像"][..]),
            ("group.jpg", &["美食"][..]),
        ] {
            let emb = clf.encode_image(&samples.join(file)).unwrap();
            let scored = clf.score_embedding(&emb);
            println!(
                "{} top3: {}",
                file,
                scored.iter().take(3).map(|(l, s)| format!("{}={:.4}", l, s)).collect::<Vec<_>>().join(" ")
            );
            assert!(
                expect_any.contains(&scored[0].0.as_str()),
                "{} top1={} 不在 {:?}",
                file,
                scored[0].0,
                expect_any
            );
        }
    }

    #[test]
    fn cancelled_classify_leaves_unprocessed_untagged() {
        let state = test_state("classify-cancel");
        let mut conn = db::connect(&state).unwrap();
        let id = insert_asset(&mut conn, "/tmp/fake/landscape.jpg");
        drop(conn);
        let handle = state
            .tasks
            .begin(crate::tasks::kind::CLASSIFY, "AI 分类")
            .unwrap();
        state.tasks.cancel(crate::tasks::kind::CLASSIFY);
        let result = classify_assets_ctx(&state, None, &handle.context());
        assert_eq!(result.classified, 0);
        assert!(result.message.contains("已取消"), "msg={}", result.message);
        let conn = db::connect(&state).unwrap();
        let tags: String = conn
            .query_row("SELECT ai_tags FROM assets WHERE id=?1", [id], |r| r.get(0))
            .unwrap();
        assert!(tags == "[]" || tags.is_empty(), "未处理项不应被标记: {}", tags);
        handle.finish("已取消");
        // 取消后重跑可正常分类（启发式 fallback，无模型）
        let result = classify_assets(&state, None);
        assert_eq!(result.classified, 1, "msg={}", result.message);
    }

}
