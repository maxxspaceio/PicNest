//! 30000 资产规模基准（ignored，手动运行，不进 CI）。
//!
//! 合成 30000 张真实小 JPEG（256x192，带 EXIF DateTimeOriginal/Make/Model，
//! 分布 2018-2025 共 96 个年月文件夹、8 类中文文件名、约 1% 精确重复、
//! 约 0.5% 近似重复），走真实 scanner::scan_folders 首次导入 + 增量扫描；
//! 导入后以单事务批量 SQL 补评分/收藏/颜色/标签/AI 标签/OCR/说明/隐藏
//! （模拟长期使用积累的元数据，非产品路径，单独计时）；再测
//! list_assets_impl 分页/搜索、list_time_buckets_impl、全选 ids、
//! 统计（get_library_stats 无 impl 版，逐字复刻其 SQL）、
//! find_duplicates（同上复刻 SQL + 真实 near_duplicate_groups）、
//! 语义向量（合成 512 维归一化向量 30000 条；semantic_search 需真实
//! ONNX 模型，故复刻其 load_embeddings 解码 + 点积/排序/截断代码段，
//! 不含文本编码；另测真实 list 搜索在有 embedding 无模型时的开销）。
//!
//! 运行：
//!   PKG_CONFIG_PATH=/tmp/picnest-stub-libs/pkgconfig \
//!   LIBRARY_PATH=/tmp/picnest-stub-libs \
//!   LD_LIBRARY_PATH=/tmp/picnest-stub-libs:$PWD/target/debug \
//!   RUSTFLAGS="-L /tmp/picnest-stub-libs -C link-arg=-Wl,--unresolved-symbols=ignore-all" \
//!   cargo test --test bench_30k -- --ignored --nocapture
//! （stub 库无符号，链接需 unresolved-symbols=ignore-all；另需
//! src-tauri/.cargo/config.toml 的 ORT_LIB_LOCATION，见 README。）
//! 数据目录：$PICNEST_BENCH_DIR 或 ~/workspace/.picnest-bench-30k
//! （测完由外部清理；PICNEST_BENCH_KEEP=1 时本测试也不删——默认本测试不删，
//! 便于复测查询段，清理责任在调用方。）

use picnest_app_lib::{commands, db, scanner, semantic, AppState};
use rusqlite::params;
use std::path::{Path, PathBuf};
use std::time::Instant;

const N: usize = 30_000;
const CATS: [(&str, &str); 8] = [
    ("风景", "海边"),
    ("动物", "猫咪"),
    ("美食", "拉面"),
    ("人像", "合影"),
    ("城市", "夜景"),
    ("文档", "票据"),
    ("植物", "花草"),
    ("Screenshot", "屏幕"),
];

fn lcg(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state >> 11
}

fn vm_hwm_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(0)
}

fn report(name: &str, ms: f64, extra: &str) {
    println!("BENCH|{}|{:.2}|{}|VmHWM={}MB", name, ms, extra, vm_hwm_kb() / 1024);
}

/// warmup 1 次 + reps 次，报 median/min/max（ms）。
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
    let med = times[times.len() / 2];
    report(
        name,
        med,
        &format!(
            "median of {} min={:.2} max={:.2}",
            reps, times[0], times[times.len() - 1]
        ),
    );
    last
}

