import React, { useEffect, useState } from "react";
import { api, formatSize, thumbUrl, type Asset, type DuplicateGroup } from "../lib/api";
import { Button, Dialog, Spinner } from "./ui";

export default function DuplicatesView({ onError }: { onError: (msg: string) => void }) {
  const [groups, setGroups] = useState<DuplicateGroup[]>([]);
  const [assetsById, setAssetsById] = useState<Map<number, Asset>>(new Map());
  const [loading, setLoading] = useState(true);
  const [keepMap, setKeepMap] = useState<Record<string, number>>({});
  const [confirmGroup, setConfirmGroup] = useState<DuplicateGroup | null>(null);
  const [busy, setBusy] = useState(false);

  const load = async () => {
    setLoading(true);
    try {
      const gs = await api.findDuplicates();
      setGroups(gs);
      const allIds = [...new Set(gs.flatMap((g) => g.asset_ids))];
      const map = new Map<number, Asset>();
      for (const id of allIds) {
        try {
          map.set(id, await api.getAsset(id));
        } catch {
          // skip assets that can no longer be read
        }
      }
      setAssetsById(map);
      const initial: Record<string, number> = {};
      for (const g of gs) initial[g.group_id] = g.asset_ids[0];
      setKeepMap(initial);
    } catch (e) {
      if (!String(e).includes("已取消")) onError(`查找重复失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const deleteRest = async (group: DuplicateGroup) => {
    const keep = keepMap[group.group_id];
    const toDelete = group.asset_ids.filter((id) => id !== keep);
    if (toDelete.length === 0) return;
    setBusy(true);
    try {
      const r = await api.batchDelete(toDelete);
      if (r.errors.length > 0) onError(`删除部分失败：${r.errors.join("; ")}`);
      setConfirmGroup(null);
      await load();
    } catch (e) {
      onError(`删除重复项失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  if (loading) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3">
        <Spinner label="正在查找重复（SHA256 精确 + pHash 近似）…" />
        <Button variant="outline" size="sm" onClick={async () => {
          try { await api.cancelTask("duplicates"); }
          catch (e) { onError(`取消查找重复失败：${String(e)}`); }
        }}>取消</Button>
      </div>
    );
  }

  if (groups.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 bg-white text-[#86868B]">
        <p className="text-[15px] font-medium text-[#1D1D1F]">未发现重复文件</p>
        <Button variant="outline" size="sm" onClick={load}>重新扫描</Button>
      </div>
    );
  }

  return (
    <div className="h-full overflow-y-auto bg-[#F5F5F7] px-6 py-5">
      <div className="mb-5 flex items-end justify-between">
        <div><h2 className="text-[22px] font-semibold tracking-tight">重复文件</h2><p className="mt-0.5 text-xs tabular-nums text-[#86868B]">{groups.length} 组</p></div>
        <Button variant="outline" size="sm" onClick={load}>重新扫描</Button>
      </div>
      <div className="space-y-3">
        {groups.map((g) => (
          <section key={g.group_id} className="rounded-[10px] bg-white p-4">
            <div className="mb-2 flex items-center justify-between">
              <p className="text-[13px] font-medium">
                {g.kind === "exact" ? "精确重复" : "近似重复"} · 相似度{" "}
                {Math.round(g.similarity * 100)}% · {g.asset_ids.length} 个文件
              </p>
              <Button
                size="sm"
                variant="destructive"
                disabled={busy}
                onClick={() => setConfirmGroup(g)}
              >
                删除其余
              </Button>
            </div>
            <div className="grid max-w-[760px] grid-cols-2 gap-[3px] sm:grid-cols-3">
              {g.asset_ids.map((id) => {
                const a = assetsById.get(id);
                if (!a) return null;
                const keep = keepMap[g.group_id] === id;
                const url = thumbUrl(a);
                return (
                  <div
                    key={id}
                    onClick={() => setKeepMap((m) => ({ ...m, [g.group_id]: id }))}
                    className={`group cursor-pointer overflow-hidden bg-white transition duration-150 ${keep ? "shadow-[inset_0_0_0_3px_#007AFF]" : ""}`}
                    title={a.path}
                  >
                    <div className="relative aspect-square bg-[#F5F5F7]">
                      {url && <img src={url} alt={a.filename} className="h-full w-full object-cover" loading="lazy" />}
                      {keep && (
                        <span className="absolute left-1.5 top-1.5 rounded-full bg-[#007AFF] px-2 py-px text-[11px] text-white">
                          保留
                        </span>
                      )}
                    </div>
                    <div className="px-1 pb-1 pt-2 text-xs">
                      <p className="truncate font-medium">{a.filename}</p>
                      <p className="tabular-nums text-[#86868B]">
                        {formatSize(a.size)} · {a.width}×{a.height}
                      </p>
                    </div>
                  </div>
                );
              })}
            </div>
            <p className="mt-2.5 text-xs text-[#86868B]">点击一张设为保留，其余将移入「最近删除」，30 天内可恢复。</p>
          </section>
        ))}
      </div>

      <Dialog
        open={confirmGroup !== null}
        onClose={() => setConfirmGroup(null)}
        title="删除重复项（保留一张）"
      >
        {confirmGroup && (
          <>
            <p className="text-[13px]">
              将保留 <b>{assetsById.get(keepMap[confirmGroup.group_id])?.filename ?? ""}</b>，
              其余 {confirmGroup.asset_ids.length - 1} 个文件将移入「最近删除」，30 天内可恢复，标签、评分和收藏都会保留；原文件不会被移动。
            </p>
            <div className="mt-4 flex justify-end gap-2">
              <Button variant="outline" onClick={() => setConfirmGroup(null)}>取消</Button>
              <Button variant="destructive" disabled={busy} onClick={() => deleteRest(confirmGroup)}>
                移入最近删除
              </Button>
            </div>
          </>
        )}
      </Dialog>
    </div>
  );
}
