import React, { useEffect, useState } from "react";
import { api, convertFileSrc, type Place } from "../lib/api";
import { Button, Spinner } from "./ui";

/**
 * 地点：EXIF GPS 坐标簇列表 + 离线坐标散点图（经纬度等距投影 SVG，
 * 非在线地图、无底图瓦片、不联网）。命名为内置城市坐标表粗粒度匹配。
 */
export default function PlacesView({
  onOpenPlace,
  onError,
}: {
  onOpenPlace: (place: Place) => void;
  onError: (msg: string) => void;
}) {
  const [places, setPlaces] = useState<Place[]>([]);
  const [loading, setLoading] = useState(true);

  const load = async (silent = false) => {
    if (!silent) setLoading(true);
    try {
      setPlaces(await api.listPlaces());
    } catch (e) {
      onError(`加载地点失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => { void load(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, []);

  if (loading) {
    return <div className="flex h-full items-center justify-center"><Spinner label="正在聚合地点（首次会回填已有照片的 GPS）…" /></div>;
  }
  if (places.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 bg-white p-6 text-center text-[#86868B]">
        <p className="text-[15px] font-medium text-[#1D1D1F]">暂无带定位的照片</p>
        <p className="max-w-md text-xs leading-relaxed">
          地点来自照片 EXIF 的 GPS 坐标。手机拍摄且开启定位的照片通常带坐标；截图、下载图、已去位置信息的照片不会出现在这里。
        </p>
        <Button variant="outline" size="sm" onClick={() => void load()}>重新检查</Button>
      </div>
    );
  }

  const total = places.reduce((n, p) => n + p.count, 0);
  // 散点投影范围（留边距；单簇时给固定跨度避免除零）
  const lats = places.map((p) => p.lat);
  const lons = places.map((p) => p.lon);
  const latMin = Math.min(...lats), latMax = Math.max(...lats);
  const lonMin = Math.min(...lons), lonMax = Math.max(...lons);
  const latSpan = Math.max(latMax - latMin, 1);
  const lonSpan = Math.max(lonMax - lonMin, 1);
  const W = 720, H = 360, PAD = 36;
  const px = (lon: number) => PAD + ((lon - lonMin + lonSpan * 0.05) / (lonSpan * 1.1)) * (W - PAD * 2);
  const py = (lat: number) => H - PAD - ((lat - latMin + latSpan * 0.05) / (latSpan * 1.1)) * (H - PAD * 2);
  const maxCount = Math.max(...places.map((p) => p.count));
  // 只给数量最多的 12 个地点标地名，避免散点密集时标签互相重叠（其余悬停可见）
  const labelKeys = new Set([...places].sort((a, b) => b.count - a.count).slice(0, 12).map((p) => p.key));

  return (
    <div className="h-full overflow-y-auto bg-[#F5F5F7] px-6 py-5">
      <div className="mb-4 flex items-end justify-between">
        <div>
          <h2 className="text-[22px] font-semibold tracking-tight">地点</h2>
          <p className="mt-0.5 text-xs tabular-nums text-[#86868B]">{places.length} 个地点 · {total.toLocaleString()} 张带定位照片</p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void load()}>刷新</Button>
      </div>

      <section className="mb-4 rounded-[10px] bg-white p-4 text-[#1D1D1F]">
        <svg viewBox={`0 0 ${W} ${H}`} className="mx-auto max-h-[360px] w-full" role="img" aria-label="地点坐标散点图（离线投影，非在线地图）">
          {/* 经纬网格线（示意） */}
          {[0.25, 0.5, 0.75].map((f) => (
            <g key={f} stroke="#E5E5EA" strokeWidth="1">
              <line x1={PAD + f * (W - PAD * 2)} y1={PAD} x2={PAD + f * (W - PAD * 2)} y2={H - PAD} />
              <line x1={PAD} y1={PAD + f * (H - PAD * 2)} x2={W - PAD} y2={PAD + f * (H - PAD * 2)} />
            </g>
          ))}
          {places.map((p) => {
            const r = 8 + 16 * Math.sqrt(p.count / maxCount);
            return (
              <g key={p.key} className="cursor-pointer" onClick={() => onOpenPlace(p)}>
                <circle cx={px(p.lon)} cy={py(p.lat)} r={r} fill="#007AFF" fillOpacity="0.75" stroke="white" strokeWidth="2">
                  <title>{`${p.name} · ${p.count} 张（${p.lat.toFixed(4)}, ${p.lon.toFixed(4)}）`}</title>
                </circle>
                <text x={px(p.lon)} y={py(p.lat) + 4} textAnchor="middle" fontSize={p.count >= 1000 ? 9 : 11} fill="white" fontWeight="600">
                  {p.count >= 10000 ? `${Math.round(p.count / 1000)}k` : p.count}
                </text>
                {labelKeys.has(p.key) && (
                  <text x={px(p.lon)} y={py(p.lat) + r + 14} textAnchor="middle" fontSize="12" fill="currentColor">
                    {p.name}
                  </text>
                )}
              </g>
            );
          })}
        </svg>
        <p className="mt-1 text-xs text-[#86868B]">
          离线坐标散点图（经纬度投影，无地图底图、不联网）；点击圆点或下方卡片查看该地点照片。地点名为内置城市坐标表粗粒度匹配（城市级），不做在线逆地理编码。
        </p>
      </section>

      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-4">
        {places.map((p) => (
          <button
            key={p.key}
            type="button"
            onClick={() => onOpenPlace(p)}
            className="overflow-hidden rounded-[10px] bg-white text-left transition duration-150 hover:brightness-[0.98]"
          >
            <div className="aspect-[4/3] bg-[#EDEDF0]">
              {p.cover_thumb_small && (
                <img src={convertFileSrc(p.cover_thumb_small)} alt={p.name} className="h-full w-full object-cover" loading="lazy" />
              )}
            </div>
            <div className="px-3 py-2.5">
              <p className="truncate text-[13px] font-medium" title={p.name}>{p.name}</p>
              <p className="text-xs tabular-nums text-[#86868B]">
                {p.count.toLocaleString()} 张 · {p.lat.toFixed(3)}°, {p.lon.toFixed(3)}°
              </p>
            </div>
          </button>
        ))}
      </div>
    </div>
  );
}
