//! 语义搜索：Chinese-CLIP ViT-B/16（量化 ONNX）图文向量检索。
//!
//! 选型依据：
//! - Chinese-CLIP（OFA-Sys）在约 2 亿中文图文对上训练，原生支持中文描述找图，
//! 比英文 CLIP + 翻译或多语言 SigLIP 更贴合中文查询（如「银行卡」「海边日落」）。
//! - 采用 Xenova 的 ONNX 量化导出（单文件含图像+文本编码器，约 190.8MB）+
//! BERT 词表 vocab.txt（109KB）；模型不进安装包，设置页下载到 models/。
//! - 已用真实模型验证：银行卡/海边日落/一份文档/森林里的树 四个查询对四张
//! 不同场景图全部 top-1 命中。
//! - 图像向量存 embeddings 独立表（512 维 f32 小端 BLOB，L2 归一化；
//!   旧版 assets.clip_embedding 列由 db::migrate 搬入），
//! 增量索引（NULL 才处理）；搜索时文本编码后余弦相似度排序。
//! 向量全量缓存在内存（3 万张 × 512 × 4B ≈ 61MB），避免每次搜索反序列化。

use crate::db;
use crate::AppState;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const CNCLIP_MODEL_FILE: &str = "cnclip.onnx";
pub const CNCLIP_VOCAB_FILE: &str = "cnclip-vocab.txt";

pub const CNCLIP_MODEL_URL: &str =
"https://huggingface.co/Xenova/chinese-clip-vit-base-patch16/resolve/main/onnx/model_quantized.onnx";
pub const CNCLIP_VOCAB_URL: &str =
"https://huggingface.co/Xenova/chinese-clip-vit-base-patch16/resolve/main/vocab.txt";

/// 语义候选最低相似度：真实模型小样本中相关图约 0.35–0.42、无关图约
/// 0.29–0.35。取 0.32 卡在无关带上沿作为候选池下限；但仅靠它仍会把
/// 0.32–0.35 的无关尾巴全部显示（Maxx 实机反馈），默认展示还要过
/// relevant_prefix_len 的相关度截断，「显示全部」才展示整个候选池。
pub const SEMANTIC_MIN_SCORE: f32 = 0.32;
pub const SEMANTIC_TOP_K: usize = 200;

/// 相关度截断参数（依据同上实测分数带：相关 0.35–0.42、无关 0.29–0.35）：
/// - 绝对下限 0.34：低于此分数落在无关带内，即使是最高分也不算匹配
///   （无匹配时给空状态 +「显示全部」入口，而不是塞满不相关图）；
/// - 相对差距 0.08：与最高分差超过 0.08 的必在无关带（最高分至多
///   约 0.42，0.42-0.08=0.34 与绝对下限衔接），直接截断；
/// - 断崖 0.025：相邻分数骤降 >=0.025 且已低于最高分 0.03 以上，
///   视为相关簇与无关尾巴的分界，在断崖处截断；与最高分接近
///   （<0.03）的同簇结果不受断崖影响，避免误切相关图。
pub const SEMANTIC_RELEVANT_FLOOR: f32 = 0.34;
pub const SEMANTIC_RELATIVE_GAP: f32 = 0.08;
pub const SEMANTIC_CLIFF_DROP: f32 = 0.025;
pub const SEMANTIC_CLIFF_MIN_GAP_FROM_TOP: f32 = 0.03;

/// 对降序分数序列做相关度截断，返回应保留的前缀长度。
/// 精确命中不走这里（调用方始终保留在前），只截语义补充部分。
pub fn relevant_prefix_len(scores_desc: &[f32]) -> usize {
    let Some(&top) = scores_desc.first() else {
        return 0;
    };
    if top < SEMANTIC_RELEVANT_FLOOR {
        return 0;
    }
    let hard_floor = SEMANTIC_RELEVANT_FLOOR.max(top - SEMANTIC_RELATIVE_GAP);
    for i in 1..scores_desc.len() {
        let score = scores_desc[i];
        if score < hard_floor {
            return i;
        }
        let drop = scores_desc[i - 1] - score;
        if drop >= SEMANTIC_CLIFF_DROP && score < top - SEMANTIC_CLIFF_MIN_GAP_FROM_TOP {
            return i;
        }
    }
    scores_desc.len()
}
const TEXT_MAX_LEN: usize = 52;

