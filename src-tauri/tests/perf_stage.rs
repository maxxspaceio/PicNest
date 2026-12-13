//! 性能阶段复测基准（ignored，手动运行，不进 CI）。
//!
//! A. 启动首屏后端查询：复用 bench_30k 生成的 30000 资产库
//!    （$PICNEST_BENCH_DIR 或 ~/workspace/.picnest-bench-30k），测
//!    init_db（已有库）、首屏分页、库统计、AI 标签计数、时间桶、
//!    地点、回忆、搜索；均为 warmup 1 + median。
//! B. 导入微基准：bench 照片抽样 process_file 串行 vs rayon 并行
//!    （同批文件背靠背，抵消机器负载漂移）；另测 6 个月目录
//!    （约 1875 张）真实 scan_folders 全量导入到临时库。
//! C. 后台索引吞吐：64 张合成图（640x480）真实模型
//!    （$PICNEST_MODELS_DIR，默认 ~/workspace/picnest-models-test，
//!    人脸模型取 ~/workspace/tools/reelisle-ai-models），测语义索引、
//!    分类（复用向量 / 需编码两条路径）、OCR、人脸的每张耗时。
//!    模型缺失时该段打印 SKIP，不假装测过。
//!
//! 运行（环境变量同 bench_30k 头注释）：
//!   cargo test --test perf_stage -- --ignored --nocapture

use picnest_app_lib::{ai, commands, db, memories, ocr, places, scanner, semantic, AppState};
use std::path::PathBuf;
use std::time::Instant;

fn vm_kb(key: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with(key))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(0)
}

fn report(name: &str, ms: f64, extra: &str) {
    println!(
        "PERF|{}|{:.2}|{}|VmRSS={}MB VmHWM={}MB",
        name,
        ms,
        extra,
        vm_kb("VmRSS:") / 1024,
        vm_kb("VmHWM:") / 1024
    );
}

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
    report(
        name,
        times[times.len() / 2],
        &format!("median of {} min={:.2} max={:.2}", reps, times[0], times[times.len() - 1]),
    );
    last
}

