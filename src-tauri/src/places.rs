//! 地点：EXIF GPS 入库（lat/lon 列）+ 坐标簇聚合 + 离线粗粒度命名。
//! 命名数据来源：下方内置城市坐标表（约 70 个中国及世界主要城市的
//! 公开地理常识坐标，手工整理），按最近城市命名；不联网、不做逆地理
//! 编码，精度只到城市级，UI 明示。隐藏/已删除素材不计入任何地点。

use crate::db;
use crate::AppState;
use rusqlite::params;
use serde::Serialize;
use std::path::Path;
use tauri::State;

/// 聚类半径（公里）：同城照片归一簇，相邻城市（>30km）分开。
pub const CLUSTER_RADIUS_KM: f64 = 30.0;
/// 最近城市命名半径（公里）：超出则用坐标命名。
const CITY_NAME_RADIUS_KM: f64 = 80.0;

/// 内置城市坐标表（名称, 纬度, 经度）：公开地理常识坐标，手工整理。
const CITIES: &[(&str, f64, f64)] = &[
    ("北京", 39.9042, 116.4074), ("上海", 31.2304, 121.4737),
    ("广州", 23.1291, 113.2644), ("深圳", 22.5431, 114.0579),
    ("成都", 30.5728, 104.0668), ("重庆", 29.5630, 106.5516),
    ("杭州", 30.2741, 120.1551), ("武汉", 30.5928, 114.3055),
    ("西安", 34.3416, 108.9398), ("南京", 32.0603, 118.7969),
    ("天津", 39.3434, 117.3616), ("苏州", 31.2989, 120.5853),
    ("长沙", 28.2282, 112.9388), ("郑州", 34.7466, 113.6254),
    ("青岛", 36.0671, 120.3826), ("大连", 38.9140, 121.6147),
    ("厦门", 24.4798, 118.0894), ("昆明", 25.0389, 102.7183),
    ("哈尔滨", 45.8038, 126.5350), ("沈阳", 41.8057, 123.4315),
    ("济南", 36.6512, 117.1201), ("福州", 26.0745, 119.2965),
    ("合肥", 31.8206, 117.2272), ("石家庄", 38.0428, 114.5149),
    ("太原", 37.8706, 112.5489), ("南昌", 28.6820, 115.8579),
    ("贵阳", 26.6470, 106.6302), ("南宁", 22.8170, 108.3665),
    ("兰州", 36.0611, 103.8343), ("乌鲁木齐", 43.8256, 87.6168),
    ("呼和浩特", 40.8426, 111.7492), ("长春", 43.8868, 125.3245),
    ("海口", 20.0440, 110.1999), ("三亚", 18.2528, 109.5120),
    ("拉萨", 29.6520, 91.1721), ("银川", 38.4872, 106.2309),
    ("西宁", 36.6171, 101.7782), ("香港", 22.3193, 114.1694),
    ("澳门", 22.1987, 113.5439), ("台北", 25.0330, 121.5654),
    ("高雄", 22.6273, 120.3014), ("丽江", 26.8721, 100.2299),
    ("大理", 25.6065, 100.2676), ("桂林", 25.2736, 110.2900),
    ("黄山", 29.7147, 118.3376), ("张家界", 29.3153, 110.4341),
    ("敦煌", 40.1421, 94.6619), ("吐鲁番", 42.9476, 89.1895),
    ("东京", 35.6762, 139.6503), ("大阪", 34.6937, 135.5023),
    ("京都", 35.0116, 135.7681), ("首尔", 37.5665, 126.9780),
    ("曼谷", 13.7563, 100.5018), ("新加坡", 1.3521, 103.8198),
    ("吉隆坡", 3.1390, 101.6869), ("巴厘岛", -8.4095, 115.1889),
    ("悉尼", -33.8688, 151.2093), ("墨尔本", -37.8136, 144.9631),
    ("伦敦", 51.5074, -0.1278), ("巴黎", 48.8566, 2.3522),
    ("罗马", 41.9028, 12.4964), ("柏林", 52.5200, 13.4050),
    ("马德里", 40.4168, -3.7038), ("阿姆斯特丹", 52.3676, 4.9041),
    ("纽约", 40.7128, -74.0060), ("洛杉矶", 34.0522, -118.2437),
    ("旧金山", 37.7749, -122.4194), ("西雅图", 47.6062, -122.3321),
    ("芝加哥", 41.8781, -87.6298), ("多伦多", 43.6532, -79.3832),
    ("温哥华", 49.2827, -123.1207), ("迪拜", 25.2048, 55.2708),
    ("开罗", 30.0444, 31.2357), ("开普敦", -33.9249, 18.4241),
];

pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 6371.0;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().asin()
}

/// 离线粗粒度命名：80km 内最近城市（15km 内直呼城市名，否则「X附近」），
/// 否则「纬度, 经度 附近」。
pub fn place_name(lat: f64, lon: f64) -> String {
    let mut best: Option<(&str, f64)> = None;
    for (name, clat, clon) in CITIES {
        let d = haversine_km(lat, lon, *clat, *clon);
        if best.map(|(_, bd)| d < bd).unwrap_or(true) {
            best = Some((name, d));
        }
    }
    match best {
        Some((name, d)) if d <= 15.0 => name.to_string(),
        Some((name, d)) if d <= CITY_NAME_RADIUS_KM => format!("{}附近", name),
        _ => format!("{:.2}°, {:.2}° 附近", lat, lon),
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Place {
    /// 稳定键：簇质心保留 2 位小数（约 1km 精度）
    pub key: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub count: i64,
    pub cover_asset_id: Option<i64>,
    pub cover_thumb_small: Option<String>,
    pub asset_ids: Vec<i64>,
}

/// 贪心距离聚类：按输入顺序，归入质心 30km 内的第一簇，否则新建。
/// 输入 (asset_id, lat, lon)，输出簇（成员 id 列表 + 质心）。
pub fn cluster_points(points: &[(i64, f64, f64)]) -> Vec<(Vec<i64>, f64, f64)> {
    let mut clusters: Vec<(Vec<i64>, f64, f64)> = Vec::new(); // ids, sum_lat, sum_lon
    for (id, lat, lon) in points {
        let mut placed = false;
        for c in clusters.iter_mut() {
            let n = c.0.len() as f64;
            if haversine_km(*lat, *lon, c.1 / n, c.2 / n) <= CLUSTER_RADIUS_KM {
                c.0.push(*id);
                c.1 += lat;
                c.2 += lon;
                placed = true;
                break;
            }
        }
        if !placed {
            clusters.push((vec![*id], *lat, *lon));
        }
    }
    clusters
        .into_iter()
        .map(|(ids, slat, slon)| {
            let n = ids.len() as f64;
            (ids, slat / n, slon / n)
        })
        .collect()
}

/// 回填已有资产 GPS：gps_checked=0 的图片逐个读原文件 EXIF（增量扫描
/// 跳过未变文件，故旧库靠这里补齐）；读不到/无 GPS 也标记已检查，
/// 不重复读。返回回填到坐标的数量。
pub fn backfill_gps(conn: &rusqlite::Connection) -> i64 {
    let candidates: Vec<(i64, String)> = {
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, path FROM assets WHERE gps_checked = 0 AND kind = 'image' AND deleted_at IS NULL",
        ) else {
            return 0;
        };
        let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) else {
            return 0;
        };
        rows.flatten().collect()
    };
    let mut filled = 0i64;
    for (id, path) in candidates {
        if !Path::new(&path).exists() {
            // 离线/未连接：不标记已检查，重连后下次回填
            continue;
        }
        let gps = crate::scanner::read_exif(Path::new(&path)).2;
        let (lat, lon) = match gps {
            Some((la, lo)) => {
                filled += 1;
                (Some(la), Some(lo))
            }
            None => (None, None),
        };
        let _ = conn.execute(
            "UPDATE assets SET lat = ?1, lon = ?2, gps_checked = 1 WHERE id = ?3",
            params![lat, lon, id],
        );
    }
    filled
}

