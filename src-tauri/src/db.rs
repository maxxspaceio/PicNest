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
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;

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
    orientation_checked INTEGER NOT NULL DEFAULT 0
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
CREATE TRIGGER IF NOT EXISTS assets_au AFTER UPDATE ON assets BEGIN
    INSERT INTO assets_fts(assets_fts, rowid, filename, path)
    VALUES ('delete', old.id, old.filename, old.path);
    INSERT INTO assets_fts(rowid, filename, path) VALUES (new.id, new.filename, new.path);
END;
"#;

/// 建库（幂等）：建表 + FTS5 + 触发器 + 索引。
pub fn init_db(db_path: &Path) -> SqlResult<()> {
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(db_path)?;
    conn.execute_batch(SCHEMA)?;
    migrate(&conn)?;
    Ok(())
}

/// 旧库迁移（幂等）：assets.deleted_at 列不存在时补上，不动已有数据。
pub fn migrate(conn: &Connection) -> SqlResult<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(assets)")?;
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
    // EXIF Orientation 自愈标记：旧库行默认 0，扫描时查一次方向并修正
    // 显示尺寸/横躺缩略图后置 1，避免每次增量扫描都读 EXIF。
    if !cols.iter().any(|c| c == "orientation_checked") {
        conn.execute("ALTER TABLE assets ADD COLUMN orientation_checked INTEGER NOT NULL DEFAULT 0", [])?;
    }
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
    // 旧库 FTS 回填：外部内容 FTS 只靠触发器同步新写入，已有行需 rebuild
    let asset_count: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap_or(0);
    let fts_count: i64 = conn.query_row("SELECT COUNT(*) FROM assets_fts", [], |r| r.get(0)).unwrap_or(-1);
    if asset_count != fts_count {
        let _ = conn.execute("INSERT INTO assets_fts(assets_fts) VALUES('rebuild')", []);
    }
    Ok(())
}

/// 每次命令调用新建一个连接（WAL 下多连接安全；Connection 本身不是 Sync）。
pub fn connect(state: &AppState) -> SqlResult<Connection> {
    let conn = Connection::open(&state.db_path)?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; PRAGMA busy_timeout = 5000;")?;
    Ok(conn)
}

pub fn connect_path(db_path: &Path) -> SqlResult<Connection> {
    let conn = Connection::open(db_path)?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
    Ok(conn)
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
    })
}

pub const ASSET_COLUMNS: &str = "id, path, filename, format, kind, size, width, height, \
    duration, taken_at, created_at, rating, favorite, color, sha256, phash, ai_tags, exif, missing, deleted_at, ocr_text, hidden, caption";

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
                 duration, taken_at, created_at, mtime, sha256, phash, exif, missing, orientation_checked) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, 0) \
                 ON CONFLICT(path) DO UPDATE SET filename=excluded.filename, format=excluded.format, \
                 kind=excluded.kind, size=excluded.size, width=excluded.width, height=excluded.height, \
                 duration=excluded.duration, taken_at=CASE WHEN assets.date_edited=1 THEN assets.taken_at ELSE excluded.taken_at END, mtime=excluded.mtime, \
                 sha256=excluded.sha256, phash=excluded.phash, exif=excluded.exif, missing=0, orientation_checked=0 /* 缩略图重生成功后由 scanner 置 1，失败则下轮扫描自愈重试 */, ocr_text=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.ocr_text ELSE NULL END, clip_embedding=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.clip_embedding ELSE NULL END, faces_checked=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.faces_checked ELSE 0 END, ai_tags=CASE WHEN assets.sha256 IS excluded.sha256 THEN assets.ai_tags ELSE '[]' END /* 文件已变更，OCR/语义索引失效待重跑；deleted_at 不动：最近删除中的文件重扫不复活 */",
            )?;
            for a in &assets[offset..end] {
                let created_at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
                stmt.execute(params![
                    a.path, a.filename, a.format, a.kind, a.size, a.width, a.height,
                    a.duration, a.taken_at, created_at, a.mtime, a.sha256, a.phash, a.exif_json,
                ])?;
                let id: i64 = tx.query_row(
                    "SELECT id FROM assets WHERE path = ?1",
                    params![a.path],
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

/// 取某路径已入库的增量比对信息。
pub fn get_existing(conn: &Connection, path: &str) -> SqlResult<Option<ExistingFile>> {
    conn.query_row(
        "SELECT id, mtime, size, sha256, phash, deleted_at, width, height, orientation_checked FROM assets WHERE path = ?1",
        params![path],
        |r| {
            Ok(ExistingFile {
                id: r.get(0)?,
                mtime: r.get(1)?,
                size: r.get(2)?,
                sha256: r.get(3)?,
                phash: r.get(4)?,
                deleted_at: r.get(5)?,
                width: r.get(6)?,
                height: r.get(7)?,
                orientation_checked: r.get::<_, i64>(8).unwrap_or(0) != 0,
            })
        },
    )
    .optional()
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
            exif_json: "{}".into(),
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
    fn schema_tables_exist() {
        let (conn, _path) = temp_db("schema");
        for table in [
            "assets", "tags", "asset_tags", "faces", "persons", "duplicates",
            "smart_folders", "folders", "assets_fts",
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
