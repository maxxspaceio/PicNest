//! SQLite 存储：WAL 模式，建表 + FTS5 + 索引。
//!
//! 表：assets / tags / asset_tags / faces / persons / duplicates /
//!      smart_folders / folders，外加 FTS5 虚表 assets_fts（文件名/路径全文搜索）。

use crate::AppState;
use rusqlite::{params, Connection, OptionalExtension, Result as SqlResult};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// 契约 Asset JSON（Rust -> TS），字段名必须与 CONTRACT.md 完全一致。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Asset {
    pub id: i64,
    pub path: String,
    pub filename: String,
    pub format: String,
    pub kind: String,
    pub size: i64,
    pub width: i64,
    pub height: i64,
    pub duration: f64,
    pub taken_at: Option<String>,
    pub created_at: String,
    pub rating: i64,
    pub favorite: bool,
    pub color: Option<String>,
    pub sha256: Option<String>,
    pub phash: Option<String>,
    pub ai_tags: Vec<String>,
    /// AI 标签来源：zero_shot（模型）/ heuristic_final（启发式）/
    /// manual（人工纠正，重跑分类不覆盖）/ ''（未分类）
    pub ai_tag_source: String,
    pub exif: HashMap<String, String>,
    pub thumb_small: Option<String>,
    pub thumb_large: Option<String>,
    pub missing: bool,
    pub deleted_at: Option<String>,
    /// OCR 识别文本（已脱敏）；None=未索引，Some("")=已索引无文字
    pub ocr_text: Option<String>,
    /// 语义搜索相似度（仅语义补充结果有值，精确命中为 None）
    pub semantic_score: Option<f32>,
    pub hidden: bool,
    pub caption: Option<String>,
    /// 非破坏编辑参数 JSON（edit::EditParams）；None = 未编辑/已还原
    pub edit_json: Option<String>,
    /// 查看器编辑预览图绝对路径（with_thumbs 补全）；无编辑为 None
    pub edited_preview: Option<String>,
    /// EXIF GPS 纬度/经度（十进制度，南/西为负）；无定位为 None
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// 离线粗粒度地点名（with_thumbs 按内置城市表补全）
    pub place_name: Option<String>,
    /// 是否在截屏集合（启发式判定或手动标记且未被纠正移出）
    pub is_screenshot: bool,
    /// 是否在宠物集合（AI 判定或手动加入且未被纠正移除）
    pub is_pet: bool,
    /// AI 判定标签（猫/狗/…）；手动加入为 None
    pub pet_label: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tag {
    pub id: i64,
    pub name: String,
    pub color: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Person {
    pub id: i64,
    pub name: String,
    pub face_count: i64,
    pub cover_asset_id: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Face {
    pub id: i64,
    pub asset_id: i64,
    pub person_id: Option<i64>,
    pub bbox: String,
    pub confidence: f64,
    pub ignored: bool,
    pub removed_person_id: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub group_id: String,
    pub kind: String,
    pub similarity: f64,
    pub asset_ids: Vec<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Album {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub asset_count: i64,
    pub cover_asset_id: Option<i64>,
    pub cover_thumb_small: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmartFolder {
    pub id: i64,
    pub name: String,
    pub rules: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibraryStats {
    pub total: i64,
    pub images: i64,
    pub videos: i64,
    pub total_size: i64,
    pub duplicates: i64,
    pub tags: i64,
    pub persons: i64,
    pub scanned: i64,
    pub recently_deleted: i64,
    pub hidden: i64,
    pub screenshots: i64,
    pub selfies: i64,
    pub portraits: i64,
    pub panoramas: i64,
    pub animated: i64,
    pub pets: i64,
    pub favorites: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiStatus {
    pub clip_available: bool,
    pub face_available: bool,
    pub clip_path: Option<String>,
    pub face_path: Option<String>,
    pub ffmpeg_available: bool,
    pub models_dir: String,
    pub note: String,
}

/// 扫描器产出的单条记录（写库用）。
#[derive(Clone, Debug)]
pub struct NewAsset {
    pub path: String,
    pub filename: String,
    pub format: String,
    pub kind: String,
    pub size: i64,
    pub width: i64,
    pub height: i64,
    pub duration: f64,
    pub taken_at: Option<String>,
    pub mtime: i64,
    pub sha256: Option<String>,
    pub phash: Option<String>,
    pub exif_json: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

/// 已入库文件的增量比对信息（path -> mtime/size/sha256）。
#[derive(Clone, Debug)]
pub struct ExistingFile {
    pub id: i64,
    pub mtime: i64,
    pub size: i64,
    pub width: i64,
    pub height: i64,
    pub orientation_checked: bool,
    pub sha256: Option<String>,
    pub phash: Option<String>,
    pub deleted_at: Option<String>,
    pub missing: bool,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA cache_size = -65536;
PRAGMA mmap_size = 134217728;

CREATE TABLE IF NOT EXISTS assets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE,
    filename TEXT NOT NULL,
    format TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'other',
    size INTEGER NOT NULL DEFAULT 0,
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    duration REAL NOT NULL DEFAULT 0,
    taken_at TEXT,
    created_at TEXT NOT NULL DEFAULT '',
    rating INTEGER NOT NULL DEFAULT 0,
    favorite INTEGER NOT NULL DEFAULT 0,
    color TEXT,
    sha256 TEXT,
    phash TEXT,
    ai_tags TEXT NOT NULL DEFAULT '[]',
    exif TEXT NOT NULL DEFAULT '{}',
    mtime INTEGER NOT NULL DEFAULT 0,
    missing INTEGER NOT NULL DEFAULT 0,
    deleted_at TEXT,
    ocr_text TEXT,
    clip_embedding BLOB,
    hidden INTEGER NOT NULL DEFAULT 0,
    caption TEXT,
    date_edited INTEGER NOT NULL DEFAULT 0,
    faces_checked INTEGER NOT NULL DEFAULT 0,
    orientation_checked INTEGER NOT NULL DEFAULT 0,
    edit_json TEXT,
    lat REAL,
    lon REAL,
    gps_checked INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS tags (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    color TEXT NOT NULL DEFAULT '#4F46E5'
);

CREATE TABLE IF NOT EXISTS asset_tags (
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (asset_id, tag_id)
);

CREATE TABLE IF NOT EXISTS faces (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    bbox TEXT NOT NULL DEFAULT '{}',
    embedding BLOB,
    person_id INTEGER REFERENCES persons(id) ON DELETE SET NULL,
    confidence REAL NOT NULL DEFAULT 0,
    ignored INTEGER NOT NULL DEFAULT 0,
    removed_person_id INTEGER
);

CREATE TABLE IF NOT EXISTS persons (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL DEFAULT '',
    cover_face_id INTEGER
);

CREATE TABLE IF NOT EXISTS duplicates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id TEXT NOT NULL,
    asset_ids TEXT NOT NULL DEFAULT '[]',
    similarity REAL NOT NULL DEFAULT 0,
    kind TEXT NOT NULL DEFAULT 'near'
);

CREATE TABLE IF NOT EXISTS smart_folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    rules TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS album_assets (
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (album_id, asset_id)
);

CREATE TABLE IF NOT EXISTS dismissed_person_pairs (
    person_a INTEGER NOT NULL,
    person_b INTEGER NOT NULL,
    PRIMARY KEY (person_a, person_b)
);

CREATE TABLE IF NOT EXISTS hidden_memories (
    key TEXT PRIMARY KEY,
    hidden_at TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS pet_ai_assets (
    asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
    label TEXT NOT NULL DEFAULT '',
    score REAL NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS pet_corrections (
    asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
    action TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS screenshot_corrections (
    asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
    action TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE
);

CREATE INDEX IF NOT EXISTS idx_assets_taken_at ON assets(taken_at);
CREATE INDEX IF NOT EXISTS idx_assets_phash ON assets(phash);
CREATE INDEX IF NOT EXISTS idx_assets_sha256 ON assets(sha256);
CREATE INDEX IF NOT EXISTS idx_assets_kind ON assets(kind);
CREATE INDEX IF NOT EXISTS idx_assets_missing ON assets(missing);
CREATE INDEX IF NOT EXISTS idx_assets_deleted_at ON assets(deleted_at);
CREATE INDEX IF NOT EXISTS idx_faces_person ON faces(person_id);
CREATE INDEX IF NOT EXISTS idx_faces_asset ON faces(asset_id);

CREATE VIRTUAL TABLE IF NOT EXISTS assets_fts
USING fts5(filename, path, content='assets', content_rowid='id');

CREATE TRIGGER IF NOT EXISTS assets_ai AFTER INSERT ON assets BEGIN
    INSERT INTO assets_fts(rowid, filename, path) VALUES (new.id, new.filename, new.path);
END;
CREATE TRIGGER IF NOT EXISTS assets_ad AFTER DELETE ON assets BEGIN
    INSERT INTO assets_fts(assets_fts, rowid, filename, path)
    VALUES ('delete', old.id, old.filename, old.path);
END;
-- WHEN 条件：只有索引字段变化才重写 FTS 行。无条件触发时 OCR/评分/
-- 隐藏等批量 UPDATE 每行都 delete+insert FTS（30000 条 embedding 更新
-- 实测慢 9.5 倍）。旧库由 migrate() drop/recreate 本触发器。
CREATE TRIGGER IF NOT EXISTS assets_au AFTER UPDATE ON assets
WHEN old.filename IS NOT new.filename OR old.path IS NOT new.path
BEGIN
    INSERT INTO assets_fts(assets_fts, rowid, filename, path)
    VALUES ('delete', old.id, old.filename, old.path);
    INSERT INTO assets_fts(rowid, filename, path) VALUES (new.id, new.filename, new.path);
END;

-- 语义向量独立表：512 维 f32 blob 内联 assets 时每行 2KB，全表扫描/
-- 随机行访问读入大量无关页（30000 条时 assets 表 123MB）。拆出后
-- assets 回到窄表。assets.clip_embedding 列保留仅作旧库迁移来源，
-- 新代码不再读写（迁移时搬数据并置 NULL，不删列以便回滚旧版本）。
CREATE TABLE IF NOT EXISTS embeddings (
    asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
    vec BLOB NOT NULL
);
"#;

/// bigram FTS 表 + 同步触发器。递归 CTE 按字符切二字词组（substr 对
/// TEXT 是字符级），字段间用 char(1) 分隔（跨字段 bigram 只产生假阳性
/// 候选，LIKE 复核会滤掉）。lower() 只折 ASCII，与 LIKE 语义一致。
const BIGRAM_SCHEMA: &str = r#"
CREATE VIRTUAL TABLE assets_bigram USING fts5(txt);
CREATE TRIGGER assets_bi_ai AFTER INSERT ON assets BEGIN
    INSERT INTO assets_bigram(rowid, txt)
    WITH RECURSIVE
      src(s) AS (SELECT lower(coalesce(new.filename,'') || char(1) || coalesce(new.path,'')
          || char(1) || coalesce(new.caption,'') || char(1) || coalesce(new.ocr_text,'')
          || char(1) || coalesce(new.ai_tags,''))),
      pos(i, s) AS (SELECT 1, s FROM src UNION ALL SELECT i + 1, s FROM pos WHERE i < length(s))
    SELECT new.id, coalesce(group_concat(substr(s, i, 2), ' '), '') FROM pos WHERE i < length(s);
END;
CREATE TRIGGER assets_bi_au AFTER UPDATE ON assets
WHEN old.filename IS NOT new.filename OR old.path IS NOT new.path
  OR old.caption IS NOT new.caption OR old.ocr_text IS NOT new.ocr_text
  OR old.ai_tags IS NOT new.ai_tags
BEGIN
    DELETE FROM assets_bigram WHERE rowid = old.id;
    INSERT INTO assets_bigram(rowid, txt)
    WITH RECURSIVE
      src(s) AS (SELECT lower(coalesce(new.filename,'') || char(1) || coalesce(new.path,'')
          || char(1) || coalesce(new.caption,'') || char(1) || coalesce(new.ocr_text,'')
          || char(1) || coalesce(new.ai_tags,''))),
      pos(i, s) AS (SELECT 1, s FROM src UNION ALL SELECT i + 1, s FROM pos WHERE i < length(s))
    SELECT new.id, coalesce(group_concat(substr(s, i, 2), ' '), '') FROM pos WHERE i < length(s);
END;
CREATE TRIGGER assets_bi_ad AFTER DELETE ON assets BEGIN
    DELETE FROM assets_bigram WHERE rowid = old.id;
END;
"#;

/// 把字段拼成 bigram 索引文本（与 BIGRAM_SCHEMA 触发器同构：
/// char(1) 分隔、ASCII 小写、相邻二字词组空格分隔）。迁移回填用。
pub fn bigram_text(fields: &[&str]) -> String {
    let joined = fields.join("\u{1}").to_ascii_lowercase();
    let chars: Vec<char> = joined.chars().collect();
    let mut out = String::with_capacity(joined.len() * 2);
    for w in chars.windows(2) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push(w[0]);
        out.push(w[1]);
    }
    out
}

/// 查询词 -> bigram FTS MATCH 表达式。仅当查询为 >=2 字符且全为
/// 字母/数字/CJK（无空格标点）时可用：此时任一字段的 LIKE 子串命中
/// 必含查询的全部 bigram，候选集是精确命中的超集，再 LIKE 复核即
/// 与纯 LIKE 结果完全一致。复杂查询返回 None，调用方走原 LIKE 路径。
pub fn search_bigram_match(query: &str) -> Option<String> {
    let q = query.trim().to_ascii_lowercase();
    let chars: Vec<char> = q.chars().collect();
    let is_cjk = |c: char| {
        matches!(c as u32,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF | 0x2A700..=0x2B73F | 0x3040..=0x30FF | 0xAC00..=0xD7AF)
    };
    if chars.len() < 2 || !chars.iter().all(|c| c.is_ascii_alphanumeric() || is_cjk(*c)) {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    let mut parts: Vec<String> = Vec::new();
    for w in chars.windows(2) {
        let bg: String = w.iter().collect();
        if seen.insert(bg.clone()) {
            parts.push(format!("\"{}\"", bg));
        }
    }
    Some(parts.join(" AND "))
}


/// 截屏启发式判定（assets 表上下文，列名未加别名）。
/// 强信号：文件名/路径含 Screenshot/截屏/屏幕截图 等截屏命名；
/// 弱信号：PNG + 无相机 Make + 尺寸命中常见屏幕分辨率
/// （含状态栏裁剪容差：短边精确、长边在原长 92%–100%）。
/// 旧规则「PNG 无 Make 且宽高≥720」把设计图/导出图/下载大图
/// 全误判为截屏，已收紧：宁可漏判不可误判，漏判可手动标记。
pub fn screenshot_heuristic_sql() -> String {
    // 常见屏幕分辨率（短边, 长边）：手机/平板竖屏与桌面横屏统一
    // 按短×长存，横竖屏两种朝向都匹配。
    const SCREENS: &[(i64, i64)] = &[
        // 手机
        (720, 1280), (720, 1520), (720, 1600), (750, 1334),
        (828, 1792), (1080, 1920), (1080, 2160), (1080, 2280),
        (1080, 2340), (1080, 2400), (1080, 2520), (1170, 2532),
        (1179, 2556), (1206, 2622), (1242, 2688), (1284, 2778),
        (1290, 2796), (1320, 2868), (1440, 2560), (1440, 2960),
        (1440, 3088), (1440, 3120), (1440, 3200),
        // 平板
        (800, 1280), (1200, 1920), (1536, 2048), (1600, 2560),
        (1668, 2388), (2048, 2732),
        // 桌面
        (720, 1280), (768, 1366), (864, 1536), (900, 1440),
        (900, 1600), (1050, 1680), (1080, 1920), (1080, 2560),
        (1200, 1920), (1440, 2560), (1440, 3440), (1600, 2560),
        (1800, 2880), (2160, 3840), (2880, 5120),
    ];
    let mut sizes: Vec<String> = Vec::new();
    for &(short, long) in SCREENS {
        let min_long = (long as f64 * 0.92).ceil() as i64;
        // 竖屏：宽=短边精确，高在 [92%长边, 长边]（状态栏裁剪）
        sizes.push(format!(
            "(width = {} AND height BETWEEN {} AND {})",
            short, min_long, long
        ));
        // 横屏：高=短边精确，宽在 [92%长边, 长边]
        sizes.push(format!(
            "(height = {} AND width BETWEEN {} AND {})",
            short, min_long, long
        ));
    }
    format!(
        "kind='image' AND (\
         lower(filename) LIKE 'screenshot%' OR filename LIKE '截屏%' \
         OR filename LIKE '屏幕截图%' OR lower(filename) LIKE 'scr\\_%' ESCAPE '\\' \
         OR lower(filename) LIKE 'screencapture%' OR lower(filename) LIKE 'screen_capture%' \
         OR lower(filename) LIKE 'screen-capture%' OR lower(filename) LIKE 'capture\\_%' ESCAPE '\\' \
         OR lower(path) LIKE '%screenshot%' OR path LIKE '%截屏%' \
         OR (format='png' AND exif NOT LIKE '%\"Make\"%' AND ({})))",
        sizes.join(" OR ")
    )
}

/// 截屏集合成员谓词：(启发式 ∪ 手动标记) − 纠正移出。
/// 纠正存 screenshot_corrections，重扫/重新判定不回加被移出的误判。
pub fn screenshot_predicate_sql() -> String {
    format!(
        "((({}) OR EXISTS (SELECT 1 FROM screenshot_corrections c \
             WHERE c.asset_id = assets.id AND c.action = 'include')) \
         AND NOT EXISTS (SELECT 1 FROM screenshot_corrections c \
             WHERE c.asset_id = assets.id AND c.action = 'exclude'))",
        screenshot_heuristic_sql()
    )
}

/// 给一批 Asset 补 is_screenshot（成员谓词同口径）。
pub fn fill_screenshot_info_batch(conn: &rusqlite::Connection, items: &mut [Asset]) {
    if items.is_empty() {
        return;
    }
    let in_list = items
        .iter()
        .map(|a| a.id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT assets.id FROM assets WHERE assets.id IN ({}) AND {}",
        in_list,
        screenshot_predicate_sql()
    );
    let mut members = std::collections::HashSet::new();
    if let Ok(mut stmt) = conn.prepare(&sql) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
            for id in rows.flatten() {
                members.insert(id);
            }
        }
    }
    for a in items.iter_mut() {
        a.is_screenshot = members.contains(&a.id);
    }
}

/// 当前 schema 版本（PRAGMA user_version）。每次 migrate 新增
/// 列/索引/触发器必须 +1，否则已有库走快速路径跳过迁移。
const SCHEMA_VERSION: i64 = 5;

/// 建库（幂等）：建表 + FTS5 + 触发器 + 索引。
/// 已有库且 user_version 已达当前版本时走快速路径：旧实现每次启动
/// 全量跑 migrate（多轮 table_info、DROP/CREATE 触发器写 WAL、
/// FTS 与 assets 双 COUNT），30000 条库实测约 69ms 且每次启动写库；
/// 快速路径只读 user_version + 表存在性，约 1ms 内。
pub fn init_db(db_path: &Path) -> SqlResult<()> {
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(db_path)?;
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap_or(0);
    if version >= SCHEMA_VERSION {
        let has_assets: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='assets')",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n != 0)
            .unwrap_or(false);
        if has_assets {
            return Ok(());
        }
    }
    conn.execute_batch(SCHEMA)?;
    migrate(&conn)?;
    Ok(())
}

/// 旧库迁移（幂等）：assets.deleted_at 列不存在时补上，不动已有数据。
pub fn migrate(conn: &Connection) -> SqlResult<()> {
    let mut stmt = conn.prepare("PRAGMA table_xinfo(assets)")?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();
    if !cols.iter().any(|c| c == "deleted_at") {
        conn.execute("ALTER TABLE assets ADD COLUMN deleted_at TEXT", [])?;
    }
    if !cols.iter().any(|c| c == "ocr_text") {
        conn.execute("ALTER TABLE assets ADD COLUMN ocr_text TEXT", [])?;
    }
    if !cols.iter().any(|c| c == "clip_embedding") {
        conn.execute("ALTER TABLE assets ADD COLUMN clip_embedding BLOB", [])?;
    }
    if !cols.iter().any(|c| c == "hidden") {
        conn.execute("ALTER TABLE assets ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0", [])?;
    }
    if !cols.iter().any(|c| c == "caption") {
        conn.execute("ALTER TABLE assets ADD COLUMN caption TEXT", [])?;
    }
    if !cols.iter().any(|c| c == "date_edited") {
        conn.execute("ALTER TABLE assets ADD COLUMN date_edited INTEGER NOT NULL DEFAULT 0", [])?;
    }
    if !cols.iter().any(|c| c == "faces_checked") {
        conn.execute("ALTER TABLE assets ADD COLUMN faces_checked INTEGER NOT NULL DEFAULT 0", [])?;
    }
    if !cols.iter().any(|c| c == "ai_tag_source") {
        conn.execute("ALTER TABLE assets ADD COLUMN ai_tag_source TEXT NOT NULL DEFAULT ''", [])?;
    }
    // EXIF Orientation 自愈标记：旧库行默认 0，扫描时查一次方向并修正
    // 显示尺寸/横躺缩略图后置 1，避免每次增量扫描都读 EXIF。
    if !cols.iter().any(|c| c == "orientation_checked") {
        conn.execute("ALTER TABLE assets ADD COLUMN orientation_checked INTEGER NOT NULL DEFAULT 0", [])?;
    }
    if !cols.iter().any(|c| c == "edit_json") {
        conn.execute("ALTER TABLE assets ADD COLUMN edit_json TEXT", [])?;
    }
    if !cols.iter().any(|c| c == "lat") {
        conn.execute("ALTER TABLE assets ADD COLUMN lat REAL", [])?;
    }
    if !cols.iter().any(|c| c == "lon") {
        conn.execute("ALTER TABLE assets ADD COLUMN lon REAL", [])?;
    }
    if !cols.iter().any(|c| c == "gps_checked") {
        conn.execute("ALTER TABLE assets ADD COLUMN gps_checked INTEGER NOT NULL DEFAULT 0", [])?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS hidden_memories (key TEXT PRIMARY KEY, hidden_at TEXT NOT NULL DEFAULT '');
         CREATE TABLE IF NOT EXISTS dismissed_person_pairs (person_a INTEGER NOT NULL, person_b INTEGER NOT NULL, PRIMARY KEY (person_a, person_b));
         CREATE TABLE IF NOT EXISTS pet_ai_assets (asset_id INTEGER PRIMARY KEY, label TEXT NOT NULL DEFAULT '', score REAL NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS pet_corrections (asset_id INTEGER PRIMARY KEY, action TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS screenshot_corrections (asset_id INTEGER PRIMARY KEY, action TEXT NOT NULL);",
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_assets_hidden ON assets(hidden)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_assets_deleted_at ON assets(deleted_at)",
        [],
    )?;
    // faces 人工纠错标记（旧库补列）
    let face_cols: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(faces)")?;
        let cols = stmt.query_map([], |r| r.get::<_, String>(1))?.filter_map(|r| r.ok()).collect();
        cols
    };
    if !face_cols.is_empty() && !face_cols.iter().any(|c| c == "ignored") {
        conn.execute("ALTER TABLE faces ADD COLUMN ignored INTEGER NOT NULL DEFAULT 0", [])?;
    }
    if !face_cols.is_empty() && !face_cols.iter().any(|c| c == "removed_person_id") {
        conn.execute("ALTER TABLE faces ADD COLUMN removed_person_id INTEGER", [])?;
    }
    // 补列后刷新列清单，has_col 才能看到刚加的 caption/ocr_text 等
    let cols: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_xinfo(assets)")?;
        let cols = stmt.query_map([], |r| r.get::<_, String>(1))?.filter_map(|r| r.ok()).collect();
        cols
    };
    let has_col = |name: &str| cols.iter().any(|c| c == name);
    let table_exists = |name: &str| -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    };
    // FTS 更新触发器加 WHEN（旧库无条件版 drop/recreate；新库 SCHEMA 已是新版，
    // 重建无副作用）。assets_fts 不存在（极旧库）时跳过，不阻断迁移。
    if table_exists("assets_fts") && has_col("filename") && has_col("path") {
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS assets_au;
             CREATE TRIGGER assets_au AFTER UPDATE ON assets
             WHEN old.filename IS NOT new.filename OR old.path IS NOT new.path
             BEGIN
                 INSERT INTO assets_fts(assets_fts, rowid, filename, path)
                 VALUES ('delete', old.id, old.filename, old.path);
                 INSERT INTO assets_fts(rowid, filename, path) VALUES (new.id, new.filename, new.path);
             END;",
        )?;
    }
    // 默认排序表达式部分索引：与 list 默认 ORDER BY COALESCE(taken_at,
    // created_at) DESC, id DESC 及 deleted/hidden 条件完全一致，分页免
    // 全量排序（TEMP B-TREE）。ASC 排序可反向扫描同一索引。
    if has_col("taken_at") && has_col("created_at") {
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_assets_sort_date \
             ON assets(COALESCE(taken_at, created_at) DESC, id DESC) \
             WHERE deleted_at IS NULL AND hidden = 0",
            [],
        )?;
    }
    // embedding 拆表迁移：建 embeddings 表 + sha256 变化清向量触发器
    // （文件内容变了旧向量失效；upsert 同 sha 不触发，保留向量），
    // 把 assets.clip_embedding 存量搬过去并置 NULL。单事务：崩溃回滚，
    // 下次启动重搬，不丢数据。INSERT OR IGNORE 保证重复迁移幂等
    // （embeddings 已有更新向量时不被旧列覆盖）。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS embeddings (
             asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
             vec BLOB NOT NULL
         );",
    )?;
    if has_col("sha256") {
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS assets_sha_clear_embedding;
             CREATE TRIGGER assets_sha_clear_embedding
             AFTER UPDATE OF sha256 ON assets
             WHEN old.sha256 IS NOT new.sha256
             BEGIN
                 DELETE FROM embeddings WHERE asset_id = old.id;
                 DELETE FROM faces WHERE asset_id = old.id;
                 DELETE FROM pet_ai_assets WHERE asset_id = old.id;
                 DELETE FROM pet_corrections WHERE asset_id = old.id;
                 DELETE FROM screenshot_corrections WHERE asset_id = old.id;
             END;",
        )?;
    }
    if has_col("clip_embedding") {
        let has_legacy: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE clip_embedding IS NOT NULL LIMIT 1)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n != 0)
            .unwrap_or(false);
        if has_legacy {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "INSERT OR IGNORE INTO embeddings (asset_id, vec) \
                 SELECT id, clip_embedding FROM assets WHERE clip_embedding IS NOT NULL",
                [],
            )?;
            tx.execute(
                "UPDATE assets SET clip_embedding = NULL WHERE clip_embedding IS NOT NULL",
                [],
            )?;
            tx.commit()?;
        }
    }
    // bigram FTS：filename/path/caption/ocr_text/ai_tags 切二字词组入
    // unicode61 FTS，中文子串搜索走索引候选 + LIKE 复核（见 commands
    // search_condition），替代全表 LIKE（30000 条约 140ms -> 个位数 ms）。
    // 触发器用递归 CTE 在 SQL 内切分，所有写入点自动同步，无需改调用方；
    // WHEN 条件保证无关 UPDATE（评分/隐藏等）不重写索引。
    // 首次创建时 Rust 回填存量，建表+触发器+回填单事务，崩溃回滚重来。
    if !table_exists("assets_bigram")
        && has_col("filename")
        && has_col("path")
        && has_col("caption")
        && has_col("ocr_text")
        && has_col("ai_tags")
    {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(BIGRAM_SCHEMA)?;
        {
            let rows: Vec<(i64, String, String, Option<String>, Option<String>, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, filename, path, caption, ocr_text, ai_tags FROM assets",
                )?;
                let mapped = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                })?;
                mapped.filter_map(|r| r.ok()).collect()
            };
            let mut ins = tx.prepare("INSERT INTO assets_bigram(rowid, txt) VALUES (?1, ?2)")?;
            for (id, filename, path, caption, ocr, ai_tags) in &rows {
                let txt = bigram_text(&[
                    filename.as_str(),
                    path.as_str(),
                    caption.as_deref().unwrap_or(""),
                    ocr.as_deref().unwrap_or(""),
                    ai_tags.as_str(),
                ]);
                ins.execute(params![id, txt])?;
            }
        }
        tx.commit()?;
    }
    // 集合判定生成列（VIRTUAL + 索引物化）：截屏/自拍/人像谓词含
    // filename/path/exif 多个 LIKE，库统计每次全表逐行求值
    // （30000 条约 70-96ms）；生成列表达式与 commands::
    // collection_predicate 逐字一致，写入时求值一次，统计改走
    // 覆盖索引 SUM。ALTER 只能加 VIRTUAL 列，索引负责物化。
    let collection_cols_ready = ["kind", "filename", "path", "format", "exif", "width", "height"]
        .iter()
        .all(|c| has_col(c));
    if collection_cols_ready {
        // is_screenshot 旧定义（PNG 无 Make 且宽高≥720）误判太多，
        // 生成列不能 ALTER 改表达式：检测旧定义后删列重建
        // （先删依赖它的 stats 索引，稍后 perf 索引段会重建）。
        if has_col("is_screenshot") {
            let def: String = conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='table' AND name='assets'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            if def.contains("width >= 720") {
                conn.execute_batch(
                    "DROP INDEX IF EXISTS idx_assets_stats; \
                     ALTER TABLE assets DROP COLUMN is_screenshot;",
                )?;
            }
        }
        let shot_pred = screenshot_heuristic_sql();
        for (col, pred) in [
            ("is_screenshot", shot_pred.as_str()),
            ("is_selfie", "kind='image' AND (lower(exif) LIKE '%front%' OR exif LIKE '%前置%' OR lower(exif) LIKE '%truedepth%')"),
            ("is_portrait", "kind='image' AND (lower(exif) LIKE '%portrait%' OR exif LIKE '%人像%')"),
        ] {
            // is_screenshot 刚被删时 has_col 仍为旧清单，需实查
            let exists = if col == "is_screenshot" {
                conn.query_row(
                    "SELECT COUNT(*) FROM pragma_table_xinfo('assets') WHERE name='is_screenshot'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map(|n| n > 0)
                .unwrap_or(false)
            } else {
                has_col(col)
            };
            if !exists {
                conn.execute(
                    &format!(
                        "ALTER TABLE assets ADD COLUMN {} INTEGER GENERATED ALWAYS AS (CASE WHEN {} THEN 1 ELSE 0 END) VIRTUAL",
                        col, pred
                    ),
                    [],
                )?;
            }
        }
    }
    // 性能索引（新索引需 ANALYZE 后规划器才肯用，见下方）：
    // - stats 部分覆盖索引：库统计单趟聚合 + 默认分页 COUNT。
    //   部分索引（WHERE 可见）而非 (hidden,deleted_at) 前导：后者会
    //   被规划器误选去跑分页 id 查询并加临时排序；统计查询用
    //   INDEXED BY 明确指定（规划器对低基数 hidden 等值估算失真）。
    // - ai_tags 部分覆盖索引：AI 标签计数只读索引内 ai_tags 文本
    // - month 表达式部分索引：时间桶 GROUP BY 走索引序免临时 B 树
    // - gps 未查部分索引：backfill_gps 每次启动/刷新只查未查子集
    let perf_indexes: Vec<(&str, String)> = {
        let mut v: Vec<(&str, String)> = Vec::new();
        if collection_cols_ready && has_col("hidden") {
            v.push((
                "idx_assets_stats",
                "CREATE INDEX IF NOT EXISTS idx_assets_stats ON assets(kind, size, format, width, height, is_screenshot, is_selfie, is_portrait) WHERE deleted_at IS NULL AND hidden = 0".to_string(),
            ));
        }
        if has_col("ai_tags") && has_col("hidden") {
            v.push((
                "idx_assets_ai_tags",
                "CREATE INDEX IF NOT EXISTS idx_assets_ai_tags ON assets(ai_tags) WHERE deleted_at IS NULL AND hidden = 0".to_string(),
            ));
        }
        if has_col("taken_at") && has_col("created_at") && has_col("hidden") {
            v.push((
                "idx_assets_month",
                "CREATE INDEX IF NOT EXISTS idx_assets_month ON assets(substr(COALESCE(taken_at, created_at), 1, 7)) WHERE deleted_at IS NULL AND hidden = 0".to_string(),
            ));
        }
        if has_col("taken_at") && has_col("created_at") && has_col("lat") && has_col("hidden") {
            v.push((
                "idx_assets_memories",
                "CREATE INDEX IF NOT EXISTS idx_assets_memories ON assets(COALESCE(taken_at, created_at), id, lat, lon, favorite, rating, width, height) WHERE deleted_at IS NULL AND hidden = 0".to_string(),
            ));
            v.push((
                "idx_assets_gps",
                "CREATE INDEX IF NOT EXISTS idx_assets_gps ON assets(favorite DESC, rating DESC, id, lat, lon) WHERE deleted_at IS NULL AND hidden = 0 AND lat IS NOT NULL AND lon IS NOT NULL".to_string(),
            ));
        }
        // 后台索引待处理部分索引：状态轮询每 2 秒 COUNT 四类待处理，
        // pending_ids 每轮拉取；索引随索引完成而缩小，完成后近乎空。
        if has_col("ocr_text") && has_col("kind") && has_col("hidden") {
            v.push((
                "idx_assets_pending_ocr",
                "CREATE INDEX IF NOT EXISTS idx_assets_pending_ocr ON assets(id) WHERE kind = 'image' AND deleted_at IS NULL AND hidden = 0 AND ocr_text IS NULL".to_string(),
            ));
        }
        if has_col("faces_checked") && has_col("kind") && has_col("hidden") {
            v.push((
                "idx_assets_pending_faces",
                "CREATE INDEX IF NOT EXISTS idx_assets_pending_faces ON assets(id) WHERE kind = 'image' AND deleted_at IS NULL AND hidden = 0 AND faces_checked = 0".to_string(),
            ));
        }
        if has_col("ai_tags") && has_col("hidden") {
            v.push((
                "idx_assets_pending_classify",
                "CREATE INDEX IF NOT EXISTS idx_assets_pending_classify ON assets(id) WHERE deleted_at IS NULL AND hidden = 0 AND (ai_tags = '[]' OR ai_tags = '' OR ai_tags IS NULL)".to_string(),
            ));
        }
        if has_col("gps_checked") && has_col("kind") {
            v.push((
                "idx_assets_gps_unchecked",
                "CREATE INDEX IF NOT EXISTS idx_assets_gps_unchecked ON assets(id) WHERE gps_checked = 0 AND kind = 'image' AND deleted_at IS NULL".to_string(),
            ));
        }
        v
    };
    let mut created_perf_index = false;
    for (name, sql) in &perf_indexes {
        if !table_exists(name) {
            created_perf_index = true;
        }
        conn.execute(sql, [])?;
    }
    // 排序索引需要统计信息才会被规划器选用：无 ANALYZE 时规划器
    // 高估 idx_assets_hidden 选择性，宁可全表排序（30000 条中页
    // 实测 35.6ms vs 走索引 0.7ms）。仅当 stat1 缺排序索引记录时
    // 跑一次（首次升级/新库），日常启动不重复；大批量导入后由
    // scanner 在扫描结束时刷新。
    let has_sort_stat: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_stat1 WHERE idx = 'idx_assets_sort_date'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false);
    if !has_sort_stat || created_perf_index {
        let _ = conn.execute_batch("ANALYZE");
    }
    // 旧库 FTS 回填：外部内容 FTS 只靠触发器同步新写入，已有行需 rebuild
    let asset_count: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap_or(0);
    let fts_count: i64 = conn.query_row("SELECT COUNT(*) FROM assets_fts", [], |r| r.get(0)).unwrap_or(-1);
    if asset_count != fts_count {
        let _ = conn.execute("INSERT INTO assets_fts(assets_fts) VALUES('rebuild')", []);
    }
    conn.execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION))?;
    Ok(())
}

