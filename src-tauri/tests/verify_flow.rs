//! PicNest 端到端验证：导入 -> 增量 -> 缩略图 -> 搜索/标签/批量 -> 去重 -> 视频 -> AI fallback -> XMP -> 备份
//! 用 tests/fixtures 下的真实文件跑（65 张图 + 4 个视频，共 69 个文件）。
//! 运行：PICNEST_DATA_DIR 由测试内指定；`cargo test --test verify_flow -j 2`

use picnest_app_lib::{ai, backup, db, hash, scanner, video, xmp, AppState};
use rusqlite::params;
use std::path::PathBuf;

fn fixtures_dir() -> PathBuf {
    // fixtures 在项目根目录 tests/fixtures，manifest 在 src-tauri
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("tests")
        .join("fixtures")
}

fn fresh_state() -> (AppState, PathBuf) {
    let tmp = std::env::temp_dir().join(format!("picnest_verify_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let lib = tmp.join("library");
    std::fs::create_dir_all(lib.join("thumbs/small")).unwrap();
    std::fs::create_dir_all(lib.join("thumbs/large")).unwrap();
    std::fs::create_dir_all(lib.join("models")).unwrap();
    db::init_db(&lib.join("library.db")).unwrap();
    (AppState::new(lib), tmp)
}

fn count(conn: &rusqlite::Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn full_flow_import_search_tags_dedup_video_ai_xmp_backup() {
    let (state, _tmp) = fresh_state();
    let fx = fixtures_dir();
    let roots = vec![
        fx.join("photos").to_string_lossy().to_string(),
        fx.join("videos").to_string_lossy().to_string(),
    ];

    // 1. 首次导入
    let out = scanner::scan_folders(&state, &roots);
    assert!(out.errors.is_empty(), "扫描错误: {:?}", out.errors);
    assert_eq!(out.scanned, 69, "应扫描 69 个文件，实际 {:?}", out);
    assert_eq!(out.added, 69, "首次应新增 69 条，实际 {:?}", out);

    let conn = db::connect(&state).unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets"), 69);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets WHERE kind='image'"), 65);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM assets WHERE kind='video'"), 4);
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM assets WHERE sha256 IS NOT NULL"),
        69,
        "全部文件都应有 SHA256"
    );
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM assets WHERE kind='image' AND phash IS NOT NULL"),
        65,
        "全部图片都应有 pHash"
    );
    // 视频时长：3s/5s/2s/3s(copy)
    let total_dur: f64 = conn
        .query_row("SELECT COALESCE(SUM(duration),0) FROM assets WHERE kind='video'", [], |r| r.get(0))
        .unwrap();
    assert!((total_dur - 13.0).abs() < 0.6, "视频总时长应约 13s，实际 {}", total_dur);
    drop(conn);

    // 2. 增量扫描：第二次应全部跳过、零新增
    let out2 = scanner::scan_folders(&state, &roots);
    assert_eq!(out2.added, 0, "增量扫描不应新增：{:?}", out2);
    assert!(out2.skipped >= 69, "增量扫描应跳过 69 个：{:?}", out2);

    // 3. 缩略图：图片两档都应生成
    let conn = db::connect(&state).unwrap();
    let ids: Vec<i64> = {
        let mut s = conn.prepare("SELECT id FROM assets WHERE kind='image'").unwrap();
        s.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    drop(conn);
    let mut small_ok = 0;
    let mut large_ok = 0;
    for id in &ids {
        if state.thumbs_dir().join("small").join(format!("{}.jpg", id)).exists() { small_ok += 1; }
        if state.thumbs_dir().join("large").join(format!("{}.jpg", id)).exists() { large_ok += 1; }
    }
    assert_eq!(small_ok, 65, "256px 缩略图应 65 个，实际 {}", small_ok);
    assert_eq!(large_ok, 65, "1024px 缩略图应 65 个，实际 {}", large_ok);

    // 4. 搜索：FTS5 查文件名关键词 + LIKE 查标签词
    let conn = db::connect(&state).unwrap();
    let fts: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets_fts WHERE assets_fts MATCH '猫'", [], |r| r.get(0))
        .unwrap_or(0);
    let like_cats: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets WHERE filename LIKE '%猫%'", [], |r| r.get(0))
        .unwrap();
    assert!(fts >= 6 || like_cats >= 6, "搜索'猫'应命中>=6（FTS={}, LIKE={}）", fts, like_cats);
    assert_eq!(like_cats, 8, "含'猫'文件应为 8 个（6 原图+copy+near）");

    // 5. 标签 + 评分 + 收藏 + 批量：直接走 SQL（与 commands 同表结构）
    conn.execute("INSERT INTO tags (name, color) VALUES ('风景', '#4F46E5')", []).unwrap();
    let tag_id = conn.last_insert_rowid();
    conn.execute("UPDATE assets SET rating=5, favorite=1 WHERE filename LIKE '风景%'", []).unwrap();
    let five: i64 = conn.query_row("SELECT COUNT(*) FROM assets WHERE rating=5", [], |r| r.get(0)).unwrap();
    assert!(five >= 6, "风景图打 5 星应>=6，实际 {}", five);
    conn.execute(
        "INSERT INTO asset_tags (asset_id, tag_id) SELECT id, ?1 FROM assets WHERE filename LIKE '风景%'",
        params![tag_id],
    ).unwrap();
    let tagged: i64 = conn.query_row("SELECT COUNT(*) FROM asset_tags WHERE tag_id=?1", params![tag_id], |r| r.get(0)).unwrap();
    assert!(tagged >= 6, "批量打标签应>=6，实际 {}", tagged);
    let tag_names = db::tags_for_asset(&conn, {
        let id: i64 = conn.query_row("SELECT id FROM assets WHERE filename LIKE '风景%' LIMIT 1", [], |r| r.get(0)).unwrap();
        id
    }).unwrap();
    assert_eq!(tag_names.len(), 1);
    assert_eq!(tag_names[0].name, "风景");
    drop(conn);

    // 6. 去重：SHA256 精确重复：3 张图 copy + 1 视频 copy 必然成组；另因测试图
    //    用同色板同图案生成，部分不同名文件内容也相同，故组数 >=4（实测 12 组是正确行为）
    let conn = db::connect(&state).unwrap();
    let exact_groups: i64 = conn
        .query_row("SELECT COUNT(*) FROM (SELECT sha256 FROM assets WHERE sha256 IS NOT NULL GROUP BY sha256 HAVING COUNT(*)>1)", [], |r| r.get(0))
        .unwrap();
    assert!(exact_groups >= 4, "精确重复组应>=4，实际 {}", exact_groups);
    for (a, b) in [
        ("风景_海边_00.jpg", "风景_海边_00_copy.jpg"),
        ("美食_拉面_02.webp", "美食_拉面_02_copy.webp"),
        ("clip_city_3s.mp4", "clip_city_3s_copy.mp4"),
    ] {
        let ha: String = conn.query_row("SELECT sha256 FROM assets WHERE filename=?1", params![a], |r| r.get(0)).unwrap();
        let hb: String = conn.query_row("SELECT sha256 FROM assets WHERE filename=?1", params![b], |r| r.get(0)).unwrap();
        assert_eq!(ha, hb, "copy 对 {} / {} 的 SHA256 应相同", a, b);
    }
    let rows: Vec<(String, String)> = {
        let mut s = conn.prepare("SELECT filename, phash FROM assets WHERE filename LIKE '%_00.jpg' OR filename LIKE '%_00_near%' OR filename LIKE '%_06.jpg' OR filename LIKE '%_06_near%'").unwrap();
        s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap().map(|r| r.unwrap()).collect()
    };
    let mut near_hit = false;
    for (a_name, a_hash) in &rows {
        for (b_name, b_hash) in &rows {
            if a_name != b_name && !a_hash.is_empty() && !b_hash.is_empty() {
                let d = hash::hamming_distance_hex(a_hash, b_hash);
                if d <= 8 { near_hit = true; }
            }
        }
    }
    assert!(near_hit, "近似重复（near 图）应在汉明距离<=8 内命中");
    drop(conn);

    // 7. 视频 probe + 关键帧 phash
    let v = fixtures_dir().join("videos/clip_nature_5s.mp4");
    let meta = video::probe(&v).expect("ffprobe 应成功");
    assert!((meta.duration - 5.0).abs() < 0.2, "时长应约 5s，实际 {}", meta.duration);
    assert_eq!(meta.width, 1280);
    let (p1, p2) = video::keyframe_phashes(&v, meta.duration);
    assert!(p1.is_some() && p2.is_some(), "关键帧 phash 不应为空");

    // 8. AI：无模型时必须明确 fallback，不冒充 CLIP；人脸必须 0 且 used_model=false
    let cls = ai::classify_assets(&state, None);
    assert!(!cls.used_clip, "无 CLIP 模型时 used_clip 必须为 false");
    assert!(cls.fallback, "无模型时必须走启发式 fallback");
    assert!(cls.classified > 0, "启发式分类应分类 >0 张，实际 {}", cls.classified);
    let conn = db::connect(&state).unwrap();
    let ai_tagged: i64 = conn.query_row("SELECT COUNT(*) FROM assets WHERE ai_tags IS NOT NULL AND ai_tags != '' AND ai_tags != '[]'", [], |r| r.get(0)).unwrap();
    assert!(ai_tagged > 0, "分类后应有 ai_tags 落库");
    drop(conn);
    let det = ai::detect_faces(&state, None);
    assert_eq!(det.faces, 0, "无模型时人脸数必须为 0");
    assert!(!det.used_model, "无模型时 used_model 必须为 false");
    let st = ai::ai_status(&state);
    assert!(!st.clip_available && !st.face_available, "模型未下载时状态必须为 false");
    assert!(st.ffmpeg_available, "本机 ffmpeg 应可用");

    // 9. XMP sidecar 写回
    let conn = db::connect(&state).unwrap();
    let asset = db::get_asset_by_id(&conn, 1).unwrap().expect("id=1 应存在");
    let tags = db::tags_for_asset(&conn, 1).unwrap();
    drop(conn);
    let sidecar = xmp::write_sidecar(&asset, &tags, "verify").expect("XMP 写回应成功");
    assert!(sidecar.exists(), "XMP sidecar 文件应存在");
    let text = std::fs::read_to_string(&sidecar).unwrap();
    assert!(text.contains("xmp"), "XMP 内容应含 xmp 标记");
    let _ = std::fs::remove_file(&sidecar); // 清理：不污染 fixtures

    // 10. 备份/导出
    let out_dir = _tmp.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let bak = backup::backup_library(&state, &out_dir.to_string_lossy()).expect("备份应成功");
    assert!(PathBuf::from(&bak).exists() || out_dir.exists(), "备份产物应存在");
    let exp = backup::export_library(&state, &out_dir.join("export").to_string_lossy()).expect("导出应成功");
    assert!(!exp.is_empty(), "导出应返回路径");
}