pub fn list_places_impl(state: &AppState) -> Result<Vec<Place>, String> {
    let conn = db::connect(state).map_err(|e| e.to_string())?;
    backfill_gps(&conn);
    // 隐藏/已删除不计入；封面优先收藏/高评分（与回忆精选同口径）
    // INDEXED BY GPS 部分索引：无 GPS 库直接空扫，不逐行查 lat/lon
    let hinted = "SELECT id, lat, lon FROM assets INDEXED BY idx_assets_gps \
             WHERE deleted_at IS NULL AND hidden = 0 AND lat IS NOT NULL AND lon IS NOT NULL \
             ORDER BY favorite DESC, rating DESC, id ASC";
    let plain = "SELECT id, lat, lon FROM assets \
             WHERE deleted_at IS NULL AND hidden = 0 AND lat IS NOT NULL AND lon IS NOT NULL \
             ORDER BY favorite DESC, rating DESC, id ASC";
    let mut stmt = match conn.prepare(hinted) {
        Ok(stmt) => stmt,
        Err(_) => conn.prepare(plain).map_err(|e| e.to_string())?,
    };
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?))
        })
        .map_err(|e| e.to_string())?;
    let points: Vec<(i64, f64, f64)> = rows.flatten().collect();
    let mut places: Vec<Place> = cluster_points(&points)
        .into_iter()
        .map(|(ids, lat, lon)| {
            let cover = ids.first().copied();
            let thumb = cover.and_then(|cid| {
                let p = crate::thumbs::small_path(&state.library_dir, cid);
                if p.exists() {
                    Some(p.to_string_lossy().to_string())
                } else {
                    None
                }
            });
            Place {
                key: format!("{:.2},{:.2}", lat, lon),
                name: place_name(lat, lon),
                lat,
                lon,
                count: ids.len() as i64,
                cover_asset_id: cover,
                cover_thumb_small: thumb,
                asset_ids: ids,
            }
        })
        .collect();
    places.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    Ok(places)
}

