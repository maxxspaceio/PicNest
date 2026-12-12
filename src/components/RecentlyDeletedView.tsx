import React, { useCallback, useEffect, useRef, useState } from "react";
import { api, parseUtcNaive, type Asset } from "../lib/api";
import { Button, ConfirmDialog, Spinner } from "./ui";
import { IconTrash } from "./icons";
import VirtualGrid from "./VirtualGrid";

const PAGE_LIMIT = 200;

export function remainingDays(deletedAt: string | null): number {
  if (!deletedAt) return 30;
  const t = parseUtcNaive(deletedAt).getTime();
  if (Number.isNaN(t)) return 30;
  const elapsed = Math.floor((Date.now() - t) / 86400000);
  return Math.max(0, 30 - elapsed);
}

export default function RecentlyDeletedView({
  onError,
  onChanged,
}: {
  onError: (msg: string) => void;
  onChanged: () => void;
}) {
  const [items, setItems] = useState<Asset[]>([]);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<number>>(new Set());
  const [busy, setBusy] = useState(false);
  const [confirmPermanent, setConfirmPermanent] = useState(false);
  const [confirmEmpty, setConfirmEmpty] = useState(false);

  const load = useCallback(async (offset: number, append: boolean) => {
    if (append) setLoadingMore(true);
    else setLoading(true);
    try {
      const res = await api.listAssets({ deleted_only: true, offset, limit: PAGE_LIMIT });
      setTotal(res.total);
      setItems((prev) => (append ? [...prev, ...res.items] : res.items));
    } catch (e) {
      onError(`加载最近删除失败：${String(e)}`);
    } finally {
      setLoading(false);
      setLoadingMore(false);
    }
  }, [onError]);

  useEffect(() => { load(0, false); }, [load]);

  const refresh = async () => {
    setSelectedIds(new Set());
    await load(0, false);
    onChanged();
  };

  const lastIndexRef = useRef<number | null>(null);
  const toggleSelect = (id: number, additive: boolean, shiftKey = false) => {
    const idx = items.findIndex((a) => a.id === id);
    if (shiftKey && lastIndexRef.current !== null && idx >= 0) {
      const [lo, hi] = [Math.min(lastIndexRef.current, idx), Math.max(lastIndexRef.current, idx)];
      setSelectedIds((prev) => new Set([...prev, ...items.slice(lo, hi + 1).map((a) => a.id)]));
      return;
    }
    if (idx >= 0) lastIndexRef.current = idx;
    setSelectedIds((prev) => {
      const next = additive ? new Set(prev) : new Set<number>();
      if (next.has(id) && additive) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const selectAll = useCallback(async () => {
    try {
      const ids = await api.listAssetIds({ deleted_only: true });
      setSelectedIds(new Set(ids));
    } catch (e) {
      onError(`全选失败：${String(e)}`);
    }
  }, [onError]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
        const el = e.target as HTMLElement;
        if (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT")) return;
        e.preventDefault();
        selectAll();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selectAll]);

  const restore = async () => {
    setBusy(true);
    try {
      const r = await api.restoreDeleted([...selectedIds]);
      if (r.errors.length > 0) onError(`恢复部分失败：${r.errors.join("; ")}`);
      await refresh();
    } catch (e) {
      onError(`恢复失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const permanent = async () => {
    setBusy(true);
    try {
      const r = await api.permanentDelete([...selectedIds]);
      if (r.errors.length > 0) onError(`彻底删除部分失败：${r.errors.join("; ")}`);
      setConfirmPermanent(false);
      await refresh();
    } catch (e) {
      onError(`彻底删除失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const emptyAll = async () => {
    setBusy(true);
    try {
      const r = await api.emptyRecentlyDeleted();
      if (r.errors.length > 0) onError(`清空部分失败：${r.errors.join("; ")}`);
      setConfirmEmpty(false);
      await refresh();
    } catch (e) {
      onError(`清空最近删除失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="relative flex h-full flex-col bg-white">
      <header className="z-10 flex items-end justify-between border-b border-black/[0.08] bg-white/80 px-5 pb-3 pt-4 backdrop-blur-xl">
        <div>
          <h2 className="text-[22px] font-semibold leading-7 tracking-tight">最近删除</h2>
          <p className="text-xs tabular-nums text-[#86868B]">
            {loading ? "正在加载" : `${total.toLocaleString()} 项 · 保留 30 天后自动移入系统回收站`}
          </p>
        </div>
        {total > 0 && (
          <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            disabled={busy}
            onClick={selectAll}
            title="全选最近删除中的全部素材（Ctrl+A）"
            className="h-8 rounded-full px-3 text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.05] disabled:opacity-40"
          >
            全选
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => setConfirmEmpty(true)}
            className="h-8 shrink-0 rounded-full px-3 text-[13px] text-[#FF3B30] transition duration-150 hover:bg-black/[0.05] disabled:opacity-40"
          >
            清空最近删除
          </button>
          </div>
        )}
      </header>

      <div className="min-h-0 flex-1">
        {loading ? (
          <div className="flex h-full items-center justify-center"><Spinner label="正在加载最近删除…" /></div>
        ) : items.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 text-[#86868B]">
            <IconTrash size={40} className="text-black/15" />
            <p className="text-[15px] font-medium text-[#1D1D1F]">最近删除为空</p>
            <p className="text-[13px]">删除的照片和视频会在这里保留 30 天，期间可恢复。</p>
          </div>
        ) : (
          <VirtualGrid
            items={items}
            selectedIds={selectedIds}
            onToggleSelect={toggleSelect}
            onOpen={() => {}}
            onLoadMore={() => { if (items.length < total && !loadingMore) load(items.length, true); }}
            hasMore={items.length < total}
            loadingMore={loadingMore}
            badgeText={(a) => {
              const d = remainingDays(a.deleted_at);
              return d <= 0 ? "今天到期" : `剩 ${d} 天`;
            }}
          />
        )}
      </div>

      {selectedIds.size > 0 && (
        <div className="absolute bottom-5 left-1/2 z-20 flex -translate-x-1/2 items-center gap-1 whitespace-nowrap rounded-full border border-black/[0.06] bg-white/85 py-1.5 pl-4 pr-2 shadow-[0_8px_32px_rgba(0,0,0,0.16)] backdrop-blur-xl">
          <span className="mr-1 text-[13px] tabular-nums text-[#86868B]">已选 {selectedIds.size} 项</span>
          <Button size="sm" disabled={busy} onClick={restore}>恢复</Button>
          <Button size="sm" variant="destructive" disabled={busy} onClick={() => setConfirmPermanent(true)}>
            彻底删除
          </Button>
          <button
            onClick={() => setSelectedIds(new Set())}
            className="ml-1 rounded-full px-2.5 py-1 text-[13px] text-[#86868B] transition hover:bg-black/[0.05] hover:text-[#1D1D1F]"
          >
            取消
          </button>
        </div>
      )}

      <ConfirmDialog
        open={confirmPermanent}
        title="彻底删除"
        message={`确定彻底删除选中的 ${selectedIds.size} 个文件吗？文件将被移入系统回收站，PicNest 中的标签、评分和收藏记录也会随之移除。此操作不能在 PicNest 内恢复。`}
        confirmLabel="彻底删除"
        destructive
        busy={busy}
        onCancel={() => setConfirmPermanent(false)}
        onConfirm={permanent}
      />
      <ConfirmDialog
        open={confirmEmpty}
        title="清空最近删除"
        message={`确定清空最近删除中的全部 ${total} 个文件吗？文件将被移入系统回收站，PicNest 中的标签、评分和收藏记录也会随之移除。此操作不能在 PicNest 内恢复。`}
        confirmLabel="清空"
        destructive
        busy={busy}
        onCancel={() => setConfirmEmpty(false)}
        onConfirm={emptyAll}
      />
    </div>
  );
}
