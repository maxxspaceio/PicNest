import React, { useEffect, useState } from "react";
import { api, convertFileSrc, type Memory } from "../lib/api";
import { Button, ConfirmDialog, Spinner } from "./ui";
import { IconEyeOff } from "./icons";

function dateRange(m: Memory): string {
  const fmt = (s: string) => {
    const [y, mo, d] = s.slice(0, 10).split("-").map(Number);
    return `${y}年${mo}月${d}日`;
  };
  return m.start_at.slice(0, 10) === m.end_at.slice(0, 10)
    ? fmt(m.start_at)
    : `${fmt(m.start_at)} – ${fmt(m.end_at)}`;
}

/** 回忆/旅行卡片：时间间隔 + 地点簇自动生成，可隐藏（持久化）。 */
export default function MemoriesView({
  onOpenMemory,
  onError,
  onChanged,
}: {
  onOpenMemory: (memory: Memory) => void;
  onError: (msg: string) => void;
  onChanged?: () => void;
}) {
  const [memories, setMemories] = useState<Memory[]>([]);
  const [hiddenCount, setHiddenCount] = useState(0);
  const [loading, setLoading] = useState(true);
  const [hideTarget, setHideTarget] = useState<Memory | null>(null);
  const [busy, setBusy] = useState(false);

  const load = async (silent = false) => {
    if (!silent) setLoading(true);
    try {
      const out = await api.listMemories();
      setMemories(out.memories);
      setHiddenCount(out.hidden_count);
      if (silent) onChanged?.();
    } catch (e) {
      onError(`加载回忆失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => { void load(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, []);

  if (loading) {
    return <div className="flex h-full items-center justify-center"><Spinner label="正在生成回忆…" /></div>;
  }

  return (
    <div className="h-full overflow-y-auto bg-[#F5F5F7] px-6 py-5">
      <div className="mb-4 flex items-end justify-between">
        <div>
          <h2 className="text-[22px] font-semibold tracking-tight">回忆</h2>
          <p className="mt-0.5 text-xs text-[#86868B]">
            按拍摄时间间隔与地点自动生成；无定位的照片按时间簇归组。{hiddenCount > 0 ? `已隐藏 ${hiddenCount} 条。` : ""}
          </p>
        </div>
        <div className="flex gap-2">
          {hiddenCount > 0 && (
            <Button
              variant="outline" size="sm" disabled={busy}
              onClick={async () => {
                setBusy(true);
                try { await api.unhideAllMemories(); await load(true); }
                catch (e) { onError(`恢复隐藏回忆失败：${String(e)}`); }
                finally { setBusy(false); }
              }}
            >
              恢复已隐藏（{hiddenCount}）
            </Button>
          )}
          <Button variant="outline" size="sm" onClick={() => void load()}>刷新</Button>
        </div>
      </div>

      {memories.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-2 py-20 text-center text-[#86868B]">
          <p className="text-[15px] font-medium text-[#1D1D1F]">暂无回忆</p>
          <p className="max-w-md text-xs leading-relaxed">
            同一时间段（间隔不超过 3 天）拍满 3 张以上会自动生成回忆卡片；带 GPS 且跨度超过一天的会标为旅行。
          </p>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {memories.map((m) => (
            <article key={m.key} className="group relative overflow-hidden rounded-[14px] bg-white shadow-[0_1px_4px_rgba(0,0,0,0.06)]">
              <button type="button" onClick={() => onOpenMemory(m)} className="block w-full text-left">
                <div className="relative aspect-[16/10] bg-[#EDEDF0]">
                  {m.cover_thumb_small && (
                    <img src={convertFileSrc(m.cover_thumb_small)} alt={m.title} className="h-full w-full object-cover" loading="lazy" />
                  )}
                  <span className="absolute left-3 top-3 rounded-full bg-black/60 px-2.5 py-0.5 text-[11px] font-medium text-white backdrop-blur">
                    {m.kind === "trip" ? "旅行" : "回忆"}
                  </span>
                </div>
                <div className="px-4 py-3">
                  <p className="truncate text-[15px] font-semibold tracking-tight" title={m.title}>{m.title}</p>
                  <p className="mt-0.5 text-xs tabular-nums text-[#86868B]">
                    {dateRange(m)} · {m.count.toLocaleString()} 张{m.place_name ? ` · ${m.place_name}` : ""}
                  </p>
                </div>
              </button>
              <button
                type="button"
                title="隐藏这条回忆"
                aria-label={`隐藏回忆 ${m.title}`}
                onClick={() => setHideTarget(m)}
                className="absolute right-3 top-3 flex h-7 w-7 items-center justify-center rounded-full bg-black/45 text-white opacity-0 backdrop-blur transition hover:bg-black/60 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
              >
                <IconEyeOff size={14} />
              </button>
            </article>
          ))}
        </div>
      )}

      <ConfirmDialog
        open={hideTarget !== null}
        title="隐藏这条回忆"
        message={<>确定隐藏「{hideTarget?.title}」吗？只隐藏这张回忆卡片，不会隐藏或删除任何照片；之后可在本页顶部恢复全部已隐藏回忆。</>}
        confirmLabel="隐藏回忆"
        busy={busy}
        onCancel={() => setHideTarget(null)}
        onConfirm={async () => {
          if (!hideTarget) return;
          setBusy(true);
          try {
            await api.hideMemory(hideTarget.key);
            setHideTarget(null);
            await load(true);
          } catch (e) { onError(`隐藏回忆失败：${String(e)}`); }
          finally { setBusy(false); }
        }}
      />
    </div>
  );
}
