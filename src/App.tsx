import React, { useCallback, useEffect, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  api,
  convertFileSrc,
  formatSize,
  type AiTagCount,
  type Album,
  type Asset,
  type AssetFilter,
  type LibraryStats,
  type ScanProgress,
  type SmartFolder,
  type Tag,
  type IndexQueueStatus,
  type TimeBucket,
} from "./lib/api";
import { Button, ConfirmDialog, Dialog, ErrorBar, Input, Select, Spinner } from "./components/ui";
import { IconAlbum, IconClock, IconCopy, IconEyeOff, IconPanorama, IconScreenshot, IconFolder, IconGrid, IconHeart, IconImage, IconImport, IconMic, IconPlay, IconPlus, IconSearch, IconSettings, IconSliders, IconSparkles, IconTag, IconTrash, IconUser, IconVideo, IconX } from "./components/icons";
import VirtualGrid from "./components/VirtualGrid";
import DetailPanel from "./components/DetailPanel";
import BatchBar from "./components/BatchBar";
import DuplicatesView from "./components/DuplicatesView";
import PersonsView from "./components/PersonsView";
import SmartFoldersView from "./components/SmartFoldersView";
import SettingsView from "./components/SettingsView";
import RecentlyDeletedView from "./components/RecentlyDeletedView";
import Viewer from "./components/Viewer";
import ContextMenu, { type MenuState } from "./components/ContextMenu";
import { isWithinLibrary } from "./components/BatchBar";

type View =
  | { type: "all" }
  | { type: "images" }
  | { type: "videos" }
  | { type: "favorites" }
  | { type: "tag"; tagId: number; name: string }
  | { type: "ai_tag"; name: string }
  | { type: "album"; albumId: number; name: string }
  | { type: "persons" }
  | { type: "person"; personId: number; personName?: string }
  | { type: "duplicates" }
  | { type: "smart"; folderId: number; name: string }
  | { type: "settings" }
  | { type: "collection"; key: string; name: string }
  | { type: "recently_deleted" };

const PAGE_LIMIT = 200;
const TAG_COLORS = ["indigo", "red", "orange", "green", "blue", "purple"];