#[tauri::command]
pub async fn list_places(state: State<'_, AppState>) -> Result<Vec<Place>, String> {
    let state = state.inner().clone();
    crate::spawn_blocking(move || list_places_impl(&state)).await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 构造带 GPS EXIF 的 JPEG（上海坐标 31°13'48"N 121°28'24"E ≈ 31.23, 121.4733）。
    pub(crate) fn jpeg_with_gps() -> Vec<u8> {
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([10, 20, 30]));
        let mut jpeg: Vec<u8> = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        // TIFF 小端布局：头 8 | IFD0(1条 GPS指针) | GPS IFD(4条) | rational 数据
        // IFD0 @8: count=1, entry 12B, next=0 -> 占 18B，GPS IFD @26
        // GPS IFD: count=4, 4*12=48, next=0 -> 占 54B，数据 @80
        // lat rationals @80 (24B), lon rationals @104 (24B)
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        // IFD0
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x8825u16.to_le_bytes()); // GPSInfo pointer
        tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&26u32.to_le_bytes()); // GPS IFD offset
        tiff.extend_from_slice(&0u32.to_le_bytes());
        // GPS IFD @26
        tiff.extend_from_slice(&4u16.to_le_bytes());
        let entry = |tiff: &mut Vec<u8>, tag: u16, ty: u16, count: u32, value: [u8; 4]| {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&ty.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            tiff.extend_from_slice(&value);
        };
        entry(&mut tiff, 0x0001, 2, 2, [b'N', 0, 0, 0]); // LatRef ASCII
        entry(&mut tiff, 0x0002, 5, 3, 80u32.to_le_bytes()); // Lat RATIONAL x3
        entry(&mut tiff, 0x0003, 2, 2, [b'E', 0, 0, 0]); // LonRef
        entry(&mut tiff, 0x0004, 5, 3, 104u32.to_le_bytes()); // Lon RATIONAL x3
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), 80);
        for (num, den) in [(31u32, 1u32), (13, 1), (48, 1), (121, 1), (28, 1), (24, 1)] {
            tiff.extend_from_slice(&num.to_le_bytes());
            tiff.extend_from_slice(&den.to_le_bytes());
        }
        let mut app1: Vec<u8> = Vec::new();
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);
        let seg_len = (app1.len() + 2) as u16;
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(&jpeg[0..2]);
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&seg_len.to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn gps_parse_cluster_and_name() {
        let dir = std::env::temp_dir().join(format!("picnest-places-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gps.jpg");
        std::fs::write(&path, jpeg_with_gps()).unwrap();
        let (_, _, gps) = crate::scanner::read_exif(&path);
        let (lat, lon) = gps.expect("GPS parsed");
        assert!((lat - 31.23).abs() < 0.001, "lat {}", lat);
        assert!((lon - 121.4733).abs() < 0.001, "lon {}", lon);
        assert_eq!(place_name(lat, lon), "上海");
        assert_eq!(place_name(31.6, 121.2), "上海附近");
        assert!(place_name(0.5, -150.0).contains("附近")); // 太平洋中部坐标命名

        // 聚类：上海两点一簇、北京一点一簇
        let clusters = cluster_points(&[(1, 31.23, 121.47), (2, 31.25, 121.49), (3, 39.90, 116.40)]);
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].0, vec![1, 2]);
        assert_eq!(clusters[1].0, vec![3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backfill_and_hidden_excluded() {
        let base = std::env::temp_dir().join(format!("picnest-places-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        db::init_db(&lib.join("library.db")).unwrap();
        let state = AppState::new(lib);
        let src = base.join("gps.jpg");
        std::fs::write(&src, jpeg_with_gps()).unwrap();
        let mut conn = db::connect(&state).unwrap();
        // 模拟旧库资产：无 lat、gps_checked=0（insert 默认置 1，手动改回）
        let ids = db::insert_assets_batch(&mut conn, &[
            db::NewAsset {
                path: src.to_string_lossy().to_string(), filename: "gps.jpg".into(),
                format: "jpg".into(), kind: "image".into(), size: 1, width: 8, height: 8,
                duration: 0.0, taken_at: None, mtime: 1, sha256: None, phash: None,
                exif_json: "{}".into(), lat: None, lon: None,
            },
            db::NewAsset {
                path: base.join("hidden.jpg").to_string_lossy().to_string(), filename: "hidden.jpg".into(),
                format: "jpg".into(), kind: "image".into(), size: 1, width: 8, height: 8,
                duration: 0.0, taken_at: None, mtime: 1, sha256: None, phash: None,
                exif_json: "{}".into(), lat: Some(39.90), lon: Some(116.40),
            },
        ]).unwrap();
        conn.execute("UPDATE assets SET gps_checked = 0 WHERE id = ?1", params![ids[0]]).unwrap();
        conn.execute("UPDATE assets SET hidden = 1 WHERE id = ?1", params![ids[1]]).unwrap();
        drop(conn);
        let places = list_places_impl(&state).unwrap();
        assert_eq!(places.len(), 1, "hidden excluded: {:?}", places);
        assert_eq!(places[0].name, "上海");
        assert_eq!(places[0].asset_ids, vec![ids[0]]);
        // 回填已落库且标记已检查
        let conn = db::connect(&state).unwrap();
        let (lat, checked): (Option<f64>, i64) = conn.query_row(
            "SELECT lat, gps_checked FROM assets WHERE id = ?1", params![ids[0]],
            |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(lat.is_some() && checked == 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
