import React, { useCallback, useEffect, useRef, useState } from "react";
import { api, convertFileSrc, safeSetItem, formatDate, formatDuration, thumbUrl, type Asset, type Tag } from "../lib/api";
import {
  PrefetchClaimCache,
  viewerGlobalIndex,
  viewerHasNext,
  viewerHasPrev,
  viewerPreloadIndices,
  type ScrollDirection,
} from "../lib/grid";
import { IconChevronLeft, IconChevronRight, IconHeart, IconInfo, IconPlay, IconSliders, IconTrash, IconVolume, IconVolumeX, IconX } from "./icons";
import EditDialog from "./EditDialog";
import DetailPanel from "./DetailPanel";
import { isEditableTarget, toggleInfoOpen, viewerEscapeAction } from "../lib/keyboard";
import { editCacheKey } from "../lib/edit";

/** 查看器主图 URL（与舞台 img 同源同缓存键，预加载才命中同一缓存条目）。 */
function viewerImageUrl(asset: Asset): string | null {
  if (asset.kind === "video") return thumbUrl(asset, true); // 视频只预取封面大图，不预拉视频流
  return asset.edited_preview
    ? `${convertFileSrc(asset.edited_preview)}?v=${editCacheKey(asset.edit_json)}`
    : convertFileSrc(asset.path);
}

/**
 * 全屏查看器：图片滚轮缩放（以光标为中心）/拖拽平移/双击适应-100%；
 * 视频走 Tauri asset protocol 播放原文件，格式不支持时如实提示并可
 * 用系统默认播放器打开。←/→ 切换，接近已加载末尾时自动加载下一页。
 */
