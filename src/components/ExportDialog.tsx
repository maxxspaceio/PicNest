import React, { useEffect, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, type ExportOptions, type ExportReport } from "../lib/api";
import { Button } from "./ui";
import { IconX } from "./icons";

/** 导出弹窗：格式/尺寸/质量/去位置/应用编辑/冲突策略 + 进度与结果报告。 */
export default function ExportDialog({
  ids,
  includeHidden,
  onClose,
  onError,
}: {
  ids: number[];
  /** 仅已隐藏视图明确操作时为 true */
  includeHidden: boolean;
  onClose: () => void;
  onError: (msg: string) => void;
}) {
  const [format, setFormat] = useState("jpeg");
  const [maxDim, setMaxDim] = useState("");
  const [quality, setQuality] = useState(90);
  const [stripLocation, setStripLocation] = useState(true);
  const [applyEdit, setApplyEdit] = useState(true);
  const [conflict, setConflict] = useState("rename");
  const [dest, setDest] = useState("");
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<{ done: number; total: number } | null>(null);
  const [report, setReport] = useState<ExportReport | null>(null);
  const pollRef = useRef<number | null>(null);

  useEffect(() => () => { if (pollRef.current) window.clearInterval(pollRef.current); }, []);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape" && !busy) onClose(); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const pickDest = async () => {
    const picked = await openDialog({ directory: true, multiple: false, title: "选择导出目标文件夹" });
    if (picked && !Array.isArray(picked)) setDest(picked);
  };

  const run = async () => {
    if (!dest) { onError("请先选择导出目标文件夹"); return; }
    setBusy(true);
    setReport(null);
    pollRef.current = window.setInterval(async () => {
      try {
        const tasks = await api.getTaskProgress();
        const t = tasks.find((x) => x.kind === "export");
        if (t) setProgress({ done: t.done, total: t.total });
      } catch { /* 进度轮询失败不影响导出 */ }
    }, 500);
    try {
      const options: ExportOptions = {
        format,
        maxDimension: maxDim ? Number(maxDim) : null,
        quality,
        stripLocation,
        applyEdit,
        conflict,
        includeHidden,
      };
      const r = await api.exportAssets(ids, dest, options);
      setReport(r);
    } catch (e) {
      onError(`导出失败：${String(e)}`);
    } finally {
      if (pollRef.current) window.clearInterval(pollRef.current);
      setProgress(null);
      setBusy(false);
    }
  };

  const radio = (value: string, label: string, cur: string, set: (v: string) => void) => (
    <button
      type="button"
      onClick={() => set(value)}
      className={`rounded-full px-3 py-1 text-[13px] transition ${cur === value ? "bg-[#007AFF] text-white" : "bg-black/[0.06] hover:bg-black/[0.09]"}`}
    >
      {label}
    </button>
  );

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/30 backdrop-blur-[2px]" onClick={(e) => { if (e.target === e.currentTarget && !busy) onClose(); }}>
      <div role="dialog" aria-modal="true" aria-label="导出" className="max-h-[92vh] w-full max-w-md overflow-y-auto rounded-2xl bg-white/95 p-5 shadow-[0_20px_60px_rgba(0,0,0,0.25)] backdrop-blur-xl">
        <div className="mb-3 flex items-center justify-between">
          <h2 className="text-[15px] font-semibold tracking-tight">导出 {ids.length} 项</h2>
          <button onClick={onClose} disabled={busy} className="flex h-6 w-6 items-center justify-center rounded-full bg-black/[0.06] text-[#86868B] transition hover:text-[#1D1D1F]" aria-label="关闭导出">
            <IconX size={12} />
          </button>
        </div>

        <div className="space-y-4 text-[13px]">
          <div>
            <p className="mb-1.5 text-xs font-medium text-[#86868B]">格式</p>
            <div className="flex gap-1.5">
              {radio("jpeg", "JPEG", format, setFormat)}
              {radio("png", "PNG", format, setFormat)}
              {radio("original", "原图", format, setFormat)}
            </div>
            <p className="mt-1.5 text-xs leading-relaxed text-[#86868B]">
              视频只能导出原图。JPEG/PNG 重编码不保留 EXIF；只有「原图 + 关闭去位置 + 不应用编辑」保留完整 EXIF。「原图」时尺寸上限仅在应用编辑或去位置触发重编码时生效，纯复制不缩放。
            </p>
          </div>

          <div className="flex items-center gap-3">
            <label className="flex items-center gap-2">
              <span className="text-[#86868B]">尺寸上限</span>
              <select value={maxDim} onChange={(e) => setMaxDim(e.target.value)} className="h-8 rounded-lg bg-black/[0.06] px-2 outline-none" aria-label="尺寸上限">
                <option value="">原尺寸</option>
                <option value="4096">长边 4096</option>
                <option value="2048">长边 2048</option>
                <option value="1024">长边 1024</option>
                <option value="800">长边 800</option>
              </select>
            </label>
            {format === "jpeg" && (
              <label className="flex flex-1 items-center gap-2">
                <span className="shrink-0 text-[#86868B]">质量</span>
                <input type="range" min={30} max={100} step={1} value={quality} aria-label="JPEG 质量"
                  onChange={(e) => setQuality(Number(e.target.value))} className="h-1 min-w-0 flex-1 cursor-pointer accent-[#007AFF]" />
                <span className="w-8 tabular-nums text-[#86868B]">{quality}</span>
              </label>
            )}
          </div>

          <div className="space-y-2">
            <label className="flex cursor-pointer items-start gap-2">
              <input type="checkbox" checked={stripLocation} onChange={(e) => setStripLocation(e.target.checked)} className="mt-0.5 h-4 w-4 accent-[#007AFF]" />
              <span>去除位置信息（默认开启）<span className="block text-xs text-[#86868B]">导出的文件不含 GPS 坐标，避免分享时泄露拍摄地点。</span></span>
            </label>
            <label className="flex cursor-pointer items-start gap-2">
              <input type="checkbox" checked={applyEdit} onChange={(e) => setApplyEdit(e.target.checked)} className="mt-0.5 h-4 w-4 accent-[#007AFF]" />
              <span>应用编辑调整<span className="block text-xs text-[#86868B]">把非破坏编辑（旋转/裁剪/色彩等）渲染进导出文件。</span></span>
            </label>
            {includeHidden && (
              <p className="rounded-[10px] bg-[#FFF8E6] px-3 py-2 text-xs text-[#8A6D00]">
                你正在已隐藏视图导出：选中的已隐藏素材将被导出，请确认目标文件夹的分享范围。
              </p>
            )}
          </div>

          <div>
            <p className="mb-1.5 text-xs font-medium text-[#86868B]">目标已有同名文件时</p>
            <div className="flex gap-1.5">
              {radio("rename", "自动改名（-1、-2…）", conflict, setConflict)}
              {radio("skip", "跳过并报告", conflict, setConflict)}
            </div>
            <p className="mt-1.5 text-xs text-[#86868B]">永不覆盖已有文件，也不能导出到 PicNest 库目录。</p>
          </div>

          <div>
            <p className="mb-1.5 text-xs font-medium text-[#86868B]">目标文件夹</p>
            <div className="flex items-center gap-2">
              <span className="min-w-0 flex-1 truncate rounded-lg bg-black/[0.05] px-3 py-2 text-xs" title={dest}>
                {dest || "尚未选择"}
              </span>
              <Button size="sm" variant="outline" disabled={busy} onClick={pickDest}>选择…</Button>
            </div>
          </div>

          {busy && (
            <div>
              <div className="h-1.5 overflow-hidden rounded-full bg-black/[0.08]">
                <div className={`h-full rounded-full bg-[#007AFF] transition-all ${progress && progress.total > 0 ? "" : "w-1/3 animate-pulse"}`} style={progress && progress.total > 0 ? { width: `${(progress.done / progress.total) * 100}%` } : undefined} />
              </div>
              <p className="mt-1.5 text-xs tabular-nums text-[#86868B]">
                导出中{progress ? ` ${progress.done}/${progress.total}` : "…"}
              </p>
            </div>
          )}

          {report && (
            <div className="rounded-[10px] bg-[#F5F5F7] px-3 py-2.5 text-xs leading-relaxed">
              <p className="text-[13px] font-medium text-[#1D1D1F]">
                已导出 {report.exported} 项{report.renamed > 0 ? `（${report.renamed} 项自动改名）` : ""}
                {report.skipped > 0 ? `，跳过 ${report.skipped} 项` : ""}
              </p>
              <p className="break-all text-[#86868B]">目标：{report.dest_dir}</p>
              {report.notes.map((n) => <p key={n} className="text-[#86868B]">{n}</p>)}
              {report.errors.length > 0 && (
                <ul className="mt-1 list-disc space-y-0.5 pl-4 text-[#B42318]">
                  {report.errors.slice(0, 10).map((e) => <li key={e} className="break-all">{e}</li>)}
                  {report.errors.length > 10 && <li>…另有 {report.errors.length - 10} 项</li>}
                </ul>
              )}
            </div>
          )}
        </div>

        <div className="mt-5 flex justify-end gap-2">
          {report && (
            <Button variant="outline" disabled={busy} onClick={() => setReport(null)}>再导出一份</Button>
          )}
          <Button variant="outline" disabled={busy} onClick={onClose}>{report ? "完成" : "取消"}</Button>
          {!report && (
            <Button disabled={busy || !dest} onClick={run}>导出 {ids.length} 项</Button>
          )}
        </div>
      </div>
    </div>
  );
}