/// 每次命令调用新建一个连接（WAL 下多连接安全；Connection 本身不是 Sync）。
/// 连接级 PRAGMA：cache_size -65536 = 64MB 页缓存上限（按需分配，
/// 非预分配；默认仅 2MB。旧值 256MB/连接在多连接并发时 RSS 叠加，
/// 30000 条库热索引远小于 64MB，分页/搜索实测无回退），mmap 128MB。
const CONN_PRAGMAS: &str = "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; \
    PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; \
    PRAGMA cache_size = -65536; PRAGMA mmap_size = 134217728;";

pub fn connect(state: &AppState) -> SqlResult<Connection> {
    let conn = Connection::open(&state.db_path)?;
    conn.execute_batch(CONN_PRAGMAS)?;
    Ok(conn)
}

pub fn connect_path(db_path: &Path) -> SqlResult<Connection> {
    let conn = Connection::open(db_path)?;
    conn.execute_batch(CONN_PRAGMAS)?;
    Ok(conn)
}

/// 刷新查询规划统计（大批量导入后调用，30000 条约 5ms）。
pub fn analyze(conn: &Connection) {
    let _ = conn.execute_batch("ANALYZE");
}

fn parse_json_vec(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

fn parse_json_map(s: &str) -> HashMap<String, String> {
    serde_json::from_str(s).unwrap_or_default()
}

pub fn asset_from_row(row: &rusqlite::Row) -> rusqlite::Result<Asset> {
    let ai_tags_s: String = row.get("ai_tags")?;
    let exif_s: String = row.get("exif")?;
    Ok(Asset {
        id: row.get("id")?,
        path: row.get("path")?,
        filename: row.get("filename")?,
        format: row.get("format")?,
        kind: row.get("kind")?,
        size: row.get("size")?,
        width: row.get("width")?,
        height: row.get("height")?,
        duration: row.get("duration")?,
        taken_at: row.get("taken_at")?,
        created_at: row.get("created_at")?,
        rating: row.get("rating")?,
        favorite: row.get::<_, i64>("favorite")? != 0,
        color: row.get("color")?,
        sha256: row.get("sha256")?,
        phash: row.get("phash")?,
        ai_tags: parse_json_vec(&ai_tags_s),
        ai_tag_source: row.get::<_, Option<String>>("ai_tag_source").unwrap_or(None).unwrap_or_default(),
        exif: parse_json_map(&exif_s),
        // thumb 路径由调用方（commands）根据库目录补全
        thumb_small: None,
        thumb_large: None,
        missing: row.get::<_, i64>("missing")? != 0,
        deleted_at: row.get("deleted_at")?,
        ocr_text: row.get("ocr_text").unwrap_or(None),
        semantic_score: None,
        hidden: row.get::<_, i64>("hidden").unwrap_or(0) != 0,
        caption: row.get("caption").unwrap_or(None),
        edit_json: row.get("edit_json").unwrap_or(None),
        edited_preview: None,
        lat: row.get("lat").unwrap_or(None),
        lon: row.get("lon").unwrap_or(None),
        place_name: None,
        is_screenshot: false,
        is_pet: false,
        pet_label: None,
    })
}

pub const ASSET_COLUMNS: &str = "id, path, filename, format, kind, size, width, height, \
    duration, taken_at, created_at, rating, favorite, color, sha256, phash, ai_tags, exif, missing, deleted_at, ocr_text, hidden, caption, edit_json, lat, lon, ai_tag_source";

/// 批量 upsert：每 500 条一个事务提交。返回每条记录的 asset id（与输入顺序一致）。
pub fn insert_assets_batch(conn: &mut Connection, assets: &[NewAsset]) -> SqlResult<Vec<i64>> {
    let mut ids: Vec<i64> = Vec::with_capacity(assets.len());
    let mut offset = 0;
    while offset < assets.len() {
        let end = (offset + 500).min(assets.len());
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO assets (path, filename, format, kind, size, width, height, \
                 duration, taken_at, created_at, mtime, sha256, phash, exif, missing, orientation_checked, lat, lon, gps_checked) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, 0, ?15, ?16, 1) \
                 ON CONFLICT(path) DO UPDATE SET filename=excluded.filename, format=excluded.format, \
                 kind=excluded.kind, size=excluded.size, width=excluded.width, height=excluded.height, \
                 duration=excluded.duration, taken_at=CASE WHEN assets.date_edited=1 THEN assets.taken_at ELSE excluded.taken_at END, mtime=excluded.mtime, \
                 sha256=excluded.sha256, phash=excluded.phash, exif=excluded.exif, lat=excluded.lat, lon=excluded.lon, gps_checked=1, missing=0, orientation_checked=0 /* 缩略图重生成功后由 scanner 置 1，失败则下轮扫描自愈重试 */, ocr_text=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.ocr_text ELSE NULL END, faces_checked=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.faces_checked ELSE 0 END, ai_tags=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.ai_tags ELSE '[]' END, ai_tag_source=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.ai_tag_source ELSE '' END /* 文件已变更，OCR/语义索引失效待重跑（向量由 sha256 变化触发器清 embeddings）；deleted_at 不动：最近删除中的文件重扫不复活 */ \
                 RETURNING id",
            )?;
            for a in &assets[offset..end] {
                // 软删除文件被外部改名/移动后以新路径出现：同 SHA 且旧路径
                // 已不存在时，把原记录路径更新到新位置但保持 deleted_at，
                // 不新建可见记录复活。
                if let Some(sha) = a.sha256.as_deref().filter(|h| !h.is_empty()) {
                    let path_exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM assets WHERE path = ?1)",
                        params![a.path], |r| r.get::<_, i64>(0),
                    ).map(|n| n != 0).unwrap_or(false);
                    if !path_exists {
                        let deleted_match: Option<(i64, String)> = tx.query_row(
                            "SELECT id, path FROM assets WHERE sha256 = ?1 AND deleted_at IS NOT NULL LIMIT 1",
                            params![sha], |r| Ok((r.get(0)?, r.get(1)?)),
                        ).ok();
                        if let Some((old_id, old_path)) = deleted_match {
                            if !std::path::Path::new(&old_path).exists() {
                                tx.execute(
                                    "UPDATE assets SET path = ?1, filename = ?2, mtime = ?3, size = ?4, missing = 0 WHERE id = ?5",
                                    params![a.path, a.filename, a.mtime, a.size, old_id],
                                )?;
                                ids.push(old_id);
                                continue;
                            }
                        }
                    }
                }
                let created_at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
                // RETURNING id 免逐行 SELECT id WHERE path 往返
                let id: i64 = stmt.query_row(
                    params![
                        a.path, a.filename, a.format, a.kind, a.size, a.width, a.height,
                        a.duration, a.taken_at, created_at, a.mtime, a.sha256, a.phash, a.exif_json, a.lat, a.lon,
                    ],
                    |r| r.get(0),
                )?;
                ids.push(id);
            }
        }
        tx.commit()?;
        offset = end;
    }
    Ok(ids)
}

