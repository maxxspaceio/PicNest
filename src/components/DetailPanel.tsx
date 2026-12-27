import React, { useEffect, useState } from "react";
import { api, formatDate, formatDuration, formatUtcDate, formatSize, thumbUrl, type Album, type Asset, type AssetPerson, type Person, type Tag } from "../lib/api";
import { COLOR_MARKS } from "../lib/color";
import { Badge, Button, ConfirmDialog, Stars } from "./ui";
import { IconHeart, IconSliders, IconX } from "./icons";
import EditDialog from "./EditDialog";
import ExportDialog from "./ExportDialog";

const COLOR_OPTIONS: { value: string | null; label: string; hex: string }[] = [
  { value: null, label: "无", hex: "#FFFFFF" },
  ...COLOR_MARKS,
];

export default function DetailPanel({
  asset,
  tags,
  assetTagIds,
  onClose,
  onChanged,
  onError,
  onAiTagClick,
  variant = "panel",
}: {
  asset: Asset;
  tags: Tag[];
  /** tag ids currently attached to this asset (tracked by App via get_asset refresh) */
  assetTagIds: number[];
  onClose: () => void;
  onChanged: (updated: Asset) => void;
  onError: (msg: string) => void;
  onAiTagClick?: (name: string) => void;
  /** panel=网格右侧栏；viewer=查看器内嵌信息面板（深色毛玻璃、不重复显示预览图） */
  variant?: "panel" | "viewer";
}) {
  const [busy, setBusy] = useState(false);
  const [xmpOpen, setXmpOpen] = useState(false);
  const [xmpDone, setXmpDone] = useState(false);
  const [editOpen, setEditOpen] = useState(false);
  const [restoreOpen, setRestoreOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [assetPersons, setAssetPersons] = useState<AssetPerson[]>([]);
  const [allPersons, setAllPersons] = useState<Person[]>([]);
  const [removeTarget, setRemoveTarget] = useState<AssetPerson | null>(null);
  const [reassign, setReassign] = useState<Record<number, string>>({});
  const [caption, setCaption] = useState(asset.caption ?? "");
  const [captionSaved, setCaptionSaved] = useState(false);
  const [tagsLoaded, setTagsLoaded] = useState(false);
  const [takenAtInput, setTakenAtInput] = useState((asset.taken_at ?? "").slice(0, 16));
  const [newAiTag, setNewAiTag] = useState("");
  const [newTagName, setNewTagName] = useState("");
  const [extraTags, setExtraTags] = useState<Tag[]>([]);
  const [allAlbums, setAllAlbums] = useState<Album[]>([]);
  const [memberAlbumIds, setMemberAlbumIds] = useState<number[]>([]);
  useEffect(() => {
    let cancelled = false;
    Promise.all([api.listAlbums(), api.listAssetAlbums(asset.id)])
      .then(([all, mine]) => { if (!cancelled) { setAllAlbums(all); setMemberAlbumIds(mine.map((a) => a.id)); } })
      .catch(() => { if (!cancelled) { setAllAlbums([]); setMemberAlbumIds([]); } });
    return () => { cancelled = true; };
  }, [asset.id]);
  useEffect(() => {
    setCaption(asset.caption ?? "");
    setTakenAtInput((asset.taken_at ?? "").slice(0, 16));
  }, [asset.id, asset.caption, asset.taken_at]);
  const assetIdRef = React.useRef(asset.id);
  assetIdRef.current = asset.id;
  const loadPersons = async () => {
    const forId = asset.id;
    try {
      const [ap, ps] = await Promise.all([api.listAssetPersons(forId), api.listPersons()]);
      if (assetIdRef.current !== forId) return;
      setAssetPersons(ap);
      setAllPersons(ps);
    } catch { if (assetIdRef.current === forId) setAssetPersons([]); }
  };
  useEffect(() => { setAssetPersons([]); loadPersons(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, [asset.id]);
  // 已挂标签从后端真实读取（list_asset_tags），刷新后也不丢失。
  const [attachedIds, setAttachedIds] = useState<number[]>(assetTagIds);
  useEffect(() => {
    let cancelled = false;
    setTagsLoaded(false);
    setAttachedIds([]);
    api
      .listAssetTags(asset.id)
      .then((ts) => {
        if (!cancelled) { setAttachedIds(ts.map((t) => t.id)); setTagsLoaded(true); }
      })
      .catch(() => {
        if (!cancelled) { setAttachedIds(assetTagIds); setTagsLoaded(true); }
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asset.id]);
  const largeUrl = thumbUrl(asset, true);
  const allTags = [...tags, ...extraTags.filter((t) => !tags.some((x) => x.id === t.id))];
  const attached = allTags.filter((t) => attachedIds.includes(t.id));

  const refresh = async () => {
    const forId = asset.id;
    try {
      const updated = await api.getAsset(forId);
      if (assetIdRef.current === forId) onChanged(updated);
    } catch (e) {
      onError(`刷新详情失败：${String(e)}`);
    }
  };

  const mutate = async (fn: () => Promise<unknown>): Promise<boolean> => {
    if (busy) return false;
    setBusy(true);
    try {
      await fn();
      await refresh();
      return true;
    } catch (e) {
      onError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const exifEntries = Object.entries(asset.exif ?? {});

  return (
    <aside className={variant === "viewer"
      ? "viewer-info flex h-full w-[320px] shrink-0 flex-col overflow-y-auto border-l border-white/10 bg-[#1c1c1e]/85 text-[#f5f5f7] backdrop-blur-2xl"
      : "flex h-full w-[320px] shrink-0 flex-col overflow-y-auto border-l border-black/[0.08] bg-white"}>
      <div className={variant === "viewer"
        ? "sticky top-0 z-10 flex items-center justify-between border-b border-white/10 bg-[#1c1c1e]/70 px-4 py-3 backdrop-blur-xl"
        : "sticky top-0 z-10 flex items-center justify-between border-b border-black/[0.08] bg-white/80 px-4 py-3 backdrop-blur-xl"}>
        <h2 className="truncate text-[13px] font-semibold">信息</h2>
        <button onClick={onClose} className="flex h-6 w-6 items-center justify-center rounded-full bg-black/[0.06] text-[#86868B] transition hover:text-[#1D1D1F]" aria-label="关闭详情"><IconX size={12} /></button>
      </div>

      {variant !== "viewer" && (
      <div className="bg-[#F5F5F7] px-4 py-4">
        {largeUrl ? (
          <img src={largeUrl} alt={asset.filename} className="max-h-[300px] w-full rounded-lg object-contain" />
        ) : (
          <div className="flex h-40 items-center justify-center text-[13px] text-[#86868B]">无预览</div>
        )}
      </div>
      )}

      <div className="space-y-5 p-4 text-[13px]">
        <div>
          <p className="break-all text-[15px] font-semibold tracking-tight">{asset.filename}</p>
          <p className="mt-1 break-all text-xs leading-relaxed text-[#86868B]">{asset.path}</p>
          {asset.missing && (
            <p className="mt-1 text-xs text-[#FF9500]">文件离线（原路径不可访问）</p>
          )}
        </div>

        <div>
          <p className="mb-1.5 flex items-center gap-2 text-xs font-medium text-[#86868B]">说明
            {captionSaved && <span className="font-normal text-[#34C759]">已保存</span>}
            {!captionSaved && caption !== (asset.caption ?? "") && <span className="font-normal">未保存（失焦保存）</span>}
          </p>
          <textarea
            value={caption}
            onChange={(e) => setCaption(e.target.value)}
            onBlur={async () => {
              if ((caption.trim() || null) !== (asset.caption ?? null)) {
                const prev = asset.caption ?? "";
                setBusy(true);
                try {
                  await api.setCaption(asset.id, caption.trim() || null);
                  await refresh();
                  setCaptionSaved(true);
                  window.setTimeout(() => setCaptionSaved(false), 2000);
                } catch (e) {
                  setCaption(prev);
                  onError(`保存说明失败：${String(e)}`);
                } finally { setBusy(false); }
              }
            }}
            placeholder="添加说明（可搜索）"
            rows={2}
            className="w-full resize-none rounded-lg bg-black/[0.05] px-3 py-2 text-[13px] outline-none transition placeholder:text-[#86868B] focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)]"
          />
        </div>

        <div>
          <p className="mb-1.5 text-xs font-medium text-[#86868B]">拍摄日期</p>
          <div className="flex items-center gap-1.5">
            <input
              type="datetime-local"
              value={takenAtInput}
              onChange={(e) => setTakenAtInput(e.target.value)}
              className="h-8 min-w-0 flex-1 rounded-lg bg-black/[0.05] px-2 text-[13px] outline-none focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)]"
            />
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !takenAtInput || takenAtInput === (asset.taken_at ?? "").slice(0, 16)}
              onClick={() => mutate(() => api.setTakenAt([asset.id], takenAtInput))}
            >
              保存
            </Button>
          </div>
          <p className="mt-1 text-xs text-[#86868B]">只改库记录，不动原文件 EXIF；改后重扫不会被覆盖。</p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="sm"
            variant={asset.favorite ? "default" : "outline"}
            disabled={busy}
            onClick={() => mutate(() => api.setFavorite(asset.id, !asset.favorite))}
          >
            <IconHeart size={13} filled={asset.favorite} />{asset.favorite ? "取消收藏" : "收藏"}
          </Button>
          {asset.kind === "image" && (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => setEditOpen(true)}>
              <IconSliders size={13} />{asset.edit_json ? "编辑（已编辑）" : "编辑"}
            </Button>
          )}
          {asset.kind === "image" && asset.edit_json && (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => setRestoreOpen(true)}>
              还原原图
            </Button>
          )}
          <Button size="sm" variant="outline" disabled={busy} onClick={() => setExportOpen(true)}>
            导出
          </Button>
          <Button
            size="sm"
            variant={asset.is_pet ? "default" : "ghost"}
            disabled={busy}
            title={asset.is_pet ? "移出宠物集合（误判纠正，重跑判定不回加）" : "手动加入宠物集合"}
            onClick={() => mutate(() => api.setPetMembership([asset.id], !asset.is_pet))}
          >
            {asset.is_pet ? `宠物${asset.pet_label ? ` · ${asset.pet_label}` : ""}（移出）` : "加入宠物"}
          </Button>
          {asset.kind === "image" && (
            <Button
              size="sm"
              variant={asset.is_screenshot ? "default" : "ghost"}
              disabled={busy}
              title={asset.is_screenshot ? "不是截屏？移出截屏集合（重扫不回加）" : "手动标记为截屏"}
              onClick={() => mutate(() => api.setScreenshotMembership([asset.id], !asset.is_screenshot))}
            >
              {asset.is_screenshot ? "截屏（不是截屏，移出）" : "标记为截屏"}
            </Button>
          )}
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={async () => {
              try {
                const ok = await api.openInFolder(asset.id);
                if (!ok) onError("打开所在文件夹失败");
              } catch (e) {
                onError(`打开所在文件夹失败：${String(e)}`);
              }
            }}
          >
            打开所在文件夹
          </Button>
        </div>

        <div>
          <p className="mb-1.5 text-xs font-medium text-[#86868B]">评分</p>
          <Stars
            disabled={busy}
            value={asset.rating}
            onChange={(v) => mutate(() => api.setRating(asset.id, v))}
          />
        </div>

        <div>
          <p className="mb-1.5 text-xs font-medium text-[#86868B]">颜色标记</p>
          <div className="flex gap-1.5">
            {COLOR_OPTIONS.map((c) => (
              <button
                key={c.label}
                type="button"
                title={c.value === null ? "无颜色标记" : `${c.label}色标记`}
                aria-label={`${c.label}色标记`}
                aria-pressed={asset.color === c.value}
                disabled={busy}
                onClick={() => mutate(() => api.setColor(asset.id, c.value))}
                style={{ backgroundColor: c.hex }}
                className={`h-7 w-7 rounded-full ${
                  asset.color === c.value ? "ring-2 ring-[#007AFF] ring-offset-2" : "ring-1 ring-black/10"
                }`}
              />
            ))}
          </div>
        </div>

        <div>
          <p className="mb-1.5 text-xs font-medium text-[#86868B]">标签</p>
          <div className="mb-2 flex flex-wrap gap-1.5">
            {!tagsLoaded && <span className="text-xs text-[#86868B]">正在加载标签…</span>}
            {tagsLoaded && attached.length === 0 && <span className="text-xs text-[#86868B]">暂无标签</span>}
            {attached.map((t) => (
              <Badge
                key={t.id}
                color={t.color}
                onRemove={async () => {
                  setAttachedIds((prev) => prev.filter((x) => x !== t.id));
                  const ok = await mutate(() => api.removeTagFromAsset(asset.id, t.id));
                  if (!ok) setAttachedIds((prev) => [...prev, t.id]);
                }}
              >
                {t.name}
              </Badge>
            ))}
          </div>
          <div className="flex flex-wrap gap-1.5">
            {allTags
              .filter((t) => !attachedIds.includes(t.id))
              .map((t) => (
                <button
                  key={t.id}
                  type="button"
                  onClick={async () => {
                    setAttachedIds((prev) => [...prev, t.id]);
                    const ok = await mutate(() => api.addTagsToAsset(asset.id, [t.id]));
                    if (!ok) setAttachedIds((prev) => prev.filter((x) => x !== t.id));
                  }}
                  disabled={busy}
                  className="rounded-full bg-black/[0.05] px-2.5 py-1 text-xs text-[#86868B] transition hover:text-[#007AFF] disabled:opacity-40"
                >
                  {t.name}
                </button>
              ))}
          </div>
        </div>

        <div className="-mt-3 flex items-center gap-1.5">
          <input
            value={newTagName}
            onChange={(e) => setNewTagName(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter") (e.currentTarget.nextElementSibling as HTMLButtonElement | null)?.click(); }}
            placeholder="新建标签并添加"
            aria-label="新建标签并添加"
            className="h-7 min-w-0 flex-1 rounded-full bg-black/[0.05] px-3 text-xs outline-none placeholder:text-[#86868B] focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)]"
          />
          <Button size="sm" variant="outline" disabled={busy || !newTagName.trim()} title={!newTagName.trim() ? "先输入标签名" : undefined}
            onClick={async () => {
              const name = newTagName.trim();
              if (!name) return;
              const existing = allTags.find((t) => t.name === name);
              const ok = await mutate(async () => {
                const tag = existing ?? (await api.createTag(name, "indigo"));
                if (!existing) setExtraTags((prev) => [...prev, tag]);
                await api.addTagsToAsset(asset.id, [tag.id]);
                setAttachedIds((prev) => [...prev, tag.id]);
              });
              if (ok) setNewTagName("");
            }}>
            添加
          </Button>
        </div>

        <div>
          <p className="mb-1.5 text-xs font-medium text-[#86868B]">相簿</p>
          <div className="mb-2 flex flex-wrap gap-1.5">
            {memberAlbumIds.length === 0 && <span className="text-xs text-[#86868B]">未加入任何相簿</span>}
            {allAlbums.filter((a) => memberAlbumIds.includes(a.id)).map((a) => (
              <Badge key={a.id} color="blue" onRemove={async () => {
                setMemberAlbumIds((prev) => prev.filter((x) => x !== a.id));
                const ok = await mutate(() => api.removeFromAlbum(a.id, [asset.id]));
                if (!ok) setMemberAlbumIds((prev) => [...prev, a.id]);
              }}>{a.name}</Badge>
            ))}
          </div>
          <div className="flex flex-wrap gap-1.5">
            {allAlbums.filter((a) => !memberAlbumIds.includes(a.id)).map((a) => (
              <button key={a.id} type="button" disabled={busy} title={`加入相簿「${a.name}」`}
                onClick={async () => {
                  setMemberAlbumIds((prev) => [...prev, a.id]);
                  const ok = await mutate(() => api.addToAlbum(a.id, [asset.id]));
                  if (!ok) setMemberAlbumIds((prev) => prev.filter((x) => x !== a.id));
                }}
                className="rounded-full bg-black/[0.05] px-2.5 py-1 text-xs text-[#86868B] transition hover:text-[#007AFF] disabled:opacity-40">
                + {a.name}
              </button>
            ))}
            {allAlbums.length === 0 && <span className="text-xs text-[#86868B]">暂无相簿，可在侧栏新建</span>}
          </div>
        </div>

        {assetPersons.length > 0 && (
          <div>
            <p className="mb-1.5 text-xs font-medium text-[#86868B]">识别到的人物</p>
            <div className="space-y-2">
              {assetPersons.map((ap) => (
                <div key={ap.face_id} className="rounded-[10px] bg-[#F5F5F7] p-2.5">
                  <div className="flex items-center justify-between gap-2">
                    <span className="min-w-0 truncate text-[13px] font-medium">{ap.person_name ?? (ap.person_id ? "未命名人物" : "未归属人脸")}</span>
                    <span className="shrink-0 text-xs tabular-nums text-[#86868B]">{Math.round(ap.confidence * 100)}%</span>
                  </div>
                  <div className="mt-2 flex items-center gap-1.5">
                    <select
                      value={reassign[ap.face_id] ?? ""}
                      onChange={(e) => setReassign((m) => ({ ...m, [ap.face_id]: e.target.value }))}
                      className="h-7 min-w-0 flex-1 rounded-full bg-white px-2 text-xs outline-none shadow-[inset_0_0_0_0.5px_rgba(0,0,0,0.12)]"
                      aria-label="改派到其他人物"
                    >
                      <option value="">改派到…</option>
                      {allPersons.filter((p) => p.id !== ap.person_id).map((p) => (
                        <option key={p.id} value={p.id}>{p.name}</option>
                      ))}
                    </select>
                    <Button size="sm" variant="outline" disabled={busy || !reassign[ap.face_id]}
                      onClick={async () => {
                        setBusy(true);
                        try {
                          await api.assignFaceToPerson(ap.face_id, Number(reassign[ap.face_id]));
                          setReassign((m) => ({ ...m, [ap.face_id]: "" }));
                          await loadPersons();
                          await refresh();
                        } catch (e) { onError(`改派失败：${String(e)}`); }
                        finally { setBusy(false); }
                      }}>
                      改派
                    </Button>
                    {ap.person_id != null && (
                      <Button size="sm" variant="outline" disabled={busy} onClick={() => setRemoveTarget(ap)}>
                        不是他
                      </Button>
                    )}
                  </div>
                </div>
              ))}
            </div>
            <ConfirmDialog
              open={removeTarget !== null}
              title="从此人物移除"
              message={<>确定将这张照片从「{removeTarget?.person_name ?? "此人物"}」中移除吗？只解除人物关联，不会删除照片文件；之后重新运行人脸检测也不会自动加回此人物。</>}
              confirmLabel="移除"
              destructive
              busy={busy}
              onCancel={() => setRemoveTarget(null)}
              onConfirm={async () => {
                if (!removeTarget?.person_id) return;
                setBusy(true);
                try {
                  const r = await api.removeFromPerson(removeTarget.person_id, [asset.id]);
                  if (r.errors.length > 0) onError(`移除部分失败：${r.errors.join("; ")}`);
                  setRemoveTarget(null);
                  await loadPersons();
                  await refresh();
                } catch (e) { onError(`移除失败：${String(e)}`); }
                finally { setBusy(false); }
              }}
            />
          </div>
        )}

        {asset.kind === "image" && (
          <div>
            <p className="mb-1.5 text-xs font-medium text-[#86868B]">
              AI 标签
              <span className="ml-1.5 font-normal">
                {asset.ai_tag_source === "zero_shot"
                  ? "（模型判定）"
                  : asset.ai_tag_source === "heuristic_final" || asset.ai_tag_source === "heuristic"
                    ? "（启发式推断，仅供参考）"
                    : asset.ai_tag_source === "manual"
                      ? "（人工纠正，重跑分类不覆盖）"
                      : "（尚未分类）"}
              </span>
            </p>
            <div className="flex flex-wrap items-center gap-1.5">
              {asset.ai_tags.map((t) => (
                <span key={t} className="group relative inline-flex items-center">
                  <button
                    type="button"
                    onClick={() => onAiTagClick?.(t)}
                    title={`查看 AI 标签「${t}」的全部素材`}
                    className="transition hover:opacity-70"
                  >
                    <Badge color="indigo">{t}</Badge>
                  </button>
                  <button
                    type="button"
                    aria-label={`删除 AI 标签 ${t}`}
                    title="删除此标签（人工纠正）"
                    disabled={busy}
                    onClick={() => mutate(() => api.setAiTags(asset.id, asset.ai_tags.filter((x) => x !== t)))}
                    className="ml-0.5 text-[#86868B] transition hover:text-[#FF3B30]"
                  >
                    <IconX size={11} />
                  </button>
                </span>
              ))}
              {asset.ai_tags.length === 0 && (
                <span className="text-xs text-[#86868B]">
                  {asset.ai_tag_source ? "未分类（置信不足，不硬给标签）" : "暂无标签"}
                </span>
              )}
              <span className="inline-flex items-center gap-1">
                <input
                  value={newAiTag}
                  onChange={(e) => setNewAiTag(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && newAiTag.trim()) {
                      const t = newAiTag.trim();
                      void mutate(() => api.setAiTags(asset.id, [...asset.ai_tags, t])).then((ok) => { if (ok) setNewAiTag(""); });
                    }
                  }}
                  placeholder="添加 AI 标签"
                  aria-label="添加 AI 标签（人工纠正）"
                  disabled={busy}
                  className="w-20 rounded-md border border-black/10 bg-white px-1.5 py-0.5 text-xs outline-none focus:border-[#007AFF]"
                />
              </span>
            </div>
          </div>
        )}

        {asset.ocr_text && asset.ocr_text.trim() && (
          <div>
            <p className="mb-1.5 text-xs font-medium text-[#86868B]">图片文字（OCR）</p>
            <p className="whitespace-pre-wrap break-all rounded-lg bg-[#F5F5F7] p-2.5 text-xs leading-relaxed text-[#1D1D1F]">{asset.ocr_text}</p>
          </div>
        )}

        <dl className="space-y-0 border-t border-black/[0.08] pt-1 text-xs">
          <Row k="类型" v={`${asset.kind === "video" ? "视频" : "图片"} · ${asset.format.toUpperCase()}`} />
          <Row k="尺寸" v={`${asset.width} × ${asset.height}`} />
          <Row k="大小" v={formatSize(asset.size)} />
          {asset.duration > 0 && <Row k="时长" v={formatDuration(asset.duration)} />}
          <Row k="拍摄时间" v={formatDate(asset.taken_at)} />
          {asset.lat != null && asset.lon != null && (
            <Row k="地点" v={`${asset.place_name ?? "未知地点"}（${asset.lat.toFixed(5)}, ${asset.lon.toFixed(5)}）`} />
          )}
          <Row k="导入时间" v={formatUtcDate(asset.created_at)} />
        </dl>
        {(asset.sha256 || asset.phash) && (
          <details className="text-xs">
            <summary className="cursor-pointer py-1 text-[#86868B]">技术信息（文件指纹）</summary>
            <dl className="space-y-0">
              {asset.sha256 && <Row k="SHA256" v={`${asset.sha256.slice(0, 16)}…`} />}
              {asset.phash && <Row k="pHash" v={asset.phash} />}
            </dl>
          </details>
        )}

        {exifEntries.length > 0 && (
          <div>
            <p className="mb-1.5 text-xs font-medium text-[#86868B]">EXIF</p>
            <dl className="space-y-1 text-xs">
              {exifEntries.map(([k, v]) => (
                <Row key={k} k={k} v={v} />
              ))}
            </dl>
          </div>
        )}

        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => setXmpOpen(true)}
        >
          {xmpDone ? "已写回 XMP ✓" : "写回 XMP sidecar"}
        </Button>
        <ConfirmDialog
          open={xmpOpen}
          title="写回 XMP"
          message={<>确定为「{asset.filename}」写回 XMP sidecar 吗？将在原文件旁生成或覆盖同名 .xmp 文件，原照片/视频本身不会被修改。</>}
          confirmLabel="写回 XMP"
          busy={busy}
          onCancel={() => setXmpOpen(false)}
          onConfirm={async () => {
            setBusy(true);
            try {
              const r = await api.writeXmp([asset.id]);
              if (r.errors.length > 0) onError(`写 XMP 部分失败：${r.errors.join("; ")}`);
              else setXmpDone(true);
              setXmpOpen(false);
            } catch (e) {
              onError(`写 XMP 失败：${String(e)}`);
            } finally { setBusy(false); }
          }}
        />
        {exportOpen && (
          <ExportDialog ids={[asset.id]} hasVideo={asset.kind === "video"} includeHidden={asset.hidden} onClose={() => setExportOpen(false)} onError={onError} />
        )}
        {editOpen && asset.kind === "image" && (
          <EditDialog asset={asset} onClose={() => setEditOpen(false)} onSaved={() => void refresh()} onError={onError} />
        )}
        <ConfirmDialog
          open={restoreOpen}
          title="还原原图"
          message={<>确定清除「{asset.filename}」的全部编辑调整吗？原图文件从未被修改，还原后缩略图与查看器恢复原样。</>}
          confirmLabel="还原原图"
          busy={busy}
          onCancel={() => setRestoreOpen(false)}
          onConfirm={async () => {
            setBusy(true);
            try {
              await api.setAssetEdit(asset.id, null);
              setRestoreOpen(false);
              await refresh();
            } catch (e) { onError(`还原原图失败：${String(e)}`); }
            finally { setBusy(false); }
          }}
        />
      </div>
    </aside>
  );
}

function Row({ k, v }: { k: string; v: string }) {
  return (
    <div className="flex justify-between gap-3 border-b border-black/[0.05] py-[7px] last:border-0">
      <dt className="shrink-0 text-[#86868B]">{k}</dt>
      <dd className="break-all text-right tabular-nums text-[#1D1D1F]">{v}</dd>
    </div>
  );
}