#[derive(Clone, Debug, Serialize)]
pub struct SemanticStatus {
pub model_available: bool,
pub indexed: i64,
pub total_images: i64,
pub note: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SemanticIndexResult {
pub indexed: i64,
pub errors: Vec<String>,
pub message: String,
}

pub fn cnclip_paths(state: &AppState) -> (PathBuf, PathBuf) {
let dir = state.models_dir();
(dir.join(CNCLIP_MODEL_FILE), dir.join(CNCLIP_VOCAB_FILE))
}

pub fn semantic_status(state: &AppState) -> SemanticStatus {
let (model, vocab) = cnclip_paths(state);
let model_available = model.exists() && vocab.exists();
let (indexed, total_images) = match db::connect(state) {
Ok(conn) => {
let indexed: i64 = conn
.query_row(
"SELECT COUNT(*) FROM assets a JOIN embeddings e ON e.asset_id = a.id WHERE a.kind='image' AND a.deleted_at IS NULL",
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
"Chinese-CLIP 模型已下载（量化版约 190.8MB + 词表）。".to_string()
} else {
"语义模型未下载（Chinese-CLIP ViT-B/16 量化版约 190.8MB，来源 HuggingFace Xenova/chinese-clip-vit-base-patch16）；未下载时搜索只有关键词匹配，不编造语义结果。".to_string()
};
SemanticStatus {
model_available,
indexed,
total_images,
note,
}
}

// ---------------------------------------------------------------------------
// BERT WordPiece 分词（Chinese-CLIP 文本编码器用 BERT 词表）
// ---------------------------------------------------------------------------

pub struct BertTokenizer {
vocab: HashMap<String, i64>,
unk_id: i64,
cls_id: i64,
sep_id: i64,
}

fn is_cjk(c: char) -> bool {
matches!(c as u32,
0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF |
0x20000..=0x2A6DF | 0x2A700..=0x2B73F | 0x3040..=0x30FF | 0xAC00..=0xD7AF)
}

impl BertTokenizer {
pub fn from_vocab_text(text: &str) -> Self {
let mut vocab = HashMap::new();
for (i, line) in text.split('\n').enumerate() {
let tok = line.trim_end_matches('\r');
if!tok.is_empty() {
vocab.insert(tok.to_string(), i as i64);
}
}
let unk_id = vocab.get("[UNK]").cloned().unwrap_or(100);
let cls_id = vocab.get("[CLS]").cloned().unwrap_or(101);
let sep_id = vocab.get("[SEP]").cloned().unwrap_or(102);
Self {
vocab,
unk_id,
cls_id,
sep_id,
}
}

fn wordpiece(&self, word: &str, out: &mut Vec<i64>) {
let chars: Vec<char> = word.chars().collect();
if chars.len() > 100 {
out.push(self.unk_id);
return;
}
let mut start = 0;
let mut pieces: Vec<i64> = Vec::new();
while start < chars.len() {
let mut end = chars.len();
let mut found: Option<i64> = None;
while end > start {
let piece: String = if start == 0 {
chars[start..end].iter().collect()
} else {
let mut s = String::from("##");
s.extend(&chars[start..end]);
s
};
if let Some(id) = self.vocab.get(&piece) {
found = Some(*id);
break;
}
end -= 1;
}
match found {
Some(id) => {
pieces.push(id);
start = end;
}
None => {
out.push(self.unk_id);
return;
}
}
}
out.extend(pieces);
}

/// 编码为 (input_ids, attention_mask)，定长 TEXT_MAX_LEN，[CLS] 开头 [SEP] 结尾。
pub fn encode(&self, text: &str) -> (Vec<i64>, Vec<i64>) {
let mut ids: Vec<i64> = vec![self.cls_id];
let lower = text.to_lowercase();
let mut word = String::new();
let flush = |word: &mut String, ids: &mut Vec<i64>, tok: &BertTokenizer| {
if!word.is_empty() {
tok.wordpiece(word, ids);
word.clear();
}
};
for c in lower.chars() {
if c.is_whitespace() {
flush(&mut word, &mut ids, self);
} else if is_cjk(c) {
flush(&mut word, &mut ids, self);
let s = c.to_string();
ids.push(self.vocab.get(&s).cloned().unwrap_or(self.unk_id));
} else if c.is_ascii_punctuation() || "，。！？、；：「」『』（）《》…—·".contains(c) {
flush(&mut word, &mut ids, self);
let s = c.to_string();
if let Some(id) = self.vocab.get(&s) {
ids.push(*id);
}
} else {
word.push(c);
}
}
flush(&mut word, &mut ids, self);
ids.truncate(TEXT_MAX_LEN - 1);
ids.push(self.sep_id);
let mut attn = vec![1i64; ids.len()];
while ids.len() < TEXT_MAX_LEN {
ids.push(0);
attn.push(0);
}
(ids, attn)
}
}

// ---------------------------------------------------------------------------
// 引擎
// ---------------------------------------------------------------------------

struct ClipEngine {
session: ort::session::Session,
tokenizer: BertTokenizer,
text_out_idx: usize,
image_out_idx: usize,
}

fn load_engine(state: &AppState) -> Result<ClipEngine, String> {
let (model_path, vocab_path) = cnclip_paths(state);
for p in [&model_path, &vocab_path] {
if!p.exists() {
return Err(format!(
"语义模型未下载（model_missing：{}），请在设置页下载 Chinese-CLIP 模型。",
p.display()
));
}
}
let vocab_text =
std::fs::read_to_string(&vocab_path).map_err(|e| format!("读词表失败: {}", e))?;
let tokenizer = BertTokenizer::from_vocab_text(&vocab_text);
let session = crate::ort_session(&model_path)
.map_err(|e| format!("Chinese-CLIP 模型加载失败: {}", e))?;
let names: Vec<String> = session.outputs().iter().map(|o| o.name().to_string()).collect();
let text_out_idx = names.iter().position(|n| n == "text_embeds").unwrap_or(2);
let image_out_idx = names.iter().position(|n| n == "image_embeds").unwrap_or(3);
Ok(ClipEngine {
session,
tokenizer,
text_out_idx,
image_out_idx,
})
}

/// 引擎会话缓存：Chinese-CLIP 约 190MB，旧实现每次索引/分类/搜索
/// 都重载 Session，自动队列分块（20 张/块）时更是每块重载。
/// 现在全进程只保留一份，模型文件指纹（路径+大小+mtime）变化
/// 或下载完成后显式失效才重载。Mutex 同时串行化推理
/// （Session::run 需要 &mut），调用方按单张图粒度取锁，
/// 长索引不会把语义搜索长时间挡在锁外。
static ENGINE_CACHE: Mutex<Option<(crate::ModelFingerprint, ClipEngine)>> = Mutex::new(None);

pub fn invalidate_engine_cache() {
    *crate::lock_poison(&ENGINE_CACHE) = None;
    *crate::lock_poison(&TEXT_EMB_CACHE) = None;
}

fn with_engine<T>(
    state: &AppState,
    f: impl FnOnce(&mut ClipEngine) -> Result<T, String>,
) -> Result<T, String> {
    let (model_path, _) = cnclip_paths(state);
    let fingerprint = crate::model_fingerprint(&model_path);
    let mut guard = crate::lock_poison(&ENGINE_CACHE);
    // 模型文件运行中被删时继续用已加载会话，不把剩余项误标失败
    let stale = guard
        .as_ref()
        .map(|(fp, _)| *fp != fingerprint && fingerprint.1 > 0)
        .unwrap_or(true);
    if stale {
        // 模型被替换：旧文本向量缓存一并失效，避免新旧模型向量混用
        *crate::lock_poison(&TEXT_EMB_CACHE) = None;
        *guard = Some((fingerprint, load_engine(state)?));
    }
    let (_, engine) = guard.as_mut().expect("engine just loaded");
    f(engine)
}

fn l2_normalize(v: &mut [f32]) {
let n: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
if n > 0.0 {
for x in v.iter_mut() {
*x /= n;
}
}
}

fn preprocess_clip_image(path: &Path) -> Result<Vec<f32>, String> {
let img = crate::orientation::decode_oriented(path)?.to_rgb8();
// CLIP 标准预处理：短边缩到 224（等比），再中心裁剪 224x224，避免拉伸变形。
let (w, h) = (img.width(), img.height());
let scale = 224.0 / w.min(h) as f32;
let nw = ((w as f32 * scale).round() as u32).max(224);
let nh = ((h as f32 * scale).round() as u32).max(224);
let resized = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::CatmullRom);
let cropped = image::imageops::crop_imm(&resized, (nw - 224) / 2, (nh - 224) / 2, 224, 224).to_image();
let mean = [0.48145466f32, 0.4578275, 0.40821073];
let std = [0.26862954f32, 0.26130258, 0.27577711];
let mut data = Vec::with_capacity(3 * 224 * 224);
for c in 0..3 {
for y in 0..224 {
for x in 0..224 {
let v = cropped.get_pixel(x, y)[c] as f32 / 255.0;
data.push((v - mean[c]) / std[c]);
}
}
}
Ok(data)
}

impl ClipEngine {
/// 双塔批推理：text_batch 与 image_batch 独立（模型动态轴）。
/// 图像批只配 1 条 dummy 文本、文本批只配 1 张零图，
/// 避免旧实现每张图都重跑文本塔/每条文本都重跑图像塔。
fn run_batch(
&mut self,
texts: &[(Vec<i64>, Vec<i64>)],
pixels_batch: &[Vec<f32>],
) -> Result<(Vec<Vec<f32>>, Vec<Vec<f32>>), String> {
let text_batch = texts.len().max(1);
let image_batch = pixels_batch.len().max(1);
let mut ids_flat = Vec::with_capacity(text_batch * TEXT_MAX_LEN);
let mut attn_flat = Vec::with_capacity(text_batch * TEXT_MAX_LEN);
for (ids, attn) in texts {
ids_flat.extend_from_slice(ids);
attn_flat.extend_from_slice(attn);
}
let mut pixels_flat = Vec::with_capacity(image_batch * 3 * 224 * 224);
for px in pixels_batch {
pixels_flat.extend_from_slice(px);
}
let ids = ndarray::Array::from_shape_vec((text_batch, TEXT_MAX_LEN), ids_flat)
.map_err(|e| e.to_string())?;
let attn = ndarray::Array::from_shape_vec((text_batch, TEXT_MAX_LEN), attn_flat)
.map_err(|e| e.to_string())?;
let pixels = ndarray::Array::from_shape_vec((image_batch, 3, 224, 224), pixels_flat)
.map_err(|e| e.to_string())?;
let outputs = self
.session
.run(ort::inputs![
"input_ids" => ort::value::Tensor::from_array(ids).map_err(|e| e.to_string())?,
"attention_mask" => ort::value::Tensor::from_array(attn).map_err(|e| e.to_string())?,
"pixel_values" => ort::value::Tensor::from_array(pixels).map_err(|e| e.to_string())?,
])
.map_err(|e| format!("ONNX 推理失败: {}", e))?;
let split = |idx: usize, batch: usize| -> Result<Vec<Vec<f32>>, String> {
let (shape, data) = outputs[idx]
.try_extract_tensor::<f32>()
.map_err(|e| e.to_string())?;
let dim = if shape.len() == 2 { shape[1] as usize } else { 0 };
if dim == 0 || data.len() < batch * dim {
return Err(format!("模型输出形状异常: {:?}", shape));
}
Ok((0..batch)
.map(|i| data[i * dim..(i + 1) * dim].to_vec())
.collect())
};
Ok((
split(self.text_out_idx, text_batch)?,
split(self.image_out_idx, image_batch)?,
))
}

fn encode_image(&mut self, path: &Path) -> Result<Vec<f32>, String> {
let pixels = preprocess_clip_image(path)?;
let dummy = self.tokenizer.encode("照片");
let (_, mut embs) = self.run_batch(&[dummy], &[pixels])?;
let mut emb = embs.pop().unwrap_or_default();
l2_normalize(&mut emb);
Ok(emb)
}

/// 批编码已预处理的像素（调用方在锁外并行预处理）。
fn encode_pixels_batch(&mut self, pixels_batch: &[Vec<f32>]) -> Result<Vec<Vec<f32>>, String> {
if pixels_batch.is_empty() {
return Ok(Vec::new());
}
let dummy = self.tokenizer.encode("照片");
let (_, mut embs) = self.run_batch(&[dummy], pixels_batch)?;
for emb in embs.iter_mut() {
l2_normalize(emb);
}
Ok(embs)
}

fn encode_text(&mut self, text: &str) -> Result<Vec<f32>, String> {
let pair = self.tokenizer.encode(text);
let zeros = vec![0f32; 3 * 224 * 224];
let (mut embs, _) = self.run_batch(&[pair], &[zeros])?;
let mut emb = embs.pop().unwrap_or_default();
l2_normalize(&mut emb);
Ok(emb)
}

/// 批编码文本（分类标签集）：text_batch=N、image_batch=1。
fn encode_texts_batch(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
if texts.is_empty() {
return Ok(Vec::new());
}
let pairs: Vec<(Vec<i64>, Vec<i64>)> =
texts.iter().map(|t| self.tokenizer.encode(t)).collect();
let zeros = vec![0f32; 3 * 224 * 224];
let (mut embs, _) = self.run_batch(&pairs, &[zeros])?;
for emb in embs.iter_mut() {
l2_normalize(emb);
}
Ok(embs)
}
}

/// 图像编码批大小：4 张/批（暂停/取消延迟约一批量推理时间，
/// 吞吐在 4 后边际递减；文本塔只跑 1 条 dummy 是主要收益）。
pub const ENCODE_BATCH: usize = 4;

/// 并行预处理（解码+缩放+归一化）在引擎锁外进行，线程上限
/// 与推理线程互补：总并发受控不压垮 UI。结果与输入同序，
/// 单张失败保留 Err 不拖垮整批。
fn preprocess_batch(paths: &[&Path]) -> Vec<Result<Vec<f32>, String>> {
use rayon::prelude::*;
if paths.len() <= 1 {
return paths.iter().map(|p| preprocess_clip_image(p)).collect();
}
let pool = rayon::ThreadPoolBuilder::new()
.num_threads(crate::thumbs::pool_size().clamp(1, 3))
.build();
match pool {
Ok(pool) => pool.install(|| paths.par_iter().map(|p| preprocess_clip_image(p)).collect()),
Err(_) => paths.iter().map(|p| preprocess_clip_image(p)).collect(),
}
}

/// 批编码图片：并行预处理 + 单次批推理；批推理失败时逐张
/// 回退隔离坏图（模型不支持动态批时也能完成，只是慢）。
pub fn encode_images_batch(
state: &AppState,
paths: &[&Path],
) -> Vec<Result<Vec<f32>, String>> {
let prepared = preprocess_batch(paths);
let mut results: Vec<Option<Result<Vec<f32>, String>>> =
prepared.iter().map(|_| None).collect();
let ok_idx: Vec<usize> = prepared
.iter()
.enumerate()
.filter(|(_, r)| r.is_ok())
.map(|(i, _)| i)
.collect();
if !ok_idx.is_empty() {
let pixels: Vec<Vec<f32>> = ok_idx
.iter()
.map(|&i| prepared[i].as_ref().unwrap().clone())
.collect();
match with_engine(state, |engine| engine.encode_pixels_batch(&pixels)) {
Ok(embs) if embs.len() == ok_idx.len() => {
for (pos, emb) in embs.into_iter().enumerate() {
results[ok_idx[pos]] = Some(Ok(emb));
}
}
_ => {
// 批推理失败：逐张回退，坏图单独报错
for &i in &ok_idx {
results[i] = Some(with_engine(state, |engine| {
engine.encode_image(paths[i])
}));
}
}
}
}
results
.into_iter()
.zip(prepared)
.map(|(r, prep)| match r {
Some(v) => v,
None => Err(prep.err().unwrap_or_else(|| "预处理失败".to_string())),
})
.collect()
}

/// 文本向量缓存：同一查询/标签只编码一次（模型文件不变时向量恒定）。
/// 分类时标签集固定，缓存后每张图只跑图像塔；语义搜索重复查询也受益。
static TEXT_EMB_CACHE: Mutex<Option<HashMap<String, Vec<f32>>>> = Mutex::new(None);

/// 批版文本缓存编码：未命中的标签一次批推理（旧实现逐标签跑
/// 全模型，10 个默认标签约 2.3s，分类每轮都付）。
fn encode_texts_cached(engine: &mut ClipEngine, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
let mut out: Vec<Option<Vec<f32>>> = vec![None; texts.len()];
let mut miss_idx: Vec<usize> = Vec::new();
if let Ok(guard) = TEXT_EMB_CACHE.lock() {
if let Some(cache) = guard.as_ref() {
for (i, text) in texts.iter().enumerate() {
if let Some(v) = cache.get(text) {
out[i] = Some(v.clone());
}
}
}
}
for (i, slot) in out.iter().enumerate() {
if slot.is_none() {
miss_idx.push(i);
}
}
if !miss_idx.is_empty() {
let miss_texts: Vec<String> = miss_idx.iter().map(|&i| texts[i].clone()).collect();
let embs = engine.encode_texts_batch(&miss_texts)?;
if let Ok(mut guard) = TEXT_EMB_CACHE.lock() {
let cache = guard.get_or_insert_with(HashMap::new);
for (pos, emb) in embs.iter().enumerate() {
cache.insert(miss_texts[pos].clone(), emb.clone());
}
}
for (pos, emb) in embs.into_iter().enumerate() {
out[miss_idx[pos]] = Some(emb);
}
}
Ok(out.into_iter().map(|v| v.unwrap_or_default()).collect())
}

fn encode_text_cached(engine: &mut ClipEngine, text: &str) -> Result<Vec<f32>, String> {
if let Ok(guard) = TEXT_EMB_CACHE.lock() {
if let Some(cache) = guard.as_ref() {
if let Some(v) = cache.get(text) {
return Ok(v.clone());
}
}
}
let emb = engine.encode_text(text)?;
if let Ok(mut guard) = TEXT_EMB_CACHE.lock() {
guard.get_or_insert_with(HashMap::new).insert(text.to_string(), emb.clone());
}
Ok(emb)
}

/// zero-shot 标签提示词：每个标签用多条贴合语义的中文描述句，
/// 文本向量取平均后归一化。实测（本地 CN-CLIP 量化模型 + 合成/
/// 真实感样本）描述句比裸标签/「一张X的照片」模板区分度更好：
/// 银行卡图 top1 由「建筑」纠正为「文档」，噪声图 top1 的
/// 相对突出度（z）由 2.65 降到 1.34，可被置信门槛拦下。
/// 自定义标签无描述句时用模板句组兜底。
pub fn label_prompts(label: &str) -> Vec<String> {
    let desc: &[&str] = match label {
        "风景" => &["美丽的自然风景照片", "山水风光景色"],
        "人像" => &["一个人的肖像照片", "人物特写照片"],
        "美食" => &["美味的食物和饮品", "一桌丰盛的菜肴"],
        "建筑" => &["建筑物和楼房", "城市建筑外观"],
        "截图" => &["手机或电脑屏幕截图", "应用界面截图"],
        "文档" => &["一份纸质文档", "文件和票据特写"],
        "动物" => &["一只可爱的动物", "猫狗等宠物动物"],
        "夜景" => &["夜晚的城市夜景", "夜空和灯光"],
        "植物" => &["绿色的植物和花朵", "树木花草"],
        "车辆" => &["汽车和交通工具", "一辆汽车"],
        "合影" => &["多个人一起合影", "一群人的合照"],
        "儿童" => &["小孩子玩耍", "儿童照片"],
        "运动" => &["人们在运动健身", "体育运动场景"],
        "室内" => &["室内房间场景", "家居室内环境"],
        "海滩" => &["海滩和大海", "海边沙滩风景"],
        "山川" => &["高山和山川", "连绵的山脉"],
        "城市" => &["城市街道和楼群", "繁华的都市"],
        _ => &[],
    };
    if desc.is_empty() {
        vec![
            format!("一张{}的照片", label),
            format!("{}的照片", label),
            format!("关于{}的图片", label),
        ]
    } else {
        desc.iter().map(|s| s.to_string()).collect()
    }
}

/// 真 zero-shot 分类器：复用 Chinese-CLIP 双塔，标签文本向量构造时编码一次并缓存。
/// 英文 CLIP 导出只有图像塔、做不了文本匹配，故分类统一走 CN-CLIP（中文标签原生）。
pub struct ZeroShotClassifier {
state: AppState,
labels: Vec<String>,
text_embs: Vec<Vec<f32>>,
}

impl ZeroShotClassifier {
pub fn new(state: &AppState, labels: &[String]) -> Result<Self, String> {
    // 每标签多条描述句提示词，文本向量平均后归一化
    let per_label: Vec<Vec<String>> = labels.iter().map(|l| label_prompts(l)).collect();
    let prompts: Vec<String> = per_label.iter().flatten().cloned().collect();
    let flat = with_engine(state, |engine| encode_texts_cached(engine, &prompts))?;
    let mut text_embs: Vec<Vec<f32>> = Vec::with_capacity(labels.len());
    let mut offset = 0usize;
    for group in &per_label {
        let dim = flat.get(offset).map(|v| v.len()).unwrap_or(0);
        let mut avg = vec![0f32; dim];
        for emb in &flat[offset..offset + group.len()] {
            for (a, b) in avg.iter_mut().zip(emb.iter()) {
                *a += b / group.len() as f32;
            }
        }
        let norm = avg.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for a in avg.iter_mut() {
                *a /= norm;
            }
        }
        text_embs.push(avg);
        offset += group.len();
    }
    Ok(Self { state: state.clone(), labels: labels.to_vec(), text_embs })
}

pub fn encode_images_batch(&mut self, paths: &[&Path]) -> Vec<Result<Vec<f32>, String>> {
encode_images_batch(&self.state, paths)
}

pub fn encode_image(&mut self, path: &Path) -> Result<Vec<f32>, String> {
with_engine(&self.state, |engine| engine.encode_image(path))
}

/// 对已归一化的图像向量打分，返回按余弦相似度降序的 (标签, 分数)。
pub fn score_embedding(&self, emb: &[f32]) -> Vec<(String, f32)> {
let mut scored: Vec<(String, f32)> = self.labels.iter().zip(self.text_embs.iter())
.map(|(label, text)| {
let dot: f32 = emb.iter().zip(text.iter()).map(|(a, b)| a * b).sum();
(label.clone(), dot)
})
.collect();
scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
scored
}
}

pub fn embedding_to_blob(emb: &[f32]) -> Vec<u8> {
let mut bytes = Vec::with_capacity(emb.len() * 4);
for v in emb {
bytes.extend_from_slice(&v.to_le_bytes());
}
bytes
}

pub fn blob_to_embedding(blob: &[u8]) -> Vec<f32> {
blob.chunks_exact(4)
.map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
.collect()
}

/// 增量语义索引：只处理 embeddings 表中尚无向量的图片。
pub fn run_semantic_index(state: &AppState, ids: Option<Vec<i64>>) -> SemanticIndexResult {
run_semantic_index_ctx(state, ids, &crate::tasks::TaskContext::none())
}

pub fn run_semantic_index_ctx(
state: &AppState,
ids: Option<Vec<i64>>,
ctx: &crate::tasks::TaskContext,
) -> SemanticIndexResult {
// 先验证模型可用（触发缓存加载），不可用时整轮不标记任何项
if let Err(msg) = with_engine(state, |_| Ok(())) {
return SemanticIndexResult {
indexed: 0,
errors: vec![],
message: msg,
};
}
let conn = match db::connect(state) {
Ok(c) => c,
Err(e) => {
return SemanticIndexResult {
indexed: 0,
errors: vec![e.to_string()],
message: "打开数据库失败".into(),
}
}
};
let targets: Vec<(i64, String)> = {
let sql = match &ids {
Some(list) if list.is_empty() => "SELECT id, path FROM assets WHERE 1 = 0".to_string(),
            Some(list) => format!(
"SELECT id, path FROM assets WHERE kind='image' AND deleted_at IS NULL AND id IN ({}) ORDER BY id",
list.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
),
_ => "SELECT a.id, a.path FROM assets a LEFT JOIN embeddings e ON e.asset_id = a.id WHERE a.kind='image' AND a.deleted_at IS NULL AND e.asset_id IS NULL ORDER BY a.id".to_string(),
};
let mut out = Vec::new();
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
ctx.report(0, total, "语义索引");
if !ctx.is_chunk() {
let mut p = state.progress.lock().unwrap();
*p = crate::ScanProgress {
phase: "语义索引".into(),
total,
running: true,
..Default::default()
};
}
let mut indexed = 0i64;
let mut errors: Vec<String> = Vec::new();
let mut cancelled = false;
let mut done = 0usize;
// 批处理：并行预处理 + 批推理 + 单事务写回（旧实现逐张推理
// 且逐张 autocommit 写）。取消/暂停在批边界生效，未处理不标记。
for chunk in targets.chunks(ENCODE_BATCH) {
if ctx.checkpoint() {
cancelled = true;
break;
}
let paths: Vec<&Path> = chunk.iter().map(|(_, path)| Path::new(path)).collect();
let results = encode_images_batch(state, &paths);
let mut writes: Vec<(i64, Vec<u8>)> = Vec::new();
for ((id, path), result) in chunk.iter().zip(results) {
match result {
Ok(emb) => writes.push((*id, embedding_to_blob(&emb))),
Err(e) => {
if errors.len() < 20 {
errors.push(format!("{}: {}", path, e));
}
}
}
}
if !writes.is_empty() {
let write_ok = (|| -> Result<i64, rusqlite::Error> {
let tx = conn.unchecked_transaction()?;
let mut n = 0i64;
{
let mut stmt = tx.prepare(
"INSERT INTO embeddings (asset_id, vec) VALUES (?2, ?1) \
ON CONFLICT(asset_id) DO UPDATE SET vec = excluded.vec",
)?;
for (id, blob) in &writes {
if stmt.execute(rusqlite::params![blob, id]).is_ok() {
n += 1;
}
}
}
tx.commit()?;
Ok(n)
})();
if let Ok(n) = write_ok {
indexed += n;
}
}
done += chunk.len();
ctx.report(done as u64, total, "语义索引");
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
invalidate_embedding_cache();
SemanticIndexResult {
indexed,
errors,
message: if cancelled {
format!("语义索引已取消：已处理 {} 张，未处理项未标记，可再次运行续跑。", indexed)
} else {
format!("语义索引完成：处理 {} 张图片。", indexed)
},
}
}

pub fn clear_semantic_index(state: &AppState) -> Result<i64, String> {
let conn = db::connect(state).map_err(|e| e.to_string())?;
let n = conn
.execute(
"DELETE FROM embeddings",
[],
)
.map_err(|e| e.to_string())?;
invalidate_embedding_cache();
Ok(n as i64)
}

// ---------------------------------------------------------------------------
// 向量缓存 + 语义检索
// ---------------------------------------------------------------------------

struct EmbeddingCache {
fingerprint: (i64, i64, i64), // (count, max_asset_id, sum_asset_id)
include_hidden: bool,
items: std::sync::Arc<Vec<(i64, Vec<f32>)>>,
}

static EMBEDDING_CACHE: Mutex<Option<EmbeddingCache>> = Mutex::new(None);

pub fn invalidate_embedding_cache() {
if let Ok(mut guard) = EMBEDDING_CACHE.lock() {
*guard = None;
}
}

/// 加载全部向量（Arc 共享，缓存命中只克隆 Arc，不再克隆 61MB 向量）。
/// 指纹用 (count, max, sum asset_id) 索引列聚合，不扫 blob 长度；
/// 同 id 向量原地更新的路径（语义索引/clear）都会 invalidate 缓存，
/// sha 变化清向量/软删/恢复改变 count，故指纹足够判变。
fn load_embeddings(state: &AppState, include_hidden: bool) -> std::sync::Arc<Vec<(i64, Vec<f32>)>> {
let empty = || std::sync::Arc::new(Vec::new());
let conn = match db::connect(state) {
Ok(c) => c,
Err(_) => return empty(),
};
let fingerprint: (i64, i64, i64) = conn
.query_row(
&format!("SELECT COUNT(*), COALESCE(MAX(e.asset_id),0), COALESCE(SUM(e.asset_id),0) \
FROM embeddings e JOIN assets a ON a.id = e.asset_id WHERE a.deleted_at IS NULL AND a.hidden = {}", if include_hidden {1} else {0}),
[],
|r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
)
.unwrap_or((0, 0, 0));
if fingerprint.0 == 0 {
return empty();
}
if let Ok(guard) = EMBEDDING_CACHE.lock() {
if let Some(cache) = guard.as_ref() {
if cache.fingerprint == fingerprint && cache.include_hidden == include_hidden {
return std::sync::Arc::clone(&cache.items);
}
}
}
let mut items: Vec<(i64, Vec<f32>)> = Vec::new();
if let Ok(mut stmt) = conn.prepare(
&format!("SELECT e.asset_id, e.vec FROM embeddings e JOIN assets a ON a.id = e.asset_id WHERE a.deleted_at IS NULL AND a.hidden = {}", if include_hidden {1} else {0}),
) {
if let Ok(rows) = stmt.query_map([], |r| {
Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
}) {
for row in rows.flatten() {
items.push((row.0, blob_to_embedding(&row.1)));
}
}
}
let items = std::sync::Arc::new(items);
if let Ok(mut guard) = EMBEDDING_CACHE.lock() {
*guard = Some(EmbeddingCache {
fingerprint,
include_hidden,
items: std::sync::Arc::clone(&items),
});
}
items
}

/// 语义检索：返回 (展示结果, 被截断的弱相关结果)，均按相似度降序、
/// score >= SEMANTIC_MIN_SCORE、合计最多 SEMANTIC_TOP_K。
/// show_all=false 时展示结果过 relevant_prefix_len 相关度截断，
/// 被截断部分单独返回供调用方计数（「还有 N 张弱相关」）；
/// show_all=true 时全部展示、截断部分为空。
/// 模型未下载或无索引时返回空（不编造）。
pub fn semantic_search(
state: &AppState,
query: &str,
show_all: bool,
include_hidden: bool,
) -> (Vec<(i64, f32)>, Vec<(i64, f32)>) {
let query = query.trim();
if query.is_empty() {
return (Vec::new(), Vec::new());
}
// 无模型时不预加载向量：旧顺序先 load_embeddings 再查模型，
// 有向量无模型时每次搜索白花约 232ms（30000 条基准）。
let (model, vocab) = cnclip_paths(state);
if !model.exists() || !vocab.exists() {
return (Vec::new(), Vec::new());
}
let embeddings = load_embeddings(state, include_hidden);
if embeddings.is_empty() {
return (Vec::new(), Vec::new());
}
let text_emb = match with_engine(state, |engine| encode_text_cached(engine, query)) {
Ok(v) => v,
Err(e) => { eprintln!("[semantic] encode_text: {}", e); return (Vec::new(), Vec::new()); }
};
// 点积多累加器展开（ILP/自动向量化友好）；先阈值过滤再部分选择
// top-k，避免对全部 30000 条全排序（旧实现排序占向量段约三成）。
let dot = |emb: &[f32]| -> f32 {
let mut acc = [0f32; 4];
let mut chunks = emb.chunks_exact(4);
let mut qchunks = text_emb.chunks_exact(4);
for (a, b) in (&mut chunks).zip(&mut qchunks) {
acc[0] += a[0] * b[0];
acc[1] += a[1] * b[1];
acc[2] += a[2] * b[2];
acc[3] += a[3] * b[3];
}
let mut sum = (acc[0] + acc[1]) + (acc[2] + acc[3]);
for (a, b) in chunks.remainder().iter().zip(qchunks.remainder().iter()) {
sum += a * b;
}
sum
};
let mut scored: Vec<(i64, f32)> = embeddings
.iter()
.filter(|(_, emb)| emb.len() == text_emb.len())
.map(|(id, emb)| (*id, dot(emb)))
.filter(|(_, score)| *score >= SEMANTIC_MIN_SCORE)
.collect();
if scored.len() > SEMANTIC_TOP_K {
scored.select_nth_unstable_by(SEMANTIC_TOP_K - 1, |a, b| {
b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)
});
scored.truncate(SEMANTIC_TOP_K);
}
scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
if show_all {
return (scored, Vec::new());
}
let scores: Vec<f32> = scored.iter().map(|(_, s)| *s).collect();
let keep = relevant_prefix_len(&scores);
let hidden = scored.split_off(keep);
(scored, hidden)
}

#[cfg(test)]
mod tests {
use super::*;

fn mini_tokenizer() -> BertTokenizer {
// 构造与真实词表同序的小词表：[PAD]=0... [UNK]=100 [CLS]=101 [SEP]=102
let mut lines: Vec<String> = (0..21128).map(|i| format!("[unused{}]", i)).collect();
lines[0] = "[PAD]".into();
lines[100] = "[UNK]".into();
lines[101] = "[CLS]".into();
lines[102] = "[SEP]".into();
lines[7213] = "银".into();
lines[6121] = "行".into();
lines[1305] = "卡".into();
lines[200] = "debit".into();
lines[201] = "##ing".into();
BertTokenizer::from_vocab_text(&lines.join("\n"))
}

#[test]
fn relevant_cutoff_truncates_unrelated_tail() {
// 空序列 / 最高分低于绝对下限（全在无关带）：无匹配
assert_eq!(relevant_prefix_len(&[]), 0);
assert_eq!(relevant_prefix_len(&[0.335, 0.33, 0.325]), 0);
// 相关簇 + 断崖 + 无关尾巴：在断崖处截断
assert_eq!(
relevant_prefix_len(&[0.42, 0.41, 0.40, 0.395, 0.36, 0.345, 0.335, 0.33]),
4
);
// 无断崖的缓慢衰减：相对差距/绝对下限截断（top=0.40，硬下限 0.34）
assert_eq!(
relevant_prefix_len(&[0.40, 0.39, 0.38, 0.37, 0.36, 0.35, 0.345, 0.338, 0.33]),
7
);
// 最高分很高时相对差距先于绝对下限生效（top=0.45，硬下限 0.37）
assert_eq!(relevant_prefix_len(&[0.45, 0.44, 0.42, 0.40, 0.38, 0.365, 0.35]), 5);
// 与最高分接近的同簇结果不受断崖误切（0.42->0.39 骤降但距 top 仅 0.03）
assert_eq!(relevant_prefix_len(&[0.42, 0.39, 0.385, 0.34, 0.33]), 3);
// 全部相关：不截断
assert_eq!(relevant_prefix_len(&[0.40, 0.395, 0.39, 0.385]), 4);
// 只有一个相关结果
assert_eq!(relevant_prefix_len(&[0.38, 0.33, 0.325]), 1);
}

#[test]
fn tokenizer_chinese_and_wordpiece() {
let tok = mini_tokenizer();
let (ids, attn) = tok.encode("银行卡");
assert_eq!(&ids[..5], &[101, 7213, 6121, 1305, 102]);
assert_eq!(ids.len(), TEXT_MAX_LEN);
assert_eq!(attn[..5], [1, 1, 1, 1, 1]);
assert_eq!(attn[5], 0);
let (ids2, _) = tok.encode("debiting 银行卡");
assert_eq!(&ids2[..6], &[101, 200, 201, 7213, 6121, 1305]);
}

#[test]
fn embedding_blob_roundtrip() {
let emb = vec![0.1f32, -0.2, 0.3];
assert_eq!(blob_to_embedding(&embedding_to_blob(&emb)), emb);
}

#[test]
fn embedding_cache_arc_shared_and_no_model_no_preload() {
let dir = std::env::temp_dir().join(format!("picnest-emb-cache-{}", std::process::id()));
let _ = std::fs::remove_dir_all(&dir);
let state = AppState::new(dir.clone());
db::init_db(&state.db_path).unwrap();
{
let mut conn = db::connect(&state).unwrap();
let assets: Vec<db::NewAsset> = (0..3).map(|i| db::NewAsset {
path: format!("/tmp/emb{}.jpg", i), filename: format!("emb{}.jpg", i),
format: "jpg".into(), kind: "image".into(), size: 1, width: 10, height: 10,
duration: 0.0, taken_at: None, mtime: 1, sha256: None, phash: None,
exif_json: "{}".into(), lat: None, lon: None,
}).collect();
let ids = db::insert_assets_batch(&mut conn, &assets).unwrap();
for id in &ids {
conn.execute("INSERT INTO embeddings (asset_id, vec) VALUES (?1, ?2)",
rusqlite::params![id, embedding_to_blob(&[0.1f32, 0.2, 0.3])]).unwrap();
}
}
invalidate_embedding_cache();
// 无模型：语义搜索直接返回空，且不预加载向量进缓存
assert!(semantic_search(&state, "海边", false, false).0.is_empty());
assert!(EMBEDDING_CACHE.lock().unwrap().is_none(), "no model must not preload embeddings");
// Arc 共享：两次加载同一份向量，不克隆
let a = load_embeddings(&state, false);
let b = load_embeddings(&state, false);
assert_eq!(a.len(), 3);
assert!(std::sync::Arc::ptr_eq(&a, &b), "cache hit must share Arc");
invalidate_embedding_cache();
let _ = std::fs::remove_dir_all(&dir);
}

/// 真实模型验证（默认忽略）：
/// PICNEST_MODELS_DIR=/tmp/picnest-models PICNEST_SAMPLES_DIR=/tmp/picnest-samples
/// cargo test real_semantic -- --ignored --nocapture
#[test]
#[ignore]
fn real_semantic_ranking() {
let models = std::env::var("PICNEST_MODELS_DIR").unwrap_or_else(|_| "/tmp/picnest-models".into());
let samples = std::env::var("PICNEST_SAMPLES_DIR").unwrap_or_else(|_| "/tmp/picnest-samples".into());
let models = Path::new(&models);
let samples = Path::new(&samples);
let dir = std::env::temp_dir().join(format!("picnest-clip-real-{}", std::process::id()));
let _ = std::fs::remove_dir_all(&dir);
let state = AppState::new(dir.clone());
std::fs::create_dir_all(state.models_dir()).unwrap();
#[cfg(unix)]
{
std::os::unix::fs::symlink(models.join("cnclip.onnx"), state.models_dir().join(CNCLIP_MODEL_FILE)).unwrap();
std::os::unix::fs::symlink(models.join("cnclip-vocab.txt"), state.models_dir().join(CNCLIP_VOCAB_FILE)).unwrap();
}
#[cfg(not(unix))]
{
std::fs::copy(models.join("cnclip.onnx"), state.models_dir().join(CNCLIP_MODEL_FILE)).unwrap();
std::fs::copy(models.join("cnclip-vocab.txt"), state.models_dir().join(CNCLIP_VOCAB_FILE)).unwrap();
}
db::init_db(&state.db_path).unwrap();
let names = ["bankcard.png", "sunset.png", "document.png", "forest.png"];
{
let mut conn = db::connect(&state).unwrap();
let assets: Vec<db::NewAsset> = names.iter().map(|n| db::NewAsset {
path: samples.join(n).to_string_lossy().to_string(),
filename: n.to_string(), format: "png".into(), kind: "image".into(),
size: 1, width: 10, height: 10, duration: 0.0, taken_at: None,
mtime: 1, sha256: None, phash: None, exif_json: "{}".into(), lat: None, lon: None,
}).collect();
db::insert_assets_batch(&mut conn, &assets).unwrap();
}
let r = run_semantic_index(&state, None);
println!("index: {} errors={:?}", r.message, r.errors);
assert_eq!(r.indexed, 4);
for (query, expect) in [
("银行卡", "bankcard.png"),
("海边日落", "sunset.png"),
("一份文档", "document.png"),
("森林里的树", "forest.png"),
] {
let (hits, _hidden) = semantic_search(&state, query, false, false);
assert!(!hits.is_empty(), "query {} 无结果（阈值 {}）", query, SEMANTIC_MIN_SCORE);
let conn = db::connect(&state).unwrap();
let top_name: String = conn.query_row(
"SELECT filename FROM assets WHERE id =?1", rusqlite::params![hits[0].0],
|row| row.get(0)).unwrap();
println!("{} -> {} ({:.4}) 共{}条 次名分数 {:?}", query, top_name, hits[0].1, hits.len(), hits.get(1).map(|h| h.1));
assert_eq!(top_name, expect, "query {}", query);
}
}
/// 批编码与逐张编码近似等价（真实模型）：量化模型动态量化 scale
/// 随批激活范围变化，批向量与单张余弦实测约 0.965-0.991
/// （python onnxruntime 同批复现，非实现 bug；同图重复批余弦=1）。
/// 阈值取 0.95 守卫实现错误（错序/错塔会远低于此），
/// 语义排序在样本上与单张一致。
/// PICNEST_MODELS_DIR/PICNEST_SAMPLES_DIR 同 real_semantic_ranking。
#[test]
#[ignore]
fn real_batch_encode_matches_single() {
let models = std::env::var("PICNEST_MODELS_DIR").unwrap_or_else(|_| "/tmp/picnest-models".into());
let samples = std::env::var("PICNEST_SAMPLES_DIR").unwrap_or_else(|_| "/tmp/picnest-samples".into());
let models = Path::new(&models);
let samples = Path::new(&samples);
let dir = std::env::temp_dir().join(format!("picnest-clip-batch-{}", std::process::id()));
let _ = std::fs::remove_dir_all(&dir);
let state = AppState::new(dir.clone());
std::fs::create_dir_all(state.models_dir()).unwrap();
#[cfg(unix)]
{
std::os::unix::fs::symlink(models.join("cnclip.onnx"), state.models_dir().join(CNCLIP_MODEL_FILE)).unwrap();
std::os::unix::fs::symlink(models.join("cnclip-vocab.txt"), state.models_dir().join(CNCLIP_VOCAB_FILE)).unwrap();
}
let names = ["bankcard.png", "sunset.png", "document.png", "forest.png"];
let paths: Vec<std::path::PathBuf> = names.iter().map(|n| samples.join(n)).collect();
let path_refs: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
let batch = encode_images_batch(&state, &path_refs);
let cosine = |a: &[f32], b: &[f32]| -> f32 {
a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
};
for (i, path) in paths.iter().enumerate() {
let single = with_engine(&state, |e| e.encode_image(path)).unwrap();
let batched = batch[i].as_ref().unwrap();
let cos = cosine(&single, batched);
println!("{} batch-vs-single cosine={:.6}", names[i], cos);
assert!(cos > 0.95, "{} 批编码向量偏离单张: {}", names[i], cos);
}
let labels: Vec<String> = ["风景", "人像", "美食", "文档"].iter().map(|s| s.to_string()).collect();
let prompts: Vec<String> = labels.iter().flat_map(|l| label_prompts(l)).collect();
let text_batch = with_engine(&state, |e| encode_texts_cached(e, &prompts)).unwrap();
for (i, prompt) in prompts.iter().enumerate() {
let single = with_engine(&state, |e| e.encode_text(prompt)).unwrap();
let cos = cosine(&single, &text_batch[i]);
println!("prompt {} batch-vs-single cosine={:.6}", prompt, cos);
assert!(cos > 0.95, "提示词 {} 批编码偏离: {}", prompt, cos);
}
}

}
