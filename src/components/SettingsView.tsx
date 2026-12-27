import React, { useEffect, useState } from "react";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import { api, formatSize, DEFAULT_AI_LABELS, loadAiLabels, saveAiLabelsLocal, type AiStatus, type IndexQueueStatus, type LibraryStats, type OcrStatus, type SemanticStatus, type TaskProgress } from "../lib/api";
import { Badge, Button, ConfirmDialog, Input, Spinner } from "./ui";

export default function SettingsView({ onError, onChanged }: { onError: (msg: string) => void; onChanged?: () => void }) {
  const [ai, setAi] = useState<AiStatus | null>(null);
  const [stats, setStats] = useState<LibraryStats | null>(null);
  const [loading, setLoading] = useState(true);
  const [downloading, setDownloading] = useState<string | null>(null);
  const [labels, setLabels] = useState<string[]>(() => loadAiLabels());
  const [newLabel, setNewLabel] = useState("");
  const [classifyMsg, setClassifyMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [ocr, setOcr] = useState<OcrStatus | null>(null);
  const [ocrMsg, setOcrMsg] = useState<string | null>(null);
  const [clearOcrOpen, setClearOcrOpen] = useState(false);
  const [semantic, setSemantic] = useState<SemanticStatus | null>(null);
  const [semanticMsg, setSemanticMsg] = useState<string | null>(null);
  const [clearSemanticOpen, setClearSemanticOpen] = useState(false);
  const [queue, setQueue] = useState<IndexQueueStatus | null>(null);
  const [backupMsg, setBackupMsg] = useState<string | null>(null);
  const [backupBusy, setBackupBusy] = useState<string | null>(null);
  const [tasks, setTasks] = useState<TaskProgress[]>([]);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const [q, t] = await Promise.all([api.getIndexQueueStatus(), api.getTaskProgress()]);
        if (alive) { setQueue(q); setTasks(t); }
      } catch { /* 轮询失败不打扰 */ }
    };
    tick();
    const id = setInterval(tick, 1000);
    return () => { alive = false; clearInterval(id); };
  }, []);

  const load = async (silent = false) => {
    if (!silent) setLoading(true);
    try {
      const [a, s, o, sem] = await Promise.all([api.getAiStatus(), api.getLibraryStats(), api.getOcrStatus(), api.getSemanticStatus()]);
      setSemantic(sem);
      setAi(a);
      setStats(s);
      setOcr(o);
      if (silent) onChanged?.();
    } catch (e) {
      onError(`加载设置失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const download = async (kind: "clip" | "face" | "ocr" | "cnclip") => {
    setDownloading(kind);
    try {
      const r = await api.downloadModel(kind);
      if (!r.ok && r.message.includes("已取消")) {
        setClassifyMsg(r.message);
      } else if (!r.ok) {
        onError(`下载${kind === "clip" ? "CLIP" : kind === "face" ? "人脸" : kind === "ocr" ? "OCR" : "语义"}模型失败：${r.message}`);
      }
      await load(true);
    } catch (e) {
      onError(`下载模型失败：${String(e)}`);
    } finally {
      setDownloading(null);
    }
  };

  const persistLabels = async (next: string[]) => {
    setLabels(next);
    saveAiLabelsLocal(next);
    try {
      const ok = await api.saveAiLabels(next);
      if (!ok) onError("保存 AI 标签词表到后端失败（已保存到本地，分类时可能仍用旧词表）。");
    } catch (e) {
      onError(`保存 AI 标签词表失败：${String(e)}（已保存到本地）`);
    }
  };

  const taskOf = (kind: string) => tasks.find((t) => t.kind === kind && t.running);
  const cancel = async (kind: string) => {
    try { await api.cancelTask(kind); }
    catch (e) { onError(`取消任务失败：${String(e)}`); }
  };
  const taskLine = (kind: string, unit: "items" | "bytes" = "items", showCancel = true) => {
    const t = taskOf(kind);
    if (!t) return null;
    const pct = t.total > 0 ? Math.min(100, Math.round((t.done / t.total) * 100)) : null;
    const amount = unit === "bytes"
      ? `${formatSize(t.done)}${t.total > 0 ? ` / ${formatSize(t.total)}` : ""}`
      : `${t.done.toLocaleString()}${t.total > 0 ? ` / ${t.total.toLocaleString()}` : ""}`;
    return (
      <span className="inline-flex items-center gap-2 text-xs tabular-nums text-[#86868B]">
        <span>{t.label}{t.phase && t.phase !== t.label ? ` · ${t.phase}` : ""}：{amount}{pct !== null ? `（${pct}%）` : ""}</span>
        {showCancel && <Button size="sm" variant="outline" onClick={() => cancel(kind)}>取消</Button>}
      </span>
    );
  };

  if (loading) {
    return (
      <div className="flex h-full items-center justify-center">
        <Spinner label="正在加载设置…" />
      </div>
    );
  }

  return (
    <div className="h-full overflow-y-auto bg-[#F5F5F7] px-6 py-5">
      <h2 className="mb-5 text-[22px] font-semibold tracking-tight">设置</h2>
      <div className="max-w-2xl space-y-7">
        {/* AI 模型状态 */}
        <div><h3 className="mb-1.5 px-1 text-xs font-medium uppercase tracking-[0.04em] text-[#86868B]">AI 模型</h3>
        <section className="rounded-[10px] bg-white px-4 py-1">
          <dl className="text-[13px]">
            <div className="flex min-h-[44px] items-center justify-between gap-3 border-b border-black/[0.06] py-2 last:border-0">
              <dt>AI 分类模型（Chinese-CLIP，与语义搜索共用，约 190.8MB）</dt>
              <dd className="flex items-center gap-2">
                {ai?.clip_available ? (
                  <Badge color="green">已下载</Badge>
                ) : (
                  <Badge color="orange">未下载</Badge>
                )}
                {!ai?.clip_available && (
                  <Button
                    size="sm"
                    disabled={downloading !== null}
                    onClick={() => download("clip")}
                  >
                    {downloading === "clip" ? "下载中…" : "下载"}
                  </Button>
                )}
                {downloading === "clip" && (
                  <Button size="sm" variant="outline" onClick={() => cancel("download")}>取消</Button>
                )}
              </dd>
            </div>
            <div className="flex min-h-[44px] items-center justify-between gap-3 border-b border-black/[0.06] py-2 last:border-0">
              <dt>人脸模型（YuNet 检测 + SFace 识别，约 39MB）</dt>
              <dd className="flex items-center gap-2">
                {ai?.face_available ? (
                  <Badge color="green">已下载</Badge>
                ) : (
                  <Badge color="orange">未下载</Badge>
                )}
                {!ai?.face_available && (
                  <Button
                    size="sm"
                    disabled={downloading !== null}
                    onClick={() => download("face")}
                  >
                    {downloading === "face" ? "下载中…" : "下载"}
                  </Button>
                )}
                {downloading === "face" && (
                  <Button size="sm" variant="outline" onClick={() => cancel("download")}>取消</Button>
                )}
              </dd>
            </div>
            <div className="flex min-h-[44px] items-center justify-between gap-3 border-b border-black/[0.06] py-2 last:border-0">
              <dt>ffmpeg（视频元数据 / 首帧缩略图）</dt>
              <dd className="flex items-center gap-2">{ai?.ffmpeg_available ? <Badge color="green">可用</Badge> : <><Badge color="orange">不可用</Badge><span className="text-xs text-[#86868B]">安装 ffmpeg 并加入 PATH 后重启应用；无它时视频时长/封面可能缺失，不影响图片</span></>}</dd>
            </div>
          </dl>
          <p className="mt-3 border-t border-black/[0.06] pt-3 text-xs leading-relaxed text-[#86868B]">
            模型目录：{ai?.models_dir ?? "—"}
            {ai?.note ? ` · ${ai.note}` : ""}
            <br />
            模型下载走国内镜像优先、官方源兜底，支持断点续传与自动重试；中断后再次点击会从断点继续，取消下载同样保留断点。
          </p>
          {taskOf("download") && <p className="mt-2">{taskLine("download", "bytes", false)}</p>}
          {!ai?.clip_available && (
            <p className="mt-2 rounded-lg bg-[#FFF7E8] p-2.5 text-xs leading-relaxed text-[#8A5A00]">
              未下载 Chinese-CLIP 模型时，自动分类只能按拍摄信息、文件名和尺寸粗略推断，结果仅供参考；下载后按画面内容做中文标签分类，并同时启用语义搜索。
            </p>
          )}
          {!ai?.face_available && (
            <p className="mt-2 rounded-lg bg-[#FFF7E8] p-2.5 text-xs leading-relaxed text-[#8A5A00]">
              人脸模型未下载，可后台下载 / 跳过：未下载时人脸检测返回 0 张，不会编造人脸；跳过不影响浏览、标签与去重。
            </p>
          )}
          <div className="flex flex-wrap gap-2 border-t border-black/[0.06] py-3">
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !!taskOf("classify")}
              title={taskOf("classify") ? "分类任务运行中" : undefined}
              onClick={async () => {
                setBusy(true);
                setClassifyMsg(null);
                try {
                  const r = await api.classifyAssets(null);
                  await load(true);
                  setClassifyMsg(
                    r.fallback
                      ? `粗略分类（未用 AI 模型）：已分类 ${r.classified} 项。${r.message}`
                      : `AI 分类完成：${r.classified} 项。${r.message}`,
                  );
                } catch (e) {
                  onError(`分类失败：${String(e)}`);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {taskOf("classify") ? "分类运行中…" : "重新分类全部素材（人工纠正不覆盖）"}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !ai?.face_available || !!taskOf("faces")}
              onClick={async () => {
                setBusy(true);
                try {
                  const r = await api.detectFaces(null);
                  await load(true);
                  setClassifyMsg(
                    r.used_model
                      ? `人脸检测完成：${r.faces} 张人脸。${r.message}`
                      : `模型未下载：人脸检测返回 0 张。${r.message}`,
                  );
                } catch (e) {
                  onError(`人脸检测失败：${String(e)}`);
                } finally {
                  setBusy(false);
                }
              }}
              title={ai?.face_available ? "" : "需先下载人脸模型"}
            >
              {taskOf("faces") ? "人脸检测运行中…" : "运行人脸检测"}
            </Button>
          </div>
          {(taskOf("classify") || taskOf("faces")) && (
            <p className="mb-3 flex flex-wrap gap-4">{taskLine("classify")}{taskLine("faces")}</p>
          )}
          {classifyMsg && (
            <p className="mb-3 rounded-lg bg-[#F5F5F7] p-2.5 text-xs text-[#86868B]">{classifyMsg}</p>
          )}
        </section></div>


        {/* 自动后台索引 */}
        <div><h3 className="mb-1.5 px-1 text-xs font-medium uppercase tracking-[0.04em] text-[#86868B]">自动后台索引</h3>
        <section className="rounded-[10px] bg-white px-4 py-3">
          <p className="text-[13px] leading-relaxed">
            导入或扫描完成后，会自动增量运行 OCR、语义、人脸与 AI 分类，只处理未索引项，可暂停、断点续跑。
            对应模型未下载的任务会跳过并在下方说明，下载后会自动补跑。手动入口仍在各模型区保留。
          </p>
          <dl className="mt-3 space-y-1 text-[13px] tabular-nums text-[#86868B]">
            <div className="flex justify-between"><dt>状态</dt><dd className="text-[#1D1D1F]">{queue ? (queue.state === "running" ? `运行中 · ${queue.current}` : queue.state === "paused" ? "已暂停" : "空闲") : "—"}</dd></div>
            <div className="flex justify-between"><dt>待处理</dt><dd>OCR {queue?.pending_ocr ?? "—"} · 语义 {queue?.pending_semantic ?? "—"} · 人脸 {queue?.pending_faces ?? "—"} · 分类 {queue?.pending_classify ?? "—"}</dd></div>
            {queue && queue.total > 0 && (
              <div className="flex justify-between"><dt>当前进度</dt><dd>{queue.done.toLocaleString()} / {queue.total.toLocaleString()}</dd></div>
            )}
          </dl>
          {queue && queue.total > 0 && queue.state !== "idle" && (
            <div className="mt-3 h-1 overflow-hidden rounded-full bg-black/[0.08]">
              <div className="h-full rounded-full bg-[#AF52DE] transition-all duration-200" style={{ width: `${Math.min(100, (queue.done / queue.total) * 100)}%` }} />
            </div>
          )}
          {queue?.last_message && (
            <p className="mt-3 rounded-lg bg-[#F5F5F7] p-2.5 text-xs leading-relaxed text-[#86868B]">{queue.last_message}</p>
          )}
          <div className="mt-3 flex flex-wrap gap-2 border-t border-black/[0.06] pt-3">
            <Button size="sm" variant="outline" onClick={async () => {
              try { await api.enqueueIndexQueue(); }
              catch (e) { onError(`启动自动索引失败：${String(e)}`); }
            }}>
              立即运行自动索引
            </Button>
            <Button size="sm" variant="outline" disabled={!queue || queue.state === "idle"} title={!queue || queue.state === "idle" ? "自动索引空闲，无可暂停" : undefined} onClick={async () => {
              try { await api.setIndexQueuePaused(queue?.state !== "paused"); }
              catch (e) { onError(`暂停/恢复失败：${String(e)}`); }
            }}>
              {queue?.state === "paused" ? "恢复" : "暂停"}
            </Button>
            <Button size="sm" variant="outline" disabled={!queue || queue.state === "idle"} title={!queue || queue.state === "idle" ? "自动索引空闲，无可取消" : undefined} onClick={() => cancel("index_queue")}>
              取消本轮
            </Button>
          </div>
        </section></div>

        {/* OCR 文字搜索 */}
        <div><h3 className="mb-1.5 px-1 text-xs font-medium uppercase tracking-[0.04em] text-[#86868B]">OCR 文字搜索</h3>
        <section className="rounded-[10px] bg-white px-4 py-1">
          <dl className="text-[13px]">
            <div className="flex min-h-[44px] items-center justify-between gap-3 border-b border-black/[0.06] py-2 last:border-0">
              <dt>PP-OCRv4 中文模型（检测+识别+字典，约 15.6MB）</dt>
              <dd className="flex items-center gap-2">
                {ocr?.model_available ? <Badge color="green">已下载</Badge> : <Badge color="orange">未下载</Badge>}
                {!ocr?.model_available && (
                  <Button size="sm" disabled={downloading !== null} onClick={() => download("ocr")}>
                    {downloading === "ocr" ? "下载中…" : "下载"}
                  </Button>
                )}
                {downloading === "ocr" && (
                  <Button size="sm" variant="outline" onClick={() => cancel("download")}>取消</Button>
                )}
              </dd>
            </div>
            <div className="flex min-h-[44px] items-center justify-between gap-3 border-b border-black/[0.06] py-2 last:border-0">
              <dt>已索引图片</dt>
              <dd className="tabular-nums text-[#86868B]">{ocr ? `${ocr.indexed.toLocaleString()} / ${ocr.total_images.toLocaleString()}` : "—"}</dd>
            </div>
          </dl>
          <p className="mt-3 border-t border-black/[0.06] pt-3 text-xs leading-relaxed text-[#86868B]">
            {ocr?.note ?? ""} 索引后可在顶部搜索图片里的文字（如搜「银行卡」）；银行卡号、身份证号等长数字串脱敏后才存入索引，不存完整号码。索引增量运行，已识别的图片自动跳过。
          </p>
          <div className="flex flex-wrap items-center gap-2 border-t border-black/[0.06] py-3">
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !ocr?.model_available || !!taskOf("ocr")}
              title={taskOf("ocr") ? "OCR 索引运行中" : ocr?.model_available ? undefined : "需先下载 OCR 模型"}
              onClick={async () => {
                setBusy(true);
                setOcrMsg(null);
                try {
                  const r = await api.runOcrIndex(null);
                  setOcrMsg(r.errors.length > 0 ? `${r.message} 部分失败：${r.errors.slice(0, 3).join("；")}` : r.message);
                  await load(true);
                } catch (e) {
                  onError(`OCR 索引失败：${String(e)}`);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {taskOf("ocr") ? "OCR 索引运行中…" : "运行 OCR 索引"}
            </Button>
            <Button size="sm" variant="outline" disabled={busy || !ocr || ocr.indexed === 0} title={!ocr || ocr.indexed === 0 ? "尚无 OCR 索引可清除" : undefined} onClick={() => setClearOcrOpen(true)}>
              清除 OCR 索引
            </Button>
            {taskLine("ocr")}
          </div>
          {ocrMsg && <p className="mb-3 rounded-lg bg-[#F5F5F7] p-2.5 text-xs text-[#86868B]">{ocrMsg}</p>}
          <ConfirmDialog
            open={clearOcrOpen}
            title="清除 OCR 索引"
            message={<>确定清除全部 OCR 索引吗？已识别的图片文字将从搜索索引中移除，照片文件本身不受影响；之后可重新运行 OCR 索引。</>}
            confirmLabel="清除索引"
            destructive
            busy={busy}
            onCancel={() => setClearOcrOpen(false)}
            onConfirm={async () => {
              setBusy(true);
              try {
                const n = await api.clearOcrIndex();
                setOcrMsg(`已清除 ${n.toLocaleString()} 条 OCR 索引。`);
                setClearOcrOpen(false);
                await load(true);
              } catch (e) {
                onError(`清除 OCR 索引失败：${String(e)}`);
              } finally {
                setBusy(false);
              }
            }}
          />
        </section></div>


        {/* 语义搜索 */}
        <div><h3 className="mb-1.5 px-1 text-xs font-medium uppercase tracking-[0.04em] text-[#86868B]">语义搜索</h3>
        <section className="rounded-[10px] bg-white px-4 py-1">
          <dl className="text-[13px]">
            <div className="flex min-h-[44px] items-center justify-between gap-3 border-b border-black/[0.06] py-2 last:border-0">
              <dt>Chinese-CLIP 模型（与上方「AI 模型」为同一个，只需下载一次）</dt>
              <dd className="flex items-center gap-2">
                {semantic?.model_available ? <Badge color="green">已下载</Badge> : <Badge color="orange">未下载</Badge>}
                {!semantic?.model_available && (
                  <span className="text-xs text-[#86868B]">在上方「AI 模型」区下载</span>
                )}
              </dd>
            </div>
            <div className="flex min-h-[44px] items-center justify-between gap-3 border-b border-black/[0.06] py-2 last:border-0">
              <dt>已索引图片</dt>
              <dd className="tabular-nums text-[#86868B]">{semantic ? `${semantic.indexed.toLocaleString()} / ${semantic.total_images.toLocaleString()}` : "—"}</dd>
            </div>
          </dl>
          <p className="mt-3 border-t border-black/[0.06] pt-3 text-xs leading-relaxed text-[#86868B]">
            {semantic?.note ?? ""} 索引后可用中文描述找图（如搜「银行卡」「海边日落」），也可用搜索框的麦克风语音输入；精确命中（文件名/OCR/AI 标签）排在前面，语义结果只显示真正匹配的并带「语义」标记，弱相关默认隐藏、可在结果区切换「显示全部」。索引增量运行，已索引图片自动跳过。
          </p>
          <div className="flex flex-wrap items-center gap-2 border-t border-black/[0.06] py-3">
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !semantic?.model_available || !!taskOf("semantic")}
              title={taskOf("semantic") ? "语义索引运行中" : semantic?.model_available ? undefined : "需先在上方 AI 模型区下载 Chinese-CLIP"}
              onClick={async () => {
                setBusy(true);
                setSemanticMsg(null);
                try {
                  const r = await api.runSemanticIndex(null);
                  setSemanticMsg(r.errors.length > 0 ? `${r.message} 部分失败：${r.errors.slice(0, 3).join("；")}` : r.message);
                  await load(true);
                } catch (e) {
                  onError(`语义索引失败：${String(e)}`);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {taskOf("semantic") ? "语义索引运行中…" : "运行语义索引"}
            </Button>
            <Button size="sm" variant="outline" disabled={busy || !semantic || semantic.indexed === 0} title={!semantic || semantic.indexed === 0 ? "尚无语义索引可清除" : undefined} onClick={() => setClearSemanticOpen(true)}>
              清除语义索引
            </Button>
            {taskLine("semantic")}
          </div>
          {semanticMsg && <p className="mb-3 rounded-lg bg-[#F5F5F7] p-2.5 text-xs text-[#86868B]">{semanticMsg}</p>}
          <ConfirmDialog
            open={clearSemanticOpen}
            title="清除语义索引"
            message={<>确定清除全部语义索引吗？描述找图将不可用，照片文件本身不受影响；之后可重新运行语义索引。</>}
            confirmLabel="清除索引"
            destructive
            busy={busy}
            onCancel={() => setClearSemanticOpen(false)}
            onConfirm={async () => {
              setBusy(true);
              try {
                const n = await api.clearSemanticIndex();
                setSemanticMsg(`已清除 ${n.toLocaleString()} 条语义索引。`);
                setClearSemanticOpen(false);
                await load(true);
              } catch (e) {
                onError(`清除语义索引失败：${String(e)}`);
              } finally {
                setBusy(false);
              }
            }}
          />
        </section></div>

        {/* AI 标签词表 */}
        <div><h3 className="mb-1.5 px-1 text-xs font-medium uppercase tracking-[0.04em] text-[#86868B]">自定义 AI 标签词表</h3>
        <section className="rounded-[10px] bg-white p-4">
          <p className="mb-3 text-xs leading-relaxed text-[#86868B]">
            分类时使用的候选标签，保存在本机并同步给分类引擎。改动后重新运行自动分类即可生效。
          </p>
          <div className="mb-3 flex flex-wrap gap-1.5">
            {labels.map((l) => (
              <Badge
                key={l}
                color="indigo"
                onRemove={() => persistLabels(labels.filter((x) => x !== l))}
              >
                {l}
              </Badge>
            ))}
            {labels.length === 0 && <span className="text-xs text-[#86868B]">词表为空，将使用内置默认词表。</span>}
          </div>
          <div className="flex gap-2">
            <Input className="flex-1"
              value={newLabel}
              onChange={(e) => setNewLabel(e.target.value)}
              placeholder="输入新标签，回车添加"
              onKeyDown={(e) => {
                if (e.key === "Enter" && newLabel.trim() && !labels.includes(newLabel.trim())) {
                  persistLabels([...labels, newLabel.trim()]);
                  setNewLabel("");
                }
              }}
            />
            <Button
              variant="outline"
              disabled={!newLabel.trim() || labels.includes(newLabel.trim())}
              title={labels.includes(newLabel.trim()) && newLabel.trim() ? "词表里已有这个标签" : !newLabel.trim() ? "先输入标签" : undefined}
              onClick={() => {
                persistLabels([...labels, newLabel.trim()]);
                setNewLabel("");
              }}
            >
              添加
            </Button>
            <Button variant="ghost" disabled={labels.join("\u0000") === DEFAULT_AI_LABELS.join("\u0000")} title={labels.join("\u0000") === DEFAULT_AI_LABELS.join("\u0000") ? "已是内置默认词表" : "恢复内置默认词表"} onClick={() => persistLabels([...DEFAULT_AI_LABELS])}>
              恢复默认
            </Button>
          </div>
        </section></div>

        {/* 库 / 缓存信息 */}
        <div><h3 className="mb-1.5 px-1 text-xs font-medium uppercase tracking-[0.04em] text-[#86868B]">库与缓存</h3>
        <section className="rounded-[10px] bg-white px-4 py-1">
          {stats && (
            <dl className="text-[13px]">
              <div className="flex min-h-[40px] items-center justify-between border-b border-black/[0.06] py-2 last:border-0"><dt>素材总数</dt><dd className="tabular-nums text-[#86868B]">{stats.total}（图片 {stats.images} / 视频 {stats.videos}）</dd></div>
              <div className="flex min-h-[40px] items-center justify-between border-b border-black/[0.06] py-2 last:border-0"><dt>占用体积</dt><dd className="tabular-nums text-[#86868B]">{formatSize(stats.total_size)}</dd></div>
              <div className="flex min-h-[40px] items-center justify-between border-b border-black/[0.06] py-2 last:border-0"><dt>已扫描</dt><dd className="tabular-nums text-[#86868B]">{stats.scanned}</dd></div>
              <div className="flex min-h-[40px] items-center justify-between border-b border-black/[0.06] py-2 last:border-0"><dt>标签 / 人物 / 重复组</dt><dd className="tabular-nums text-[#86868B]">{stats.tags} / {stats.persons} / {stats.duplicates}</dd></div>
            </dl>
          )}
          <p className="border-t border-black/[0.06] py-3 text-xs leading-relaxed text-[#86868B]">
            缩略图缓存分网格小图与预览大图两档，3 万张约占 3–6GB。缓存可安全删除，之后浏览时会自动重新生成（原图不受影响）。
          </p>
          <div className="flex flex-wrap gap-2 border-t border-black/[0.06] py-3">
            <Button
              size="sm"
              variant="outline"
              disabled={backupBusy !== null}
              onClick={async () => {
                if (backupBusy) return;
                setBackupBusy("backup");
                try {
                  const path = await saveDialog({
                    title: "备份库（生成文件夹，用于恢复）",
                    defaultPath: "picnest-backup",
                  });
                  if (!path) return;
                  const r = await api.backupLibrary(path);
                  if (!r.ok) onError(`备份失败：${r.message}`);
                  else setBackupMsg(`备份完成：${path}（含数据库与元数据，可用于恢复）`);
                } catch (e) {
                  onError(`备份失败：${String(e)}`);
                } finally { setBackupBusy(null); }
              }}
            >
              {backupBusy === "backup" ? "备份中…" : "备份库"}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={backupBusy !== null}
              onClick={async () => {
                if (backupBusy) return;
                setBackupBusy("export");
                try {
                  const path = await saveDialog({
                    title: "导出库（数据库 + 元数据 JSON，用于迁移）",
                    defaultPath: "picnest-export",
                  });
                  if (!path) return;
                  const r = await api.exportLibrary(path);
                  if (!r.ok) onError(`导出失败：${r.message}`);
                  else setBackupMsg(`导出完成：${path}（数据库 + 元数据 JSON，便于迁移或二次处理）`);
                } catch (e) {
                  onError(`导出失败：${String(e)}`);
                } finally { setBackupBusy(null); }
              }}
            >
              {backupBusy === "export" ? "导出中…" : "导出库"}
            </Button>
            {taskLine("export")}
          </div>
          <p className="pb-3 text-xs leading-relaxed text-[#86868B]">备份库用于日后恢复（数据库+元数据打包）；导出库多一份可读的元数据 JSON，便于迁移到其他工具。两者都不复制照片原文件。</p>
          {backupMsg && <p className="mb-3 rounded-lg bg-[#E8F5E9] p-2.5 text-xs text-[#1D1D1F]">{backupMsg}</p>}
        </section></div>
      </div>
    </div>
  );
}
