import React, { useEffect, useState } from "react";
import { api, thumbUrl, type Asset, type Face, type Person, type PersonSuggestion } from "../lib/api";
import { Button, ConfirmDialog, Dialog, Input, Spinner } from "./ui";
import { IconUser } from "./icons";

export default function PersonsView({
  onOpenPerson,
  onError,
  onOpenSettings,
  onChanged,
}: {
  onOpenPerson: (personId: number, personName: string) => void;
  onError: (msg: string) => void;
  onOpenSettings?: () => void;
  onChanged?: () => void;
}) {
  const [persons, setPersons] = useState<Person[]>([]);
  const [covers, setCovers] = useState<Map<number, Asset>>(new Map());
  const [loading, setLoading] = useState(true);
  const [renameTarget, setRenameTarget] = useState<Person | null>(null);
  const [newName, setNewName] = useState("");
  const [mergeSource, setMergeSource] = useState<Person | null>(null);
  const [mergeTargetId, setMergeTargetId] = useState<number | "">("");
  const [splitTarget, setSplitTarget] = useState<Person | null>(null);
  const [faces, setFaces] = useState<Face[]>([]);
  const [faceAssets, setFaceAssets] = useState<Map<number, Asset>>(new Map());
  const [splitFaceIds, setSplitFaceIds] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const [suggestions, setSuggestions] = useState<PersonSuggestion[]>([]);
  const [suggCovers, setSuggCovers] = useState<Map<number, Asset>>(new Map());
  const [mergeSugg, setMergeSugg] = useState<PersonSuggestion | null>(null);
  const [coverTarget, setCoverTarget] = useState<Person | null>(null);
  const [coverAssets, setCoverAssets] = useState<Asset[]>([]);
  const [faceReady, setFaceReady] = useState<boolean | null>(null);
  useEffect(() => { api.getAiStatus().then((a) => setFaceReady(a.face_available)).catch(() => {}); }, []);

  const load = async (silent = false) => {
    if (!silent) setLoading(true);
    try {
      const ps = await api.listPersons();
      setPersons(ps);
      if (silent) onChanged?.();
      const map = new Map<number, Asset>();
      for (const p of ps) {
        if (p.cover_asset_id != null) {
          try {
            map.set(p.id, await api.getAsset(p.cover_asset_id));
          } catch {
            // cover unreadable; card still renders without image
          }
        }
      }
      setCovers(map);
      const sugg = await api.listPersonSuggestions().catch(() => [] as PersonSuggestion[]);
      setSuggestions(sugg);
      const smap = new Map<number, Asset>();
      for (const sg of sugg) {
        for (const cid of [sg.cover_a, sg.cover_b]) {
          if (cid != null && !smap.has(cid)) {
            try { smap.set(cid, await api.getAsset(cid)); } catch { /* skip */ }
          }
        }
      }
      setSuggCovers(smap);
    } catch (e) {
      onError(`加载人物失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const openSplit = async (p: Person) => {
    setSplitTarget(p);
    setSplitFaceIds([]);
    try {
      const all = await api.listFaces();
      const mine = all.filter((f) => f.person_id === p.id);
      setFaces(mine);
      const map = new Map<number, Asset>();
      for (const f of mine) {
        if (!map.has(f.asset_id)) {
          try { map.set(f.asset_id, await api.getAsset(f.asset_id)); } catch { /* skip */ }
        }
      }
      setFaceAssets(map);
    } catch (e) {
      onError(`加载人脸失败：${String(e)}`);
    }
  };

  if (loading) {
    return (
      <div className="flex h-full items-center justify-center">
        <Spinner label="正在加载人物…" />
      </div>
    );
  }

  if (persons.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 bg-white p-6 text-center text-[#86868B]">
        <p className="text-[15px] font-medium text-[#1D1D1F]">还没有人物分组</p>
        <p className="text-xs">
          {faceReady
            ? "人脸模型已就绪。运行人脸检测后会自动聚类为“人物 1 / 2 / 3”，你再改名；若仍为空，可能是照片中没有可识别的人脸。"
            : "先在「设置」中下载人脸模型，再运行人脸检测；检测后会自动聚类为“人物 1 / 2 / 3”，你再改名。"}
        </p>
        <div className="flex gap-2">
        {faceReady ? (
          <Button
            size="sm"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                const r = await api.detectFaces(null);
                if (!r.used_model) onError("人脸模型未下载：请先在设置页下载模型，或跳过人脸识别。");
                await load(true);
              } catch (e) {
                onError(`人脸检测失败：${String(e)}`);
              } finally { setBusy(false); }
            }}
          >
            {busy ? "检测中…" : "运行人脸检测"}
          </Button>
        ) : (
          onOpenSettings && <Button size="sm" onClick={onOpenSettings}>去设置下载人脸模型</Button>
        )}
        </div>
      </div>
    );
  }

  return (
    <div className="h-full overflow-y-auto bg-white px-6 py-5">
      <h2 className="text-[22px] font-semibold tracking-tight">人物</h2>
      <p className="mb-6 mt-0.5 text-xs tabular-nums text-[#86868B]">{persons.length} 位</p>
      {suggestions.length > 0 && (
        <section className="mb-8 rounded-[10px] bg-[#F5F5F7] p-4">
          <h3 className="text-[13px] font-semibold">可能是同一个人</h3>
          <p className="mt-0.5 text-xs text-[#86868B]">这两组人脸相似度较高，可能是同一个人。合并前请核对照片；点「不是同一人」后不再提示这一对。</p>
          <div className="mt-3 space-y-2">
            {suggestions.map((sg) => {
              const coverUrl = (cid: number | null) => {
                const a = cid != null ? suggCovers.get(cid) : undefined;
                return a ? thumbUrl(a) : null;
              };
              const targetIsA = sg.count_a >= sg.count_b;
              return (
                <div key={`${sg.person_a}-${sg.person_b}`} className="flex flex-wrap items-center gap-3 rounded-[10px] bg-white px-3 py-2.5">
                  <span className="flex items-center gap-2">
                    {coverUrl(sg.cover_a) && <img src={coverUrl(sg.cover_a)!} alt={sg.name_a} className="h-10 w-10 rounded-full object-cover" />}
                    <span className="text-[13px] font-medium">{sg.name_a}<span className="ml-1 text-xs font-normal text-[#86868B]">{sg.count_a} 张</span></span>
                  </span>
                  <span className="text-xs tabular-nums text-[#86868B]">相似度 {Math.round(sg.similarity * 100)}%</span>
                  <span className="flex items-center gap-2">
                    {coverUrl(sg.cover_b) && <img src={coverUrl(sg.cover_b)!} alt={sg.name_b} className="h-10 w-10 rounded-full object-cover" />}
                    <span className="text-[13px] font-medium">{sg.name_b}<span className="ml-1 text-xs font-normal text-[#86868B]">{sg.count_b} 张</span></span>
                  </span>
                  <span className="flex-1" />
                  <Button size="sm" variant="outline" disabled={busy} onClick={async () => {
                    setBusy(true);
                    try { await api.dismissPersonSuggestion(sg.person_a, sg.person_b); await load(true); }
                    catch (e) { onError(`忽略建议失败：${String(e)}`); }
                    finally { setBusy(false); }
                  }}>不是同一人</Button>
                  <Button size="sm" disabled={busy} onClick={() => setMergeSugg(sg)}>
                    合并到「{targetIsA ? sg.name_a : sg.name_b}」…
                  </Button>
                </div>
              );
            })}
          </div>
        </section>
      )}
      <div className="grid grid-cols-3 gap-x-6 gap-y-8 sm:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6">
        {persons.map((p) => {
          const cover = covers.get(p.id);
          const url = cover ? thumbUrl(cover) : null;
          return (
            <div key={p.id} className="group text-center">
              <button
                type="button"
                onClick={() => onOpenPerson(p.id, p.name)}
                className="block w-full"
                title="查看该人物的全部照片"
              >
                <div className="mx-auto flex aspect-square w-full max-w-[124px] items-center justify-center overflow-hidden rounded-full bg-[#F5F5F7] transition duration-150 group-hover:brightness-[0.97]">
                  {url ? (
                    <img src={url} alt={p.name} className="h-full w-full object-cover" loading="lazy" />
                  ) : (
                    <span className="text-black/20"><IconUser size={44} /></span>
                  )}
                </div>
                <div className="pt-2.5">
                  <p className="truncate text-[13px] font-medium" title={p.name}>{p.name}</p>
                  <p className="text-xs tabular-nums text-[#86868B]">{p.face_count} 张人脸</p>
                </div>
              </button>
              <div className="flex flex-wrap justify-center gap-0.5 pt-1 opacity-70 [&>button]:px-2 transition duration-150 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100">
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    setRenameTarget(p);
                    setNewName(p.name);
                  }}
                >
                  改名
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={persons.length < 2}
                  title={persons.length < 2 ? "只有一位人物，无可合并对象" : undefined}
                  onClick={() => {
                    setMergeSource(p);
                    setMergeTargetId("");
                  }}
                >
                  合并
                </Button>
                <Button size="sm" variant="ghost" onClick={() => openSplit(p)}>
                  拆分
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={async () => {
                    setCoverTarget(p);
                    try { setCoverAssets(await api.searchPersonAssets(p.id)); }
                    catch (e) { onError(`加载人物照片失败：${String(e)}`); setCoverAssets([]); }
                  }}
                >
                  封面
                </Button>
              </div>
            </div>
          );
        })}
      </div>

      <Dialog open={renameTarget !== null} onClose={() => setRenameTarget(null)} title="重命名人物" closable={!busy} onEnter={() => { if (newName.trim() && !busy) document.getElementById("person-rename-save")?.click(); }}>
        <Input className="w-full" value={newName} onChange={(e) => setNewName(e.target.value)} placeholder="人物姓名" />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setRenameTarget(null)}>取消</Button>
          <Button
            id="person-rename-save"
            disabled={!newName.trim() || busy}
            title={!newName.trim() ? "先输入姓名" : undefined}
            onClick={async () => {
              if (!renameTarget) return;
              setBusy(true);
              try {
                await api.renamePerson(renameTarget.id, newName.trim());
                setRenameTarget(null);
                await load(true);
              } catch (e) {
                onError(`改名失败：${String(e)}`);
              } finally {
                setBusy(false);
              }
            }}
          >
            保存
          </Button>
        </div>
      </Dialog>

      <Dialog open={mergeSource !== null} onClose={() => setMergeSource(null)} title="合并人物" closable={!busy}>
        <p className="mb-3 text-[13px] text-[#86868B]">
          将 <b>{mergeSource?.name}</b>（{mergeSource?.face_count} 张）合并到以下人物：源人物将被删除，其人脸全部归入目标人物。此操作不可自动撤销，照片和视频文件本身不会被修改。
        </p>
        <select
          className="h-8 w-full rounded-lg bg-black/[0.06] px-2 text-[13px] outline-none focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)]"
          value={mergeTargetId}
          onChange={(e) => setMergeTargetId(e.target.value ? Number(e.target.value) : "")}
        >
          <option value="">选择目标人物…</option>
          {persons
            .filter((p) => p.id !== mergeSource?.id)
            .map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}（{p.face_count} 张）
              </option>
            ))}
        </select>
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setMergeSource(null)}>取消</Button>
          <Button
            variant="destructive"
            data-destructive="true"
            disabled={mergeTargetId === "" || busy}
            onClick={async () => {
              if (!mergeSource || mergeTargetId === "") return;
              setBusy(true);
              try {
                await api.mergePersons(mergeSource.id, mergeTargetId);
                setMergeSource(null);
                await load(true);
              } catch (e) {
                onError(`合并失败：${String(e)}`);
              } finally {
                setBusy(false);
              }
            }}
          >
            确认合并
          </Button>
        </div>
      </Dialog>

      <Dialog open={splitTarget !== null} onClose={() => setSplitTarget(null)} title="拆分人物" closable={!busy}>
        <p className="mb-3 text-[13px] text-[#86868B]">
          勾选要拆出去的人脸，它们将成为一个新人物（用于纠正聚类错分）。
        </p>
        <div className="max-h-64 space-y-2 overflow-y-auto">
          {faces.length === 0 && <p className="text-[13px] text-[#86868B]">该人物暂无人脸记录。</p>}
          {faces.map((f) => {
            const a = faceAssets.get(f.asset_id);
            const url = a ? thumbUrl(a) : null;
            let crop: React.CSSProperties = {};
            try {
              const b = JSON.parse(f.bbox) as { x: number; y: number; w: number; h: number };
              if (b.w > 0 && b.h > 0) {
                crop = {
                  width: `${100 / Math.max(b.w, 0.05)}%`,
                  height: `${100 / Math.max(b.h, 0.05)}%`,
                  maxWidth: "none",
                  transform: `translate(${-b.x * 100}%, ${-b.y * 100}%)`,
                  transformOrigin: "top left",
                };
              }
            } catch { /* 无 bbox 时显示整图缩略图 */ }
            return (
            <label key={f.id} className="flex cursor-pointer items-center gap-3 rounded-[10px] p-1.5 text-[13px] transition hover:bg-black/[0.04]">
              <input
                type="checkbox"
                checked={splitFaceIds.includes(f.id)}
                onChange={() =>
                  setSplitFaceIds((prev) =>
                    prev.includes(f.id) ? prev.filter((x) => x !== f.id) : [...prev, f.id],
                  )
                }
                className="h-4 w-4 shrink-0 accent-[#007AFF]"
              />
              <span className="relative h-12 w-12 shrink-0 overflow-hidden rounded-lg bg-[#F5F5F7]">
                {url && <img src={url} alt={a?.filename ?? ""} style={crop} className="absolute left-0 top-0 object-cover" loading="lazy" />}
              </span>
              <span className="min-w-0">
                <span className="block truncate font-medium">{a?.filename ?? `素材 #${f.asset_id}`}</span>
                <span className="block text-xs tabular-nums text-[#86868B]">置信度 {Math.round(f.confidence * 100)}%</span>
              </span>
            </label>
            );
          })}
        </div>
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setSplitTarget(null)}>取消</Button>
          <Button
            disabled={splitFaceIds.length === 0 || busy}
            onClick={async () => {
              if (!splitTarget) return;
              setBusy(true);
              try {
                await api.splitPerson(splitTarget.id, splitFaceIds);
                setSplitTarget(null);
                await load(true);
              } catch (e) {
                onError(`拆分失败：${String(e)}`);
              } finally {
                setBusy(false);
              }
            }}
          >
            拆为新人物
          </Button>
        </div>
      </Dialog>

      <ConfirmDialog
        open={mergeSugg !== null}
        title="合并人物"
        message={mergeSugg ? <>确定把「{mergeSugg.count_a >= mergeSugg.count_b ? mergeSugg.name_b : mergeSugg.name_a}」合并到「{mergeSugg.count_a >= mergeSugg.count_b ? mergeSugg.name_a : mergeSugg.name_b}」吗？源人物将被删除，其人脸全部归入目标人物。此操作不可自动撤销，照片文件本身不会被修改。</> : null}
        confirmLabel="确认合并"
        destructive
        busy={busy}
        onCancel={() => setMergeSugg(null)}
        onConfirm={async () => {
          if (!mergeSugg) return;
          const targetIsA = mergeSugg.count_a >= mergeSugg.count_b;
          setBusy(true);
          try {
            await api.mergePersons(
              targetIsA ? mergeSugg.person_b : mergeSugg.person_a,
              targetIsA ? mergeSugg.person_a : mergeSugg.person_b,
            );
            setMergeSugg(null);
            await load(true);
          } catch (e) { onError(`合并失败：${String(e)}`); }
          finally { setBusy(false); }
        }}
      />

      <Dialog open={coverTarget !== null} onClose={() => setCoverTarget(null)} title={`选择「${coverTarget?.name ?? ""}」的封面`} closable={!busy}>
        <p className="mb-3 text-[13px] text-[#86868B]">从该人物的照片中选一张作为封面，人物列表立即生效。</p>
        <div className="grid max-h-80 grid-cols-4 gap-1.5 overflow-y-auto">
          {coverAssets.length === 0 && <p className="col-span-4 text-[13px] text-[#86868B]">该人物暂无可见照片。</p>}
          {coverAssets.map((a) => {
            const url = thumbUrl(a);
            const isCover = coverTarget?.cover_asset_id === a.id;
            return (
              <button
                key={a.id}
                type="button"
                disabled={busy}
                title={a.filename}
                onClick={async () => {
                  if (!coverTarget) return;
                  setBusy(true);
                  try {
                    await api.setPersonCover(coverTarget.id, a.id);
                    setCoverTarget(null);
                    await load(true);
                  } catch (e) { onError(`设置封面失败：${String(e)}`); }
                  finally { setBusy(false); }
                }}
                className={`relative aspect-square overflow-hidden rounded-lg bg-[#F5F5F7] ${isCover ? "shadow-[inset_0_0_0_3px_#007AFF]" : ""}`}
              >
                {url && <img src={url} alt={a.filename} className="h-full w-full object-cover" loading="lazy" />}
                {isCover && <span className="absolute left-1 top-1 rounded-full bg-[#007AFF] px-1.5 py-px text-[10px] text-white">当前封面</span>}
              </button>
            );
          })}
        </div>
      </Dialog>
    </div>
  );
}