fn existing_from_row(r: &rusqlite::Row) -> rusqlite::Result<(String, ExistingFile)> {
    Ok((
        r.get::<_, String>(0)?,
        ExistingFile {
            id: r.get(1)?,
            mtime: r.get(2)?,
            size: r.get(3)?,
            sha256: r.get(4)?,
            phash: r.get(5)?,
            deleted_at: r.get(6)?,
            width: r.get(7)?,
            height: r.get(8)?,
            orientation_checked: r.get::<_, i64>(9).unwrap_or(0) != 0,
            missing: r.get::<_, i64>(10).unwrap_or(0) != 0,
        },
    ))
}

const EXISTING_COLUMNS: &str =
    "path, id, mtime, size, sha256, phash, deleted_at, width, height, orientation_checked, missing";

/// 取某路径已入库的增量比对信息。
pub fn get_existing(conn: &Connection, path: &str) -> SqlResult<Option<ExistingFile>> {
    conn.query_row(
        &format!("SELECT {} FROM assets WHERE path = ?1", EXISTING_COLUMNS),
        params![path],
        |r| existing_from_row(r).map(|(_, e)| e),
    )
    .optional()
}

/// 一次预载全部已入库文件的增量比对信息（path -> ExistingFile）。
/// 增量扫描逐文件 SELECT 是 30000 次往返；预载后内存比对。
pub fn load_existing_map(conn: &Connection) -> SqlResult<HashMap<String, ExistingFile>> {
    let mut stmt = conn.prepare(&format!("SELECT {} FROM assets", EXISTING_COLUMNS))?;
    let rows = stmt.query_map([], existing_from_row)?;
    let mut map = HashMap::new();
    for row in rows {
        let (path, existing) = row?;
        map.insert(path, existing);
    }
    Ok(map)
}