export default function App() {
  const [view, setView] = useState<View>({ type: "all" });
  const [stats, setStats] = useState<LibraryStats | null>(null);
  const [tags, setTags] = useState<Tag[]>([]);
  const [aiTags, setAiTags] = useState<AiTagCount[]>([]);
  const [smartFolders, setSmartFolders] = useState<SmartFolder[]>([]);
  const [albums, setAlbums] = useState<Album[]>([]);
  const [newAlbumName, setNewAlbumName] = useState("");
  const [deleteAlbumTarget, setDeleteAlbumTarget] = useState<Album | null>(null);
  const [renameAlbumTarget, setRenameAlbumTarget] = useState<Album | null>(null);
  const [renameAlbumName, setRenameAlbumName] = useState("");
  const [folders, setFolders] = useState<string[]>([]);
  const [items, setItems] = useState<Asset[]>([]);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [scan, setScan] = useState<ScanProgress | null>(null);
  const [indexQueue, setIndexQueue] = useState<IndexQueueStatus | null>(null);
  const [importing, setImporting] = useState(false);

  // filters
  const [query, setQuery] = useState("");
  const [queryInput, setQueryInput] = useState("");
  const [listening, setListening] = useState(false);

  // 语音搜索：WebView 语音识别（webkitSpeechRecognition），不可用时明确提示
  const startVoiceSearch = () => {
    const w = window as unknown as Record<string, unknown>;
    const Ctor = (w.SpeechRecognition ?? w.webkitSpeechRecognition) as
      | (new () => {
          lang: string;
          interimResults: boolean;
          maxAlternatives: number;
          onresult: ((e: { results: ArrayLike<ArrayLike<{ transcript: string }>> }) => void) | null;
          onerror: ((e: { error?: string }) => void) | null;
          onend: (() => void) | null;
          start: () => void;
        })
      | undefined;
    if (!Ctor) {
      setError("当前 WebView 不支持语音识别，请打字搜索，或用 Windows 语音输入（Win+H）输入描述。");
      return;
    }
    try {
      const rec = new Ctor();
      rec.lang = "zh-CN";
      rec.interimResults = false;
      rec.maxAlternatives = 1;
      rec.onresult = (e) => {
        const text = e.results?.[0]?.[0]?.transcript?.trim() ?? "";
        if (text) {
          setQueryInput(text);
          setQuery(text);
        }
      };
      rec.onerror = (e) => {
        setListening(false);
        setError(`语音识别失败${e.error ? `（${e.error}）` : ""}，请打字搜索或用 Windows 语音输入（Win+H）。`);
      };
      rec.onend = () => setListening(false);
      setListening(true);
      rec.start();
    } catch (err) {
      setListening(false);
      setError(`语音识别不可用：${String(err)}。请打字搜索或用 Windows 语音输入（Win+H）。`);
    }
  };
  const [rating, setRating] = useState("");
  const [dateFrom, setDateFrom] = useState("");
  const [dateTo, setDateTo] = useState("");
  const [minSizeMB, setMinSizeMB] = useState("");
  const [maxSizeMB, setMaxSizeMB] = useState("");
  const [minDuration, setMinDuration] = useState("");
  const [maxDuration, setMaxDuration] = useState("");
  const [sort, setSort] = useState("taken_at_desc");

  const [selectedIds, setSelectedIds] = useState<Set<number>>(new Set());
  const [detailAsset, setDetailAsset] = useState<Asset | null>(null);
  const [viewerIndex, setViewerIndex] = useState<number | null>(null);
  const [viewerDeleteTarget, setViewerDeleteTarget] = useState<Asset | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [menuMove, setMenuMove] = useState<{ ids: number[]; dest: string; inLibrary: boolean } | null>(null);
  const [menuMoveAddLib, setMenuMoveAddLib] = useState(true);
  const [menuRename, setMenuRename] = useState<{ ids: number[] } | null>(null);
  const [menuRenamePattern, setMenuRenamePattern] = useState("{date}_{name}_{n}");
  const [menuDelete, setMenuDelete] = useState<{ ids: number[] } | null>(null);
  const [deleteSmartTarget, setDeleteSmartTarget] = useState<SmartFolder | null>(null);
  const [hiddenUnlocked, setHiddenUnlocked] = useState(false);
  const [hiddenConfirmOpen, setHiddenConfirmOpen] = useState(false);
  const [focusedIndex, setFocusedIndex] = useState(0);
  const [gridCell, setGridCell] = useState(() => {
    const v = Number(localStorage.getItem("picnest.gridCell"));
    return v >= 72 && v <= 360 ? v : 176;
  });
  const changeGridCell = useCallback((cell: number) => {
    setGridCell(cell);
    localStorage.setItem("picnest.gridCell", String(cell));
  }, []);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [toast, setToast] = useState<{ label: string; undo: () => Promise<void> } | null>(null);
  const undoStackRef = useRef<{ label: string; undo: () => Promise<void> }[]>([]);
  const toastTimerRef = useRef<number | null>(null);
  const columnsRef = useRef(6);
  const searchInputRef = useRef<HTMLInputElement>(null);

  /** 注册可撤销操作：底部 toast 5 秒 + Ctrl+Z 撤销最近一步。 */
  const pushUndo = useCallback((label: string, undo: () => Promise<void>) => {
    const entry = { label, undo };
    undoStackRef.current.push(entry);
    if (undoStackRef.current.length > 20) undoStackRef.current.shift();
    setToast(entry);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToast(null), 5000);
  }, []);

  const refreshRef = useRef<() => Promise<void>>(async () => {});
  const runUndo = useCallback(async () => {
    const entry = undoStackRef.current.pop();
    if (!entry) return;
    setToast(null);
    try {
      await entry.undo();
      await refreshRef.current();
    } catch (e) {
      setError(`撤销失败：${String(e)}`);
    }
  }, []);
  const [newTagName, setNewTagName] = useState("");
  const [showFilters, setShowFilters] = useState(false);
  const [deleteTagTarget, setDeleteTagTarget] = useState<Tag | null>(null);
  const [removeFolderTarget, setRemoveFolderTarget] = useState<string | null>(null);

  const itemsRef = useRef<Asset[]>([]);
  itemsRef.current = items;
  const offsetRef = useRef(0);
  const windowStartRef = useRef(0);
  const [timeBuckets, setTimeBuckets] = useState<TimeBucket[]>([]);
  const [loadingPrev, setLoadingPrev] = useState(false);

  const onError = useCallback((msg: string) => setError(msg), []);

  const buildFilter = useCallback(
    (offset: number): AssetFilter => {
      const f: AssetFilter = { offset, limit: PAGE_LIMIT, sort };
      if (query) f.query = query;
      if (rating) f.rating = Number(rating);
      if (dateFrom) f.date_from = dateFrom;
      if (dateTo) f.date_to = dateTo;
      if (minSizeMB) f.min_size = Math.round(Number(minSizeMB) * 1024 * 1024);
      if (maxSizeMB) f.max_size = Math.round(Number(maxSizeMB) * 1024 * 1024);
      if (minDuration) f.min_duration = Number(minDuration);
      if (maxDuration) f.max_duration = Number(maxDuration);
      switch (view.type) {
        case "images":
          f.kind = "image";
          break;
        case "videos":
          f.kind = "video";
          break;
        case "favorites":
          f.favorite = true;
          break;
        case "tag":
          f.tag_id = view.tagId;
          break;
        case "ai_tag":
          f.ai_tag = view.name;
          break;
        case "album":
          f.album_id = view.albumId;
          break;
        case "person":
          f.person_id = view.personId;
          break;
        case "smart":
          f.smart_folder_id = view.folderId;
          break;
        case "collection":
          f.collection = view.key;
          break;
        default:
          break;
      }
      return f;
    },
    [query, rating, dateFrom, dateTo, minSizeMB, maxSizeMB, minDuration, maxDuration, sort, view],
  );

  const loadPage = useCallback(
    async (offset: number, append: boolean) => {
      if (view.type === "duplicates" || view.type === "settings" || view.type === "persons" || view.type === "recently_deleted") return;
      if (append) setLoadingMore(true);
      else setLoading(true);
      try {
        const res = await api.listAssets(buildFilter(offset));
        setTotal(res.total);
        if (append) {
          setItems((prev) => [...prev, ...res.items]);
        } else {
          windowStartRef.current = offset;
          setItems(res.items);
        }
        offsetRef.current = offset + res.items.length;
      } catch (e) {
        setError(`加载素材失败：${String(e)}`);
      } finally {
        setLoading(false);
        setLoadingMore(false);
      }
    },
    [buildFilter, view.type],
  );

  const refreshAll = useCallback(async () => {
    try {
      const [s, t, sf, fo, at, al] = await Promise.all([
        api.getLibraryStats(),
        api.listTags(),
        api.listSmartFolders(),
        api.getFolders(),
        api.listAiTags().catch(() => [] as AiTagCount[]),
        api.listAlbums().catch(() => [] as Album[]),
      ]);
      setAlbums(al);
      setStats(s);
      setTags(t);
      setAiTags(at);
      setSmartFolders(sf);
      setFolders(fo);
    } catch (e) {
      setError(`加载库信息失败：${String(e)}`);
    }
  }, []);

  // initial load + reload when view / filters change
  useEffect(() => {
    setSelectedIds(new Set());
    setDetailAsset(null);
    setFocusedIndex(0);
    offsetRef.current = 0;
    loadPage(0, false);
  }, [loadPage]);

  useEffect(() => {
    refreshAll();
  }, [refreshAll]);


  // scan progress polling every 2s
  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const p = await api.getScanProgress();
        if (alive) setScan(p);
        const q = await api.getIndexQueueStatus().catch(() => null);
        if (alive && q) setIndexQueue(q);
      } catch {
        // polling failure must not blank the UI
      }
    };
    tick();
    const id = setInterval(tick, 2000);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, []);

  // when a scan finishes, refresh the grid
  const wasRunning = useRef(false);
  useEffect(() => {
    if (scan?.running) {
      wasRunning.current = true;
    } else if (wasRunning.current && scan && !scan.running) {
      wasRunning.current = false;
      refreshAll();
      loadPage(0, false);
    }
  }, [scan, refreshAll, loadPage]);

  const wasIndexing = useRef(false);
  useEffect(() => {
    if (indexQueue?.state === "running" || indexQueue?.state === "paused") {
      wasIndexing.current = true;
    } else if (wasIndexing.current && indexQueue?.state === "idle") {
      wasIndexing.current = false;
      refreshAll();
      loadPage(0, false);
    }
  }, [indexQueue?.state, refreshAll, loadPage]);

  const loadMore = useCallback(() => {
    if (offsetRef.current >= total || loadingMore) return;
    loadPage(offsetRef.current, true);
  }, [total, loadingMore, loadPage]);

  const isGridViewEarly =
    view.type !== "duplicates" && view.type !== "settings" && view.type !== "persons" && view.type !== "recently_deleted";
  const groupByMonth =
    (sort === "taken_at_desc" || sort === "taken_at_asc") && !query && isGridViewEarly;

  useEffect(() => {
    if (!groupByMonth) {
      setTimeBuckets([]);
      return;
    }
    let alive = true;
    api
      .listTimeBuckets(buildFilter(0))
      .then((b) => { if (alive) setTimeBuckets(b); })
      .catch(() => { if (alive) setTimeBuckets([]); });
    return () => { alive = false; };
  }, [groupByMonth, buildFilter]);

  /** 时间滚动条跳转：直接加载该月份起始 offset 的窗口，向上滚动再前置加载。 */
  const jumpToOffset = useCallback(
    (offset: number) => {
      setSelectedIds(new Set());
      setFocusedIndex(0);
      void loadPage(offset, false);
    },
    [loadPage],
  );

  const loadPrev = useCallback(async () => {
    if (windowStartRef.current <= 0 || loadingPrev) return;
    const start = Math.max(0, windowStartRef.current - PAGE_LIMIT);
    const limit = windowStartRef.current - start;
    setLoadingPrev(true);
    try {
      const filter = buildFilter(start);
      filter.limit = limit;
      const res = await api.listAssets(filter);
      windowStartRef.current = start;
      setItems((prev) => [...res.items, ...prev]);
      setFocusedIndex((i) => i + res.items.length);
    } catch (e) {
      setError(`加载更早素材失败：${String(e)}`);
    } finally {
      setLoadingPrev(false);
    }
  }, [buildFilter, loadingPrev]);

  const importFolders = async () => {
    try {
      const picked = await openDialog({
        directory: true,
        multiple: true,
        title: "选择要导入的文件夹",
      });
      if (!picked) return;
      const paths = Array.isArray(picked) ? picked : [picked];
      setImporting(true);
      const r = await api.importFolders(paths);
      await refreshAll();
      await loadPage(0, false);
      if (r.errors.length > 0) setError(`导入部分失败：${r.errors.join("; ")}`);
    } catch (e) {
      setError(`导入失败：${String(e)}`);
    } finally {
      setImporting(false);
    }
  };

  const lastSelectedIndexRef = useRef<number | null>(null);
  const toggleSelect = (id: number, additive: boolean, shiftKey = false) => {
    const idx = itemsRef.current.findIndex((a) => a.id === id);
    if (shiftKey && lastSelectedIndexRef.current !== null && idx >= 0) {
      const [lo, hi] = [Math.min(lastSelectedIndexRef.current, idx), Math.max(lastSelectedIndexRef.current, idx)];
      const rangeIds = itemsRef.current.slice(lo, hi + 1).map((a) => a.id);
      setSelectedIds((prev) => new Set([...prev, ...rangeIds]));
      return;
    }
    if (idx >= 0) lastSelectedIndexRef.current = idx;
    setSelectedIds((prev) => {
      const next = additive ? new Set(prev) : new Set<number>();
      if (next.has(id) && additive) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const [selectingAll, setSelectingAll] = useState(false);
  const selectAllCurrentView = useCallback(async () => {
    setSelectingAll(true);
    try {
      const ids = await api.listAssetIds(buildFilter(0));
      setSelectedIds(new Set(ids));
    } catch (e) {
      setError(`全选失败：${String(e)}`);
    } finally {
      setSelectingAll(false);
    }
  }, [buildFilter]);

  // Ctrl+A / Cmd+A 全选当前视图（输入框内不拦截）
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
        const el = e.target as HTMLElement;
        if (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable)) return;
        if (view.type === "duplicates" || view.type === "settings" || view.type === "persons" || view.type === "recently_deleted") return;
        if (view.type === "smart" && view.folderId === -1) return;
        if (viewerIndex !== null || document.querySelector('[role="dialog"]')) return;
        e.preventDefault();
        selectAllCurrentView();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selectAllCurrentView, view, viewerIndex]);

  // 键盘体系：方向键焦点、空格/Enter 查看、F 收藏、Delete 删除、1-5 评分、
  // Ctrl+F 搜索、? 快捷键表、Ctrl+Z 撤销。输入框/查看器打开时不拦截。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement;
      if (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable)) return;
      if (viewerIndex !== null || menu) return;
      if (document.querySelector('[role="dialog"]')) return;
      if (view.type === "smart" && view.folderId === -1) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        void runUndo();
        return;
      }
      if (view.type === "duplicates" || view.type === "settings" || view.type === "persons" || view.type === "recently_deleted") return;
      const list = itemsRef.current;
      if (list.length === 0) return;
      const cols = Math.max(1, columnsRef.current);
      const focused = list[Math.min(focusedIndex, list.length - 1)];
      const targetIds = selectedIds.size > 0 ? [...selectedIds] : focused ? [focused.id] : [];
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      switch (e.key) {
        case "ArrowRight":
          e.preventDefault();
          setFocusedIndex((i) => Math.min(list.length - 1, i + 1));
          break;
        case "ArrowLeft":
          e.preventDefault();
          setFocusedIndex((i) => Math.max(0, i - 1));
          break;
        case "ArrowDown":
          e.preventDefault();
          setFocusedIndex((i) => {
            const next = Math.min(list.length - 1, i + cols);
            if (next >= list.length - cols) loadMore();
            return next;
          });
          break;
        case "ArrowUp":
          e.preventDefault();
          setFocusedIndex((i) => Math.max(0, i - cols));
          break;
        case " ":
        case "Enter":
          if (el && el.tagName === "BUTTON") return;
          e.preventDefault();
          if (focused) openViewer(focused);
          break;
        case "Delete":
        case "Backspace":
          e.preventDefault();
          if (targetIds.length) setMenuDelete({ ids: targetIds });
          break;
        case "?":
          setShowShortcuts(true);
          break;
        default: {
          const k = e.key.toLowerCase();
          if (k === "f" && focused) {
            if (selectedIds.size > 1) {
              const ids = [...selectedIds];
              void (async () => {
                try {
                  for (const id of ids) await api.setFavorite(id, true);
                  await refreshGrid();
                  pushUndo(`已收藏 ${ids.length} 项`, async () => {
                    for (const id of ids) await api.setFavorite(id, false);
                    await refreshGrid();
                  });
                } catch (err) { setError(`收藏失败：${String(err)}`); }
              })();
            } else {
              const wasFav = focused.favorite;
              void toggleFavorite(focused).then(() =>
                pushUndo(wasFav ? "已取消收藏" : "已收藏", async () => {
                  await api.setFavorite(focused.id, wasFav);
                  await refreshGrid();
                }),
              );
            }
          } else if (/^[1-5]$/.test(k) && targetIds.length) {
            const n = Number(k);
            const prev = new Map(list.filter((a) => targetIds.includes(a.id)).map((a) => [a.id, a.rating]));
            void (async () => {
              try {
                for (const id of targetIds) await api.setRating(id, n);
                setItems((p) => p.map((a) => (targetIds.includes(a.id) ? { ...a, rating: n } : a)));
                pushUndo(`已评分 ${n} 星`, async () => {
                  for (const [id, r] of prev) await api.setRating(id, r);
                  await refreshGrid();
                });
              } catch (err) { setError(`评分失败：${String(err)}`); }
            })();
          }
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusedIndex, selectedIds, viewerIndex, menu, view, runUndo, pushUndo, loadMore]);

  const openDetail = async (asset: Asset) => {
    setDetailAsset(asset);
    try {
      const full = await api.getAsset(asset.id);
      setDetailAsset(full);
    } catch {
      // keep the grid copy if the refresh fails
    }
  };

  const openViewer = (asset: Asset) => {
    const idx = itemsRef.current.findIndex((a) => a.id === asset.id);
    if (idx >= 0) setViewerIndex(idx);
  };

  const toggleFavorite = async (asset: Asset) => {
    try {
      await api.setFavorite(asset.id, !asset.favorite);
      setItems((prev) => prev.map((a) => (a.id === asset.id ? { ...a, favorite: !a.favorite } : a)));
      if (detailAsset?.id === asset.id) setDetailAsset({ ...detailAsset, favorite: !asset.favorite });
    } catch (e) {
      setError(`收藏操作失败：${String(e)}`);
    }
  };

  const refreshGrid = useCallback(async () => {
    await refreshAll();
    await loadPage(0, false);
  }, [refreshAll, loadPage]);
  refreshRef.current = refreshGrid;

  /** 右键菜单：作用于选中集（右键项在选中集内）或单项。 */
  const openAssetMenu = (asset: Asset, e: React.MouseEvent) => {
    const ids = selectedIds.has(asset.id) && selectedIds.size > 1 ? [...selectedIds] : [asset.id];
    const multi = ids.length > 1;
    const suffix = multi ? `（${ids.length} 项）` : "";
    setMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        { label: "打开", disabled: multi, shortcut: "Enter", onClick: () => openViewer(asset) },
        { label: "信息", disabled: multi, onClick: () => void openDetail(asset) },
        {
          label: multi ? `收藏全部${suffix}` : asset.favorite ? "取消收藏" : "收藏",
          shortcut: "F",
          onClick: async () => {
            try {
              if (multi) {
                for (const id of ids) await api.setFavorite(id, true);
                await refreshGrid();
                pushUndo(`已收藏 ${ids.length} 项`, async () => {
                  for (const id of ids) await api.setFavorite(id, false);
                  await refreshGrid();
                });
              } else {
                const wasFav = asset.favorite;
                await toggleFavorite(asset);
                pushUndo(wasFav ? "已取消收藏" : "已收藏", async () => {
                  await api.setFavorite(asset.id, wasFav);
                  await refreshGrid();
                });
              }
            } catch (err) { setError(`收藏操作失败：${String(err)}`); }
          },
        },
        {
          label: `加入相簿${suffix}`,
          children: albums.length
            ? albums.map((a) => ({
                label: a.name,
                onClick: async () => {
                  try {
                    await api.addToAlbum(a.id, ids);
                    await refreshGrid();
                    pushUndo(`已加入相簿「${a.name}」`, async () => { await api.removeFromAlbum(a.id, ids); await refreshGrid(); });
                  }
                  catch (err) { setError(`加入相簿失败：${String(err)}`); }
                },
              }))
            : [{ label: "暂无相簿，请先在侧栏新建", disabled: true }],
        },
        {
          label: `打标签${suffix}`,
          children: tags.length
            ? tags.map((t) => ({
                label: t.name,
                onClick: async () => {
                  try {
                    await api.batchTag(ids, [t.id]);
                    await refreshGrid();
                    pushUndo(`已打标签「${t.name}」`, async () => {
                      for (const id of ids) await api.removeTagFromAsset(id, t.id);
                      await refreshGrid();
                    });
                  }
                  catch (err) { setError(`打标签失败：${String(err)}`); }
                },
              }))
            : [{ label: "暂无标签，请先在侧栏新建", disabled: true }],
        },
        {
          label: `评分${suffix}`,
          children: [5, 4, 3, 2, 1, 0].map((n) => ({
            label: n === 0 ? "清除评分" : `${n} 星`,
            shortcut: n > 0 ? String(n) : undefined,
            onClick: async () => {
              try {
                const prevRatings = new Map(itemsRef.current.filter((a) => ids.includes(a.id)).map((a) => [a.id, a.rating]));
                for (const id of ids) await api.setRating(id, n);
                setItems((prev) => prev.map((a) => (ids.includes(a.id) ? { ...a, rating: n } : a)));
                pushUndo(n === 0 ? "已清除评分" : `已评分 ${n} 星`, async () => {
                  for (const [id, r] of prevRatings) await api.setRating(id, r);
                  await refreshGrid();
                });
              } catch (err) { setError(`评分失败：${String(err)}`); }
            },
          })),
        },
        { label: "-" },
        {
          label: `移动${suffix}…`,
          onClick: async () => {
            const dest = await openDialog({ directory: true, multiple: false, title: "选择目标文件夹" });
            if (!dest || Array.isArray(dest)) return;
            let inLibrary = true;
            try { inLibrary = isWithinLibrary(dest, await api.getFolders()); } catch { inLibrary = true; }
            setMenuMoveAddLib(true);
            setMenuMove({ ids, dest, inLibrary });
          },
        },
        { label: `重命名${suffix}…`, onClick: () => setMenuRename({ ids }) },
        {
          label: multi ? "复制路径（全部）" : "复制路径",
          onClick: async () => {
            const paths = multi
              ? itemsRef.current.filter((a) => ids.includes(a.id)).map((a) => a.path)
              : [asset.path];
            try {
              await navigator.clipboard.writeText(paths.join("\n"));
            } catch (err) {
              setError(`复制路径失败：${String(err)}`);
            }
          },
        },
        {
          label: "在资源管理器中显示",
          disabled: multi,
          onClick: async () => {
            try {
              const ok = await api.openInFolder(asset.id);
              if (!ok) setError("打开所在文件夹失败（文件可能已离线）");
            } catch (err) { setError(`打开所在文件夹失败：${String(err)}`); }
          },
        },
        {
          label: view.type === "collection" && view.key === "hidden" ? `取消隐藏${suffix}` : `隐藏${suffix}`,
          onClick: async () => {
            const toHidden = !(view.type === "collection" && view.key === "hidden");
            try {
              await api.setHidden(ids, toHidden);
              setSelectedIds(new Set());
              await refreshGrid();
              pushUndo(toHidden ? `已隐藏 ${ids.length} 项` : `已取消隐藏 ${ids.length} 项`, async () => {
                await api.setHidden(ids, !toHidden);
                await refreshGrid();
              });
            } catch (err) { setError(`隐藏操作失败：${String(err)}`); }
          },
        },
        { label: "-" },
        { label: `删除${suffix}`, danger: true, shortcut: "Delete", onClick: () => setMenuDelete({ ids }) },
      ],
    });
  };

  const viewTitle = (): string => {
    switch (view.type) {
      case "all": return "全部";
      case "images": return "图片";
      case "videos": return "视频";
      case "favorites": return "收藏";
      case "tag": return `标签：${view.name}`;
      case "ai_tag": return `AI 标签：${view.name}`;
      case "album": return `相簿：${view.name}`;
      case "persons": return "人物";
      case "person": return view.personName ?? `人物 #${view.personId}`;
      case "duplicates": return "重复文件";
      case "smart": return `智能文件夹：${view.name}`;
      case "settings": return "设置";
      case "recently_deleted": return "最近删除";
      case "collection": return view.name;
      default: return "全部";
    }
  };

  const isGridView =
    view.type !== "duplicates" && view.type !== "settings" && view.type !== "persons" && view.type !== "recently_deleted";

  const navItem = (icon: React.ReactNode, label: string, active: boolean, onClick: () => void, count?: number, onContextMenu?: (e: React.MouseEvent) => void) => (
    <button
      key={label}
      type="button"
      onClick={onClick}
      onContextMenu={onContextMenu ? (e) => { e.preventDefault(); onContextMenu(e); } : undefined}
      className={`group flex h-[30px] w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-[13px] transition duration-150 ${
        active ? "bg-black/[0.08] font-medium text-[#1D1D1F]" : "text-[#1D1D1F] hover:bg-black/[0.04]"
      }`}
    >
      <span className={active ? "text-[#007AFF]" : "text-[#86868B]"}>{icon}</span>
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {count !== undefined && <span className="text-xs tabular-nums text-[#86868B]">{count.toLocaleString()}</span>}
    </button>
  );

  const sectionLabel = "px-2.5 pb-1 pt-3 text-[11px] font-semibold uppercase tracking-[0.06em] text-[#86868B]";

  return (
    <div className="flex h-full flex-col bg-white text-[#1D1D1F]">
      {error && <ErrorBar message={error} onDismiss={() => setError(null)} />}

      {scan?.running && (
        <div className="flex items-center gap-3 border-b border-black/[0.08] bg-white/80 px-5 py-2 text-xs text-[#86868B] backdrop-blur-xl">
          <Spinner label={`扫描中 · ${scan.phase}`} />
          <span className="tabular-nums">
            {scan.done.toLocaleString()}/{scan.total.toLocaleString()} · 新增 {scan.added} · 更新 {scan.updated} · 跳过 {scan.skipped}
          </span>
          {scan.total > 0 && (
            <div className="h-1 flex-1 overflow-hidden rounded-full bg-black/[0.08]">
              <div className="h-full rounded-full bg-[#007AFF] transition-all duration-200" style={{ width: `${Math.min(100, (scan.done / scan.total) * 100)}%` }} />
            </div>
          )}
        </div>
      )}

      {indexQueue && indexQueue.state !== "idle" && (
        <div className="flex items-center gap-3 border-b border-black/[0.08] bg-white/80 px-5 py-2 text-xs text-[#86868B] backdrop-blur-xl">
          <Spinner label={indexQueue.state === "paused" ? "自动索引已暂停" : `自动索引 · ${indexQueue.current || "准备中"}`} />
          {indexQueue.total > 0 && (
            <>
              <span className="tabular-nums">{indexQueue.done.toLocaleString()}/{indexQueue.total.toLocaleString()}</span>
              <div className="h-1 flex-1 overflow-hidden rounded-full bg-black/[0.08]">
                <div className="h-full rounded-full bg-[#AF52DE] transition-all duration-200" style={{ width: `${Math.min(100, (indexQueue.done / indexQueue.total) * 100)}%` }} />
              </div>
            </>
          )}
          <button
            type="button"
            className="shrink-0 rounded-full px-2.5 py-1 text-[13px] text-[#007AFF] transition hover:bg-black/[0.05]"
            onClick={async () => {
              try { await api.setIndexQueuePaused(indexQueue.state !== "paused"); }
              catch (e) { setError(`暂停/恢复自动索引失败：${String(e)}`); }
            }}
          >
            {indexQueue.state === "paused" ? "恢复" : "暂停"}
          </button>
        </div>
      )}

      <div className="flex min-h-0 flex-1">
        {/* Sidebar — macOS source list */}
        <aside className="flex w-60 shrink-0 flex-col overflow-y-auto border-r border-black/[0.08] bg-[#F5F5F7]/90 px-3 pb-3 backdrop-blur-xl">
          <div className="px-2.5 pb-0.5 pt-4">
            <h1 className="text-[15px] font-semibold tracking-tight">PicNest 图巢</h1>
            {stats && (
              <p className="mt-0.5 text-xs tabular-nums text-[#86868B]">
                {stats.total.toLocaleString()} 项 · {formatSize(stats.total_size)}
              </p>
            )}
          </div>

          <p className={sectionLabel}>图库</p>
          <nav className="space-y-px">
            {navItem(<IconGrid />, "全部", view.type === "all", () => setView({ type: "all" }), stats?.total)}
            {navItem(<IconImage />, "图片", view.type === "images", () => setView({ type: "images" }), stats?.images)}
            {navItem(<IconVideo />, "视频", view.type === "videos", () => setView({ type: "videos" }), stats?.videos)}
            {navItem(<IconHeart />, "收藏", view.type === "favorites", () => setView({ type: "favorites" }))}
            {navItem(<IconUser />, "人物", view.type === "persons" || view.type === "person", () => setView({ type: "persons" }), stats?.persons)}
          </nav>

          <p className={sectionLabel}>媒体类型</p>
          <nav className="space-y-px">
            {navItem(<IconScreenshot />, "截屏", view.type === "collection" && view.key === "screenshots", () => setView({ type: "collection", key: "screenshots", name: "截屏" }), stats?.screenshots)}
            {navItem(<IconUser />, "自拍", view.type === "collection" && view.key === "selfies", () => setView({ type: "collection", key: "selfies", name: "自拍" }), stats?.selfies)}
            {navItem(<IconImage />, "人像", view.type === "collection" && view.key === "portraits", () => setView({ type: "collection", key: "portraits", name: "人像" }), stats?.portraits)}
            {navItem(<IconPanorama />, "全景", view.type === "collection" && view.key === "panoramas", () => setView({ type: "collection", key: "panoramas", name: "全景" }), stats?.panoramas)}
            {navItem(<IconPlay size={14} />, "动图", view.type === "collection" && view.key === "animated", () => setView({ type: "collection", key: "animated", name: "动图" }), stats?.animated)}
            {navItem(<IconClock />, "最近添加", view.type === "collection" && view.key === "recent", () => setView({ type: "collection", key: "recent", name: "最近添加" }))}
            {navItem(<IconEyeOff />, "已隐藏", view.type === "collection" && view.key === "hidden", () => {
              if (hiddenUnlocked) setView({ type: "collection", key: "hidden", name: "已隐藏" });
              else setHiddenConfirmOpen(true);
            }, stats?.hidden)}
          </nav>

          <p className={sectionLabel}>标签</p>
          <div className="space-y-px">
            {tags.map((t) => {
              const active = view.type === "tag" && view.tagId === t.id;
              return (
                <div key={t.id} className={`group flex h-[30px] items-center rounded-lg pr-1 transition duration-150 ${active ? "bg-black/[0.08]" : "hover:bg-black/[0.04]"}`}
                  onContextMenu={(e) => { e.preventDefault(); setMenu({ x: e.clientX, y: e.clientY, items: [
                    { label: "打开", onClick: () => setView({ type: "tag", tagId: t.id, name: t.name }) },
                    { label: "-" },
                    { label: "删除标签", danger: true, onClick: () => setDeleteTagTarget(t) },
                  ] }); }}>
                  <button type="button" onClick={() => setView({ type: "tag", tagId: t.id, name: t.name })} className="flex min-w-0 flex-1 items-center gap-2.5 px-2.5 text-left text-[13px]">
                    <span className={active ? "text-[#007AFF]" : "text-[#86868B]"}><IconTag /></span>
                    <span className={`min-w-0 flex-1 truncate ${active ? "font-medium" : ""}`}>{t.name}</span>
                  </button>
                  <button
                    type="button" title={`删除标签 ${t.name}`} aria-label={`删除标签 ${t.name}`}
                    className="rounded-full p-1 text-[#86868B] opacity-0 transition duration-150 hover:text-[#FF3B30] group-hover:opacity-100"
                    onClick={() => setDeleteTagTarget(t)}
                  >
                    <IconX size={12} />
                  </button>
                </div>
              );
            })}
            {tags.length === 0 && <p className="px-2.5 py-1 text-xs text-[#86868B]">暂无标签</p>}
          </div>
          <div className="mt-1.5 flex items-center gap-1 px-0.5">
            <Input
              value={newTagName}
              onChange={(e) => setNewTagName(e.target.value)}
              placeholder="新建标签"
              className="h-7 min-w-0 flex-1 bg-black/[0.05] text-xs"
              onKeyDown={async (e) => {
                if (e.key === "Enter" && newTagName.trim()) {
                  try {
                    await api.createTag(newTagName.trim(), TAG_COLORS[tags.length % TAG_COLORS.length]);
                    setNewTagName("");
                    await refreshAll();
                  } catch (err) { setError(`创建标签失败：${String(err)}`); }
                }
              }}
            />
            <button
              type="button" aria-label="新建标签" disabled={!newTagName.trim()}
              className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-[#007AFF] transition hover:bg-black/[0.05] disabled:opacity-30"
              onClick={async () => {
                try {
                  await api.createTag(newTagName.trim(), TAG_COLORS[tags.length % TAG_COLORS.length]);
                  setNewTagName("");
                  await refreshAll();
                } catch (err) { setError(`创建标签失败：${String(err)}`); }
              }}
            >
              <IconPlus size={15} />
            </button>
          </div>

          <p className={sectionLabel}>AI 标签</p>
          {aiTags.length === 0 ? (
            <p className="px-2.5 py-1 text-xs leading-5 text-[#86868B]">暂无 AI 标签，去「设置」运行 AI 分类后会显示在这里。</p>
          ) : (
            <nav className="space-y-px">
              {aiTags.map((at) =>
                navItem(
                  <IconSparkles size={15} className="text-[#AF52DE]" />,
                  at.name,
                  view.type === "ai_tag" && view.name === at.name,
                  () => setView({ type: "ai_tag", name: at.name }),
                  at.count,
                ),
              )}
            </nav>
          )}

          <p className={sectionLabel}>相簿</p>
          <div className="space-y-px">
            {albums.map((a) => {
              const active = view.type === "album" && view.albumId === a.id;
              return (
                <div key={a.id} className={`group flex h-[30px] items-center rounded-lg pr-1 transition duration-150 ${active ? "bg-black/[0.08]" : "hover:bg-black/[0.04]"}`}
                  onContextMenu={(e) => { e.preventDefault(); setMenu({ x: e.clientX, y: e.clientY, items: [
                    { label: "打开", onClick: () => setView({ type: "album", albumId: a.id, name: a.name }) },
                    { label: "重命名…", onClick: () => { setRenameAlbumTarget(a); setRenameAlbumName(a.name); } },
                    { label: "-" },
                    { label: "删除相簿", danger: true, onClick: () => setDeleteAlbumTarget(a) },
                  ] }); }}>
                  <button type="button" onClick={() => setView({ type: "album", albumId: a.id, name: a.name })} className="flex min-w-0 flex-1 items-center gap-2.5 px-2.5 text-left text-[13px]">
                    {a.cover_thumb_small ? (
                      <img src={convertFileSrc(a.cover_thumb_small)} alt="" className="h-[22px] w-[22px] shrink-0 rounded-[5px] object-cover" />
                    ) : (
                      <span className={active ? "text-[#007AFF]" : "text-[#86868B]"}><IconAlbum /></span>
                    )}
                    <span className={`min-w-0 flex-1 truncate ${active ? "font-medium" : ""}`}>{a.name}</span>
                    <span className="text-xs tabular-nums text-[#86868B]">{a.asset_count.toLocaleString()}</span>
                  </button>
                  <button type="button" title={`重命名相簿 ${a.name}`} className="shrink-0 rounded-full px-1 text-xs text-[#86868B] opacity-0 transition hover:text-[#007AFF] group-hover:opacity-100"
                    onClick={() => { setRenameAlbumTarget(a); setRenameAlbumName(a.name); }}>改名</button>
                  <button type="button" title={`删除相簿 ${a.name}`} aria-label={`删除相簿 ${a.name}`} className="shrink-0 rounded-full p-1 text-[#86868B] opacity-0 transition hover:text-[#FF3B30] group-hover:opacity-100"
                    onClick={() => setDeleteAlbumTarget(a)}>
                    <IconX size={12} />
                  </button>
                </div>
              );
            })}
            {albums.length === 0 && <p className="px-2.5 py-1 text-xs text-[#86868B]">暂无相簿</p>}
          </div>
          <div className="mt-1.5 flex items-center gap-1 px-0.5">
            <Input
              value={newAlbumName}
              onChange={(e) => setNewAlbumName(e.target.value)}
              placeholder="新建相簿"
              className="h-7 min-w-0 flex-1 bg-black/[0.05] text-xs"
              onKeyDown={async (e) => {
                if (e.key === "Enter" && newAlbumName.trim()) {
                  try {
                    const album = await api.createAlbum(newAlbumName.trim());
                    setNewAlbumName("");
                    await refreshAll();
                    setView({ type: "album", albumId: album.id, name: album.name });
                  } catch (err) { setError(`创建相簿失败：${String(err)}`); }
                }
              }}
            />
            <button
              type="button" aria-label="新建相簿" disabled={!newAlbumName.trim()}
              className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-[#007AFF] transition hover:bg-black/[0.05] disabled:opacity-30"
              onClick={async () => {
                try {
                  const album = await api.createAlbum(newAlbumName.trim());
                  setNewAlbumName("");
                  await refreshAll();
                  setView({ type: "album", albumId: album.id, name: album.name });
                } catch (err) { setError(`创建相簿失败：${String(err)}`); }
              }}
            >
              <IconPlus size={15} />
            </button>
          </div>

          <p className={sectionLabel}>智能文件夹</p>
          <div className="space-y-px">
            {smartFolders.map((f) =>
              navItem(<IconFolder />, f.name, view.type === "smart" && view.folderId === f.id, () => setView({ type: "smart", folderId: f.id, name: f.name }), undefined, (e) => setMenu({ x: e.clientX, y: e.clientY, items: [
                { label: "打开", onClick: () => setView({ type: "smart", folderId: f.id, name: f.name }) },
                { label: "管理智能文件夹", onClick: () => setView({ type: "smart", folderId: -1, name: "" }) },
                { label: "-" },
                { label: "删除智能文件夹", danger: true, onClick: () => setDeleteSmartTarget(f) },
              ] })),
            )}
            <button type="button" onClick={() => setView({ type: "smart", folderId: -1, name: "" })} className="flex h-[30px] w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.04]">
              <IconPlus size={15} />
              <span>管理 / 新建</span>
            </button>
          </div>

          <p className={sectionLabel}>工具</p>
          <div className="space-y-px">
            {navItem(<IconCopy />, "重复文件", view.type === "duplicates", () => setView({ type: "duplicates" }), stats?.duplicates)}
            {navItem(<IconTrash />, "最近删除", view.type === "recently_deleted", () => setView({ type: "recently_deleted" }), stats?.recently_deleted)}
            {navItem(<IconSettings />, "设置", view.type === "settings", () => setView({ type: "settings" }))}
          </div>

          <div className="mt-auto pt-3">
            <p className="px-2.5 pb-1 text-[11px] font-semibold uppercase tracking-[0.06em] text-[#86868B]">库文件夹</p>
            {folders.length === 0 && <p className="px-2.5 py-0.5 text-xs text-[#86868B]">尚未导入文件夹</p>}
            {folders.map((f) => (
              <div key={f} className="group flex items-center gap-1 px-2.5">
                <p className="min-w-0 flex-1 truncate text-xs leading-5 text-[#86868B]" title={f}>{f}</p>
                <button type="button" title="移除库文件夹" aria-label={`移除库文件夹 ${f}`}
                  className="shrink-0 rounded-full p-0.5 text-[#86868B] opacity-0 transition hover:text-[#FF3B30] group-hover:opacity-100"
                  onClick={() => setRemoveFolderTarget(f)}>
                  <IconX size={11} />
                </button>
              </div>
            ))}
            <button type="button" onClick={importFolders} disabled={importing} className="mt-1.5 flex h-8 items-center gap-2 rounded-lg px-2.5 text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.04] disabled:opacity-40">
              <IconImport size={15} />
              <span>{importing ? "导入中…" : "导入文件夹"}</span>
            </button>
          </div>
        </aside>

        {/* Main column */}
        <main className="relative flex min-w-0 flex-1 flex-col bg-white">
          {view.type !== "settings" && view.type !== "duplicates" && view.type !== "persons" && view.type !== "recently_deleted" && !(view.type === "smart" && view.folderId === -1) && (
            <header className="z-10 border-b border-black/[0.08] bg-white/80 px-5 pb-3 pt-4 backdrop-blur-xl">
              <div className="flex items-center gap-3">
                <div className="min-w-0 shrink-0">
                  <h2 className="truncate text-[22px] font-semibold leading-7 tracking-tight">{viewTitle().replace(/^(标签|智能文件夹|AI 标签|相簿)：/, "")}</h2>
                  <p className="text-xs tabular-nums text-[#86868B]">{loading ? "正在加载" : `${total.toLocaleString()} 项`}</p>
                </div>
                <div className="flex-1" />
                <form
                  className="relative w-64 shrink-0"
                  onSubmit={(e) => { e.preventDefault(); setQuery(queryInput.trim()); }}
                >
                  <span className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-[#86868B]"><IconSearch size={14} /></span>
                  <input
                    ref={searchInputRef}
                    value={queryInput}
                    onChange={(e) => { setQueryInput(e.target.value); if (!e.target.value) setQuery(""); }}
                    placeholder="搜索文件名、图片文字或描述"
                    className="h-8 w-full rounded-full bg-black/[0.06] pl-8 pr-9 text-[13px] outline-none transition duration-150 placeholder:text-[#86868B] focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)]"
                  />
                  {(queryInput || query) && (
                    <button
                      type="button"
                      onClick={() => { setQueryInput(""); setQuery(""); }}
                      title="清除搜索"
                      aria-label="清除搜索"
                      className="absolute right-8 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center rounded-full text-[#86868B] transition hover:bg-black/[0.06] hover:text-[#1D1D1F]"
                    >
                      <IconX size={12} />
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={startVoiceSearch}
                    title={listening ? "正在聆听…" : "语音搜索（说出描述，如「银行卡」）"}
                    aria-label="语音搜索"
                    className={`absolute right-1.5 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center rounded-full transition ${listening ? "bg-[#FF3B30] text-white" : "text-[#86868B] hover:bg-black/[0.06] hover:text-[#1D1D1F]"}`}
                  >
                    <IconMic size={14} />
                  </button>
                </form>
                <Select value={sort} onChange={(e) => setSort(e.target.value)} title="排序" className="h-8 shrink-0 rounded-full bg-black/[0.06] px-3 text-[13px]">
                  <option value="taken_at_desc">拍摄时间 ↓</option>
                  <option value="taken_at_asc">拍摄时间 ↑</option>
                  <option value="created_at_desc">导入时间 ↓</option>
                  <option value="size_desc">大小 ↓</option>
                  <option value="size_asc">大小 ↑</option>
                  <option value="name_asc">名称 A–Z</option>
                </Select>
                <button type="button" onClick={() => setShowFilters((v) => !v)} title="筛选" aria-label="筛选" className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-full transition duration-150 ${showFilters ? "bg-[#007AFF] text-white" : "bg-black/[0.06] text-[#1D1D1F] hover:bg-black/[0.09]"}`}>
                  <IconSliders size={15} />
                </button>
                <label className="flex shrink-0 items-center gap-1.5 text-xs text-[#86868B]" title="网格密度（也可 Ctrl+滚轮缩放）">
                  <span className="text-[10px]">小</span>
                  <input
                    type="range" min={72} max={360} step={4} value={gridCell}
                    aria-label="网格密度"
                    onChange={(e) => changeGridCell(Number(e.target.value))}
                    className="h-1 w-20 cursor-pointer accent-[#007AFF]"
                  />
                  <span className="text-[13px]">大</span>
                </label>
                <button type="button" onClick={selectAllCurrentView} disabled={selectingAll || total === 0} title="全选当前筛选下的全部素材（Ctrl+A）" className="h-8 shrink-0 rounded-full px-3 text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.05] disabled:opacity-40">
                  {selectingAll ? "全选中…" : "全选"}
                </button>
                <button type="button" onClick={importFolders} disabled={importing} className="flex h-8 shrink-0 items-center gap-1.5 rounded-full px-3 text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.05] disabled:opacity-40">
                  <IconImport size={15} />
                  <span>{importing ? "导入中…" : "导入"}</span>
                </button>
              </div>
              {showFilters && (
                <div className="mt-3 flex flex-wrap items-end gap-x-4 gap-y-2 text-xs text-[#86868B]">
                  <label className="flex flex-col gap-1">评分
                    <Select value={rating} onChange={(e) => setRating(e.target.value)} className="w-28">
                      <option value="">不限</option>
                      {[1, 2, 3, 4, 5].map((n) => (<option key={n} value={n}>{n} 星及以上</option>))}
                    </Select>
                  </label>
                  <label className="flex flex-col gap-1">日期 从
                    <Input type="date" value={dateFrom} onChange={(e) => setDateFrom(e.target.value)} className="w-36" />
                  </label>
                  <label className="flex flex-col gap-1">日期 到
                    <Input type="date" value={dateTo} onChange={(e) => setDateTo(e.target.value)} className="w-36" />
                  </label>
                  <label className="flex flex-col gap-1">大小 ≥ (MB)
                    <Input type="number" min={0} value={minSizeMB} onChange={(e) => setMinSizeMB(e.target.value)} className="w-24" />
                  </label>
                  <label className="flex flex-col gap-1">大小 ≤ (MB)
                    <Input type="number" min={0} value={maxSizeMB} onChange={(e) => setMaxSizeMB(e.target.value)} className="w-24" />
                  </label>
                  <label className="flex flex-col gap-1">时长 ≥ (秒)
                    <Input type="number" min={0} value={minDuration} onChange={(e) => setMinDuration(e.target.value)} className="w-24" />
                  </label>
                  <label className="flex flex-col gap-1">时长 ≤ (秒)
                    <Input type="number" min={0} value={maxDuration} onChange={(e) => setMaxDuration(e.target.value)} className="w-24" />
                  </label>
                  <button type="button" className="pb-1.5 text-[13px] text-[#007AFF] hover:underline" onClick={() => {
                    setRating(""); setDateFrom(""); setDateTo("");
                    setMinSizeMB(""); setMaxSizeMB("");
                    setMinDuration(""); setMaxDuration("");
                    setQuery(""); setQueryInput("");
                  }}>清除筛选</button>
                </div>
              )}
            </header>
          )}

          <div className="flex min-h-0 flex-1">
            <div className="min-w-0 flex-1">
              {view.type === "recently_deleted" ? (
                <RecentlyDeletedView onError={onError} onChanged={refreshAll} />
              ) : view.type === "duplicates" ? (
                <DuplicatesView onError={onError} />
              ) : view.type === "settings" ? (
                <SettingsView onError={onError} />
              ) : view.type === "smart" && view.folderId === -1 ? (
                <SmartFoldersView tags={tags} onOpen={(f) => setView({ type: "smart", folderId: f.id, name: f.name })} onError={onError} onChanged={() => void refreshAll()} />
              ) : view.type === "persons" ? (
                <PersonsView onOpenPerson={(id, name) => setView({ type: "person", personId: id, personName: name })} onError={onError} />
              ) : loading ? (
                <div className="flex h-full items-center justify-center"><Spinner label="正在加载素材…" /></div>
              ) : (
                <VirtualGrid items={items} selectedIds={selectedIds} onToggleSelect={toggleSelect} onOpen={openViewer} onContextMenu={openAssetMenu} focusedId={items[focusedIndex]?.id ?? null} targetCell={gridCell} onTargetCellChange={changeGridCell} onFocusIndex={setFocusedIndex} onColumnsChange={(c) => { columnsRef.current = c; }} onLoadMore={loadMore} onLoadPrev={loadPrev} hasMore={offsetRef.current < total} groupByMonth={groupByMonth} timeBuckets={timeBuckets} onJumpToOffset={jumpToOffset} loadingMore={loadingMore} badgeText={(a) => (a.semantic_score != null ? "语义" : null)}
                  emptyText={
                    view.type === "collection"
                      ? {
                          screenshots: "暂无截屏。按文件名/路径的 Screenshot、截屏标记，或无相机信息的较大 PNG 自动归入（启发式，可能误判）。",
                          selfies: "暂无自拍。仅当 EXIF 含前置镜头标识（front/前置/TrueDepth）时自动归入；多数照片不带此信息，所以这里可能一直为空。",
                          portraits: "暂无人像。仅当 EXIF 含人像模式标识（portrait/人像）时自动归入；无此信息的照片不会被猜测归入。",
                          panoramas: "暂无全景。宽高比达到 2.5:1 以上的图片会自动归入。",
                          animated: "暂无动图。GIF 文件会自动归入。",
                          recent: "暂无素材，导入文件夹后按导入时间显示。",
                          hidden: "暂无已隐藏素材。右键照片选择「隐藏」后会出现在这里，不会出现在普通视图和搜索中。",
                        }[view.key] ?? "没有找到素材。"
                      : undefined
                  } />
              )}
            </div>

            {detailAsset && isGridView && (
              <DetailPanel
                asset={detailAsset}
                tags={tags}
                assetTagIds={[]}
                onClose={() => setDetailAsset(null)}
                onChanged={(updated) => {
                  setDetailAsset(updated);
                  setItems((prev) => prev.map((a) => (a.id === updated.id ? updated : a)));
                }}
                onError={onError}
                onAiTagClick={(name) => { setDetailAsset(null); setView({ type: "ai_tag", name }); }}
              />
            )}
          </div>

          {selectedIds.size > 0 && isGridView && (
            <BatchBar
              count={selectedIds.size}
              ids={[...selectedIds]}
              tags={tags}
              onDone={async () => {
                setSelectedIds(new Set());
                await refreshAll();
                await loadPage(0, false);
              }}
              onClear={() => setSelectedIds(new Set())}
              onError={onError}
              personContext={view.type === "person" ? { personId: view.personId, personName: view.personName ?? `人物 #${view.personId}` } : null}
              albums={albums}
              albumContext={view.type === "album" ? { albumId: view.albumId, albumName: view.name } : null}
              onUndoable={pushUndo}
              hiddenContext={view.type === "collection" && view.key === "hidden"}
            />
          )}
        </main>
      </div>
      {toast && (
        <div className="fixed bottom-20 left-1/2 z-[55] flex -translate-x-1/2 items-center gap-3 rounded-full bg-[#1D1D1F]/90 py-2 pl-4 pr-2 text-[13px] text-white shadow-[0_8px_32px_rgba(0,0,0,0.3)] backdrop-blur-xl">
          <span>{toast.label}</span>
          <button type="button" onClick={() => void runUndo()} className="rounded-full bg-white/15 px-3 py-1 font-medium text-[#64B5FF] transition hover:bg-white/25">
            撤销
          </button>
          <button type="button" aria-label="关闭提示" onClick={() => setToast(null)} className="rounded-full p-1 text-white/60 transition hover:text-white">
            <IconX size={13} />
          </button>
        </div>
      )}
      <Dialog open={showShortcuts} onClose={() => setShowShortcuts(false)} title="键盘快捷键">
        <dl className="space-y-1.5 text-[13px]">
          {[
            ["方向键", "移动焦点"],
            ["空格 / Enter", "打开查看器"],
            ["← / →（查看器内）", "上一张 / 下一张"],
            ["Esc", "关闭查看器 / 菜单 / 弹窗"],
            ["F", "收藏 / 取消收藏"],
            ["1 – 5", "评分"],
            ["Delete", "移入最近删除"],
            ["Ctrl+A", "全选当前视图"],
            ["Ctrl+F", "搜索"],
            ["Ctrl+Z", "撤销上一步"],
            ["Ctrl+滚轮", "缩放网格密度"],
            ["?", "显示本表"],
          ].map(([k, v]) => (
            <div key={k} className="flex justify-between gap-6">
              <dt className="rounded-md bg-black/[0.06] px-2 py-0.5 font-mono text-xs">{k}</dt>
              <dd className="text-[#86868B]">{v}</dd>
            </div>
          ))}
        </dl>
      </Dialog>
      <ConfirmDialog
        open={hiddenConfirmOpen}
        title="查看已隐藏"
        message={<>已隐藏的素材不会出现在普通视图和搜索中。确定要查看吗？（当前版本暂未接入 Windows Hello/密码锁，仅作确认提示。）</>}
        confirmLabel="查看已隐藏"
        onCancel={() => setHiddenConfirmOpen(false)}
        onConfirm={() => {
          setHiddenUnlocked(true);
          setHiddenConfirmOpen(false);
          setView({ type: "collection", key: "hidden", name: "已隐藏" });
        }}
      />
      <ContextMenu menu={menu} onClose={() => setMenu(null)} />
      <ConfirmDialog
        open={menuDelete !== null}
        title="删除选中项"
        message={<>确定删除选中的 <b>{menuDelete?.ids.length}</b> 项吗？文件将移入「最近删除」，30 天内可恢复，标签、评分和收藏都会保留；原文件不会被移动。</>}
        confirmLabel="移入最近删除"
        destructive
        onCancel={() => setMenuDelete(null)}
        onConfirm={async () => {
          if (!menuDelete) return;
          try {
            const r = await api.batchDelete(menuDelete.ids);
            if (r.errors.length > 0) setError(`删除部分失败：${r.errors.join("; ")}`);
            const deletedIds = menuDelete.ids;
            setMenuDelete(null);
            setSelectedIds(new Set());
            await refreshGrid();
            pushUndo(`已移入最近删除 ${deletedIds.length} 项`, async () => {
              await api.restoreDeleted(deletedIds);
              await refreshGrid();
            });
          } catch (err) { setError(`删除失败：${String(err)}`); }
        }}
      />
      <ConfirmDialog
        open={menuMove !== null}
        title="移动选中项"
        message={
          <>
            <p>确定将选中的 <b>{menuMove?.ids.length}</b> 个真实文件移动到「{menuMove?.dest}」吗？文件路径会改变。同名文件不会被覆盖，会逐个报错跳过。</p>
            {menuMove && !menuMove.inLibrary && (
              <div className="mt-3 rounded-[10px] bg-[#F5F5F7] p-3">
                <p className="text-[#86868B]">该文件夹不在库文件夹内：移动后素材仍会显示，但之后往该文件夹添加的文件不会自动导入。</p>
                <label className="mt-2 flex cursor-pointer items-center gap-2">
                  <input type="checkbox" checked={menuMoveAddLib} onChange={(e) => setMenuMoveAddLib(e.target.checked)} className="h-4 w-4 accent-[#007AFF]" />
                  <span>同时添加到库文件夹并监听</span>
                </label>
              </div>
            )}
          </>
        }
        confirmLabel="移动"
        onCancel={() => setMenuMove(null)}
        onConfirm={async () => {
          if (!menuMove) return;
          try {
            const originals = new Map<number, string>();
            for (const id of menuMove.ids) {
              try { originals.set(id, (await api.getAsset(id)).path); } catch { /* 忽略单项 */ }
            }
            const r = await api.batchMove(menuMove.ids, menuMove.dest);
            if (r.errors.length > 0) setError(`移动部分失败：${r.errors.join("; ")}`);
            if (!menuMove.inLibrary && menuMoveAddLib) {
              try { await api.addFolder(menuMove.dest); }
              catch (e) { setError(`已移动，但添加到库文件夹失败：${String(e)}`); }
            }
            setMenuMove(null);
            setSelectedIds(new Set());
            await refreshGrid();
            pushUndo(`已移动 ${menuMove.ids.length} 项`, async () => {
              const byDir = new Map<string, number[]>();
              for (const [id, path] of originals) {
                const dir = path.replace(/[/\\][^/\\]*$/, "");
                byDir.set(dir, [...(byDir.get(dir) ?? []), id]);
              }
              for (const [dir, dirIds] of byDir) await api.batchMove(dirIds, dir);
              await refreshGrid();
            });
          } catch (err) { setError(`移动失败：${String(err)}`); }
        }}
      />
      <Dialog open={menuRename !== null} onClose={() => setMenuRename(null)} title="重命名">
        <p className="mb-2 text-[13px] text-[#86868B]">
          将重命名选中的 {menuRename?.ids.length} 个真实文件。占位符：{"{n}"} 序号、{"{name}"} 原名、{"{date}"} 拍摄日期。
        </p>
        <Input className="w-full" value={menuRenamePattern} onChange={(e) => setMenuRenamePattern(e.target.value)} placeholder="{date}_{name}_{n}" />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setMenuRename(null)}>取消</Button>
          <Button disabled={!menuRenamePattern.trim()} onClick={async () => {
            if (!menuRename) return;
            try {
              const r = await api.batchRename(menuRename.ids, menuRenamePattern);
              if (r.errors.length > 0) setError(`重命名部分失败：${r.errors.join("; ")}`);
              setMenuRename(null);
              await refreshGrid();
            } catch (err) { setError(`重命名失败：${String(err)}`); }
          }}>确认重命名</Button>
        </div>
      </Dialog>
      <ConfirmDialog
        open={deleteSmartTarget !== null}
        title="删除智能文件夹"
        message={<>确定删除智能文件夹「{deleteSmartTarget?.name}」吗？只删除规则本身，不会删除任何照片或真实文件。</>}
        confirmLabel="删除"
        destructive
        onCancel={() => setDeleteSmartTarget(null)}
        onConfirm={async () => {
          if (!deleteSmartTarget) return;
          try {
            await api.deleteSmartFolder(deleteSmartTarget.id);
            if (view.type === "smart" && view.folderId === deleteSmartTarget.id) setView({ type: "all" });
            setDeleteSmartTarget(null);
            await refreshAll();
          } catch (err) { setError(`删除智能文件夹失败：${String(err)}`); }
        }}
      />
      {viewerIndex !== null && items[viewerIndex] && (
        <Viewer
          items={items}
          index={viewerIndex}
          total={total}
          hasMore={offsetRef.current < total}
          onLoadMore={loadMore}
          onIndexChange={setViewerIndex}
          onClose={() => setViewerIndex(null)}
          onToggleFavorite={toggleFavorite}
          onDelete={(a) => setViewerDeleteTarget(a)}
          onInfo={(a) => { setViewerIndex(null); void openDetail(a); }}
          onError={onError}
        />
      )}
      <ConfirmDialog
        open={viewerDeleteTarget !== null}
        title="删除素材"
        message={<>确定删除「{viewerDeleteTarget?.filename}」吗？文件将移入「最近删除」，30 天内可恢复，标签、评分和收藏都会保留；原文件不会被移动。</>}
        confirmLabel="移入最近删除"
        destructive
        onCancel={() => setViewerDeleteTarget(null)}
        onConfirm={async () => {
          if (!viewerDeleteTarget) return;
          try {
            const r = await api.batchDelete([viewerDeleteTarget.id]);
            if (r.errors.length > 0) setError(`删除部分失败：${r.errors.join("; ")}`);
            const deletedId = viewerDeleteTarget.id;
            setViewerDeleteTarget(null);
            setViewerIndex(null);
            await refreshGrid();
            pushUndo("已移入最近删除", async () => {
              await api.restoreDeleted([deletedId]);
              await refreshGrid();
            });
          } catch (err) { setError(`删除失败：${String(err)}`); }
        }}
      />
      <ConfirmDialog
        open={deleteTagTarget !== null}
        title="删除标签"
        message={<>确定删除标签「{deleteTagTarget?.name}」吗？只会删除标签本身及其与素材的关联，不会删除任何照片、视频或真实文件。此操作不可恢复。</>}
        confirmLabel="删除标签"
        destructive
        onCancel={() => setDeleteTagTarget(null)}
        onConfirm={async () => {
          if (!deleteTagTarget) return;
          try {
            const deletedId = deleteTagTarget.id;
            await api.deleteTag(deletedId);
            setDeleteTagTarget(null);
            if (view.type === "tag" && view.tagId === deletedId) setView({ type: "all" });
            await refreshAll();
            await refreshGrid();
          }
          catch (err) { setError(`删除标签失败：${String(err)}`); }
        }}
      />
      <ConfirmDialog
        open={deleteAlbumTarget !== null}
        title="删除相簿"
        message={<>确定删除相簿「{deleteAlbumTarget?.name}」吗？只会删除相簿本身，不会删除任何照片、视频或真实文件，照片仍在图库中。</>}
        confirmLabel="删除相簿"
        destructive
        onCancel={() => setDeleteAlbumTarget(null)}
        onConfirm={async () => {
          if (!deleteAlbumTarget) return;
          try {
            await api.deleteAlbum(deleteAlbumTarget.id);
            if (view.type === "album" && view.albumId === deleteAlbumTarget.id) setView({ type: "all" });
            setDeleteAlbumTarget(null);
            await refreshAll();
          } catch (err) { setError(`删除相簿失败：${String(err)}`); }
        }}
      />
      <Dialog open={renameAlbumTarget !== null} onClose={() => setRenameAlbumTarget(null)} title="重命名相簿">
        <Input className="w-full" value={renameAlbumName} onChange={(e) => setRenameAlbumName(e.target.value)} placeholder="相簿名称" />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" onClick={() => setRenameAlbumTarget(null)}>取消</Button>
          <Button disabled={!renameAlbumName.trim()} onClick={async () => {
            if (!renameAlbumTarget) return;
            try {
              await api.renameAlbum(renameAlbumTarget.id, renameAlbumName.trim());
              if (view.type === "album" && view.albumId === renameAlbumTarget.id) {
                setView({ type: "album", albumId: renameAlbumTarget.id, name: renameAlbumName.trim() });
              }
              setRenameAlbumTarget(null);
              await refreshAll();
            } catch (err) { setError(`重命名相簿失败：${String(err)}`); }
          }}>保存</Button>
        </div>
      </Dialog>
      <ConfirmDialog
        open={removeFolderTarget !== null}
        title="移除库文件夹"
        message={<>确定将「{removeFolderTarget}」从库文件夹中移除吗？不会删除真实文件，也不会删除已导入素材的标签和评分；之后该文件夹的新文件将不再被自动监听。</>}
        confirmLabel="移除"
        destructive
        onCancel={() => setRemoveFolderTarget(null)}
        onConfirm={async () => {
          if (!removeFolderTarget) return;
          try { await api.removeFolder(removeFolderTarget); setRemoveFolderTarget(null); await refreshAll(); }
          catch (err) { setError(`移除库文件夹失败：${String(err)}`); }
        }}
      />
    </div>
  );
}