fn bench_dir() -> PathBuf {
    std::env::var("PICNEST_BENCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap()).join("workspace/.picnest-bench-30k"))
}

#[test]
#[ignore]
fn perf_stage() {
    let base = bench_dir();
    let lib = base.join("library");
    assert!(lib.join("library.db").exists(), "先跑 bench_30k 生成 30k 库: {}", lib.display());
    let state = AppState::new(lib.clone());

    // ---- A. 启动首屏后端查询（30k 库）----
    bench("startup_init_db_existing", 5, || db::init_db(&lib.join("library.db")).unwrap());
    let page = bench("startup_first_page_200", 20, || {
        commands::list_assets_impl(
            &state,
            commands::AssetFilter { limit: Some(200), offset: Some(0), ..Default::default() },
            1000,
        )
        .unwrap()
    });
    println!("  -> items={} total={}", page.items.len(), page.total);
    bench("startup_library_stats", 10, || commands::get_library_stats_blocking(&state).unwrap().total);
    {
        let conn = db::connect(&state).unwrap();
        bench("startup_ai_tag_counts", 10, || commands::ai_tag_counts(&conn).unwrap().len());
    }
    bench("startup_time_buckets", 10, || {
        commands::list_time_buckets_impl(&state, commands::AssetFilter::default()).unwrap().len()
    });
    bench("startup_list_places", 5, || places::list_places_impl(&state).map(|v| v.len()).unwrap_or(0));
    bench("startup_list_memories", 5, || {
        memories::list_memories_impl(&state).map(|v| v.memories.len()).unwrap_or(0)
    });
    for (name, q) in [("search_common", "海边"), ("search_rare", "珍稀标记"), ("search_substring", "银行")] {
        bench(name, 10, || {
            commands::list_assets_impl(
                &state,
                commands::AssetFilter { query: Some(q.to_string()), limit: Some(200), ..Default::default() },
                1000,
            )
            .unwrap()
            .total
        });
    }
    bench("page_mid_off14900", 20, || {
        commands::list_assets_impl(
            &state,
            commands::AssetFilter { limit: Some(200), offset: Some(14900), ..Default::default() },
            1000,
        )
        .unwrap()
        .items
        .len()
    });
    // 前端首屏串行依赖下限：init_db + 首屏页 + 统计 + 时间桶（其余并行/延后）
    bench("startup_critical_path_sum", 5, || {
        db::init_db(&lib.join("library.db")).unwrap();
        let n = commands::list_assets_impl(
            &state,
            commands::AssetFilter { limit: Some(200), offset: Some(0), ..Default::default() },
            1000,
        )
        .unwrap()
        .items
        .len();
        n + commands::get_library_stats_blocking(&state).unwrap().total as usize
            + commands::list_time_buckets_impl(&state, commands::AssetFilter::default()).unwrap().len()
    });

    // ---- B. 导入微基准 ----
    let photos = base.join("photos");
    let mut sample: Vec<PathBuf> = Vec::new();
    for year in ["2023", "2024"] {
        for month in 1..=12 {
            let dir = photos.join(year).join(format!("{:02}", month));
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    sample.push(e.path());
                }
            }
        }
    }
    sample.sort();
    sample.truncate(1000);
    assert_eq!(sample.len(), 1000);
    bench("process_file_serial_x1000", 3, || {
        sample.iter().map(|p| scanner::process_file(p).map(|_| 1).unwrap_or(0)).sum::<i32>()
    });
    {
        use rayon::prelude::*;
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(picnest_app_lib::thumbs::pool_size())
            .build()
            .unwrap();
        bench("process_file_parallel_x1000", 3, || {
            pool.install(|| {
                sample
                    .par_iter()
                    .map(|p| scanner::process_file(p).map(|_| 1).unwrap_or(0))
                    .sum::<i32>()
            })
        });
    }
    // 真实导入子集：6 个月目录 -> 临时库（每轮重建库，含缩略图）
    let subset_roots: Vec<String> = (1..=6)
        .map(|m| photos.join("2024").join(format!("{:02}", m)).to_string_lossy().to_string())
        .collect();
    for round in 0..2 {
        let tmp = std::env::temp_dir().join(format!("picnest-perf-import-{}-{}", std::process::id(), round));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("thumbs/small")).unwrap();
        std::fs::create_dir_all(tmp.join("thumbs/large")).unwrap();
        db::init_db(&tmp.join("library.db")).unwrap();
        let st = AppState::new(tmp.clone());
        let t = Instant::now();
        let out = scanner::scan_folders(&st, &subset_roots);
        report(
            &format!("import_subset_round{}", round),
            t.elapsed().as_secs_f64() * 1000.0,
            &format!("added={} errors={}", out.added, out.errors.len()),
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // ---- C. 后台索引吞吐（真实模型，小样本）----
    let models_src = std::env::var("PICNEST_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap()).join("workspace/picnest-models-test"));
    let face_src = PathBuf::from(std::env::var("HOME").unwrap()).join("workspace/tools/reelisle-ai-models");
    if !models_src.join("cnclip_quantized.onnx").exists() {
        println!("PERF|index_throughput|0|SKIP 模型不存在 {}", models_src.display());
        return;
    }
    let tmp = std::env::temp_dir().join(format!("picnest-perf-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let ilib = tmp.join("lib");
    let src_dir = tmp.join("src");
    std::fs::create_dir_all(ilib.join("models")).unwrap();
    std::fs::create_dir_all(&src_dir).unwrap();
    #[cfg(unix)]
    {
        let link = |from: PathBuf, name: &str| {
            if from.exists() {
                let _ = std::os::unix::fs::symlink(&from, ilib.join("models").join(name));
            }
        };
        link(models_src.join("cnclip_quantized.onnx"), semantic::CNCLIP_MODEL_FILE);
        link(models_src.join("vocab.txt"), semantic::CNCLIP_VOCAB_FILE);
        link(models_src.join("ocr_det.onnx"), ocr::OCR_DET_FILE);
        link(models_src.join("ocr_rec.onnx"), ocr::OCR_REC_FILE);
        link(models_src.join("ocr_keys.txt"), ocr::OCR_KEYS_FILE);
        link(face_src.join("yunet.onnx"), ai::FACE_DET_MODEL_FILE);
        link(face_src.join("sface.onnx"), ai::FACE_REC_MODEL_FILE);
    }
    // 64 张 640x480 合成图：色块+渐变+条纹（OCR/人脸大概率无检出，
    // 测的是解码+预处理+推理吞吐，不测检出率）
    let n = 64usize;
    let mut paths = Vec::new();
    for i in 0..n {
        let mut img = image::RgbImage::new(640, 480);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let block = ((x / 64) + (y / 64) * 10 + i as u32) % 7;
            *px = image::Rgb([
                ((x * 255 / 640) as u8).wrapping_add((block * 30) as u8),
                (y * 255 / 480) as u8,
                if (x / 16) % 2 == 0 { 200 } else { 60 },
            ]);
        }
        let p = src_dir.join(format!("idx{:03}.jpg", i));
        img.save(&p).unwrap();
        paths.push(p);
    }
    db::init_db(&ilib.join("library.db")).unwrap();
    let istate = AppState::new(ilib.clone());
    let ids: Vec<i64> = {
        let mut conn = db::connect(&istate).unwrap();
        let assets: Vec<db::NewAsset> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| db::NewAsset {
                path: p.to_string_lossy().to_string(),
                filename: format!("idx{:03}.jpg", i),
                format: "jpg".into(),
                kind: "image".into(),
                size: 50_000,
                width: 640,
                height: 480,
                duration: 0.0,
                taken_at: None,
                mtime: 1_700_000_000,
                sha256: Some(format!("{:064x}", i + 1)),
                phash: None,
                exif_json: "{}".into(),
                lat: None,
                lon: None,
            })
            .collect();
        db::insert_assets_batch(&mut conn, &assets).unwrap()
    };

    // 语义：先 1 张热身（模型加载单列），再测其余 63 张
    let t = Instant::now();
    let warm = semantic::run_semantic_index(&istate, Some(vec![ids[0]]));
    report("index_semantic_warmup_1_model_load", t.elapsed().as_secs_f64() * 1000.0, &warm.message);
    let t = Instant::now();
    let r = semantic::run_semantic_index(&istate, Some(ids[1..].to_vec()));
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    report("index_semantic_63", ms, &format!("indexed={} per_image={:.1}ms {}", r.indexed, ms / 63.0, r.message));

    // 分类（向量已存在，复用打分路径）
    let t = Instant::now();
    let r = ai::classify_assets(&istate, Some(ids.clone()));
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    report("index_classify_reuse_emb_64", ms, &format!("classified={} per_image={:.1}ms {}", r.classified, ms / 64.0, r.message));

    // 分类（清向量+标签，走图像编码路径）
    {
        let conn = db::connect(&istate).unwrap();
        conn.execute("DELETE FROM embeddings", []).unwrap();
        conn.execute("UPDATE assets SET ai_tags='[]'", []).unwrap();
    }
    semantic::invalidate_embedding_cache();
    let t = Instant::now();
    let r = ai::classify_assets(&istate, Some(ids.clone()));
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    report("index_classify_encode_64", ms, &format!("classified={} per_image={:.1}ms {}", r.classified, ms / 64.0, r.message));

    // OCR 32 张（先 1 张热身加载模型）
    let t = Instant::now();
    let warm = ocr::run_ocr_index(&istate, Some(vec![ids[0]]));
    report("index_ocr_warmup_1_model_load", t.elapsed().as_secs_f64() * 1000.0, &warm.message);
    let t = Instant::now();
    let r = ocr::run_ocr_index(&istate, Some(ids[1..33].to_vec()));
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    report("index_ocr_32", ms, &format!("indexed={} per_image={:.1}ms {}", r.indexed, ms / 32.0, r.message));

    // 人脸 32 张
    let t = Instant::now();
    let r = ai::detect_faces(&istate, Some(ids[..32].to_vec()));
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    report("index_faces_32", ms, &format!("faces={} per_image={:.1}ms {}", r.faces, ms / 32.0, r.message));

    let _ = std::fs::remove_dir_all(&tmp);
}