/// 最小 EXIF APP1 段：IFD0(Make/Model/ExifIFD 指针) + ExifIFD(DateTimeOriginal)。
fn exif_app1(datetime: &str) -> Vec<u8> {
    // TIFF 布局（小端）：header 8 | IFD0(2+3*12+4=42) | Make/Model 字符串 |
    // ExifIFD(2+1*12+4=18) | datetime 字符串(20)
    let make = b"Canon\0";
    let model = b"Canon EOS R5\0";
    let dt = format!("{}\0", datetime);
    assert_eq!(dt.len(), 20);
    let ifd0_off = 8u32;
    let make_off = ifd0_off + 42;
    let model_off = make_off + make.len() as u32;
    let exif_ifd_off = model_off + model.len() as u32;
    let dt_off = exif_ifd_off + 18;
    let mut tiff: Vec<u8> = Vec::new();
    tiff.extend_from_slice(b"II*\0");
    tiff.extend_from_slice(&ifd0_off.to_le_bytes());
    let entry = |tiff: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val: u32| {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&typ.to_le_bytes());
        tiff.extend_from_slice(&count.to_le_bytes());
        tiff.extend_from_slice(&val.to_le_bytes());
    };
    tiff.extend_from_slice(&3u16.to_le_bytes());
    entry(&mut tiff, 0x010F, 2, make.len() as u32, make_off);
    entry(&mut tiff, 0x0110, 2, model.len() as u32, model_off);
    entry(&mut tiff, 0x8769, 4, 1, exif_ifd_off);
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(make);
    tiff.extend_from_slice(model);
    tiff.extend_from_slice(&1u16.to_le_bytes());
    entry(&mut tiff, 0x9003, 2, 20, dt_off);
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(dt.as_bytes());
    let seg_len = (2 + 6 + tiff.len()) as u16;
    let mut seg = vec![0xFF, 0xE1];
    seg.extend_from_slice(&seg_len.to_be_bytes());
    seg.extend_from_slice(b"Exif\0\0");
    seg.extend_from_slice(&tiff);
    seg
}

fn make_jpeg(seed: usize, brightness: i32, datetime: Option<&str>) -> Vec<u8> {
    let (w, h) = (256u32, 192u32);
    let mut img = image::RgbImage::new(w, h);
    let mut st = (seed as u64).wrapping_mul(0x9E3779B97F4A7C15) | 1;
    // 16x12 色块（每块 16px）+ 渐变：pHash 分布接近随机、JPEG 体积小
    let mut blocks = [[(0u8, 0u8, 0u8); 16]; 12];
    for row in blocks.iter_mut() {
        for b in row.iter_mut() {
            *b = (
                (lcg(&mut st) % 256) as u8,
                (lcg(&mut st) % 256) as u8,
                (lcg(&mut st) % 256) as u8,
            );
        }
    }
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = blocks[(y / 16) as usize][(x / 16) as usize];
            let grad = ((x + y) / 8) as i32;
            let adj = |v: u8| (v as i32 + grad / 4 + brightness).clamp(0, 255) as u8;
            img.put_pixel(x, y, image::Rgb([adj(r), adj(g), adj(b)]));
        }
    }
    let mut buf: Vec<u8> = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 72);
    enc.encode_image(&img).unwrap();
    if let Some(dt) = datetime {
        let seg = exif_app1(dt);
        let mut out = Vec::with_capacity(buf.len() + seg.len());
        out.extend_from_slice(&buf[..2]); // SOI
        out.extend_from_slice(&seg);
        out.extend_from_slice(&buf[2..]);
        out
    } else {
        buf
    }
}

fn asset_rel_path(i: usize) -> (PathBuf, String) {
    // 2018-01 .. 2025-12 共 96 个月均匀分布
    let month_idx = i * 96 / N;
    let year = 2018 + month_idx / 12;
    let month = month_idx % 12 + 1;
    let (cat, sub) = CATS[i % 8];
    let rare = if i % 1000 == 0 { "_珍稀标记" } else { "" };
    let name = format!("{}_{}_{:05}{}.jpg", cat, sub, i, rare);
    let dir = PathBuf::from(format!("{:04}/{:02}", year, month));
    let dt = format!(
        "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
        year,
        month,
        i % 28 + 1,
        i % 24,
        i % 60,
        (i * 7) % 60
    );
    (dir.join(name), dt)
}

