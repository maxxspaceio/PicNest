import React, { useCallback, useEffect, useRef, useState } from "react";
import { api, convertFileSrc, formatDate, formatDuration, thumbUrl, type Asset } from "../lib/api";
import { IconHeart, IconPlay, IconTrash, IconX } from "./icons";

/**
 * 全屏查看器：图片滚轮缩放（以光标为中心）/拖拽平移/双击适应-100%；
 * 视频走 Tauri asset protocol 播放原文件，格式不支持时如实提示并可
 * 用系统默认播放器打开。←/→ 切换，接近已加载末尾时自动加载下一页。
 */
export default function Viewer({
  items,
  index,
  total,
  hasMore,
  onLoadMore,
  onIndexChange,
  onClose,
  onToggleFavorite,
  onDelete,
  onInfo,
  onError,
}: {
  items: Asset[];
  index: number;
  total: number;
  hasMore: boolean;
  onLoadMore: () => void;
  onIndexChange: (i: number) => void;
  onClose: () => void;
  onToggleFavorite: (a: Asset) => void;
  onDelete: (a: Asset) => void;
  onInfo: (a: Asset) => void;
  onError: (msg: string) => void;
}) {
  const asset = items[index];
  const [scale, setScale] = useState(1);
  const [tx, setTx] = useState(0);
  const [ty, setTy] = useState(0);
  const [imgFailed, setImgFailed] = useState(false);
  const [videoFailed, setVideoFailed] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [cur, setCur] = useState(0);
  const [dur, setDur] = useState(0);
  const [rate, setRate] = useState(1);
  const [muted, setMuted] = useState(() => localStorage.getItem("picnest.videoMuted") === "1");
  const stageRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  const dragRef = useRef<{ x: number; y: number; tx: number; ty: number } | null>(null);
  const filmRef = useRef<HTMLDivElement>(null);

  const resetView = useCallback(() => {
    setScale(1);
    setTx(0);
    setTy(0);
    setImgFailed(false);
    setVideoFailed(false);
    setPlaying(false);
    setCur(0);
    setDur(0);
  }, []);

  useEffect(() => {
    resetView();
    // 胶片条滚动到当前项
    filmRef.current
      ?.querySelector(`[data-idx="${index}"]`)
      ?.scrollIntoView({ block: "nearest", inline: "center" });
    // 接近已加载末尾时预加载下一页，保证 → 能跨分页继续
    if (hasMore && index >= items.length - 5) onLoadMore();
  }, [index, items.length, hasMore, onLoadMore, resetView]);

  const go = useCallback(
    (delta: number) => {
      const next = index + delta;
      if (next < 0) return;
      if (next >= items.length) {
        if (hasMore) onLoadMore();
        return;
      }
      onIndexChange(next);
    },
    [index, items.length, hasMore, onLoadMore, onIndexChange],
  );

  const togglePlay = useCallback(() => {
    const v = videoRef.current;
    if (!v) return;
    if (v.paused) {
      void v.play().catch(() => setVideoFailed(true));
    } else {
      v.pause();
    }
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement;
      if (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT")) return;
      if (document.querySelector('[role="dialog"]')) return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        go(1);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        go(-1);
      } else if (e.key === " " && asset?.kind === "video") {
        e.preventDefault();
        togglePlay();
      } else if (e.key.toLowerCase() === "f" && asset) {
        onToggleFavorite(asset);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [go, onClose, togglePlay, asset, onToggleFavorite]);

  if (!asset) return null;

  const onWheel = (e: React.WheelEvent) => {
    if (asset.kind !== "image") return;
    const stage = stageRef.current;
    if (!stage) return;
    const rect = stage.getBoundingClientRect();
    const cx = e.clientX - rect.left - rect.width / 2;
    const cy = e.clientY - rect.top - rect.height / 2;
    const factor = Math.exp(-e.deltaY * 0.0015);
    const next = Math.min(8, Math.max(1, scale * factor));
    if (next === scale) return;
    // 以光标为中心：保持光标下的图像点不动
    const ratio = next / scale;
    setTx(cx - (cx - tx) * ratio);
    setTy(cy - (cy - ty) * ratio);
    setScale(next);
    if (next === 1) {
      setTx(0);
      setTy(0);
    }
  };

  const onDoubleClick = () => {
    if (asset.kind !== "image") return;
    if (scale > 1) {
      setScale(1);
      setTx(0);
      setTy(0);
    } else {
      // 100%：原图宽 / 当前显示宽
      const img = imgRef.current;
      const s =
        img && img.clientWidth > 0 && img.naturalWidth > 0
          ? Math.min(8, Math.max(1.5, img.naturalWidth / img.clientWidth))
          : 2.5;
      setScale(s);
    }
  };

  const openWithSystem = async () => {
    try {
      const ok = await api.openFile(asset.id);
      if (!ok) onError("用系统播放器打开失败，可右键选择「在资源管理器中显示」后手动打开。");
    } catch (e) {
      onError(`用系统播放器打开失败：${String(e)}`);
    }
  };

  const filmStart = Math.max(0, index - 30);
  const filmItems = items.slice(filmStart, index + 31);

  return (
    <div className="fixed inset-0 z-40 flex flex-col bg-black/95 text-white backdrop-blur-xl" role="dialog" aria-label="查看器">
      {/* 顶栏 */}
      <div className="flex items-center gap-3 px-5 py-3">
        <div className="min-w-0 flex-1">
          <p className="truncate text-[13px] font-medium">{asset.filename}</p>
          <p className="text-xs tabular-nums text-white/50">
            {index + 1} / {total.toLocaleString()}
            {asset.taken_at ? ` · ${formatDate(asset.taken_at)}` : ""}
            {asset.width > 0 ? ` · ${asset.width}×${asset.height}` : ""}
          </p>
        </div>
        <button
          type="button"
          title={asset.favorite ? "取消收藏 (F)" : "收藏 (F)"}
          aria-label="收藏"
          onClick={() => onToggleFavorite(asset)}
          className={`flex h-8 w-8 items-center justify-center rounded-full transition hover:bg-white/10 ${asset.favorite ? "text-[#FF375F]" : "text-white/80"}`}
        >
          <IconHeart size={17} filled={asset.favorite} />
        </button>
        <button
          type="button"
          title="信息"
          onClick={() => onInfo(asset)}
          className="flex h-8 w-8 items-center justify-center rounded-full text-[15px] italic text-white/80 transition hover:bg-white/10"
          aria-label="信息"
        >
          i
        </button>
        <button
          type="button"
          title="删除（移入最近删除）"
          aria-label="删除"
          onClick={() => onDelete(asset)}
          className="flex h-8 w-8 items-center justify-center rounded-full text-white/80 transition hover:bg-white/10 hover:text-[#FF453A]"
        >
          <IconTrash size={16} />
        </button>
        <button
          type="button"
          title="关闭 (Esc)"
          aria-label="关闭查看器"
          onClick={onClose}
          className="flex h-8 w-8 items-center justify-center rounded-full bg-white/10 text-white transition hover:bg-white/20"
        >
          <IconX size={15} />
        </button>
      </div>

      {/* 舞台 */}
      <div
        ref={stageRef}
        className="relative min-h-0 flex-1 overflow-hidden"
        onWheel={onWheel}
        onDoubleClick={onDoubleClick}
        onMouseDown={(e) => {
          if (scale > 1 && asset.kind === "image") {
            dragRef.current = { x: e.clientX, y: e.clientY, tx, ty };
          }
        }}
        onMouseMove={(e) => {
          const d = dragRef.current;
          if (!d) return;
          setTx(d.tx + (e.clientX - d.x));
          setTy(d.ty + (e.clientY - d.y));
        }}
        onMouseUp={() => (dragRef.current = null)}
        onMouseLeave={() => (dragRef.current = null)}
        style={{ cursor: asset.kind === "image" && scale > 1 ? "grab" : "default" }}
      >
        {asset.kind === "video" ? (
          videoFailed ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center">
              <p className="text-[15px]">当前 WebView 无法解码这个视频格式（{asset.format.toUpperCase()}）</p>
              <p className="max-w-md text-[13px] leading-relaxed text-white/50">
                MP4/H.264、WebM 通常可直接播放；MKV、HEVC、AVI 等可能需要系统解码器。文件本身没有问题。
              </p>
              <div className="flex gap-2">
                <button type="button" onClick={openWithSystem} className="h-8 rounded-full bg-[#007AFF] px-4 text-[13px] transition hover:bg-[#0066D6]">
                  用系统播放器打开
                </button>
                <button
                  type="button"
                  onClick={() => void api.openInFolder(asset.id)}
                  className="h-8 rounded-full bg-white/10 px-4 text-[13px] transition hover:bg-white/20"
                >
                  在资源管理器中显示
                </button>
              </div>
            </div>
          ) : (
            <video
              key={asset.id}
              ref={videoRef}
              src={convertFileSrc(asset.path)}
              className="h-full w-full object-contain"
              muted={muted}
              playsInline
              onClick={togglePlay}
              onPlay={() => setPlaying(true)}
              onPause={() => setPlaying(false)}
              onTimeUpdate={(e) => setCur(e.currentTarget.currentTime)}
              onLoadedMetadata={(e) => {
                setDur(e.currentTarget.duration || asset.duration || 0);
                e.currentTarget.playbackRate = rate;
              }}
              onError={() => setVideoFailed(true)}
            />
          )
        ) : imgFailed ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center">
            {thumbUrl(asset, true) && (
              <img src={thumbUrl(asset, true) ?? undefined} alt={asset.filename} className="max-h-[70%] max-w-full rounded-lg object-contain" />
            )}
            <p className="text-[13px] text-white/60">
              原图格式（{asset.format.toUpperCase()}）无法在 WebView 中直接解码，上方为预览图。
            </p>
            <button type="button" onClick={openWithSystem} className="h-8 rounded-full bg-[#007AFF] px-4 text-[13px] transition hover:bg-[#0066D6]">
              用系统查看器打开原图
            </button>
          </div>
        ) : (
          <img
            key={asset.id}
            ref={imgRef}
            src={convertFileSrc(asset.path)}
            alt={asset.filename}
            draggable={false}
            onError={() => setImgFailed(true)}
            className="absolute inset-0 m-auto max-h-full max-w-full select-none object-contain"
            style={{ transform: `translate(${tx}px, ${ty}px) scale(${scale})` }}
          />
        )}

        {/* 左右切换 */}
        <button
          type="button"
          aria-label="上一张"
          disabled={index === 0}
          onClick={() => go(-1)}
          className="absolute left-4 top-1/2 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-full bg-black/40 text-xl text-white/85 backdrop-blur transition hover:bg-black/60 disabled:opacity-25"
        >
          ‹
        </button>
        <button
          type="button"
          aria-label="下一张"
          disabled={index >= total - 1}
          onClick={() => go(1)}
          className="absolute right-4 top-1/2 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-full bg-black/40 text-xl text-white/85 backdrop-blur transition hover:bg-black/60 disabled:opacity-25"
        >
          ›
        </button>
      </div>

      {/* 视频控制条 */}
      {asset.kind === "video" && !videoFailed && (
        <div className="flex items-center gap-3 px-5 py-2.5">
          <button type="button" onClick={togglePlay} aria-label={playing ? "暂停" : "播放"} className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-white/10 transition hover:bg-white/20">
            {playing ? <span className="flex gap-[3px]"><span className="h-3.5 w-[3px] rounded bg-white" /><span className="h-3.5 w-[3px] rounded bg-white" /></span> : <IconPlay size={14} />}
          </button>
          <span className="shrink-0 text-xs tabular-nums text-white/60">{formatDuration(cur) || "0:00"}</span>
          <input
            type="range"
            min={0}
            max={dur || 0}
            step={0.1}
            value={Math.min(cur, dur || 0)}
            aria-label="播放进度"
            onChange={(e) => {
              const v = videoRef.current;
              if (v) v.currentTime = Number(e.target.value);
              setCur(Number(e.target.value));
            }}
            className="h-1 flex-1 cursor-pointer accent-[#007AFF]"
          />
          <span className="shrink-0 text-xs tabular-nums text-white/60">{formatDuration(dur) || formatDuration(asset.duration)}</span>
          <select
            value={rate}
            aria-label="播放速度"
            onChange={(e) => {
              const r = Number(e.target.value);
              setRate(r);
              if (videoRef.current) videoRef.current.playbackRate = r;
            }}
            className="h-7 shrink-0 rounded-full bg-white/10 px-2 text-xs text-white outline-none [&>option]:text-black"
          >
            {[0.5, 0.75, 1, 1.25, 1.5, 2].map((r) => (
              <option key={r} value={r}>{r}×</option>
            ))}
          </select>
          <button
            type="button"
            aria-label={muted ? "取消静音" : "静音"}
            title={muted ? "取消静音" : "静音"}
            onClick={() => {
              const next = !muted;
              setMuted(next);
              localStorage.setItem("picnest.videoMuted", next ? "1" : "0");
              if (videoRef.current) videoRef.current.muted = next;
            }}
            className="h-7 shrink-0 rounded-full bg-white/10 px-3 text-xs transition hover:bg-white/20"
          >
            {muted ? "已静音" : "静音"}
          </button>
        </div>
      )}

      {/* 胶片条 */}
      <div ref={filmRef} className="flex gap-1.5 overflow-x-auto px-5 pb-4 pt-1 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
        {filmItems.map((a, i) => {
          const idx = filmStart + i;
          const url = thumbUrl(a);
          return (
            <button
              key={a.id}
              data-idx={idx}
              type="button"
              onClick={() => onIndexChange(idx)}
              aria-label={a.filename}
              className={`relative h-12 w-12 shrink-0 overflow-hidden rounded-md transition ${idx === index ? "shadow-[0_0_0_2px_#007AFF]" : "opacity-55 hover:opacity-90"}`}
            >
              {url && <img src={url} alt="" loading="lazy" draggable={false} className="h-full w-full object-cover" />}
              {a.kind === "video" && (
                <span className="absolute bottom-0.5 right-0.5 text-white drop-shadow"><IconPlay size={9} /></span>
              )}
            </button>
          );
        })}
      </div>
    </div>
  );
}
