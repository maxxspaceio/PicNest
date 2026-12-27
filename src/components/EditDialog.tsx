import React, { useEffect, useState } from "react";
import { api, convertFileSrc, thumbUrl, type Asset, type EditParams } from "../lib/api";
import { CROP_PRESETS, DEFAULT_EDIT, FILTER_PRESETS, cropForAspect, cssFilter, isIdentityEdit, parseEdit } from "../lib/edit";
import { Button, ConfirmDialog } from "./ui";
import { IconX } from "./icons";

/**
 * 非破坏编辑器：滑杆 CSS 近似实时预览，保存后后端按同一参数重渲染
 * 缩略图/预览（色温与校正的预览与后端可能有细微差异）。
 * 单张模式 asset 必填；批量模式传 ids，保存前二次确认显示数量。
 */
export default function EditDialog({
  asset,
  ids,
  onClose,
  onSaved,
  onError,
}: {
  /** 预览素材（批量时为第一张已加载图片，可为 null） */
  asset: Asset | null;
  /** 批量目标；为空/单元素时为单张编辑 */
  ids?: number[];
  onClose: () => void;
  onSaved: () => void;
  onError: (msg: string) => void;
}) {
  const batch = (ids?.length ?? 0) > 1;
  const [params, setParams] = useState<EditParams>(() =>
    batch ? { ...DEFAULT_EDIT } : parseEdit(asset?.edit_json),
  );
  const [busy, setBusy] = useState(false);
  const [initialParams] = useState<EditParams>(() => (batch ? { ...DEFAULT_EDIT } : parseEdit(asset?.edit_json)));
  const [discardOpen, setDiscardOpen] = useState(false);
  const [cropPreset, setCropPreset] = useState<string | null>(null);
  const dirty = JSON.stringify(params) !== JSON.stringify(initialParams);
  const requestClose = () => { if (busy) return; if (dirty) setDiscardOpen(true); else onClose(); };
  const [confirming, setConfirming] = useState(false);
  const [imgSrc, setImgSrc] = useState<string | null>(null);

  useEffect(() => {
    if (!asset) { setImgSrc(null); return; }
    // 预览基图用原图（已编辑素材的缩略图已含旧编辑，会叠加）；解码失败回退缩略图
    setImgSrc(convertFileSrc(asset.path));
  }, [asset]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector('[aria-modal="true"] [aria-modal="true"]')) requestClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dirty, busy]);

  const set = (patch: Partial<EditParams>) => setParams((p) => ({ ...p, ...patch }));
  const rotated = params.rotate % 180 !== 0;
  const imgW = asset ? (rotated ? asset.height : asset.width) : 4;
  const imgH = asset ? (rotated ? asset.width : asset.height) : 3;

  const save = async () => {
    setBusy(true);
    try {
      const edit = isIdentityEdit(params) ? null : params;
      if (batch && ids) {
        const r = await api.batchSetAssetEdit(ids, edit);
        if (r.errors.length > 0) onError(`批量编辑部分失败（成功 ${r.updated} 项）：${r.errors.join("; ")}`);
      } else if (asset) {
        await api.setAssetEdit(asset.id, edit);
      }
      onSaved();
      onClose();
    } catch (e) {
      onError(`保存编辑失败：${String(e)}`);
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  const restore = async () => {
    if (!asset) return;
    setBusy(true);
    try {
      await api.setAssetEdit(asset.id, null);
      onSaved();
      onClose();
    } catch (e) {
      onError(`还原原图失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const slider = (
    label: string,
    value: number,
    min: number,
    max: number,
    step: number,
    onChange: (v: number) => void,
    format: (v: number) => string = (v) => (v > 0 ? `+${Math.round(v * 100)}` : `${Math.round(v * 100)}`),
    resetValue = 0,
  ) => (
    <label className="flex items-center gap-2 text-[13px]">
      <span className="w-14 shrink-0 text-[#86868B]">{label}</span>
      <input
        type="range" min={min} max={max} step={step} value={value} aria-label={label}
        title="双击复位"
        onDoubleClick={() => onChange(resetValue)}
        onChange={(e) => onChange(Number(e.target.value))}
        className="h-1 min-w-0 flex-1 cursor-pointer accent-[#007AFF]"
      />
      <span className="w-12 shrink-0 text-right tabular-nums text-[#86868B]">{format(value)}</span>
    </label>
  );

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 backdrop-blur-[2px]" onClick={(e) => { if (e.target === e.currentTarget) requestClose(); }}>
      <div role="dialog" aria-modal="true" aria-label="编辑照片" className="flex max-h-[92vh] w-full max-w-3xl flex-col overflow-hidden rounded-2xl bg-white/95 shadow-[0_20px_60px_rgba(0,0,0,0.3)] backdrop-blur-xl">
        <div className="flex items-center justify-between px-5 py-3">
          <h2 className="text-[15px] font-semibold tracking-tight">
            {batch ? `批量编辑（${ids?.length} 项）` : `编辑 ${asset?.filename ?? ""}`}
          </h2>
          <button onClick={requestClose} disabled={busy} title="关闭（Esc）" className="flex h-7 w-7 items-center justify-center rounded-full bg-black/[0.06] text-[#86868B] transition hover:text-[#1D1D1F]" aria-label="关闭编辑器">
            <IconX size={12} />
          </button>
        </div>

        <div className="grid min-h-0 flex-1 grid-cols-[1fr_280px] gap-4 overflow-y-auto px-5 pb-4">
          {/* 预览 */}
          <div className="flex min-h-[320px] items-center justify-center overflow-hidden rounded-[10px] bg-[#1D1D1F]">
            {imgSrc ? (
              <div className="relative max-h-full max-w-full" style={{ aspectRatio: `${imgW} / ${imgH}` }}>
                <img
                  src={imgSrc}
                  alt={asset?.filename ?? ""}
                  draggable={false}
                  onError={() => { if (asset) setImgSrc(thumbUrl(asset, true)); }}
                  className="h-full w-full object-contain"
                  style={{
                    filter: cssFilter(params),
                    transform: `rotate(${params.rotate + params.straighten}deg) scaleX(${params.flipH ? -1 : 1}) scaleY(${params.flipV ? -1 : 1})`,
                  }}
                />
                {params.crop && (
                  <div
                    className="pointer-events-none absolute border-2 border-white shadow-[0_0_0_9999px_rgba(0,0,0,0.45)]"
                    style={{
                      left: `${params.crop.x * 100}%`,
                      top: `${params.crop.y * 100}%`,
                      width: `${params.crop.w * 100}%`,
                      height: `${params.crop.h * 100}%`,
                    }}
                  />
                )}
              </div>
            ) : (
              <p className="px-6 text-center text-[13px] text-white/60">
                选中项未加载预览，调整将直接应用到全部 {ids?.length} 项。
              </p>
            )}
          </div>

          {/* 控件 */}
          <div className="space-y-4 text-[13px]">
            <div>
              <p className="mb-1.5 text-xs font-medium text-[#86868B]">旋转 / 翻转</p>
              <div className="flex flex-wrap gap-1.5">
                <Button size="sm" variant="outline" onClick={() => set({ rotate: (params.rotate + 270) % 360 })}>左转 90°</Button>
                <Button size="sm" variant="outline" onClick={() => set({ rotate: (params.rotate + 90) % 360 })}>右转 90°</Button>
                <Button size="sm" variant={params.flipH ? "default" : "outline"} onClick={() => set({ flipH: !params.flipH })}>水平翻转</Button>
                <Button size="sm" variant={params.flipV ? "default" : "outline"} onClick={() => set({ flipV: !params.flipV })}>垂直翻转</Button>
              </div>
            </div>

            <div>
              <p className="mb-1.5 text-xs font-medium text-[#86868B]">裁剪比例</p>
              <div className="flex flex-wrap gap-1.5">
                {CROP_PRESETS.map((c) => (
                  <Button
                    key={c.label} size="sm" variant={cropPreset === c.label && params.crop ? "default" : "outline"}
                    onClick={() => { setCropPreset(c.label); set({ crop: cropForAspect(imgW, imgH, c.aspect) }); }}
                  >
                    {c.label}
                  </Button>
                ))}
                {params.crop && (
                  <Button size="sm" variant="ghost" onClick={() => { setCropPreset(null); set({ crop: null }); }}>清除裁剪</Button>
                )}
              </div>
              {params.crop && (
                <div className="mt-2 space-y-1.5">
                  {slider("左", params.crop.x, 0, 0.9, 0.01, (v) => set({ crop: { ...params.crop!, x: v, w: Math.min(params.crop!.w, 1 - v) } }), (v) => `${Math.round(v * 100)}%`)}
                  {slider("上", params.crop.y, 0, 0.9, 0.01, (v) => set({ crop: { ...params.crop!, y: v, h: Math.min(params.crop!.h, 1 - v) } }), (v) => `${Math.round(v * 100)}%`)}
                  {slider("宽", params.crop.w, 0.05, 1, 0.01, (v) => set({ crop: { ...params.crop!, w: Math.min(v, 1 - params.crop!.x) } }), (v) => `${Math.round(v * 100)}%`)}
                  {slider("高", params.crop.h, 0.05, 1, 0.01, (v) => set({ crop: { ...params.crop!, h: Math.min(v, 1 - params.crop!.y) } }), (v) => `${Math.round(v * 100)}%`)}
                </div>
              )}
            </div>

            <div className="space-y-1.5">
              {slider("水平校正", params.straighten, -15, 15, 0.1, (v) => set({ straighten: v }), (v) => `${v.toFixed(1)}°`)}
              {slider("曝光", params.exposure, -2, 2, 0.05, (v) => set({ exposure: v }))}
              {slider("对比度", params.contrast, -1, 1, 0.05, (v) => set({ contrast: v }))}
              {slider("饱和度", params.saturation, -1, 1, 0.05, (v) => set({ saturation: v }))}
              {slider("色温", params.temperature, -1, 1, 0.05, (v) => set({ temperature: v }), (v) => (v > 0 ? `暖 ${Math.round(v * 100)}` : v < 0 ? `冷 ${Math.round(-v * 100)}` : "0"))}
            </div>

            <div>
              <p className="mb-1.5 text-xs font-medium text-[#86868B]">滤镜</p>
              <div className="flex flex-wrap gap-1.5">
                {FILTER_PRESETS.map((f) => (
                  <Button
                    key={f.value} size="sm"
                    variant={params.filter === f.value ? "default" : "outline"}
                    onClick={() => set({ filter: f.value })}
                  >
                    {f.label}
                  </Button>
                ))}
              </div>
            </div>

            <p className="text-xs leading-relaxed text-[#86868B]">
              非破坏编辑：只保存调整参数，原图不动，随时可还原。预览为近似效果，保存后缩略图与查看器以后端渲染为准；导出时应用编辑。
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2 border-t border-black/[0.06] px-5 py-3">
          {!batch && asset?.edit_json && (
            <Button variant="outline" disabled={busy} onClick={restore}>还原原图</Button>
          )}
          <Button variant="ghost" disabled={busy} onClick={() => setParams({ ...DEFAULT_EDIT })}>重置调整</Button>
          <div className="flex-1" />
          {confirming ? (
            <>
              <span className="text-[13px] text-[#86868B]">确认将此调整应用到 {ids?.length} 项？将覆盖这些照片已有的编辑调整（原图不动，之后可逐张还原）。</span>
              <Button variant="outline" disabled={busy} onClick={() => setConfirming(false)}>取消</Button>
              <Button disabled={busy} onClick={save}>确认应用到 {ids?.length} 项</Button>
            </>
          ) : (
            <>
              <Button variant="outline" disabled={busy} onClick={requestClose}>取消</Button>
              <Button
                disabled={busy || (batch && isIdentityEdit(params))}
                title={batch && isIdentityEdit(params) ? "先做至少一项调整；无调整应用会清掉各图已有编辑" : undefined}
                onClick={() => (batch ? setConfirming(true) : void save())}
              >
                {batch ? (isIdentityEdit(params) ? "先做调整再应用" : `应用到 ${ids?.length} 项…`) : "保存编辑"}
              </Button>
            </>
          )}
        </div>
      </div>
      <ConfirmDialog
        open={discardOpen}
        title="放弃未保存的调整？"
        message="你已修改了编辑调整但尚未保存，关闭后这些调整将丢失。原图不会受影响。"
        confirmLabel="放弃调整"
        destructive
        onCancel={() => setDiscardOpen(false)}
        onConfirm={() => { setDiscardOpen(false); onClose(); }}
      />
    </div>
  );
}