fn dir_size(p: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                total += dir_size(&path);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

#[test]
#[ignore]
fn bench_30k() {
    let base = std::env::var("PICNEST_BENCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap()).join("workspace/.picnest-bench-30k")
        });
    let photos = base.join("photos");
    let lib = base.join("library");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(lib.join("thumbs/small")).unwrap();
    std::fs::create_dir_all(lib.join("thumbs/large")).unwrap();
    std::fs::create_dir_all(lib.join("models")).unwrap();
    println!("BENCH_DIR={}", base.display());

    // ---- 1. 合成文件（setup，不计入导入；4 线程并行生成）----
    let t = Instant::now();
    std::thread::scope(|s| {
        for chunk in 0..4 {
            let photos = &photos;
            s.spawn(move || {
                for i in (chunk..N).step_by(4) {
                    let (rel, dt) = asset_rel_path(i);
                    let path = photos.join(&rel);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    // 1% 精确重复：与前一张字节完全相同（同 seed 同 EXIF）
                    // 0.5% 近似重复：同 seed + 亮度偏移
                    let (seed, bright, dt_i) = if i % 100 == 99 {
                        let (_, prev_dt) = asset_rel_path(i - 1);
                        (i - 1, 0, prev_dt)
                    } else if i % 200 == 150 {
                        (i - 1, 6, dt.clone())
                    } else {
                        (i, 0, dt.clone())
                    };
                    // Screenshot 类（1/8）无 EXIF，taken_at 为空走 created_at
                    let bytes = if i % 8 == 7 && i % 100 != 99 {
                        make_jpeg(seed, bright, None)
                    } else {
                        make_jpeg(seed, bright, Some(&dt_i))
                    };
                    std::fs::write(&path, bytes).unwrap();
                }
            });
        }
    });
    report(
        "setup_generate_30000_jpeg",
        t.elapsed().as_secs_f64() * 1000.0,
        &format!("photos={}MB", dir_size(&photos) / 1_000_000),
    );

    db::init_db(&lib.join("library.db")).unwrap();
    let state = AppState::new(lib.clone());
    let roots = vec![photos.to_string_lossy().to_string()];

    // ---- 2. 首次导入（真实 scan_folders：串行 process_file + 批量入库 + rayon 缩略图）----
    let t = Instant::now();
    let out = scanner::scan_folders(&state, &roots);
    let import_ms = t.elapsed().as_secs_f64() * 1000.0;
    report(
        "import_first_30000",
        import_ms,
        &format!(
            "scanned={} added={} updated={} skipped={} errors={} per_file={:.2}ms",
            out.scanned,
            out.added,
            out.updated,
            out.skipped,
            out.errors.len(),
            import_ms / N as f64
        ),
    );
    assert_eq!(out.added as usize, N, "errors: {:?}", &out.errors[..out.errors.len().min(5)]);

    // ---- 3. 增量扫描（无变化）----
    let t = Instant::now();
    let out2 = scanner::scan_folders(&state, &roots);
    report(
        "scan_incremental_nochange",
        t.elapsed().as_secs_f64() * 1000.0,
        &format!("added={} updated={} skipped={} errors={}", out2.added, out2.updated, out2.skipped, out2.errors.len()),
    );
    assert_eq!(out2.added, 0);
    assert_eq!(out2.skipped as usize, N);

    // 导入分项（事后抽样，文件已在页缓存）：process_file 串行单文件成本
    let sample_paths: Vec<PathBuf> = (0..500).map(|i| photos.join(asset_rel_path(i * 60).0)).collect();
    let t = Instant::now();
    for p in &sample_paths {
        std::hint::black_box(scanner::process_file(p).unwrap());
    }
    report(
        "sample_process_file_x500",
        t.elapsed().as_secs_f64() * 1000.0,
        "sha256+dims+exif+phash(decode) serial, page-cached",
    );
    let thumb_sample_dir = base.join("thumb-sample");
    let jobs: Vec<(i64, PathBuf, String)> = sample_paths
        .iter()
        .enumerate()
        .map(|(k, p)| (k as i64 + 1, p.clone(), "image".to_string()))
        .collect();
    let t = Instant::now();
    let (ok, errs) = picnest_app_lib::thumbs::generate_batch(&thumb_sample_dir, &jobs);
    report(
        "sample_thumbs_batch_x500",
        t.elapsed().as_secs_f64() * 1000.0,
        &format!("ok={} errors={} rayon pool={}", ok.len(), errs.len(), picnest_app_lib::thumbs::pool_size()),
    );

    // ---- 4. 元数据补全（setup：单事务批量 UPDATE/INSERT）----
    let t = Instant::now();
    {
        let mut conn = db::connect(&state).unwrap();
        let ids: Vec<i64> = {
            let mut s = conn.prepare("SELECT id FROM assets ORDER BY id").unwrap();
            s.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let ai_pool = [
            "海滩", "山峰", "猫", "狗", "食物", "人像", "城市", "夜景", "花草", "文档",
            "建筑", "车辆", "天空", "河流", "森林", "雪景", "室内", "运动", "儿童", "老人",
            "节日", "旅行", "工作", "宠物",
        ];
        let ocr_templates = [
            "会议记录 本周工作安排与项目进度汇报 请相关同事准时参加",
            "发票金额 合计人民币壹仟贰佰元整 税率百分之六 购买方信息",
            "菜单推荐 今日特价菜品 宫保鸡丁 麻婆豆腐 清蒸鲈鱼 欢迎品尝",
            "通知 请于本周五之前提交年度总结报告 逾期将影响绩效考核结果",
            "车票信息 上海虹桥至北京南 二等座 请提前三十分钟到达车站候车",
        ];
        let caption_templates = [
            "在海边拍的照片，天气很好",
            "周末出游随手拍",
            "值得纪念的一天",
            "和朋友一起的时光",
        ];
        let colors = ["red", "orange", "green", "blue", "purple"];
        let tx = conn.transaction().unwrap();
        for tname in 0..20 {
            tx.execute("INSERT INTO tags (name, color) VALUES (?1, '#4F46E5')", params![format!("标签{:02}", tname)]).unwrap();
        }
        {
            let mut upd = tx
                .prepare("UPDATE assets SET rating=?1, favorite=?2, color=?3, ai_tags=?4, ocr_text=?5, caption=?6, hidden=?7 WHERE id=?8")
                .unwrap();
            let mut tag_ins = tx
                .prepare("INSERT OR IGNORE INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)")
                .unwrap();
            for (k, id) in ids.iter().enumerate() {
                let rating = match k % 10 { 0..=3 => 0, 4..=5 => 3, 6..=7 => 4, 8 => 5, _ => 2 };
                let favorite = if k % 10 == 8 { 1 } else { 0 }; // 与 rating=5 重叠
                let color: Option<&str> = if k % 10 == 1 { Some(colors[(k / 10) % 5]) } else { None };
                let ai_tags = serde_json::to_string(&vec![
                    ai_pool[(k * 7) % 24],
                    ai_pool[(k * 7 + 5) % 24],
                    ai_pool[(k * 13 + 2) % 24],
                ])
                .unwrap();
                let ocr: Option<String> = if k % 20 == 0 {
                    Some("中国建设银行转账凭证 交易金额 5000 元 收款人 张三 附言 货款".to_string())
                } else if k % 10 == 2 {
                    Some("银行对账单 本月收入支出明细 余额查询请登录手机银行".to_string())
                } else if k % 2 == 0 {
                    Some(ocr_templates[k % 5].to_string())
                } else {
                    None
                };
                let caption: Option<&str> = if k % 3 == 0 { Some(caption_templates[k % 4]) } else { None };
                let hidden = if k % 100 == 50 { 1 } else { 0 };
                upd.execute(params![rating, favorite, color, ai_tags, ocr, caption, hidden, id]).unwrap();
                tag_ins.execute(params![id, (k % 20) as i64 + 1]).unwrap();
                if k % 2 == 0 {
                    tag_ins.execute(params![id, ((k / 7) % 20) as i64 + 1]).unwrap();
                }
            }
        }
        tx.commit().unwrap();
        let taken: i64 = conn.query_row("SELECT COUNT(*) FROM assets WHERE taken_at IS NOT NULL", [], |r| r.get(0)).unwrap();
        let total: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap();
        println!("META total={} taken_at_nonnull={} db={}MB thumbs={}MB", total, taken, dir_size(&lib) / 1_000_000, dir_size(&lib.join("thumbs")) / 1_000_000);
    }
    report("setup_enrich_metadata", t.elapsed().as_secs_f64() * 1000.0, "single tx, FTS trigger per UPDATE");

    // ---- 5. 查询路径 ----
    let filter = |f: &dyn Fn(&mut commands::AssetFilter)| {
        let mut flt = commands::AssetFilter::default();
        f(&mut flt);
        flt
    };
    // 分页 limit=200（list_assets_impl 默认 limit）
    for (name, offset) in [("list_page_first_off0", 0), ("list_page_mid_off14900", 14900), ("list_page_last_off29500", 29500)] {
        let out = bench(name, 20, || {
            commands::list_assets_impl(&state, filter(&|f| {
                f.limit = Some(200);
                f.offset = Some(offset);
            }), 1000).unwrap()
        });
        println!("  -> items={} total={}", out.items.len(), out.total);
    }
    // 搜索：文件名常见词 / 稀有词 / 中文子串(OCR+说明) / OCR 专有短语
    for (name, q) in [
        ("search_filename_common_haibian", "海边"),
        ("search_filename_rare", "珍稀标记"),
        ("search_substring_yinhang", "银行"),
        ("search_ocr_phrase", "中国建设银行"),
        ("search_no_hit", "不存在的词组xyz"),
    ] {
        let out = bench(name, 10, || {
            commands::list_assets_impl(&state, filter(&|f| {
                f.query = Some(q.to_string());
                f.limit = Some(200);
            }), 1000).unwrap()
        });
        println!("  -> query={} items={} total={}", q, out.items.len(), out.total);
    }
    // 筛选：AI 标签 / 用户标签 / 收藏+评分
    let out = bench("filter_ai_tag", 10, || {
        commands::list_assets_impl(&state, filter(&|f| {
            f.ai_tag = Some("海滩".to_string());
            f.limit = Some(200);
        }), 1000).unwrap()
    });
    println!("  -> ai_tag=海滩 total={}", out.total);
    let out = bench("filter_tag_id", 10, || {
        commands::list_assets_impl(&state, filter(&|f| {
            f.tag_id = Some(1);
            f.limit = Some(200);
        }), 1000).unwrap()
    });
    println!("  -> tag_id=1 total={}", out.total);
    let out = bench("filter_favorite_rating5", 10, || {
        commands::list_assets_impl(&state, filter(&|f| {
            f.favorite = Some(true);
            f.rating = Some(5);
            f.limit = Some(200);
        }), 1000).unwrap()
    });
    println!("  -> favorite+rating>=5 total={}", out.total);

    // 时间桶
    let buckets = bench("list_time_buckets_all", 20, || {
        commands::list_time_buckets_impl(&state, commands::AssetFilter::default()).unwrap()
    });
    println!("  -> buckets={} sum={}", buckets.len(), buckets.iter().map(|b| b.count).sum::<i64>());
    let buckets = bench("list_time_buckets_search", 10, || {
        commands::list_time_buckets_impl(&state, filter(&|f| f.query = Some("海边".to_string()))).unwrap()
    });
    println!("  -> buckets={} sum={}", buckets.len(), buckets.iter().map(|b| b.count).sum::<i64>());

    // 全选 ids（复刻 list_asset_ids 函数体：limit=100000 走 list_assets_impl）
    let ids = bench("list_asset_ids_all", 5, || {
        let out = commands::list_assets_impl(&state, filter(&|f| {
            f.offset = Some(0);
            f.limit = Some(100_000);
        }), 100_000).unwrap();
        out.items.into_iter().map(|a| a.id).collect::<Vec<i64>>()
    });
    println!("  -> ids={}", ids.len());
    let ids = bench("list_asset_ids_favorite", 5, || {
        let out = commands::list_assets_impl(&state, filter(&|f| {
            f.favorite = Some(true);
            f.offset = Some(0);
            f.limit = Some(100_000);
        }), 100_000).unwrap();
        out.items.into_iter().map(|a| a.id).collect::<Vec<i64>>()
    });
    println!("  -> ids={}", ids.len());

    // 统计（复刻 get_library_stats 全部 SQL）
    bench("library_stats_replica", 10, || {
        let conn = db::connect(&state).unwrap();
        let q = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        let mut v = vec![
            q("SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0"),
            q("SELECT COUNT(*) FROM assets WHERE kind='image' AND deleted_at IS NULL AND hidden = 0"),
            q("SELECT COUNT(*) FROM assets WHERE kind='video' AND deleted_at IS NULL AND hidden = 0"),
            q("SELECT COALESCE(SUM(size),0) FROM assets WHERE deleted_at IS NULL AND hidden = 0"),
            q("SELECT COUNT(*) FROM duplicates"),
            q("SELECT COUNT(*) FROM tags"),
            q("SELECT COUNT(DISTINCT f.person_id) FROM faces f JOIN assets a ON a.id = f.asset_id WHERE f.person_id IS NOT NULL AND a.deleted_at IS NULL AND a.hidden = 0"),
            q("SELECT COUNT(*) FROM assets WHERE deleted_at IS NOT NULL"),
        ];
        for extra in [
            "hidden = 1".to_string(),
            format!("hidden = 0 AND ({})", commands::collection_predicate("screenshots").unwrap()),
            format!("hidden = 0 AND ({})", commands::collection_predicate("selfies").unwrap()),
            format!("hidden = 0 AND ({})", commands::collection_predicate("portraits").unwrap()),
            format!("hidden = 0 AND ({})", commands::collection_predicate("panoramas").unwrap()),
            format!("hidden = 0 AND ({})", commands::collection_predicate("animated").unwrap()),
        ] {
            v.push(q(&format!("SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND {}", extra)));
        }
        v
    });
    let conn = db::connect(&state).unwrap();
    let ai_counts = bench("list_ai_tags_counts", 10, || commands::ai_tag_counts(&conn).unwrap());
    println!("  -> ai_tags={} top={}({})", ai_counts.len(), ai_counts[0].name, ai_counts[0].count);
    drop(conn);

    // ---- 6. 去重（复刻 find_duplicates：精确 SQL + 真实 near_duplicate_groups + 写回）----
    let dup_once = |state: &AppState| {
        let mut conn = db::connect(state).unwrap();
        let t0 = Instant::now();
        let mut groups: Vec<db::DuplicateGroup> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT sha256, GROUP_CONCAT(id) FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND sha256 IS NOT NULL AND sha256 != '' GROUP BY sha256 HAVING COUNT(*) > 1",
            ).unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap();
            for row in rows.flatten() {
                let (sha, ids_s) = row;
                let ids: Vec<i64> = ids_s.split(',').filter_map(|s| s.parse().ok()).collect();
                if ids.len() > 1 {
                    groups.push(db::DuplicateGroup {
                        group_id: format!("exact-{}", &sha[..16.min(sha.len())]),
                        kind: "exact".into(),
                        similarity: 1.0,
                        asset_ids: ids,
                    });
                }
            }
        }
        let exact_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let exact_groups = groups.len();
        let t1 = Instant::now();
        let exact_pairs: std::collections::HashSet<(i64, i64)> = groups.iter()
            .filter(|g| g.kind == "exact")
            .flat_map(|g| {
                let ids = &g.asset_ids;
                (0..ids.len()).flat_map(move |i| ((i + 1)..ids.len()).map(move |j| {
                    if ids[i] < ids[j] { (ids[i], ids[j]) } else { (ids[j], ids[i]) }
                }))
            })
            .collect();
        let items: Vec<(i64, u64)> = {
            let mut stmt = conn.prepare("SELECT id, phash FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND phash IS NOT NULL AND phash != ''").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).unwrap();
            rows.flatten()
                .filter_map(|(id, ph)| u64::from_str_radix(ph.trim(), 16).ok().map(|h| (id, h)))
                .collect()
        };
        let load_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let t2 = Instant::now();
        let near = commands::near_duplicate_groups(&items, &exact_pairs);
        let near_ms = t2.elapsed().as_secs_f64() * 1000.0;
        let near_groups = near.len();
        let near_assets: usize = near.iter().map(|g| g.asset_ids.len()).sum();
        groups.extend(near);
        let t3 = Instant::now();
        let _ = conn.execute("DELETE FROM duplicates", []);
        let tx = conn.transaction().unwrap();
        for g in &groups {
            let ids_json = serde_json::to_string(&g.asset_ids).unwrap_or_else(|_| "[]".into());
            let _ = tx.execute(
                "INSERT INTO duplicates (group_id, asset_ids, similarity, kind) VALUES (?1, ?2, ?3, ?4)",
                params![g.group_id, ids_json, g.similarity, g.kind],
            );
        }
        let _ = tx.commit();
        let write_ms = t3.elapsed().as_secs_f64() * 1000.0;
        (exact_ms, load_ms, near_ms, write_ms, exact_groups, near_groups, near_assets, items)
    };
    let (e, l, n, w, eg, ng, na, phash_items) = dup_once(&state);
    report("find_duplicates_total", e + l + n + w, &format!("exact_sql={:.2}ms load_phash={:.2}ms near_groups={:.2}ms writeback={:.2}ms exact_groups={} near_groups_count={} near_assets={}", e, l, n, w, eg, ng, na));
    // 近似去重规模增长（同一批 phash 取前缀子集）
    let empty_pairs = std::collections::HashSet::new();
    for sub in [5_000usize, 10_000, 20_000, 30_000] {
        let slice = &phash_items[..sub.min(phash_items.len())];
        let g = bench(&format!("near_dup_groups_n{}", sub), 5, || {
            commands::near_duplicate_groups(slice, &empty_pairs)
        });
        println!("  -> groups={}", g.len());
    }

    // ---- 7. 语义向量：合成 512 维归一化向量入库 ----
    let t = Instant::now();
    {
        let mut conn = db::connect(&state).unwrap();
        let ids: Vec<i64> = {
            let mut s = conn.prepare("SELECT id FROM assets ORDER BY id").unwrap();
            s.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let tx = conn.transaction().unwrap();
        {
            let mut upd = tx.prepare("INSERT INTO embeddings (asset_id, vec) VALUES (?2, ?1) ON CONFLICT(asset_id) DO UPDATE SET vec=excluded.vec").unwrap();
            for (k, id) in ids.iter().enumerate() {
                let mut st = (k as u64).wrapping_mul(0x2545F4914F6CDD1D) | 1;
                let mut v: Vec<f32> = (0..512).map(|_| (lcg(&mut st) % 2000) as f32 / 1000.0 - 1.0).collect();
                let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                for x in v.iter_mut() { *x /= norm; }
                upd.execute(params![semantic::embedding_to_blob(&v), id]).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    report("setup_insert_30000_embeddings", t.elapsed().as_secs_f64() * 1000.0, "512dim f32 blob=2048B each, single tx, embeddings table");

    // 冷加载（复刻 load_embeddings 的 SELECT + blob 解码，不含缓存克隆）
    let load_emb = |state: &AppState| -> Vec<(i64, Vec<f32>)> {
        let conn = db::connect(state).unwrap();
        let mut items = Vec::new();
        let mut stmt = conn.prepare("SELECT e.asset_id, e.vec FROM embeddings e JOIN assets a ON a.id=e.asset_id WHERE a.deleted_at IS NULL").unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))).unwrap();
        for row in rows.flatten() {
            items.push((row.0, semantic::blob_to_embedding(&row.1)));
        }
        items
    };
    let embeddings = bench("semantic_load_embeddings_cold", 5, || load_emb(&state));
    println!("  -> embeddings={} dim={}", embeddings.len(), embeddings[0].1.len());
    // 缓存克隆成本（load_embeddings 命中缓存时 items.clone()）
    bench("semantic_cache_clone", 10, || embeddings.clone());
    // 向量搜索（复刻 semantic_search 点积+排序+阈值+截断，不含文本编码）
    let query_vec: Vec<f32> = {
        let mut st = 42u64;
        let mut v: Vec<f32> = (0..512).map(|_| (lcg(&mut st) % 2000) as f32 / 1000.0 - 1.0).collect();
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        for x in v.iter_mut() { *x /= norm; }
        v
    };
    for sub in [5_000usize, 10_000, 20_000, 30_000] {
        let slice = &embeddings[..sub];
        let hits = bench(&format!("semantic_vector_search_n{}", sub), 20, || {
            let mut scored: Vec<(i64, f32)> = slice.iter()
                .filter(|(_, emb)| emb.len() == query_vec.len())
                .map(|(id, emb)| {
                    let dot: f32 = emb.iter().zip(query_vec.iter()).map(|(a, b)| a * b).sum();
                    (*id, dot)
                })
                .collect();
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            scored.retain(|(_, s)| *s >= semantic::SEMANTIC_MIN_SCORE);
            scored.truncate(semantic::SEMANTIC_TOP_K);
            scored
        });
        println!("  -> hits>={} : {} top_score={:?}", semantic::SEMANTIC_MIN_SCORE, hits.len(), hits.first().map(|h| h.1));
    }
    // 真实路径：有 embedding、无模型时 list 搜索的额外开销
    // （semantic_search 先 load_embeddings 全量克隆，再因模型缺失返回空）
    semantic::invalidate_embedding_cache();
    let out = bench("search_with_embeddings_no_model", 5, || {
        commands::list_assets_impl(&state, filter(&|f| {
            f.query = Some("海边".to_string());
            f.limit = Some(200);
        }), 1000).unwrap()
    });
    println!("  -> total={} (compare search_filename_common_haibian)", out.total);

    // ---- 8. EXPLAIN QUERY PLAN（支撑索引建议）----
    let conn = db::connect(&state).unwrap();
    for (name, sql) in [
        ("list_page", "SELECT id FROM assets WHERE deleted_at IS NULL AND hidden = 0 ORDER BY COALESCE(taken_at, created_at) DESC, id DESC LIMIT 200 OFFSET 14900"),
        ("list_count", "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0"),
        ("search_like_count", "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND (filename LIKE '%海边%' OR path LIKE '%海边%' OR EXISTS (SELECT 1 FROM json_each(ai_tags) WHERE value LIKE '%海边%') OR ocr_text LIKE '%海边%' OR caption LIKE '%海边%')"),
        ("time_buckets", "SELECT substr(COALESCE(taken_at, created_at), 1, 7) AS month, COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 GROUP BY month ORDER BY month DESC"),
        ("stats_screenshots", "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND (kind='image' AND (lower(filename) LIKE 'screenshot%' OR filename LIKE '截屏%' OR filename LIKE '屏幕截图%' OR lower(path) LIKE '%screenshot%' OR path LIKE '%截屏%' OR (format='png' AND exif NOT LIKE '%\"Make\"%' AND width >= 720 AND height >= 720)))"),
        ("ai_tag_counts", "SELECT je.value, COUNT(*) FROM assets a, json_each(a.ai_tags) je WHERE a.deleted_at IS NULL AND a.hidden = 0 GROUP BY je.value"),
        ("exact_dup", "SELECT sha256, GROUP_CONCAT(id) FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND sha256 IS NOT NULL AND sha256 != '' GROUP BY sha256 HAVING COUNT(*) > 1"),
        ("incremental_get_existing", "SELECT id, mtime, size FROM assets WHERE path = '/x/y.jpg'"),
    ] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {}", sql)).unwrap();
        let rows: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(3)).unwrap().map(|r| r.unwrap()).collect();
        println!("PLAN|{}|{}", name, rows.join(" ; "));
    }
    println!("META final db_dir={}MB photos={}MB thumbs={}MB VmHWM={}MB",
        dir_size(&lib) / 1_000_000, dir_size(&photos) / 1_000_000,
        dir_size(&lib.join("thumbs")) / 1_000_000, vm_hwm_kb() / 1024);
}