export default function Viewer({
  items,
  index,
  total,
  windowStart,
  hasMore,
  onLoadMore,
  onLoadPrev,
  onIndexChange,
  onClose,
  onToggleFavorite,
  onDelete,
  tags,
  onAssetChanged,
  onAiTagClick,
  onError,
  onEdited,
}: {
  items: Asset[];
  index: number;
  total: number;
  /** 已加载窗口在全局结果中的起点，计数显示全局序号。 */
  windowStart: number;
  hasMore: boolean;
  /** 加载下一页，返回实际新增数量。 */
  onLoadMore: () => Promise<number>;
  /** 加载上一页（前置），返回实际新增数量；App 会同步平移 index 保持当前素材。 */
  onLoadPrev?: () => Promise<number>;
  onIndexChange: (i: number) => void;
  onClose: () => void;
  onToggleFavorite: (a: Asset) => void;
  onDelete: (a: Asset) => void;
  /** 信息面板（预览内滑出，复用 DetailPanel）所需 */
  tags: Tag[];
  onAssetChanged: (updated: Asset) => void;
  onAiTagClick?: (name: string) => void;
  onError: (msg: string) => void;
  /** 编辑保存后刷新网格（查看器保持打开、位置不变） */
  onEdited?: () => void;
}) {
  const asset = items[index];
  const [scale, setScale] = useState(1);
  const [tx, setTx] = useState(0);
  const [ty, setTy] = useState(0);
  const [imgFailed, setImgFailed] = useState(false);
  const [imgLoaded, setImgLoaded] = useState(false);
  const [videoFailed, setVideoFailed] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [cur, setCur] = useState(0);
  const [dur, setDur] = useState(0);
  const [rate, setRate] = useState(1);
  const [editOpen, setEditOpen] = useState(false);
  const [infoOpen, setInfoOpen] = useState(false);
  const [infoAsset, setInfoAsset] = useState<Asset | null>(null);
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
    setImgLoaded(false);
    setVideoFailed(false);
    setPlaying(false);
    setCur(0);
    setDur(0);
  }, []);

  // 只在素材真正切换时重置缩放/播放状态；分页追加（items 变长但素材不变）不重置。
  const assetId = asset?.id;
  const prevAssetIdRef = useRef<number | null>(null);
  useEffect(() => {
    if (assetId !== undefined && prevAssetIdRef.current !== assetId) {
      prevAssetIdRef.current = assetId;
      resetView();
    }
  }, [assetId, resetView]);

  // 信息面板打开时拉取完整记录（EXIF/OCR 等网格副本可能不全），切换照片自动更新
  useEffect(() => {
    if (!infoOpen || assetId === undefined) return;
    let cancelled = false;
    api.getAsset(assetId)
      .then((full) => { if (!cancelled) setInfoAsset(full); })
      .catch(() => { if (!cancelled) setInfoAsset(null); });
    return () => { cancelled = true; };
  }, [infoOpen, assetId]);

  // 胶片条滚动到当前项（只随下标变化，不随分页追加）
  useEffect(() => {
    filmRef.current
      ?.querySelector(`[data-idx="${index}"]`)
      ?.scrollIntoView({ block: "nearest", inline: "center" });
  }, [index]);

  // 相邻张预加载：前后各 2 张（翻页方向一侧优先），含编辑预览图；
  // claim 去重 + 保留 Image 引用防 GC 取消，翻到时直接命中缓存解码。
  const navDirRef = useRef<ScrollDirection>(0);
  const prevIndexRef = useRef(index);
  const preloadCacheRef = useRef(new PrefetchClaimCache(64));
  const preloadImgsRef = useRef<HTMLImageElement[]>([]);
  useEffect(() => {
    if (index > prevIndexRef.current) navDirRef.current = 1;
    else if (index < prevIndexRef.current) navDirRef.current = -1;
    prevIndexRef.current = index;
    const urls = viewerPreloadIndices(index, items.length, navDirRef.current, 2)
      .map((i) => viewerImageUrl(items[i]))
      .filter((u): u is string => !!u);
    for (const url of preloadCacheRef.current.claim(urls)) {
      const img = new Image();
      img.decoding = "async";
      (img as HTMLImageElement & { fetchPriority?: string }).fetchPriority = "low";
      img.src = url;
      void img.decode().catch(() => {});
      preloadImgsRef.current.push(img);
    }
    if (preloadImgsRef.current.length > 16) {
      preloadImgsRef.current.splice(0, preloadImgsRef.current.length - 16);
    }
  }, [index, items]);

  // 接近已加载末尾时预加载下一页，保证 → 能跨分页继续
  useEffect(() => {
    if (hasMore && index >= items.length - 5) void onLoadMore();
  }, [index, items.length, hasMore, onLoadMore]);

  // 跨分页前进/后退：先加载相邻页，到达后自动迈出这一步。
  // 加载正忙（返回 -1）时保留意图等在途分页到达；3 秒未到达则放弃，避免迟到跳转。
  const pendingDeltaRef = useRef<0 | 1 | -1>(0);
  const pendingTimerRef = useRef<number | null>(null);
  const clearPending = useCallback(() => {
    pendingDeltaRef.current = 0;
    if (pendingTimerRef.current) {
      window.clearTimeout(pendingTimerRef.current);
      pendingTimerRef.current = null;
    }
  }, []);
  const armPending = useCallback(
    (delta: 1 | -1) => {
      clearPending();
      pendingDeltaRef.current = delta;
      pendingTimerRef.current = window.setTimeout(clearPending, 3000);
    },
    [clearPending],
  );
  useEffect(() => () => clearPending(), [clearPending]);
  useEffect(() => {
    const pending = pendingDeltaRef.current;
    if (pending === 1 && index + 1 < items.length) {
      clearPending();
      onIndexChange(index + 1);
    } else if (pending === -1 && index > 0) {
      clearPending();
      onIndexChange(index - 1);
    }
  }, [index, items.length, onIndexChange, clearPending]);

  const go = useCallback(
    (delta: number) => {
      clearPending();
      const next = index + delta;
      if (next >= 0 && next < items.length) {
        onIndexChange(next);
        return;
      }
      if (delta > 0 && viewerHasNext(windowStart, index, total)) {
        armPending(1);
        void onLoadMore().then((added) => {
          if (added === 0 && pendingDeltaRef.current === 1) clearPending();
        });
      } else if (delta < 0 && viewerHasPrev(windowStart, index) && onLoadPrev) {
        armPending(-1);
        void onLoadPrev().then((added) => {
          if (added === 0 && pendingDeltaRef.current === -1) clearPending();
        });
      }
    },
    [index, items.length, windowStart, total, onLoadMore, onLoadPrev, onIndexChange, armPending, clearPending],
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
      if (isEditableTarget(e.target)) return;
      // 焦点在按钮上时空格/回车归按钮，不劫持为播放/导航
      const tag = (e.target as HTMLElement)?.tagName;
      if ((e.key === " " || e.key === "Enter") && (tag === "BUTTON" || tag === "A")) return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (e.key === "Escape") {
        // 分层：模态弹窗（编辑/确认等）自己处理；信息面板开着先关面板；否则退出预览。
        // 注意查看器自身 role=dialog，不能用 [role=dialog] 判断弹窗。
        const action = viewerEscapeAction({
          infoOpen,
          modalOpen: !!document.querySelector('[aria-modal="true"]'),
        });
        if (action === "ignore") return;
        e.preventDefault();
        if (action === "close-info") setInfoOpen(false);
        else onClose();
        return;
      }
      if (document.querySelector('[aria-modal="true"]')) return;
      if (e.key.toLowerCase() === "i") {
        setInfoOpen((o) => toggleInfoOpen(o));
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
      } else if ((e.key === "Delete" || e.key === "Backspace") && asset) {
        e.preventDefault();
        onDelete(asset);
      } else if (/^[1-5]$/.test(e.key) && asset) {
        const n = Number(e.key);
        void api.setRating(asset.id, n)
          .then(() => onAssetChanged({ ...asset, rating: n }))
          .catch((err) => onError(`评分失败：${String(err)}`));
      } else if (e.key === "+" || e.key === "=") {
        setScale((v) => Math.min(8, v * 1.25));
      } else if (e.key === "-") {
        setScale((v) => { const n = Math.max(1, v / 1.25); if (n === 1) { setTx(0); setTy(0); } return n; });
      } else if (e.key === "0") {
        setScale(1); setTx(0); setTy(0);
      } else if (e.key === "Home") {
        e.preventDefault(); clearPending(); onIndexChange(0);
      } else if (e.key === "End") {
        e.preventDefault(); clearPending(); onIndexChange(items.length - 1);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [go, onClose, togglePlay, asset, onToggleFavorite, infoOpen, onDelete, onAssetChanged, onError, clearPending, onIndexChange, items.length]);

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
    <div className="fixed inset-0 z-40 flex flex-col bg-black/95 text-white backdrop-blur-xl" role="dialog" aria-modal="true" aria-label="查看器">
      {/* 顶栏 */}
      <div className="flex items-center gap-3 px-5 py-3">
        <div className="min-w-0 flex-1">
          <p className="truncate text-[13px] font-medium">{asset.filename}</p>
          <p className="text-xs tabular-nums text-white/50">
            {viewerGlobalIndex(windowStart, index) + 1} / {total.toLocaleString()}
            {asset.taken_at ? ` · ${formatDate(asset.taken_at)}` : ""}
            {asset.width > 0 ? ` · ${asset.width}×${asset.height}` : ""}
            {asset.rating > 0 ? ` · ${asset.rating} 星` : ""}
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
        {asset.kind === "image" && (
          <button
            type="button"
            title={asset.edit_json ? "编辑（已编辑，可还原）" : "编辑"}
            aria-label="编辑"
            onClick={() => setEditOpen(true)}
            className={`flex h-8 w-8 items-center justify-center rounded-full transition hover:bg-white/10 ${asset.edit_json ? "text-[#64B5FF]" : "text-white/80"}`}
          >
            <IconSliders size={16} />
          </button>
        )}
        <button
          type="button"
          title="信息 (I)"
          onClick={() => setInfoOpen((o) => toggleInfoOpen(o))}
          aria-pressed={infoOpen}
          className={`flex h-8 w-8 items-center justify-center rounded-full transition hover:bg-white/10 ${infoOpen ? "bg-white/20 text-white" : "text-white/80"}`}
          aria-label="信息"
        >
          <IconInfo size={17} />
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

      {/* 舞台 + 信息面板（占位滑出，舞台自适应收窄，图片不被遮挡） */}
      <div className="flex min-h-0 flex-1">
      <div
        ref={stageRef}
        className="relative min-h-0 min-w-0 flex-1 overflow-hidden"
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
          const stage = stageRef.current;
          const maxTx = stage ? (stage.clientWidth * (scale - 1)) / 2 + 80 : 0;
          const maxTy = stage ? (stage.clientHeight * (scale - 1)) / 2 + 80 : 0;
          setTx(Math.max(-maxTx, Math.min(maxTx, d.tx + (e.clientX - d.x))));
          setTy(Math.max(-maxTy, Math.min(maxTy, d.ty + (e.clientY - d.y))));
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
                  onClick={async () => { try { const ok = await api.openInFolder(asset.id); if (!ok) onError("打开所在文件夹失败（文件可能已离线）"); } catch (e) { onError(`打开所在文件夹失败：${String(e)}`); } }}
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
          <>
            {!imgLoaded && thumbUrl(asset, true) && (
              <img src={thumbUrl(asset, true) as string} alt="" aria-hidden="true" draggable={false}
                className="absolute inset-0 m-auto max-h-full max-w-full select-none object-contain opacity-80" />
            )}
            {!imgLoaded && (
              <span className="absolute bottom-4 left-1/2 flex -translate-x-1/2 items-center gap-2 rounded-full bg-black/55 px-3 py-1 text-xs text-white/85 backdrop-blur-sm">
                <span className="inline-block h-3.5 w-3.5 animate-spin rounded-full border-2 border-white/25 border-t-white" />
                正在加载原图…
              </span>
            )}
            <img
              key={asset.id}
              ref={imgRef}
              src={viewerImageUrl(asset) ?? undefined}
              alt={asset.filename}
              draggable={false}
              onLoad={() => setImgLoaded(true)}
              onError={() => setImgFailed(true)}
              className={`absolute inset-0 m-auto max-h-full max-w-full select-none object-contain transition-opacity duration-200 ${imgLoaded ? "opacity-100" : "opacity-0"}`}
              style={{ transform: `translate(${tx}px, ${ty}px) scale(${scale})` }}
            />
          </>
        )}

        {/* 左右切换 */}
        <button
          type="button"
          aria-label="上一张"
          disabled={!viewerHasPrev(windowStart, index)}
          onClick={() => go(-1)}
          className="absolute left-4 top-1/2 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-full bg-black/40 text-white/85 backdrop-blur transition hover:bg-black/60 disabled:opacity-25"
        >
          <IconChevronLeft size={20} />
        </button>
        <button
          type="button"
          aria-label="下一张"
          disabled={!viewerHasNext(windowStart, index, total)}
          onClick={() => go(1)}
          className="absolute right-4 top-1/2 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-full bg-black/40 text-white/85 backdrop-blur transition hover:bg-black/60 disabled:opacity-25"
        >
          <IconChevronRight size={20} />
        </button>
        {asset.kind === "image" && scale > 1 && (
          <button
            type="button"
            title="回到适应窗口（0）"
            onClick={() => { setScale(1); setTx(0); setTy(0); }}
            className="absolute bottom-4 right-4 rounded-full bg-black/55 px-3 py-1 text-xs tabular-nums text-white/90 backdrop-blur-sm transition hover:bg-black/70"
          >
            {Math.round(scale * 100)}% · 适应窗口
          </button>
        )}
      </div>

      <div
        className="shrink-0 overflow-hidden transition-[width] duration-300 ease-out"
        style={{ width: infoOpen ? 320 : 0 }}
        aria-hidden={!infoOpen}
      >
        {infoOpen && (
          <DetailPanel
            variant="viewer"
            asset={infoAsset && infoAsset.id === asset.id ? { ...infoAsset, favorite: asset.favorite, edit_json: asset.edit_json, edited_preview: asset.edited_preview } : asset}
            tags={tags}
            assetTagIds={[]}
            onClose={() => setInfoOpen(false)}
            onChanged={(updated) => {
              setInfoAsset(updated);
              onAssetChanged(updated);
            }}
            onError={onError}
            onAiTagClick={onAiTagClick}
          />
        )}
      </div>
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
              safeSetItem("picnest.videoMuted", next ? "1" : "0");
              if (videoRef.current) videoRef.current.muted = next;
            }}
            aria-pressed={muted}
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-white/10 transition hover:bg-white/20"
          >
            {muted ? <IconVolumeX size={15} /> : <IconVolume size={15} />}
          </button>
        </div>
      )}

      {/* 胶片条 */}
      <div ref={filmRef} onWheel={(e) => { if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) e.currentTarget.scrollLeft += e.deltaY; }} className="flex gap-1.5 overflow-x-auto px-5 pb-4 pt-1 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
        {filmItems.map((a, i) => {
          const idx = filmStart + i;
          const url = thumbUrl(a);
          return (
            <button
              key={a.id}
              data-idx={idx}
              type="button"
              onClick={() => {
                clearPending();
                onIndexChange(idx);
              }}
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
      {editOpen && asset.kind === "image" && (
        <EditDialog
          asset={asset}
          onClose={() => setEditOpen(false)}
          onSaved={() => onEdited?.()}
          onError={onError}
        />
      )}
    </div>
  );
}
