import React, { useEffect, useState } from "react";
import { api, formatDate, formatSize, thumbUrl, type Asset, type DuplicateGroup } from "../lib/api";
import { Button, ConfirmDialog, Dialog, Spinner } from "./ui";

export default function DuplicatesView({ onError, onChanged }: { onError: (msg: string) => void; onChanged?: () => void }) {
  const [groups, setGroups] = useState<DuplicateGroup[]>([]);
  const [assetsById, setAssetsById] = useState<Map<number, Asset>>(new Map());
  const [loading, setLoading] = useState(true);
  const [keepMap, setKeepMap] = useState<Record<string, number>>({});
  const [confirmGroup, setConfirmGroup] = useState<DuplicateGroup | null>(null);
  const [busy, setBusy] = useState(false);
  const [reasons, setReasons] = useState<Map<number, string[]>>(new Map());
  const [recommended, setRecommended] = useState<Map<string, number>>(new Map());
  const [lastMerge, setLastMerge] = useState<{ keepName: string; mergedIds: number[] } | null>(null);
  const [mergeAllOpen, setMergeAllOpen] = useState(false);

  const load = async (silent = false) => {
    if (!silent) setLoading(true);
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
      // 推荐保留最清晰一张（分辨率/文件大小/EXIF 完整度评分）
      const initial: Record<string, number> = {};
      const reasonMap = new Map<number, string[]>();
      const recMap = new Map<string, number>();
      for (const g of gs) {
        initial[g.group_id] = g.asset_ids[0];
        try {
          const rec = await api.duplicateRecommendation(g.asset_ids);
          // 推荐结果异常（keep 不在本组）时回退第一张，绝不出现全组都标删除
          if (g.asset_ids.includes(rec.keep_id)) {
            initial[g.group_id] = rec.keep_id;
            recMap.set(g.group_id, rec.keep_id);
          }
          for (const sc of rec.scores ?? []) reasonMap.set(sc.id, sc.reasons);
        } catch { /* 推荐失败回退第一张，仍可手动选 */ }
      }
      if (silent) onChanged?.();
      setKeepMap(initial);
      setReasons(reasonMap);
      setRecommended(recMap);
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
      // 合并：相簿/收藏/标签/评分(最高)/说明(拼接去重)/颜色汇到保留项，
      // 其余进最近删除；后端校验禁止删全部副本。
      const r = await api.mergeDuplicates(keep, toDelete);
      if (r.errors.length > 0) onError(`合并部分失败：${r.errors.join("; ")}`);
      setLastMerge({ keepName: assetsById.get(keep)?.filename ?? `#${keep}`, mergedIds: toDelete });
      setConfirmGroup(null);
      await load(true);
    } catch (e) {
      onError(`合并重复项失败：${String(e)}`);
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
        <Button variant="outline" size="sm" disabled={busy} title={busy ? "合并进行中，完成后可重新扫描" : undefined} onClick={() => void load()}>重新扫描</Button>
      </div>
    );
  }

  return (
    <div className="h-full overflow-y-auto bg-[#F5F5F7] px-6 py-5">
      <div className="mb-5 flex items-end justify-between">
        <div><h2 className="text-[22px] font-semibold tracking-tight">重复文件</h2><p className="mt-0.5 text-xs tabular-nums text-[#86868B]">{groups.length} 组 · 全部按推荐合并预计释放 {formatSize(groups.reduce((sum, g) => sum + g.asset_ids.filter((id) => id !== keepMap[g.group_id]).reduce((n, id) => n + (assetsById.get(id)?.size ?? 0), 0), 0))}（副本进最近删除，30 天后才真正释放）</p></div>
        <div className="flex gap-2">
          <Button size="sm" disabled={busy} onClick={() => setMergeAllOpen(true)}>全部按推荐合并</Button>
          <Button variant="outline" size="sm" disabled={busy} title={busy ? "合并进行中，完成后可重新扫描" : undefined} onClick={() => void load()}>重新扫描</Button>
        </div>
      </div>
      {lastMerge && (
        <div className="mb-3 flex items-center gap-3 rounded-[10px] bg-[#E8F5E9] px-4 py-2.5 text-[13px]">
          <span className="min-w-0 flex-1 truncate">
            已合并到「{lastMerge.keepName}」，{lastMerge.mergedIds.length} 个副本已移入最近删除（元数据已汇到保留项）。
          </span>
          <Button size="sm" variant="outline" disabled={busy} onClick={async () => {
            setBusy(true);
            try {
              await api.restoreDeleted(lastMerge.mergedIds);
              setLastMerge(null);
              await load(true);
            } catch (e) { onError(`撤销合并失败：${String(e)}`); }
            finally { setBusy(false); }
          }}>撤销（恢复副本）</Button>
          <Button size="sm" variant="ghost" onClick={() => setLastMerge(null)}>知道了</Button>
        </div>
      )}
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
                合并并删除其余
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
                    role="radio"
                    aria-checked={keep}
                    aria-label={`保留 ${a.filename}`}
                    tabIndex={0}
                    onClick={() => setKeepMap((m) => ({ ...m, [g.group_id]: id }))}
                    onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); setKeepMap((m) => ({ ...m, [g.group_id]: id })); } }}
                    className="group relative cursor-pointer overflow-hidden bg-white transition duration-150"
                    title={a.path}
                  >
                    {keep && <span className="pointer-events-none absolute inset-0 z-10 shadow-[inset_0_0_0_3px_#007AFF]" />}
                    <div className="relative aspect-square bg-[#F5F5F7]">
                      {url && <img src={url} alt={a.filename} className={`h-full w-full object-cover transition duration-150 ${keep ? "" : "opacity-60"}`} loading="lazy" />}
                      {keep ? (
                        <span className="absolute left-1.5 top-1.5 rounded-full bg-[#007AFF] px-2 py-px text-[11px] text-white">
                          {recommended.get(g.group_id) === id ? "推荐保留" : "保留"}
                        </span>
                      ) : (
                        <span className="absolute left-1.5 top-1.5 rounded-full bg-black/55 px-2 py-px text-[11px] text-white backdrop-blur-sm">
                          将移入最近删除
                        </span>
                      )}
                    </div>
                    <div className="px-1 pb-1 pt-2 text-xs">
                      <p className="truncate font-medium">{a.filename}</p>
                      <p className="truncate text-[11px] text-[#86868B]" title={a.path}>{a.path}</p>
                      <p className="tabular-nums text-[#86868B]">
                        {formatSize(a.size)} · {a.width}×{a.height} · {formatDate(a.taken_at ?? a.created_at)}
                      </p>
                      {keep && (reasons.get(id)?.length ?? 0) > 0 && (
                        <p className="mt-0.5 text-[11px] leading-4 text-[#007AFF]">
                          推荐理由：{reasons.get(id)!.join(" · ")}
                        </p>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
            <p className="mt-2.5 text-xs text-[#86868B]">默认推荐保留最清晰一张（分辨率/文件大小/EXIF 完整度），点击可改选。合并时其余副本的相簿、收藏、标签、评分（取最高）、说明（拼接去重）、颜色会汇到保留项，其余移入「最近删除」30 天可恢复；不会删除全部副本。</p>
          </section>
        ))}
      </div>

      <ConfirmDialog
        open={mergeAllOpen}
        title="全部按推荐合并"
        message={<>将按当前每组选中的保留项合并全部 <b>{groups.length}</b> 组：其余副本的元数据汇到保留项，副本移入「最近删除」30 天内可恢复，不会删除全部副本。确定继续吗？</>}
        confirmLabel="全部合并"
        destructive
        busy={busy}
        onCancel={() => setMergeAllOpen(false)}
        onConfirm={async () => {
          setBusy(true);
          const merged: number[] = [];
          try {
            for (const g of groups) {
              const keep = keepMap[g.group_id];
              const rest = g.asset_ids.filter((id) => id !== keep);
              if (!keep || rest.length === 0) continue;
              const r = await api.mergeDuplicates(keep, rest);
              if (r.errors.length > 0) onError(`合并部分失败：${r.errors.join("; ")}`);
              merged.push(...rest);
            }
            setLastMerge({ keepName: `${groups.length} 组保留项`, mergedIds: merged });
            setMergeAllOpen(false);
            await load(true);
          } catch (e) {
            onError(`全部合并失败：${String(e)}`);
          } finally { setBusy(false); }
        }}
      />
      <Dialog
        open={confirmGroup !== null}
        onClose={() => setConfirmGroup(null)}
        title="合并重复项（保留一张）"
      >
        {confirmGroup && (
          <>
            <p className="text-[13px]">
              将保留 <b>{assetsById.get(keepMap[confirmGroup.group_id])?.filename ?? ""}</b>，
              其余 {confirmGroup.asset_ids.length - 1} 个副本的相簿、收藏、标签、评分（取最高）、说明（拼接去重）、颜色将汇到保留项，
              副本移入「最近删除」30 天内可恢复（恢复后汇聚的元数据仍保留在保留项上）；原文件不会被移动，也不会删除全部副本。
            </p>
            <div className="mt-4 flex justify-end gap-2">
              <Button variant="outline" onClick={() => setConfirmGroup(null)}>取消</Button>
              <Button variant="destructive" disabled={busy} onClick={() => deleteRest(confirmGroup)}>
                合并 {confirmGroup.asset_ids.length - 1} 个副本
              </Button>
            </div>
          </>
        )}
      </Dialog>
    </div>
  );
}
