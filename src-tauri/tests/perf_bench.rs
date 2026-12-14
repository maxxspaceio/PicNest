//! 性能优化复测微基准（ignored，手动运行）：5000 资产规模，
//! 同一库内新路径 vs 旧路径复刻对比（旧复刻不含 embedding 内联
//! 宽表惩罚，旧数字偏乐观）。运行：
//!   cargo test --test perf_bench -- --ignored --nocapture
//! （环境变量同 bench_30k 头注释。）

use picnest_app_lib::{commands, db, scanner, semantic, thumbs, AppState};
use rusqlite::params;
use std::time::Instant;

const N: usize = 5_000;
const CATS: [(&str, &str); 8] = [
    ("风景", "海边"), ("动物", "猫咪"), ("美食", "拉面"), ("人像", "合影"),
    ("城市", "夜景"), ("文档", "票据"), ("植物", "花草"), ("Screenshot", "屏幕"),
];

fn bench<T>(name: &str, reps: usize, mut f: impl FnMut() -> T) -> T {
    let mut last = f();
    let mut times = Vec::with_capacity(reps);
    for _ in 0..reps {
        let t = Instant::now();
        last = f();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(&last);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("BENCH|{}|{:.2}|min={:.2} max={:.2}", name, times[times.len() / 2], times[0], times[times.len() - 1]);
    last
}

#[test]
#[ignore]
fn perf_bench_5k() {
    let base = std::env::temp_dir().join(format!("picnest-perf-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let lib = base.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    db::init_db(&lib.join("library.db")).unwrap();
    let state = AppState::new(lib.clone());
    let mut conn = db::connect(&state).unwrap();
    let assets: Vec<db::NewAsset> = (0..N)
        .map(|i| {
            let (cat, sub) = CATS[i % 8];
            db::NewAsset {
                path: format!("/photos/20{:02}-{:02}/{}_{}_{}.jpg", 18 + i % 8, 1 + i % 12, cat, sub, i),
                filename: format!("{}_{}_{}.jpg", cat, sub, i),
                format: "jpg".into(),
                kind: "image".into(),
                size: 3_300,
                width: 256,
                height: 192,
                duration: 0.0,
                taken_at: Some(format!("20{:02}-{:02}-15T10:00:00", 18 + i % 8, 1 + i % 12)),
                mtime: 1_700_000_000,
                sha256: Some(format!("{:064x}", i)),
                phash: Some("aaaaaaaaaaaaaaaa".into()),
                exif_json: "{\"Make\":\"Canon\"}".into(), lat: None, lon: None,
            }
        })
        .collect();
    let ids = db::insert_assets_batch(&mut conn, &assets).unwrap();
    // 元数据 + embedding（单事务）
    {
        let tx = conn.transaction().unwrap();
        {
            let mut upd = tx.prepare(
                "UPDATE assets SET caption=?1, ocr_text=?2, ai_tags=?3, hidden=?4, rating=?5, favorite=?6 WHERE id=?7",
            ).unwrap();
            let mut emb = tx.prepare("INSERT INTO embeddings (asset_id, vec) VALUES (?1, ?2)").unwrap();
            let vec_blob = semantic::embedding_to_blob(&vec![0.01f32; 512]);
            for (i, id) in ids.iter().enumerate() {
                upd.execute(params![
                    if i % 3 == 0 { Some("海边日落说明") } else { None },
                    if i % 2 == 0 { Some("中国建设银行账单金额") } else { None },
                    "[\"海滩\",\"风景\",\"旅行\"]",
                    if i % 100 == 0 { 1 } else { 0 },
                    (i % 6) as i64,
                    if i % 10 == 0 { 1 } else { 0 },
                    id,
                ]).unwrap();
                emb.execute(params![id, vec_blob]).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    db::analyze(&conn); // 模拟扫描结束刷新统计
    drop(conn);

    let filter = |q: Option<&str>, offset: i64| commands::AssetFilter {
        query: q.map(|s| s.to_string()),
        offset: Some(offset),
        limit: Some(200),
        ..Default::default()
    };

    // 分页中页：新（排序索引）vs 旧复刻（NOT INDEXED 全量排序+计数）
    bench("list_mid_new", 10, || commands::list_assets_impl(&state, filter(None, 2500), 1000).unwrap().total);
    bench("list_mid_old_sim", 10, || {
        let conn = db::connect(&state).unwrap();
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets NOT INDEXED WHERE deleted_at IS NULL AND hidden=0",
            [], |r| r.get(0)).unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM assets NOT INDEXED WHERE deleted_at IS NULL AND hidden=0 \
             ORDER BY COALESCE(taken_at, created_at) DESC, id DESC LIMIT 200 OFFSET 2500",
            db::ASSET_COLUMNS)).unwrap();
        let rows = stmt.query_map([], db::asset_from_row).unwrap();
        (total, rows.count())
    });

    // 搜索：新（bigram 候选+LIKE 复核）vs 旧复刻（纯 LIKE 全表）
    for q in ["海边", "银行", "珍稀标记"] {
        bench(&format!("search_new_{}", q), 10, || {
            commands::list_assets_impl(&state, filter(Some(q), 0), 1000).unwrap().total
        });
        // 旧复刻与新同口径：计数 + 分页取行（纯 LIKE 全表、无 bigram）
        bench(&format!("search_old_like_{}", q), 10, || {
            let conn = db::connect(&state).unwrap();
            let like = format!("%{}%", q);
            let cond = "deleted_at IS NULL AND hidden=0 AND \
                 (filename LIKE ?1 OR path LIKE ?1 \
                  OR EXISTS (SELECT 1 FROM json_each(ai_tags) WHERE value LIKE ?1) \
                  OR ocr_text LIKE ?1 OR caption LIKE ?1)";
            let total: i64 = conn.query_row(
                &format!("SELECT COUNT(*) FROM assets WHERE {}", cond),
                params![like], |r| r.get(0)).unwrap();
            let mut stmt = conn.prepare(&format!(
                "SELECT {} FROM assets WHERE {} \
                 ORDER BY COALESCE(taken_at, created_at) DESC, id DESC LIMIT 200",
                db::ASSET_COLUMNS, cond)).unwrap();
            let rows = stmt.query_map(params![like], db::asset_from_row).unwrap();
            (total, rows.count())
        });
    }

    // 全选 ids：新（SELECT id）vs 旧复刻（list 物化全部 Asset）
    bench("ids_new", 10, || commands::list_asset_ids_impl(&state, commands::AssetFilter::default()).unwrap().len());
    bench("ids_old_sim", 5, || {
        commands::list_assets_impl(&state, commands::AssetFilter { limit: Some(100_000), ..Default::default() }, 100_000)
            .unwrap().items.len()
    });

    // stats：新（单趟聚合）vs 旧复刻（逐条 COUNT）
    bench("stats_new", 10, || commands::get_library_stats_blocking(&state).unwrap().total);
    bench("stats_old_sim", 10, || {
        let conn = db::connect(&state).unwrap();
        let mut sum = 0i64;
        for sql in [
            "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden=0",
            "SELECT COUNT(*) FROM assets WHERE kind='image' AND deleted_at IS NULL AND hidden=0",
            "SELECT COUNT(*) FROM assets WHERE kind='video' AND deleted_at IS NULL AND hidden=0",
            "SELECT COALESCE(SUM(size),0) FROM assets WHERE deleted_at IS NULL AND hidden=0",
            "SELECT COUNT(*) FROM duplicates",
            "SELECT COUNT(*) FROM tags",
            "SELECT COUNT(*) FROM assets WHERE deleted_at IS NOT NULL",
            "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden=1",
        ] {
            sum += conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        }
        for name in ["screenshots", "selfies", "portraits", "panoramas", "animated"] {
            let pred = commands::collection_predicate(name).unwrap();
            sum += conn.query_row(
                &format!("SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden=0 AND ({})", pred),
                [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        }
        sum
    });

    // 语义：无模型不预加载 + Arc 克隆 vs Vec 克隆
    bench("semantic_no_model_new", 10, || semantic::semantic_search(&state, "海边", false).0.len());
    let embeddings: Vec<(i64, Vec<f32>)> = (0..N as i64).map(|i| (i, vec![0.01f32; 512])).collect();
    bench("emb_clone_old", 10, || embeddings.clone().len());
    let arc = std::sync::Arc::new(embeddings);
    bench("emb_arc_clone_new", 10, || std::sync::Arc::clone(&arc).len());

    // FTS 触发器：WHEN 版 vs 无条件版批量 UPDATE（单事务内）
    bench("fts_update_when_new", 3, || {
        let mut conn = db::connect(&state).unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE assets SET rating = rating + 0", []).unwrap();
        tx.commit().unwrap();
    });
    {
        let conn = db::connect(&state).unwrap();
        conn.execute_batch(
            "DROP TRIGGER assets_au;
             CREATE TRIGGER assets_au AFTER UPDATE ON assets BEGIN
                 INSERT INTO assets_fts(assets_fts, rowid, filename, path)
                 VALUES ('delete', old.id, old.filename, old.path);
                 INSERT INTO assets_fts(rowid, filename, path) VALUES (new.id, new.filename, new.path);
             END;",
        ).unwrap();
    }
    bench("fts_update_unconditional_old", 3, || {
        let mut conn = db::connect(&state).unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE assets SET rating = rating + 0", []).unwrap();
        tx.commit().unwrap();
    });
    {
        let conn = db::connect(&state).unwrap();
        db::migrate(&conn).unwrap(); // 恢复 WHEN 版
    }

    // 缩略图：100 张 256x192 JPEG，新（cap+复用）vs 旧复刻（放大 1024 编码）
    let src_dir = base.join("thumbsrc");
    std::fs::create_dir_all(&src_dir).unwrap();
    let mut files = Vec::new();
    for i in 0..100 {
        let p = src_dir.join(format!("t{}.jpg", i));
        let mut img = image::RgbImage::new(256, 192);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([((x * 7 + i as u32) % 256) as u8, ((y * 5) % 256) as u8, ((x + y) % 256) as u8]);
        }
        img.save(&p).unwrap();
        files.push(p);
    }
    bench("thumb_100_new", 1, || {
        for (i, f) in files.iter().enumerate() {
            thumbs::generate_thumb(&lib, 10_000 + i as i64, f, "image").unwrap();
        }
    });
    bench("thumb_100_old_upscale_sim", 1, || {
        for (i, f) in files.iter().enumerate() {
            let img = image::open(f).unwrap();
            img.thumbnail(256, 256).save(thumbs::small_path(&lib, 20_000 + i as i64)).unwrap();
            img.thumbnail(1024, 1024).save(thumbs::large_path(&lib, 20_000 + i as i64)).unwrap();
        }
    });

    // 增量扫描：2000 张真实小图，首次导入后复扫（新）vs 旧循环复刻
    let scan_src = base.join("scansrc");
    let scan_lib = base.join("scanlib");
    std::fs::create_dir_all(&scan_src).unwrap();
    std::fs::create_dir_all(&scan_lib).unwrap();
    for i in 0..2000 {
        let img = image::RgbImage::from_pixel(32, 32, image::Rgb([(i % 256) as u8, 100, 150]));
        img.save(scan_src.join(format!("s{:04}.png", i))).unwrap();
    }
    db::init_db(&scan_lib.join("library.db")).unwrap();
    let scan_state = AppState::new(scan_lib.clone());
    let root = scan_src.to_string_lossy().to_string();
    let t = Instant::now();
    let first = scanner::scan_folders(&scan_state, &[root.clone()]);
    println!("BENCH|scan_first_2000|{:.2}|added={}", t.elapsed().as_secs_f64() * 1000.0, first.added);
    bench("scan_incremental_2000_new", 3, || scanner::scan_folders(&scan_state, &[root.clone()]).skipped);
    bench("scan_incremental_2000_old_sim", 3, || {
        // 旧循环：逐文件 SELECT + missing autocommit UPDATE + 缩略图 stat
        let conn = db::connect(&scan_state).unwrap();
        let mut skipped = 0u64;
        for entry in std::fs::read_dir(&scan_src).unwrap().flatten() {
            let path = entry.path();
            let path_str = path.to_string_lossy().to_string();
            if let Ok(Some(existing)) = db::get_existing(&conn, &path_str) {
                let _ = conn.execute(
                    "UPDATE assets SET missing = 0 WHERE id = ?1 AND missing = 1",
                    params![existing.id]);
                let _ = thumbs::thumb_exists(&scan_lib, existing.id);
                skipped += 1;
            }
        }
        skipped
    });

    let _ = std::fs::remove_dir_all(&base);
}
