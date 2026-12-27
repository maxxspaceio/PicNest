import React, { useEffect, useState } from "react";
import { api, type AiTagCount, type SmartFolder, type Tag } from "../lib/api";
import { Button, ConfirmDialog, Dialog, Input, Select, Spinner } from "./ui";
import { IconFolder } from "./icons";

export interface SmartRule {
  tag_id?: number;
  /** 旧规则兼容：曾保存标签名，后端按名称解析 */
  tag?: string;
  ai_tag?: string;
  favorite?: boolean;
  rating?: number;
  kind?: string;
  date_from?: string;
  date_to?: string;
}

export function describeRules(rules: SmartRule, tags: Tag[]): string[] {
  const out: string[] = [];
  if (rules.tag_id != null) out.push(`标签：${tags.find((t) => t.id === rules.tag_id)?.name ?? `#${rules.tag_id}`}`);
  else if (rules.tag) out.push(`标签：${rules.tag}`);
  if (rules.ai_tag) out.push(`AI 标签：${rules.ai_tag}`);
  if (rules.favorite === true) out.push("仅收藏");
  if (rules.favorite === false) out.push("未收藏");
  if (rules.rating) out.push(`评分 ≥ ${rules.rating} 星`);
  if (rules.kind) out.push(rules.kind === "image" ? "图片" : rules.kind === "video" ? "视频" : rules.kind);
  if (rules.date_from || rules.date_to) out.push(`拍摄日期 ${rules.date_from ?? "…"} ~ ${rules.date_to ?? "…"}`);
  return out;
}

export function parseRules(rules: string): SmartRule {
  try {
    return JSON.parse(rules) as SmartRule;
  } catch {
    return {};
  }
}

export default function SmartFoldersView({
  tags,
  onOpen,
  onError,
  onChanged,
}: {
  tags: Tag[];
  onOpen: (folder: SmartFolder) => void;
  onError: (msg: string) => void;
  onChanged?: () => void;
}) {
  const [folders, setFolders] = useState<SmartFolder[]>([]);
  const [loading, setLoading] = useState(true);
  const [createOpen, setCreateOpen] = useState(false);
  const [editing, setEditing] = useState<SmartFolder | null>(null);
  const [name, setName] = useState("");
  const [tag, setTag] = useState("");
  const [rating, setRating] = useState("");
  const [kind, setKind] = useState("");
  const [dateFrom, setDateFrom] = useState("");
  const [dateTo, setDateTo] = useState("");
  const [aiTag, setAiTag] = useState("");
  const [favorite, setFavorite] = useState("");
  const [aiTags, setAiTags] = useState<AiTagCount[]>([]);
  const [busy, setBusy] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<SmartFolder | null>(null);
  const [counts, setCounts] = useState<Map<number, number>>(new Map());

  const load = async (silent = false) => {
    if (!silent) setLoading(true);
    try {
      const list = await api.listSmartFolders();
      setFolders(list);
      const cm = new Map<number, number>();
      await Promise.all(list.map(async (f) => {
        try { cm.set(f.id, (await api.listAssets({ smart_folder_id: f.id, limit: 1 })).total); } catch { /* 计数失败不挡列表 */ }
      }));
      setCounts(cm);
      setAiTags(await api.listAiTags().catch(() => []));
    } catch (e) {
      onError(`加载智能文件夹失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const openCreate = () => {
    setEditing(null);
    setName(""); setTag(""); setRating(""); setKind("");
    setDateFrom(""); setDateTo(""); setAiTag(""); setFavorite("");
    setCreateOpen(true);
  };
  const openEdit = (f: SmartFolder) => {
    const r = parseRules(f.rules);
    setEditing(f);
    setName(f.name);
    setTag(r.tag_id != null ? String(r.tag_id) : "");
    setAiTag(r.ai_tag ?? "");
    setFavorite(r.favorite == null ? "" : String(r.favorite));
    setRating(r.rating ? String(r.rating) : "");
    setKind(r.kind ?? "");
    setDateFrom(r.date_from ?? "");
    setDateTo(r.date_to ?? "");
    setCreateOpen(true);
  };

  const create = async () => {
    const rules: SmartRule = {};
    if (tag) rules.tag_id = Number(tag);
    if (aiTag) rules.ai_tag = aiTag;
    if (favorite) rules.favorite = favorite === "true";
    if (rating) rules.rating = Number(rating);
    if (kind) rules.kind = kind;
    if (dateFrom) rules.date_from = dateFrom;
    if (dateTo) rules.date_to = dateTo;
    if (dateFrom && dateTo && dateFrom > dateTo) {
      onError("拍摄日期范围倒置：「从」不能晚于「到」，请调整后再保存。");
      return;
    }
    if (Object.keys(rules).length === 0) {
      onError("请至少设置一条规则（标签 / AI 标签 / 收藏 / 评分 / 类型 / 日期）。");
      return;
    }
    setBusy(true);
    try {
      if (editing) await api.updateSmartFolder(editing.id, name.trim(), JSON.stringify(rules));
      else await api.createSmartFolder(name.trim(), JSON.stringify(rules));
      setCreateOpen(false);
      setName("");
      setTag("");
      setRating("");
      setKind("");
      setDateFrom("");
      setDateTo("");
      setAiTag("");
      setFavorite("");
      await load(true);
      onChanged?.();
    } catch (e) {
      onError(`${editing ? "保存" : "创建"}智能文件夹失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  if (loading) {
    return (
      <div className="flex h-full items-center justify-center">
        <Spinner label="正在加载智能文件夹…" />
      </div>
    );
  }

  return (
    <div className="h-full overflow-y-auto bg-[#F5F5F7] px-6 py-5">
      <div className="mb-5 flex items-end justify-between">
        <div><h2 className="text-[22px] font-semibold tracking-tight">智能文件夹</h2><p className="mt-0.5 text-xs tabular-nums text-[#86868B]">{folders.length} 个</p></div>
        <Button size="sm" onClick={openCreate}>新建</Button>
      </div>
      {folders.length === 0 && (
        <p className="text-[13px] text-[#86868B]">
          还没有智能文件夹。新建一个：按标签 / 评分 / 类型 / 日期组合规则，符合规则的素材会自动聚合。
        </p>
      )}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
        {folders.map((f) => {
          const rules = parseRules(f.rules);
          return (
            <div key={f.id} role="button" tabIndex={0} aria-label={`打开智能文件夹 ${f.name}`} className="group cursor-pointer rounded-[10px] bg-white p-4 transition duration-150 hover:shadow-[0_4px_20px_rgba(0,0,0,0.08)]" onClick={() => onOpen(f)} onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onOpen(f); } }}>
              <div className="flex items-start justify-between gap-2">
                <p className="flex min-w-0 items-center gap-2 text-[15px] font-medium tracking-tight"><span className="shrink-0 text-[#86868B]"><IconFolder size={17} /></span><span className="truncate" title={f.name}>{f.name}</span></p>
                <span className="flex shrink-0 gap-1">
                  <button
                    type="button"
                    className="rounded-full px-2 py-0.5 text-xs text-[#86868B] opacity-40 transition hover:text-[#007AFF] group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                    onClick={(e) => { e.stopPropagation(); openEdit(f); }}
                  >
                    编辑
                  </button>
                  <button
                    type="button"
                    className="rounded-full px-2 py-0.5 text-xs text-[#86868B] opacity-40 transition hover:text-[#FF3B30] group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                    onClick={(e) => { e.stopPropagation(); setDeleteTarget(f); }}
                  >
                    删除
                  </button>
                </span>
              </div>
              <div className="mt-3 flex flex-wrap gap-1.5">
                {describeRules(rules, tags).map((d) => (
                  <span key={d} className="rounded-full bg-black/[0.06] px-2.5 py-[3px] text-xs text-[#1D1D1F]">{d}</span>
                ))}
                {describeRules(rules, tags).length === 0 && <span className="text-xs text-[#86868B]">无规则（全部素材）</span>}
              </div>
              <p className="mt-3 text-xs tabular-nums text-[#86868B]">
                {counts.has(f.id) ? `命中 ${counts.get(f.id)!.toLocaleString()} 项 · ` : ""}符合规则的素材会自动聚合，点击查看
              </p>
            </div>
          );
        })}
      </div>

      <ConfirmDialog
        open={deleteTarget !== null}
        title="删除智能文件夹"
        message={<>确定删除智能文件夹「{deleteTarget?.name}」吗？只会删除这条聚合规则，不会删除任何照片、视频或真实文件。此操作不可恢复。</>}
        confirmLabel="删除"
        destructive
        busy={busy}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={async () => {
          if (!deleteTarget) return;
          setBusy(true);
          try {
            await api.deleteSmartFolder(deleteTarget.id);
            setDeleteTarget(null);
            await load(true);
            onChanged?.();
          } catch (e) {
            onError(`删除失败：${String(e)}`);
          } finally { setBusy(false); }
        }}
      />
      <Dialog open={createOpen} onClose={() => setCreateOpen(false)} title={editing ? "编辑智能文件夹" : "新建智能文件夹"} closable={!busy}>
        <div className="space-y-3">
          <div>
            <label className="mb-1 block text-xs font-medium text-[#86868B]">名称</label>
            <Input className="w-full" value={name} onChange={(e) => setName(e.target.value)} placeholder="例如：五星风景" />
          </div>
          <div>
            <label className="mb-1 block text-xs font-medium text-[#86868B]">标签</label>
            <Select value={tag} onChange={(e) => setTag(e.target.value)} className="w-full">
              <option value="">不限</option>
              {tags.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.name}
                </option>
              ))}
            </Select>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs font-medium text-[#86868B]">AI 标签</label>
              <Select value={aiTag} onChange={(e) => setAiTag(e.target.value)} className="w-full">
                <option value="">不限</option>
                {aiTags.map((t) => (
                  <option key={t.name} value={t.name}>{t.name}（{t.count}）</option>
                ))}
              </Select>
            </div>
            <div>
              <label className="mb-1 block text-xs font-medium text-[#86868B]">收藏</label>
              <Select value={favorite} onChange={(e) => setFavorite(e.target.value)} className="w-full">
                <option value="">不限</option>
                <option value="true">仅收藏</option>
                <option value="false">未收藏</option>
              </Select>
            </div>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs font-medium text-[#86868B]">最低评分</label>
              <Select value={rating} onChange={(e) => setRating(e.target.value)} className="w-full">
                <option value="">不限</option>
                {[1, 2, 3, 4, 5].map((n) => (
                  <option key={n} value={n}>
                    {n} 星及以上
                  </option>
                ))}
              </Select>
            </div>
            <div>
              <label className="mb-1 block text-xs font-medium text-[#86868B]">类型</label>
              <Select value={kind} onChange={(e) => setKind(e.target.value)} className="w-full">
                <option value="">不限</option>
                <option value="image">图片</option>
                <option value="video">视频</option>
              </Select>
            </div>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs font-medium text-[#86868B]">拍摄日期 从</label>
              <Input className="w-full" type="date" value={dateFrom} onChange={(e) => setDateFrom(e.target.value)} />
            </div>
            <div>
              <label className="mb-1 block text-xs font-medium text-[#86868B]">拍摄日期 到</label>
              <Input className="w-full" type="date" value={dateTo} onChange={(e) => setDateTo(e.target.value)} />
            </div>
          </div>
          <p className="text-xs leading-relaxed text-[#86868B]">
            多条规则同时生效（全部满足才命中）；留空的字段不限定。之后导入的新素材只要符合规则也会自动出现在这里。
          </p>
        </div>
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setCreateOpen(false)}>取消</Button>
          <Button disabled={!name.trim() || busy} title={!name.trim() ? "先输入名称" : undefined} onClick={create}>
            {busy ? '处理中…' : editing ? '保存' : '创建'}
          </Button>
        </div>
      </Dialog>
    </div>
  );
}