pub fn get_asset_by_id(conn: &Connection, id: i64) -> SqlResult<Option<Asset>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM assets WHERE id = ?1",
        ASSET_COLUMNS
    ))?;
    stmt.query_row(params![id], asset_from_row).optional()
}

pub fn get_asset_by_path(conn: &Connection, path: &str) -> SqlResult<Option<Asset>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM assets WHERE path = ?1",
        ASSET_COLUMNS
    ))?;
    stmt.query_row(params![path], asset_from_row).optional()
}

pub fn asset_exists(conn: &Connection, id: i64) -> SqlResult<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM assets WHERE id = ?1",
        params![id],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

pub fn tags_for_asset(conn: &Connection, asset_id: i64) -> SqlResult<Vec<Tag>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.name, t.color FROM tags t \
         JOIN asset_tags at ON at.tag_id = t.id WHERE at.asset_id = ?1 ORDER BY t.name",
    )?;
    let rows = stmt.query_map(params![asset_id], |r| {
        Ok(Tag {
            id: r.get(0)?,
            name: r.get(1)?,
            color: r.get(2)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn temp_db(name: &str) -> (Connection, std::path::PathBuf) {
        // 每个测试用独立库文件：测试在同一进程内并行跑，共用路径会报 database is locked
        let dir = std::env::temp_dir()
            .join(format!("picnest-test-db-{}-{}", std::process::id(), name));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("library.db");
        let _ = std::fs::remove_file(&path);
        init_db(&path).expect("init_db");
        (connect_path(&path).expect("connect"), path)
    }

    fn sample_asset(i: i64) -> NewAsset {
        NewAsset {
            path: format!("/tmp/picnest-test-{}.jpg", i),
            filename: format!("picnest-test-{}.jpg", i),
            format: "jpg".into(),
            kind: "image".into(),
            size: 1000 + i,
            width: 100,
            height: 100,
            duration: 0.0,
            taken_at: None,
            mtime: 1700000000,
            sha256: Some(format!("{:064}", i)),
            phash: Some("aaaaaaaaaaaaaaaa".into()),
            exif_json: "{}".into(), lat: None, lon: None,
        }
    }

    #[test]
    fn batch_insert_1200_in_chunks_of_500() {
        let (mut conn, _path) = temp_db("batch");
        let assets: Vec<NewAsset> = (0..1200).map(sample_asset).collect();
        let ids = insert_assets_batch(&mut conn, &assets).expect("batch insert");
        assert_eq!(ids.len(), 1200);
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1200);
        // 再次 upsert 同批路径：数量不变（ON CONFLICT 更新）
        let ids2 = insert_assets_batch(&mut conn, &assets).expect("re-upsert");
        assert_eq!(ids2.len(), 1200);
        let n2: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n2, 1200);
        // FTS5 同步：按文件名能搜到
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM assets_fts WHERE assets_fts MATCH ?1",
                params!["\"picnest-test-42\""],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(found, 1);
        let _ = HashMap::<String, String>::new();
    }

    #[test]
    fn fts_trigger_when_skips_unrelated_updates() {
        let (mut conn, _path) = temp_db("fts-when");
        let ids = insert_assets_batch(&mut conn, &[sample_asset(1)]).unwrap();
        // 无关字段更新（评分）：FTS 不重写，total_changes 只 +1
        let before = conn.total_changes();
        conn.execute("UPDATE assets SET rating = 5 WHERE id = ?1", params![ids[0]]).unwrap();
        assert_eq!(conn.total_changes() - before, 1, "rating update must not rewrite FTS/bigram");
        // 文件名变化：FTS 同步更新
        conn.execute(
            "UPDATE assets SET filename = 'renamed-photo.jpg', path = '/tmp/renamed-photo.jpg' WHERE id = ?1",
            params![ids[0]],
        ).unwrap();
        let found: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets_fts WHERE assets_fts MATCH ?1",
            params!["\"renamed-photo\""],
            |r| r.get(0),
        ).unwrap();
        assert_eq!(found, 1);
        let gone: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets_fts WHERE assets_fts MATCH ?1",
            params!["\"picnest-test-1\""],
            |r| r.get(0),
        ).unwrap();
        assert_eq!(gone, 0);
        // bigram 同步：新文件名 bigram 可查，旧的不可查
        let bg: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets_bigram WHERE assets_bigram MATCH ?1",
            params!["\"re\" AND \"en\""],
            |r| r.get(0),
        ).unwrap();
        assert_eq!(bg, 1);
    }

    #[test]
    fn legacy_embedding_column_migrated_to_embeddings_table() {
        let (mut conn, _path) = temp_db("emb-migrate");
        let mut a = sample_asset(7);
        a.sha256 = Some("a".repeat(64));
        let ids = insert_assets_batch(&mut conn, &[a.clone()]).unwrap();
        // 模拟旧库：向量在 assets.clip_embedding、FTS 触发器无 WHEN、无 bigram 表
        conn.execute(
            "UPDATE assets SET clip_embedding = ?1 WHERE id = ?2",
            params![vec![1u8, 2, 3, 4], ids[0]],
        ).unwrap();
        conn.execute_batch(
            "DROP TRIGGER assets_au;
             CREATE TRIGGER assets_au AFTER UPDATE ON assets BEGIN
                 INSERT INTO assets_fts(assets_fts, rowid, filename, path)
                 VALUES ('delete', old.id, old.filename, old.path);
                 INSERT INTO assets_fts(rowid, filename, path) VALUES (new.id, new.filename, new.path);
             END;
             DROP TRIGGER assets_bi_ai; DROP TRIGGER assets_bi_au; DROP TRIGGER assets_bi_ad;
             DROP TABLE assets_bigram;",
        ).unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap(); // 幂等
        // 向量已搬入 embeddings，旧列置 NULL
        let vec_bytes: Vec<u8> = conn.query_row(
            "SELECT vec FROM embeddings WHERE asset_id = ?1", params![ids[0]], |r| r.get(0),
        ).unwrap();
        assert_eq!(vec_bytes, vec![1u8, 2, 3, 4]);
        let legacy: Option<Vec<u8>> = conn.query_row(
            "SELECT clip_embedding FROM assets WHERE id = ?1", params![ids[0]], |r| r.get(0),
        ).unwrap();
        assert!(legacy.is_none());
        // FTS 触发器恢复 WHEN 版
        let trig_sql: String = conn.query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'assets_au'", [], |r| r.get(0),
        ).unwrap();
        assert!(trig_sql.contains("WHEN"), "trigger sql: {}", trig_sql);
        // bigram 表重建并回填存量行
        let bg: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets_bigram WHERE assets_bigram MATCH ?1",
            params!["\"pi\" AND \"ic\""],
            |r| r.get(0),
        ).unwrap();
        assert_eq!(bg, 1);
        // 同 sha 重扫保留向量，sha 变化清向量
        insert_assets_batch(&mut conn, &[a.clone()]).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM embeddings", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "same sha keeps embedding");
        a.sha256 = Some("b".repeat(64));
        insert_assets_batch(&mut conn, &[a]).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM embeddings", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "changed sha clears embedding");
    }

    #[test]
    fn sort_index_used_for_default_pagination() {
        let (mut conn, _path) = temp_db("sort-index");
        let assets: Vec<NewAsset> = (0..3000)
            .map(|i| {
                let mut a = sample_asset(i);
                a.taken_at = Some(format!("20{:02}-{:02}-15T10:00:00", 18 + i % 8, 1 + i % 12));
                a
            })
            .collect();
        insert_assets_batch(&mut conn, &assets).unwrap();
        analyze(&conn); // 模拟扫描结束刷新统计
        let plan: Vec<String> = {
            // 两阶段分页第一阶段（只取 id）应走排序索引免排序
            let mut stmt = conn.prepare(
                "EXPLAIN QUERY PLAN SELECT id FROM assets \
                 WHERE deleted_at IS NULL AND hidden = 0 \
                 ORDER BY COALESCE(taken_at, created_at) DESC, id DESC LIMIT 200 OFFSET 1500",
            ).unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(3)).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        let plan_text = plan.join(" | ");
        assert!(plan_text.contains("idx_assets_sort_date"), "plan: {}", plan_text);
        assert!(!plan_text.contains("TEMP B-TREE"), "plan: {}", plan_text);
        // 连接级页缓存已放大
        let cache: i64 = conn.query_row("PRAGMA cache_size", [], |r| r.get(0)).unwrap();
        assert_eq!(cache, -65536);
    }

    #[test]
    fn collection_generated_columns_match_predicates_and_init_fast_path() {
        let (mut conn, path) = temp_db("gen-cols");
        let mk = |i: i64, filename: &str, format: &str, exif: &str, w: i64, h: i64| {
            let mut a = sample_asset(i);
            a.path = format!("/photos/{}", filename);
            a.filename = filename.to_string();
            a.format = format.to_string();
            a.exif_json = exif.to_string();
            a.width = w;
            a.height = h;
            a
        };
        let assets = vec![
            mk(1, "Screenshot_2026.png", "png", "{}", 1080, 2400),
            mk(2, "截屏2026.png", "png", "{}", 800, 600),
            mk(3, "IMG_0001.png", "png", "{}", 2000, 1500), // 大 PNG 设计图非屏幕尺寸 -> 不是截屏（旧规则误判）
            mk(4, "IMG_0002.png", "png", "{\"Make\":\"Canon\"}", 1920, 1080),
            mk(8, "IMG_0006.png", "png", "{}", 1170, 2532), // 手机分辨率 PNG 无 Make -> 截屏
            mk(9, "IMG_0007.png", "png", "{}", 1080, 2300), // 1080 宽、状态栏裁剪容差内 -> 截屏
            mk(10, "Screenshot_1.jpg", "jpg", "{\"Make\":\"Canon\"}", 800, 600), // 命名强信号（JPG 也算）
            mk(11, "IMG_0008.png", "png", "{}", 3000, 2000), // 导出大图 -> 不是截屏
            mk(5, "IMG_0003.jpg", "jpg", "{\"Lens\":\"front camera\"}", 100, 100),
            mk(6, "IMG_0004.jpg", "jpg", "{\"Mode\":\"portrait\"}", 100, 100),
            mk(7, "IMG_0005.jpg", "jpg", "{\"Make\":\"Canon\"}", 100, 100),
        ];
        insert_assets_batch(&mut conn, &assets).unwrap();
        let rows: Vec<(i64, i64, i64)> = {
            let mut stmt = conn
                .prepare("SELECT is_screenshot, is_selfie, is_portrait FROM assets ORDER BY id")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(
            rows,
            // 按插入序（id 自增）：截屏命名/截屏命名/设计图/有Make/
            // 手机分辨率/裁剪容差/Screenshot JPG/导出大图/自拍/人像/普通
            vec![
                (1, 0, 0), (1, 0, 0), (0, 0, 0), (0, 0, 0),
                (1, 0, 0), (1, 0, 0), (1, 0, 0), (0, 0, 0),
                (0, 1, 0), (0, 0, 1), (0, 0, 0),
            ]
        );
        // user_version 已写入；再次 init_db 走快速路径且不丢数据
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        drop(conn);
        init_db(&path).unwrap();
        let conn = connect_path(&path).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 11);
        // 性能索引存在
        for idx in ["idx_assets_stats", "idx_assets_ai_tags", "idx_assets_month", "idx_assets_gps_unchecked"] {
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = ?1", params![idx], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 1, "missing index {}", idx);
        }
    }

    #[test]
    fn screenshot_old_generated_column_migrates_and_corrections_persist() {
        // 构造旧版库：is_screenshot 为旧宽松定义 + stats 索引 + 旧版本号
        let dir = std::env::temp_dir().join(format!("picnest-test-db-{}-shotmig", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("library.db");
        let _ = std::fs::remove_file(&path);
        init_db(&path).unwrap();
        {
            let conn = connect_path(&path).unwrap();
            conn.execute_batch(
                "DROP INDEX IF EXISTS idx_assets_stats; \
                 ALTER TABLE assets DROP COLUMN is_screenshot; \
                 ALTER TABLE assets ADD COLUMN is_screenshot INTEGER GENERATED ALWAYS AS \
                   (CASE WHEN kind='image' AND (format='png' AND width >= 720 AND height >= 720) THEN 1 ELSE 0 END) VIRTUAL; \
                 CREATE INDEX idx_assets_stats ON assets(kind, size, format, width, height, is_screenshot, is_selfie, is_portrait) \
                   WHERE deleted_at IS NULL AND hidden = 0; \
                 PRAGMA user_version = 4;",
            )
            .unwrap();
        }
        // 重新 init 走迁移：旧列被新定义替换
        init_db(&path).unwrap();
        let mut conn = connect_path(&path).unwrap();
        let def: String = conn
            .query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='assets'", [], |r| r.get(0))
            .unwrap();
        assert!(!def.contains("width >= 720"), "旧定义应被替换: {}", def);
        // 设计图不再入选、手机分辨率入选
        let mut design = sample_asset(1);
        design.path = "/photos/design.png".into();
        design.filename = "design.png".into();
        design.format = "png".into();
        design.width = 2000;
        design.height = 1500;
        let mut phone = sample_asset(2);
        phone.path = "/photos/IMG_1.png".into();
        phone.filename = "IMG_1.png".into();
        phone.format = "png".into();
        phone.width = 1290;
        phone.height = 2796;
        let ids = insert_assets_batch(&mut conn, &[design, phone]).unwrap();
        let member = |conn: &Connection, id: i64| -> i64 {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM assets WHERE id = ?1 AND {}", screenshot_predicate_sql()),
                params![id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(member(&conn, ids[0]), 0, "设计图误判");
        assert_eq!(member(&conn, ids[1]), 1, "手机截屏漏判");
        // 纠正移出后重扫（同 path upsert）不回来；手动标记设计图入选
        conn.execute(
            "INSERT INTO screenshot_corrections (asset_id, action) VALUES (?1, 'exclude')",
            params![ids[1]],
        )
        .unwrap();
        assert_eq!(member(&conn, ids[1]), 0);
        let mut phone2 = sample_asset(2);
        phone2.path = "/photos/IMG_1.png".into();
        phone2.filename = "IMG_1.png".into();
        phone2.format = "png".into();
        phone2.width = 1290;
        phone2.height = 2796;
        insert_assets_batch(&mut conn, &[phone2]).unwrap();
        assert_eq!(member(&conn, ids[1]), 0, "重扫不应回加被移出的误判");
        conn.execute(
            "INSERT INTO screenshot_corrections (asset_id, action) VALUES (?1, 'include') \
             ON CONFLICT(asset_id) DO UPDATE SET action = 'include'",
            params![ids[0]],
        )
        .unwrap();
        assert_eq!(member(&conn, ids[0]), 1, "手动标记应入选");
    }

    #[test]
    fn schema_tables_exist() {
        let (conn, _path) = temp_db("schema");
        for table in [
            "assets", "tags", "asset_tags", "faces", "persons", "duplicates",
            "smart_folders", "folders", "assets_fts", "embeddings", "assets_bigram",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing table {}", table);
        }
    }
}
