import React, { useCallback, useEffect, useRef, useState } from "react";
import { convertFileSrc, thumbUrl, type Asset } from "../lib/api";
import { editCacheKey } from "../lib/edit";
import { IconPlay, IconX } from "./icons";

/**
 * 幻灯片：全屏、间隔可调、淡入过渡；空格暂停/继续、←/→ 切换、Esc 退出。
 * 视频显示封面，可点播（播放时暂停自动前进）或跳过。
 */
export default function Slideshow({
  assets,
  startIndex,
  onClose,
}: {
  assets: Asset[];
  startIndex: number;
  onClose: () => void;
}) {
  const [index, setIndex] = useState(Math.min(startIndex, Math.max(0, assets.length - 1)));
  const [playing, setPlaying] = useState(true);
  const [intervalSec, setIntervalSec] = useState(3);
  const [videoPlaying, setVideoPlaying] = useState(false);
  const [ended, setEnded] = useState(false);
  const [chromeVisible, setChromeVisible] = useState(true);
  const chromeTimer = useRef<number | null>(null);
  const pokeChrome = useCallback(() => {
    setChromeVisible(true);
    if (chromeTimer.current) window.clearTimeout(chromeTimer.current);
    chromeTimer.current = window.setTimeout(() => setChromeVisible(false), 2500);
  }, []);
  useEffect(() => { pokeChrome(); return () => { if (chromeTimer.current) window.clearTimeout(chromeTimer.current); }; }, [pokeChrome]);
  const videoRef = useRef<HTMLVideoElement>(null);
  const asset = assets[index];

  const go = useCallback((delta: number) => {
    setVideoPlaying(false);
    setEnded(false);
    setIndex((i) => {
      const next = i + delta;
      if (next < 0) return assets.length - 1;
      if (next >= assets.length) return 0;
      return next;
    });
  }, [assets.length]);

  // 自动前进（视频点播时暂停计时）
  useEffect(() => {
    if (!playing || videoPlaying || assets.length <= 1 || ended) return;
    const id = window.setTimeout(() => {
      if (index >= assets.length - 1) { setEnded(true); setPlaying(false); pokeChrome(); }
      else go(1);
    }, intervalSec * 1000);
    return () => window.clearTimeout(id);
  }, [playing, videoPlaying, index, intervalSec, go, assets.length, ended, pokeChrome]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "SELECT" || tag === "INPUT" || tag === "TEXTAREA") return;
      if (e.key === " " && (tag === "BUTTON" || tag === "A")) return;
      if (e.key === "Escape") { e.preventDefault(); onClose(); }
      else if (e.key === " ") { e.preventDefault(); setPlaying((p) => !p); }
      else if (e.key === "ArrowRight") { e.preventDefault(); go(1); }
      else if (e.key === "ArrowLeft") { e.preventDefault(); go(-1); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [go, onClose]);

  if (!asset) return null;
  const cover = thumbUrl(asset, true);

  return (
    <div className={`fixed inset-0 z-[60] flex flex-col bg-black text-white ${chromeVisible ? "" : "cursor-none"}`} role="dialog" aria-modal="true" aria-label="幻灯片" onMouseMove={pokeChrome}>
      <style>{`@keyframes picnest-fade { from { opacity: 0; } to { opacity: 1; } }`}</style>
      <div className="relative min-h-0 flex-1" onClick={() => setPlaying((p) => !p)}>
        {asset.kind === "video" && videoPlaying ? (
          <video
            key={asset.id}
            ref={videoRef}
            src={convertFileSrc(asset.path)}
            className="h-full w-full object-contain"
            autoPlay
            controls
            onEnded={() => { setVideoPlaying(false); go(1); }}
            onClick={(e) => e.stopPropagation()}
          />
        ) : asset.kind === "video" ? (
          <div key={asset.id} className="relative h-full w-full" style={{ animation: "picnest-fade 600ms ease" }}>
            {cover && <img src={cover} alt={asset.filename} className="h-full w-full object-contain" />}
            <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-black/35">
              <button
                type="button"
                aria-label="播放视频"
                onClick={(e) => { e.stopPropagation(); setVideoPlaying(true); }}
                className="flex h-16 w-16 items-center justify-center rounded-full bg-white/15 backdrop-blur transition hover:bg-white/25"
              >
                <IconPlay size={26} />
              </button>
              <p className="text-[13px] text-white/80">视频封面 · 点播放观看，或等待自动跳过</p>
              <button
                type="button"
                onClick={(e) => { e.stopPropagation(); go(1); }}
                className="rounded-full bg-white/15 px-4 py-1.5 text-[13px] backdrop-blur transition hover:bg-white/25"
              >
                跳过
              </button>
            </div>
          </div>
        ) : (
          <img
            key={asset.id}
            src={asset.edited_preview ? `${convertFileSrc(asset.edited_preview)}?v=${editCacheKey(asset.edit_json)}` : convertFileSrc(asset.path)}
            alt={asset.filename}
            draggable={false}
            className="h-full w-full object-contain"
            style={{ animation: "picnest-fade 600ms ease" }}
          />
        )}
      </div>

      <div className={`absolute inset-x-0 bottom-0 flex items-center gap-3 bg-gradient-to-t from-black/70 to-transparent px-5 pb-4 pt-10 text-[13px] transition-opacity duration-300 ${chromeVisible || ended || !playing ? "opacity-100" : "pointer-events-none opacity-0"}`}>
        <span className="min-w-0 flex-1 truncate text-white/70" title={asset.filename}>
          {asset.filename} · {index + 1} / {assets.length}{ended ? " · 播放完毕" : playing ? "" : " · 已暂停"}
        </span>
        <label className="flex items-center gap-1.5 text-white/70">
          间隔
          <select
            value={intervalSec}
            aria-label="幻灯片间隔"
            onChange={(e) => setIntervalSec(Number(e.target.value))}
            className="h-7 rounded-full bg-white/10 px-2 text-white outline-none [&>option]:text-black"
          >
            {[2, 3, 5, 8, 12].map((s) => <option key={s} value={s}>{s} 秒</option>)}
          </select>
        </label>
        <button type="button" onClick={() => go(-1)} aria-label="上一张" title="上一张（←）" className="flex h-8 w-8 items-center justify-center rounded-full bg-white/10 transition hover:bg-white/20">‹</button>
        <button
          type="button"
          onClick={() => { if (ended) { setIndex(0); setEnded(false); setPlaying(true); } else setPlaying((p) => !p); }}
          aria-label={ended ? "重新播放" : playing ? "暂停" : "继续"}
          className="h-8 rounded-full bg-white/10 px-4 transition hover:bg-white/20"
        >
          {ended ? "重新播放" : playing ? "暂停" : "继续"}
        </button>
        <button type="button" onClick={() => go(1)} aria-label="下一张" title="下一张（→）" className="flex h-8 w-8 items-center justify-center rounded-full bg-white/10 transition hover:bg-white/20">›</button>
        <button type="button" onClick={onClose} aria-label="退出幻灯片" title="退出（Esc）" className="flex h-8 w-8 items-center justify-center rounded-full bg-white/10 transition hover:bg-white/20">
          <IconX size={15} />
        </button>
      </div>
      <p className={`pointer-events-none absolute inset-x-0 bottom-16 text-center text-xs text-white/50 transition-opacity duration-300 ${chromeVisible ? "opacity-100" : "opacity-0"}`}>空格暂停/继续 · ←/→ 切换 · Esc 退出</p>
    </div>
  );
}
