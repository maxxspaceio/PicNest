import React, { useEffect, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, type Album, type Asset, type Tag } from "../lib/api";
import {
  fieldMap,
  groupRestorePlan,
  newlyAdded,
  restorePlan,
  snapshotAssetFields,
  snapshotPriorAlbumMembers,
  snapshotPriorTagMembership,
  tagPairsToRemove,
  type SnapshotDeps,
} from "../lib/undo";
import { Button, ConfirmDialog, Dialog, Input } from "./ui";
import EditDialog from "./EditDialog";
import ExportDialog from "./ExportDialog";

const snapshotDeps: SnapshotDeps = {
  listAssetIds: api.listAssetIds,
  listAssetTags: api.listAssetTags,
  getAsset: api.getAsset,
};

/** 目标是否在某个库文件夹内（含其子目录）；Windows 路径大小写/斜杠不敏感。 */
export function isWithinLibrary(dest: string, folders: string[]): boolean {
  const norm = (s: string) => s.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  const d = norm(dest);
  return folders.some((f) => {
    const base = norm(f);
    return d === base || d.startsWith(base + "/");
  });
}

export default function BatchBar({
  count,
  ids,
  tags,
  loadedItems,
  onDone,
  onClear,
  onError,
  personContext,
  albums,
  albumContext,
  onUndoable,
  onNotice,
  hiddenContext,
  petsContext,
  screenshotsContext,
  onSlideshow,
}: {
  count: number;
  ids: number[];
  tags: Tag[];
  /** 当前已加载窗口的素材，用于撤销快照时免查已加载项的操作前状态。 */
  loadedItems?: Asset[];
  onDone: () => void;
  onClear: () => void;
  onError: (msg: string) => void;
  personContext?: { personId: number; personName: string } | null;
  albums?: Album[];
  albumContext?: { albumId: number; albumName: string } | null;
  onUndoable?: (label: string, undo: () => Promise<void>) => void;
  onNotice?: (msg: string) => void;
  hiddenContext?: boolean;
  petsContext?: boolean;
  screenshotsContext?: boolean;
  onSlideshow?: (ids: number[]) => void;
}) {
  const [tagOpen, setTagOpen] = useState(false);
  const [renameOpen, setRenameOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [selectedTagIds, setSelectedTagIds] = useState<number[]>([]);
  const [pattern, setPattern] = useState("{date}_{name}_{n}");
  const [busy, setBusy] = useState(false);
  const [moveDest, setMoveDest] = useState<string | null>(null);
  const [moveDestInLibrary, setMoveDestInLibrary] = useState(true);
  const [addDestToLibrary, setAddDestToLibrary] = useState(true);
  const [xmpOpen, setXmpOpen] = useState(false);
  const [removePersonOpen, setRemovePersonOpen] = useState(false);
  const [albumOpen, setAlbumOpen] = useState(false);
  const [newAlbumName, setNewAlbumName] = useState("");
  const [newTagName, setNewTagName] = useState("");
  const [extraTags, setExtraTags] = useState<Tag[]>([]);
  const [removeAlbumOpen, setRemoveAlbumOpen] = useState(false);
  const [dateOpen, setDateOpen] = useState(false);
  const [dateInput, setDateInput] = useState("");
  const [editOpen, setEditOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!moreOpen) return;
    moreRef.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
    const onDown = (e: PointerEvent) => {
      if (moreRef.current && !moreRef.current.contains(e.target as Node)) setMoreOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setMoreOpen(false);
        moreRef.current?.querySelector<HTMLElement>("button")?.focus();
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const items = Array.from(moreRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []);
        if (!items.length) return;
        e.preventDefault();
        const i = items.indexOf(document.activeElement as HTMLElement);
        const next = e.key === "ArrowDown" ? (i + 1) % items.length : (i - 1 + items.length) % items.length;
        items[next].focus();
      } else if (["Delete", "Backspace"].includes(e.key) || /^[1-5fF]$/.test(e.key)) {
        // 菜单打开时网格快捷键不穿透
        e.stopPropagation();
      }
    };
    window.addEventListener("pointerdown", onDown);
    window.addEventListener("keydown", onKey, true);
    return () => { window.removeEventListener("pointerdown", onDown); window.removeEventListener("keydown", onKey, true); };
  }, [moreOpen]);

  const loadedMap = () => new Map((loadedItems ?? []).map((a) => [a.id, a]));

  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
      onDone();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <div className="absolute bottom-5 left-1/2 z-20 flex w-max max-w-[calc(100%-2rem)] -translate-x-1/2 items-center justify-start gap-1 overflow-x-auto rounded-full border border-black/[0.06] bg-white/85 py-1.5 pl-4 pr-2 shadow-[0_8px_32px_rgba(0,0,0,0.16)] backdrop-blur-xl [&>button]:shrink-0">
        <span className="shrink-0 text-[13px] tabular-nums text-[#86868B]">{busy ? `处理中…（已选 ${count} 项）` : `已选 ${count} 项`}</span>
        <button onClick={onClear} title="清除选择（Esc）" className="mr-1 shrink-0 rounded-full px-2 py-1 text-[13px] text-[#86868B] transition hover:bg-black/[0.05] hover:text-[#1D1D1F]">清除选择</button>
        <span className="mx-0.5 h-5 w-px shrink-0 bg-black/[0.08]" aria-hidden="true" />
        {(() => {
          // 已加载选中项全部收藏时按钮为「取消收藏」（收藏视图全选场景），
          // 混合/未收藏时统一收藏；均可撤销。
          const known = (loadedItems ?? []).filter((a) => ids.includes(a.id));
          const allFav = known.length > 0 && known.every((a) => a.favorite);
          const target = !allFav;
          return (
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              title={target ? "将选中项全部设为收藏（可撤销）" : "取消选中项的收藏（可撤销）"}
              onClick={() =>
                run(async () => {
                  const targetIds = [...ids];
                  const prior = fieldMap(
                    await snapshotAssetFields(snapshotDeps, targetIds, loadedMap(), ["favorite"]),
                    "favorite",
                  );
                  for (const id of targetIds) await api.setFavorite(id, target);
                  onUndoable?.(target ? `已收藏 ${targetIds.length} 项` : `已取消收藏 ${targetIds.length} 项`, async () => {
                    for (const [value, groupIds] of groupRestorePlan(restorePlan(targetIds, prior, target))) {
                      for (const id of groupIds) await api.setFavorite(id, value);
                    }
                  });
                })
              }
            >
              {target ? "收藏" : "取消收藏"}
            </Button>
          );
        })()}
        <Button size="sm" variant="outline" onClick={() => setTagOpen(true)} disabled={busy}>
          打标签
        </Button>
        <Button size="sm" variant="outline" onClick={() => setAlbumOpen(true)} disabled={busy}>
          加入相簿
        </Button>
        <Button size="sm" variant="outline" onClick={() => setExportOpen(true)} disabled={busy}>
          导出
        </Button>
        {onSlideshow && (
          <Button size="sm" variant="outline" onClick={() => onSlideshow(ids)} disabled={busy}>
            幻灯片
          </Button>
        )}
        <div ref={moreRef} className="relative shrink-0">
          <Button size="sm" variant="outline" disabled={busy} aria-haspopup="menu" aria-expanded={moreOpen} onClick={() => setMoreOpen((v) => !v)}>
            更多
          </Button>
          {moreOpen && (
            <div role="menu" className="absolute bottom-[calc(100%+8px)] right-0 z-30 w-52 overflow-hidden rounded-xl border border-black/[0.06] bg-white py-1 shadow-[0_16px_48px_rgba(0,0,0,0.22)] backdrop-blur-xl">
              {([
                { label: "批量编辑", run: () => setEditOpen(true) },
                { label: "改拍摄日期", run: () => setDateOpen(true) },
                { label: hiddenContext ? "取消隐藏" : "隐藏", run: () => run(async () => {
                    const targetIds = [...ids];
                    const toHidden = !hiddenContext;
                    const prior = fieldMap(
                      await snapshotAssetFields(snapshotDeps, targetIds, loadedMap(), ["hidden"]),
                      "hidden",
                    );
                    await api.setHidden(targetIds, toHidden);
                    onUndoable?.(hiddenContext ? `已取消隐藏 ${targetIds.length} 项` : `已隐藏 ${targetIds.length} 项`, async () => {
                      for (const [value, groupIds] of groupRestorePlan(restorePlan(targetIds, prior, toHidden))) {
                        await api.setHidden(groupIds, value);
                      }
                    });
                  }) },
                { label: petsContext ? "移出宠物" : "加入宠物", run: () => run(async () => { await api.setPetMembership(ids, !petsContext); }) },
                { label: screenshotsContext ? "不是截屏（移出）" : "标记为截屏", run: () => run(async () => { await api.setScreenshotMembership(ids, !screenshotsContext); }) },
                ...(albumContext ? [{ label: "从相簿移除", run: () => setRemoveAlbumOpen(true) }] : []),
                ...(personContext ? [{ label: "从此人物移除", run: () => setRemovePersonOpen(true) }] : []),
              ] as { label: string; run: () => void }[]).map((item) => (
                <button key={item.label} role="menuitem" className="block w-full px-3.5 py-1.5 text-left text-[13px] transition hover:bg-black/[0.05]" onClick={() => { setMoreOpen(false); item.run(); }}>
                  {item.label}
                </button>
              ))}
              <div className="my-1 border-t border-black/[0.06]" />
              <p className="px-3.5 pb-0.5 pt-1 text-[11px] text-[#86868B]">真实文件操作</p>
              {([
                { label: "移动到文件夹…", run: async () => {
                    const dest = await openDialog({ directory: true, multiple: false, title: "选择目标文件夹" });
                    if (!dest || Array.isArray(dest)) return;
                    let inLibrary = true;
                    try { inLibrary = isWithinLibrary(dest, await api.getFolders()); } catch { inLibrary = true; }
                    setMoveDestInLibrary(inLibrary);
                    setAddDestToLibrary(true);
                    setMoveDest(dest);
                  } },
                { label: "批量重命名…", run: () => setRenameOpen(true) },
                { label: "写回 XMP sidecar", run: () => setXmpOpen(true) },
              ] as { label: string; run: () => void }[]).map((item) => (
                <button key={item.label} role="menuitem" className="block w-full px-3.5 py-1.5 text-left text-[13px] transition hover:bg-black/[0.05]" onClick={() => { setMoreOpen(false); item.run(); }}>
                  {item.label}
                </button>
              ))}
            </div>
          )}
        </div>
        <span className="mx-0.5 h-5 w-px shrink-0 bg-black/[0.08]" aria-hidden="true" />
        <Button size="sm" variant="destructive" onClick={() => setDeleteOpen(true)} disabled={busy}>
          删除
        </Button>
      </div>

      <Dialog open={tagOpen} onClose={() => { setTagOpen(false); setSelectedTagIds([]); }} title="批量打标签" closable={!busy}>
        <p className="mb-3 text-[13px] text-[#86868B]">将以下标签添加到全部 {count} 个选中项：</p>
        <div className="mb-4 flex flex-wrap gap-2">
          {tags.length === 0 && extraTags.length === 0 && <span className="text-[13px] text-[#86868B]">暂无标签，在下方新建。</span>}
          {[...tags, ...extraTags.filter((t) => !tags.some((x) => x.id === t.id))].map((t) => {
            const on = selectedTagIds.includes(t.id);
            return (
              <button
                key={t.id}
                type="button"
                onClick={() =>
                  setSelectedTagIds((prev) =>
                    on ? prev.filter((x) => x !== t.id) : [...prev, t.id],
                  )
                }
                aria-pressed={on}
                className={`rounded-full px-3 py-1 text-[13px] transition ${on ? "bg-[#0066D6] text-white" : "bg-black/[0.06] text-[#1D1D1F] hover:bg-black/[0.09]"}`}
              >
                {t.name}
              </button>
            );
          })}
        </div>
        <div className="mb-4 flex gap-2 border-t border-black/[0.06] pt-3">
          <Input className="flex-1" value={newTagName} onChange={(e) => setNewTagName(e.target.value)} placeholder="新建标签名称" aria-label="新建标签名称" />
          <Button variant="outline" disabled={!newTagName.trim() || busy} title={!newTagName.trim() ? "先输入标签名" : undefined}
            onClick={async () => {
              const name = newTagName.trim();
              const existing = [...tags, ...extraTags].find((t) => t.name === name);
              try {
                const tag = existing ?? (await api.createTag(name, "indigo"));
                if (!existing) setExtraTags((prev) => [...prev, tag]);
                setSelectedTagIds((prev) => [...new Set([...prev, tag.id])]);
                setNewTagName("");
              } catch (e) { onError(`新建标签失败：${String(e)}`); }
            }}>
            新建并选中
          </Button>
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="outline" disabled={busy} onClick={() => { setTagOpen(false); setSelectedTagIds([]); }}>取消</Button>
          <Button
            disabled={selectedTagIds.length === 0 || busy}
            title={selectedTagIds.length === 0 ? "先选择或新建标签" : undefined}
            onClick={() =>
              run(async () => {
                const tagIds = [...selectedTagIds];
                const targetIds = [...ids];
                // 先快照已有标签关联，撤销只移除本次新增的
                const priorByTag = await snapshotPriorTagMembership(snapshotDeps, targetIds, tagIds);
                await api.batchTag(targetIds, tagIds);
                onUndoable?.(`已打标签 ${targetIds.length} 项`, async () => {
                  for (const pair of tagPairsToRemove(targetIds, tagIds, priorByTag)) {
                    await api.removeTagFromAsset(pair.assetId, pair.tagId);
                  }
                });
                setTagOpen(false);
                setSelectedTagIds([]);
              })
            }
          >
            确认打标签
          </Button>
        </div>
      </Dialog>

      <Dialog open={albumOpen} onClose={() => setAlbumOpen(false)} title="加入相簿" closable={!busy}>
        <p className="mb-3 text-[13px] text-[#86868B]">将选中的 {count} 项加入相簿（不移动真实文件，一张照片可进多个相簿）：</p>
        <div className="mb-4 space-y-1">
          {(albums ?? []).length === 0 && <span className="text-[13px] text-[#86868B]">暂无相簿，在下方新建。</span>}
          {(albums ?? []).map((a) => (
            <button
              key={a.id}
              type="button"
              disabled={busy}
              onClick={() => run(async () => {
                const targetIds = [...ids];
                const priorMembers = await snapshotPriorAlbumMembers(snapshotDeps, targetIds, a.id);
                await api.addToAlbum(a.id, targetIds);
                const added = newlyAdded(targetIds, priorMembers);
                onUndoable?.(`已加入相簿「${a.name}」`, async () => {
                  if (added.length) await api.removeFromAlbum(a.id, added);
                });
                setAlbumOpen(false);
              })}
              className="flex w-full items-center justify-between rounded-lg px-3 py-2 text-left text-[13px] transition hover:bg-black/[0.05]"
            >
              <span className="truncate">{a.name}</span>
              <span className="text-xs tabular-nums text-[#86868B]">{a.asset_count} 项</span>
            </button>
          ))}
        </div>
        <div className="flex gap-2 border-t border-black/[0.06] pt-3">
          <Input className="flex-1" value={newAlbumName} onChange={(e) => setNewAlbumName(e.target.value)} placeholder="新建相簿名称" />
          <Button
            disabled={!newAlbumName.trim() || busy}
            onClick={() => run(async () => {
              const album = await api.createAlbum(newAlbumName.trim());
              const targetIds = [...ids];
              await api.addToAlbum(album.id, targetIds);
              onUndoable?.(`已加入相簿「${album.name}」`, async () => { await api.removeFromAlbum(album.id, targetIds); });
              setNewAlbumName("");
              setAlbumOpen(false);
            })}
          >
            新建并加入
          </Button>
        </div>
      </Dialog>

      <ConfirmDialog
        open={removeAlbumOpen}
        title="从相簿移除"
        message={<>确定将选中的 <b>{count}</b> 项从相簿「{albumContext?.albumName}」中移除吗？只解除相簿关联，不会删除照片文件，照片仍在图库中。</>}
        confirmLabel="移除"
        destructive
        busy={busy}
        onCancel={() => setRemoveAlbumOpen(false)}
        onConfirm={() => run(async () => {
          if (!albumContext) return;
          const targetIds = [...ids];
          const priorMembers = await snapshotPriorAlbumMembers(snapshotDeps, targetIds, albumContext.albumId);
          await api.removeFromAlbum(albumContext.albumId, targetIds);
          const removed = targetIds.filter((id) => priorMembers.has(id));
          onUndoable?.(`已从相簿「${albumContext.albumName}」移除`, async () => {
            if (removed.length) await api.addToAlbum(albumContext.albumId, removed);
          });
          setRemoveAlbumOpen(false);
        })}
      />

      <Dialog open={renameOpen} onClose={() => setRenameOpen(false)} title="批量重命名" closable={!busy}>
        <p className="mb-2 text-[13px] text-[#86868B]">
          将重命名选中的 {count} 个真实文件（不是只改库记录）。占位符：{"{n}"} 序号、{"{name}"} 原名、{"{date}"} 拍摄日期。预览：{pattern.split("{n}").join("1").split("{name}").join("原文件名").split("{date}").join("20261210")}
        </p>
        <Input className="w-full" value={pattern} onChange={(e) => setPattern(e.target.value)} placeholder="{date}_{name}_{n}" />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setRenameOpen(false)}>取消</Button>
          <Button
            disabled={!pattern.trim() || busy}
            onClick={() =>
              run(async () => {
                const r = await api.batchRename(ids, pattern);
                if (r.errors.length > 0) onError(`重命名部分失败：${r.errors.join("; ")}`);
                setRenameOpen(false);
              })
            }
          >
            确认重命名
          </Button>
        </div>
      </Dialog>

      <Dialog open={dateOpen} onClose={() => setDateOpen(false)} title="批量修改拍摄日期" closable={!busy}>
        <p className="mb-3 text-[13px] text-[#86868B]">
          将选中的 {count} 项拍摄日期统一改为下方时间。只改库记录，不动原文件 EXIF；时间分组会随之变化。
        </p>
        <Input type="datetime-local" className="w-full" value={dateInput} onChange={(e) => setDateInput(e.target.value)} />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setDateOpen(false)}>取消</Button>
          <Button
            disabled={!dateInput || busy}
            onClick={() =>
              run(async () => {
                const targetIds = [...ids];
                const prev = new Map<number, string | null>();
                for (const id of targetIds) {
                  try { prev.set(id, (await api.getAsset(id)).taken_at); } catch { /* 忽略 */ }
                }
                await api.setTakenAt(targetIds, dateInput);
                onUndoable?.(`已修改 ${targetIds.length} 项拍摄日期`, async () => {
                  for (const [id, taken] of prev) await api.setTakenAt([id], taken);
                });
                setDateOpen(false);
              })
            }
          >
            确认修改
          </Button>
        </div>
      </Dialog>

      <Dialog open={deleteOpen} onClose={() => setDeleteOpen(false)} title="删除选中项" closable={!busy}>
        <p className="text-[13px]">
          确定删除选中的 <b>{count}</b> 个文件吗？
        </p>
        <p className="mt-2 text-[13px] text-[#86868B]">
          文件将移入「最近删除」，30 天内可恢复，标签、评分和收藏都会保留；原文件不会被移动。超过 30 天后将自动移入系统回收站。
        </p>
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setDeleteOpen(false)}>取消</Button>
          <Button
            variant="destructive"
            disabled={busy}
            onClick={() =>
              run(async () => {
                const targetIds = [...ids];
                const r = await api.batchDelete(targetIds);
                if (r.errors.length > 0) onError(`删除部分失败：${r.errors.join("; ")}`);
                onUndoable?.(`已移入最近删除 ${targetIds.length} 项`, async () => { await api.restoreDeleted(targetIds); });
                setDeleteOpen(false);
              })
            }
          >
            移入最近删除
          </Button>
        </div>
      </Dialog>

      <ConfirmDialog
        open={removePersonOpen}
        title="从此人物移除"
        message={<>确定将选中的 <b>{count}</b> 张照片从「{personContext?.personName}」中移除吗？只解除人物关联，不会删除照片文件；之后重新运行人脸检测也不会自动加回此人物。</>}
        confirmLabel="移除"
        destructive
        busy={busy}
        onCancel={() => setRemovePersonOpen(false)}
        onConfirm={() => run(async () => {
          if (!personContext) return;
          const r = await api.removeFromPerson(personContext.personId, ids);
          if (r.errors.length > 0) onError(`移除部分失败：${r.errors.join("; ")}`);
          setRemovePersonOpen(false);
        })}
      />
      <ConfirmDialog
        open={moveDest !== null}
        title="移动选中项"
        message={
          <>
            <p>确定将选中的 <b>{count}</b> 个真实文件移动到「{moveDest}」吗？文件路径会改变；如需撤销，需手动移回原文件夹。同名文件不会被覆盖，会逐个报错跳过。</p>
            {!moveDestInLibrary && (
              <div className="mt-3 rounded-[10px] bg-[#F5F5F7] p-3">
                <p className="text-[#86868B]">该文件夹不在库文件夹内：移动后素材仍会显示，但之后往该文件夹添加的文件不会自动导入，外部改名或删除应用也感知不到。</p>
                <label className="mt-2 flex cursor-pointer items-center gap-2">
                  <input
                    type="checkbox"
                    checked={addDestToLibrary}
                    onChange={(e) => setAddDestToLibrary(e.target.checked)}
                    className="h-4 w-4 accent-[#007AFF]"
                  />
                  <span>同时添加到库文件夹并监听</span>
                </label>
              </div>
            )}
          </>
        }
        confirmLabel="移动"
        busy={busy}
        onCancel={() => setMoveDest(null)}
        onConfirm={() => run(async () => {
          if (!moveDest) return;
          const targetIds = [...ids];
          const originals = new Map<number, string>();
          for (const id of targetIds) {
            try { originals.set(id, (await api.getAsset(id)).path); } catch { /* 忽略单项 */ }
          }
          const r = await api.batchMove(targetIds, moveDest);
          // 只撤销真正移动成功的（部分失败的原地不动，移回会自冲突）
          const movedIds: number[] = [];
          for (const [id, path] of originals) {
            try {
              if ((await api.getAsset(id)).path !== path) movedIds.push(id);
            } catch {
              movedIds.push(id);
            }
          }
          onUndoable?.(`已移动 ${targetIds.length} 项`, async () => {
            const byDir = new Map<string, number[]>();
            for (const id of movedIds) {
              const dir = (originals.get(id) as string).replace(/[/\\][^/\\]*$/, "");
              byDir.set(dir, [...(byDir.get(dir) ?? []), id]);
            }
            for (const [dir, dirIds] of byDir) await api.batchMove(dirIds, dir);
          });
          if (r.errors.length > 0) onError(`移动部分失败：${r.errors.join("; ")}`);
          if (!moveDestInLibrary && addDestToLibrary) {
            try { await api.addFolder(moveDest); }
            catch (e) { onError(`已移动，但添加到库文件夹失败：${String(e)}`); }
          }
          setMoveDest(null);
        })}
      />
      {editOpen && (
        <EditDialog
          asset={(loadedItems ?? []).find((a) => ids.includes(a.id) && a.kind === "image") ?? null}
          ids={ids}
          onClose={() => setEditOpen(false)}
          onSaved={() => { setEditOpen(false); onDone(); }}
          onError={onError}
        />
      )}
      {exportOpen && (
        <ExportDialog
          ids={ids}
          hasVideo={(loadedItems ?? []).some((a) => ids.includes(a.id) && a.kind === "video")}
          includeHidden={!!hiddenContext}
          onClose={() => setExportOpen(false)}
          onError={onError}
        />
      )}
      <ConfirmDialog
        open={xmpOpen}
        title="写回 XMP"
        message={<>确定为选中的 <b>{count}</b> 个文件写回 XMP sidecar 吗？将在原文件旁生成或覆盖同名 .xmp 文件，原照片/视频本身不会被修改。</>}
        confirmLabel="写回 XMP"
        busy={busy}
        onCancel={() => setXmpOpen(false)}
        onConfirm={() => run(async () => {
          const r = await api.writeXmp(ids);
          if (r.errors.length > 0) onError(`写 XMP 部分失败：${r.errors.join("; ")}`);
          else onNotice?.(`已为 ${ids.length} 项写回 XMP sidecar`);
          setXmpOpen(false);
        })}
      />
    </>
  );
}
