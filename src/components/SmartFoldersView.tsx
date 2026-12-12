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

  const load = async () => {
    setLoading(true);
    try {
      setFolders(await api.listSmartFolders());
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

  const create = async () => {
    const rules: SmartRule = {};
    if (tag) rules.tag_id = Number(tag);
    if (aiTag) rules.ai_tag = aiTag;
    if (favorite) rules.favorite = favorite === "true";
    if (rating) rules.rating = Number(rating);
    if (kind) rules.kind = kind;
    if (dateFrom) rules.date_from = dateFrom;
    if (dateTo) rules.date_to = dateTo;
    if (Object.keys(rules).length === 0) {
      onError("请至少设置一条规则（标签 / AI 标签 / 收藏 / 评分 / 类型 / 日期）。");
      return;
    }
    setBusy(true);
    try {
      await api.createSmartFolder(name.trim(), JSON.stringify(rules));
      setCreateOpen(false);
      setName("");
      setTag("");
      setRating("");
      setKind("");
      setDateFrom("");
      setDateTo("");
      setAiTag("");
      setFavorite("");
      await load();
      onChanged?.();
    } catch (e) {
      onError(`创建智能文件夹失败：${String(e)}`);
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
        <Button size="sm" onClick={() => setCreateOpen(true)}>新建</Button>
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
            <div key={f.id} className="group rounded-[10px] bg-white p-4">
              <div className="flex items-start justify-between gap-2">
                <button type="button" onClick={() => onOpen(f)} className="text-left">
                  <p className="flex items-center gap-2 text-[15px] font-medium tracking-tight"><span className="text-[#86868B]"><IconFolder size={17} /></span>{f.name}</p>
                </button>
                <button
                  type="button"
                  className="text-xs text-[#86868B] opacity-0 transition hover:text-[#FF3B30] group-hover:opacity-100"
                  onClick={() => setDeleteTarget(f)}
                >
                  删除
                </button>
              </div>
              <pre className="mt-3 overflow-x-auto rounded-lg bg-[#F5F5F7] p-2.5 font-mono text-xs leading-relaxed text-[#86868B]">
                {JSON.stringify(rules, null, 2)}
              </pre>
              <Button size="sm" variant="outline" className="mt-3" onClick={() => onOpen(f)}>
                查看素材
              </Button>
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
            await load();
            onChanged?.();
          } catch (e) {
            onError(`删除失败：${String(e)}`);
          } finally { setBusy(false); }
        }}
      />
      <Dialog open={createOpen} onClose={() => setCreateOpen(false)} title="新建智能文件夹">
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
            规则以 JSON 保存：{"{tag_id, ai_tag, favorite, rating, kind, date_from, date_to}"} 的组合；留空的字段不限定。
          </p>
        </div>
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setCreateOpen(false)}>取消</Button>
          <Button disabled={!name.trim() || busy} onClick={create}>
            创建
          </Button>
        </div>
      </Dialog>
    </div>
  );
}
