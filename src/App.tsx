import React, { useCallback, useEffect, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import Logo from "./components/Logo";
import {
  api,
  safeSetItem,
  convertFileSrc,
  formatSize,
  thumbUrl,
  type AiTagCount,
  type Album,
  type Asset,
  type AssetFilter,
  type LibraryStats,
  type ScanProgress,
  type SmartFolder,
  type Tag,
  type IndexQueueStatus,
  type PetStatus,
  type Person,
  type Place,
  type TimeBucket,
} from "./lib/api";
import {
  addChip,
  buildSuggestions,
  chipCategory,
  chipKey,
  findChip,
  nextSuggestionIndex,
  removeChip,
  type Chip,
} from "./lib/chips";
import { Button, ConfirmDialog, Dialog, ErrorBar, Input, Select, Spinner } from "./components/ui";
import { IconAlbum, IconClock, IconCopy, IconEyeOff, IconPanorama, IconScreenshot, IconFolder, IconGrid, IconHeart, IconMapPin, IconSparkleHeart, IconPaw, IconImage, IconImport, IconMic, IconPlay, IconPlus, IconSearch, IconSettings, IconSliders, IconSparkles, IconTag, IconTrash, IconUser, IconVideo, IconX } from "./components/icons";
import VirtualGrid from "./components/VirtualGrid";
import DetailPanel from "./components/DetailPanel";
import BatchBar from "./components/BatchBar";
import DuplicatesView from "./components/DuplicatesView";
import PersonsView from "./components/PersonsView";
import PlacesView from "./components/PlacesView";
import MemoriesView from "./components/MemoriesView";
import Slideshow from "./components/Slideshow";
import SmartFoldersView from "./components/SmartFoldersView";
import SettingsView from "./components/SettingsView";
import RecentlyDeletedView from "./components/RecentlyDeletedView";
import Viewer from "./components/Viewer";
import TitleBar from "./components/TitleBar";
import ContextMenu, { type MenuState } from "./components/ContextMenu";
import { isWithinLibrary } from "./components/BatchBar";
import { COLOR_MARKS } from "./lib/color";
import { buildAssetFilter, viewDescriptor } from "./lib/filter";
import { RequestSequencer, clampWindowOffset, refreshWindow } from "./lib/grid";
import { gridKeyScope } from "./lib/keyboard";
import {
  applyTheme,
  loadThemeMode,
  resolveDark,
  saveThemeMode,
  type ThemeMode,
} from "./lib/theme";
import {
  centerInWorkArea,
  clampToWorkArea,
  DEFAULT_WINDOW_HEIGHT,
  DEFAULT_WINDOW_WIDTH,
  isPositionVisible,
  parseSidebarWidth,
  pickWorkArea,
  parseWindowState,
  SIDEBAR_WIDTH_KEY,
  WINDOW_STATE_KEY,
} from "./lib/windowState";
import {
  dragIdsFor,
  dragThresholdExceeded,
  dropTargetKey,
  parseDropTarget,
  type DropTarget,
} from "./lib/drag";
import {
  UndoStack,
  fieldMap,
  groupRestorePlan,
  newlyAdded,
  restorePlan,
  snapshotAssetFields,
  snapshotPriorAlbumMembers,
  snapshotPriorTagMembership,
  tagPairsToRemove,
  type SnapshotDeps,
  type UndoEntry,
} from "./lib/undo";

const snapshotDeps: SnapshotDeps = {
  listAssetIds: api.listAssetIds,
  listAssetTags: api.listAssetTags,
  getAsset: api.getAsset,
};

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
  | { type: "places" }
  | { type: "memories" }
  | { type: "asset_ids"; ids: number[]; name: string; returnTo?: "places" | "memories" }
  | { type: "recently_deleted" };

const PAGE_LIMIT = 200;
const TAG_COLORS = ["indigo", "red", "orange", "green", "blue", "purple"];

export default function App() {
  const [view, setView] = useState<View>({ type: "all" });
  const [stats, setStats] = useState<LibraryStats | null>(null);
  const [tags, setTags] = useState<Tag[]>([]);
  const [aiTags, setAiTags] = useState<AiTagCount[]>([]);
  const [aiTagsExpanded, setAiTagsExpanded] = useState(false);
  const [smartFolders, setSmartFolders] = useState<SmartFolder[]>([]);
  const [albums, setAlbums] = useState<Album[]>([]);
  const [newAlbumName, setNewAlbumName] = useState("");
  const [deleteAlbumTarget, setDeleteAlbumTarget] = useState<Album | null>(null);
  const [renameAlbumTarget, setRenameAlbumTarget] = useState<Album | null>(null);
  const [renameAlbumName, setRenameAlbumName] = useState("");
  const [renameBusy, setRenameBusy] = useState(false);
  const [folders, setFolders] = useState<string[]>([]);
  const [places, setPlaces] = useState<Place[]>([]);
  const [persons, setPersons] = useState<Person[]>([]);
  const [memoriesCount, setMemoriesCount] = useState<number | undefined>(undefined);
  const [petStatus, setPetStatus] = useState<PetStatus | null>(null);
  const [petRefreshing, setPetRefreshing] = useState(false);
  const [aiReady, setAiReady] = useState<boolean | null>(null);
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
  // 语义搜索默认只显示相关度截断后的匹配；semanticAll 为「显示全部」
  // 开关，semanticHidden 是后端实算的被截断弱相关数（换搜索词重置）。
  const [semanticAll, setSemanticAll] = useState(false);
  const [semanticHidden, setSemanticHidden] = useState(0);
  useEffect(() => { setSemanticAll(false); }, [query]);
  const [listening, setListening] = useState(false);
  const voiceRecRef = useRef<{ stop: () => void } | null>(null);

  // 语音搜索：WebView 语音识别（webkitSpeechRecognition），不可用时明确提示
  const startVoiceSearch = () => {
    if (listening) { voiceRecRef.current?.stop(); return; }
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
          stop: () => void;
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
      rec.onend = () => { setListening(false); voiceRecRef.current = null; };
      voiceRecRef.current = rec;
      setListening(true);
      rec.start();
    } catch (err) {
      setListening(false);
      setError(`语音识别不可用：${String(err)}。请打字搜索或用 Windows 语音输入（Win+H）。`);
    }
  };
  // 组合筛选 chips：评分/颜色/时间/类型/收藏与实体筛选的唯一来源，
  // 筛选面板与搜索建议都读写它（见 lib/chips.ts）。
  const [chips, setChips] = useState<Chip[]>([]);
  const [minSizeMB, setMinSizeMB] = useState("");
  const [maxSizeMB, setMaxSizeMB] = useState("");
  const [minDuration, setMinDuration] = useState("");
  const [maxDuration, setMaxDuration] = useState("");
  const [sort, setSort] = useState("taken_at_desc");
  const ratingChip = findChip(chips, "rating");
  const colorChip = findChip(chips, "color");
  const dateChip = findChip(chips, "date_range");
  const kindChip = findChip(chips, "media_kind");
  const favoriteChip = findChip(chips, "favorite");
  const setDateRangeChip = (from: string, to: string) => {
    setChips((prev) => {
      const rest = prev.filter((c) => c.kind !== "date_range");
      if (!from && !to) return rest;
      return addChip(rest, {
        kind: "date_range", from, to,
        label: `${from || "…"} ~ ${to || "…"}`,
      });
    });
  };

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
  const [focusedIndex, setFocusedIndex] = useState(-1);
  const [gridCell, setGridCell] = useState(() => {
    const v = Number(localStorage.getItem("picnest.gridCell"));
    return v >= 72 && v <= 360 ? v : 176;
  });
  const changeGridCell = useCallback((cell: number) => {
    setGridCell(cell);
    safeSetItem("picnest.gridCell", String(cell));
  }, []);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [themeMode, setThemeMode] = useState<ThemeMode>(() => loadThemeMode());
  useEffect(() => {
    saveThemeMode(themeMode);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => applyTheme(resolveDark(themeMode, mq.matches));
    apply();
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [themeMode]);
  const [sidebarWidth, setSidebarWidth] = useState(() =>
    parseSidebarWidth(localStorage.getItem(SIDEBAR_WIDTH_KEY)),
  );
  const changeSidebarWidth = useCallback((w: number) => {
    const clamped = parseSidebarWidth(String(w));
    setSidebarWidth(clamped);
    safeSetItem(SIDEBAR_WIDTH_KEY, String(clamped));
  }, []);
  const [slideshow, setSlideshow] = useState<{ assets: Asset[]; index: number } | null>(null);
  const [toast, setToast] = useState<UndoEntry | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const noticeTimerRef = useRef<number | null>(null);
  const showNotice = useCallback((msg: string) => {
    setNotice(msg);
    if (noticeTimerRef.current) window.clearTimeout(noticeTimerRef.current);
    noticeTimerRef.current = window.setTimeout(() => setNotice(null), 4000);
  }, []);
  // 拖放归类（指针拖拽）：ghost 位置走 DOM 直写不触发整树渲染，
  // 只有落点高亮变化才 setState。
  const [dragCount, setDragCount] = useState(0);
  const [dropHighlight, setDropHighlight] = useState<string | null>(null);
  const dragGhostRef = useRef<HTMLDivElement>(null);
  const dragStateRef = useRef<{
    ids: number[]; startX: number; startY: number; active: boolean;
    target: DropTarget | null; thumb: string | null;
  } | null>(null);
  const suppressClickRef = useRef(false);
  const [fileDragOver, setFileDragOver] = useState(false);
  const [pendingImport, setPendingImport] = useState<{ accepted: string[]; rejected: string[] } | null>(null);
  const undoStackRef = useRef(new UndoStack<UndoEntry>(20));
  const toastTimerRef = useRef<number | null>(null);
  const columnsRef = useRef(6);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const [suggestOpen, setSuggestOpen] = useState(false);
  const [suggestIndex, setSuggestIndex] = useState(-1);
  const suggestions = buildSuggestions(queryInput, {
    persons,
    places,
    tags,
    aiTags,
    albums,
  }, chips);
  const pickSuggestion = (chip: Chip) => {
    setChips((prev) => addChip(prev, chip));
    setQueryInput("");
    setQuery("");
    setSuggestOpen(false);
    setSuggestIndex(-1);
    searchInputRef.current?.focus();
  };

  /** 注册可撤销操作：底部 toast 5 秒 + Ctrl+Z 撤销最近一步。 */
  const pushUndo = useCallback((label: string, undo: () => Promise<void>) => {
    const entry = { label, undo };
    undoStackRef.current.push(entry);
    setToast(entry);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToast(null), 5000);
  }, []);

  const refreshRef = useRef<() => Promise<void>>(async () => {});
  const undoInFlightRef = useRef(false);
  const runUndo = useCallback(async () => {
    if (undoInFlightRef.current) return;
    const entry = undoStackRef.current.pop();
    if (!entry) return;
    undoInFlightRef.current = true;
    setToast(null);
    try {
      await entry.undo();
      await refreshRef.current();
    } catch (e) {
      // 撤销失败保留条目，Ctrl+Z 可重试
      undoStackRef.current.push(entry);
      setError(`撤销失败：${String(e)}`);
    } finally {
      undoInFlightRef.current = false;
    }
  }, []);
  const [newTagName, setNewTagName] = useState("");
  const [showFilters, setShowFilters] = useState(false);
  const [deleteTagTarget, setDeleteTagTarget] = useState<Tag | null>(null);
  const [removeFolderTarget, setRemoveFolderTarget] = useState<string | null>(null);

  const itemsRef = useRef<Asset[]>([]);
  itemsRef.current = items;
  const offsetRef = useRef(0);
  const [windowStart, setWindowStartState] = useState(0);
  const windowStartRef = useRef(0);
  const setWindowStart = useCallback((v: number) => {
    windowStartRef.current = v;
    setWindowStartState(v);
  }, []);
  /** 变化时网格滚动回顶部（切视图/筛选/跳转）；操作后刷新不改变它。 */
  const [scrollResetToken, setScrollResetToken] = useState(0);
  /** 网格加载竞态序号：只有最新请求能写入 items/total/loading。 */
  const loadSeqRef = useRef(new RequestSequencer());
  const replaceInFlightRef = useRef(false);
  const viewerIndexRef = useRef<number | null>(null);
  viewerIndexRef.current = viewerIndex;
  const [timeBuckets, setTimeBuckets] = useState<TimeBucket[]>([]);
  const [loadingPrev, setLoadingPrev] = useState(false);

  const onError = useCallback((msg: string) => setError(msg), []);

  // 视图描述只含筛选相关字段：相簿改名等展示变化不触发网格重载/回顶部。
  const descriptor = viewDescriptor(view);
  const descriptorRef = useRef(descriptor);
  if (JSON.stringify(descriptorRef.current) !== JSON.stringify(descriptor)) {
    descriptorRef.current = descriptor;
  }
  const stableDescriptor = descriptorRef.current;

  // 数字筛选防抖：逐字输入不逐字刷网格（会连刷并丢选择），停顿 500ms 后应用
  const [appliedNumeric, setAppliedNumeric] = useState({ minSizeMB: "", maxSizeMB: "", minDuration: "", maxDuration: "" });
  useEffect(() => {
    const t = window.setTimeout(
      () => setAppliedNumeric({ minSizeMB, maxSizeMB, minDuration, maxDuration }),
      500,
    );
    return () => window.clearTimeout(t);
  }, [minSizeMB, maxSizeMB, minDuration, maxDuration]);

  const buildFilter = useCallback(
    (offset: number): AssetFilter =>
      buildAssetFilter({
        view: stableDescriptor,
        offset,
        limit: PAGE_LIMIT,
        sort,
        query,
        rating: "",
        dateFrom: "",
        dateTo: "",
        minSizeMB: appliedNumeric.minSizeMB,
        maxSizeMB: appliedNumeric.maxSizeMB,
        minDuration: appliedNumeric.minDuration,
        maxDuration: appliedNumeric.maxDuration,
        color: "",
        chips,
        semanticAll,
      }),
    [stableDescriptor, query, chips, appliedNumeric, sort, semanticAll],
  );

  /**
   * 网格窗口加载核心。seq 在操作发起时领取（调用方传入或此处领取），
   * 响应回来时若已被更新的请求取代则整份丢弃，不覆盖新视图/搜索结果。
   * 返回实际新增/载入数量（被取代或失败返回 0）。
   */
  const loadWindow = useCallback(
    async (
      offset: number,
      limit: number,
      mode: "replace" | "append" | "prepend",
      seq?: number,
    ): Promise<number> => {
      if (view.type === "duplicates" || view.type === "settings" || view.type === "persons" || view.type === "recently_deleted" || view.type === "places" || view.type === "memories") return 0;
      // 调用方领取的序号若已被取代（如刷新途中切视图），直接放弃，不碰 loading 标记
      if (seq !== undefined && !loadSeqRef.current.isCurrent(seq)) return 0;
      const mySeq = seq ?? loadSeqRef.current.next();
      if (mode === "append") setLoadingMore(true);
      else if (mode === "prepend") setLoadingPrev(true);
      else {
        setLoading(true);
        replaceInFlightRef.current = true;
      }
      try {
        const filter = buildFilter(offset);
        filter.limit = limit;
        const res = await api.listAssets(filter);
        if (!loadSeqRef.current.isCurrent(mySeq)) return 0;
        setTotal(res.total);
        setSemanticHidden(res.semantic_hidden ?? 0);
        if (mode === "replace") {
          // 窗口已越过新总数（末尾一批被删/隐藏）：钳制到最后一窗重试
          if (res.items.length === 0 && offset > 0 && res.total > 0) {
            const clamped = clampWindowOffset(offset, res.total, limit);
            if (clamped !== offset) return await loadWindow(clamped, limit, mode, mySeq);
          }
          setWindowStart(offset);
          // 刷新替换窗口后按 id 重定位查看器/详情，避免跳到另一张或显示已删除素材
          if (viewerIndexRef.current !== null) {
            const curId = itemsRef.current[viewerIndexRef.current]?.id;
            const found = curId != null ? res.items.findIndex((a) => a.id === curId) : -1;
            if (found >= 0) setViewerIndex(found);
            else if (curId != null) setViewerIndex(null);
          }
          setItems(res.items);
          offsetRef.current = offset + res.items.length;
          setFocusedIndex((i) => Math.min(i, Math.max(0, res.items.length - 1)));
          return res.items.length;
        }
        const existing = new Set(itemsRef.current.map((a) => a.id));
        const fresh = res.items.filter((a) => !existing.has(a.id));
        if (mode === "append") {
          if (fresh.length) {
            setItems((prev) => {
              const seen = new Set(prev.map((a) => a.id));
              return [...prev, ...fresh.filter((a) => !seen.has(a.id))];
            });
          }
          offsetRef.current = Math.max(offsetRef.current, offset + res.items.length);
          return fresh.length;
        }
        // prepend：重叠部分在页尾，窗口起点相应后移
        setWindowStart(offset + (res.items.length - fresh.length));
        if (fresh.length) {
          setItems((prev) => {
            const seen = new Set(prev.map((a) => a.id));
            return [...fresh.filter((a) => !seen.has(a.id)), ...prev];
          });
          setFocusedIndex((i) => i + fresh.length);
          if (viewerIndexRef.current !== null) {
            setViewerIndex((i) => (i === null ? i : i + fresh.length));
          }
        }
        return fresh.length;
      } catch (e) {
        if (loadSeqRef.current.isCurrent(mySeq)) setError(`加载素材失败：${String(e)}`);
        return 0;
      } finally {
        if (loadSeqRef.current.isCurrent(mySeq)) {
          setLoading(false);
          setLoadingMore(false);
          setLoadingPrev(false);
          if (mode === "replace") replaceInFlightRef.current = false;
        }
      }
    },
    [buildFilter, view.type, setWindowStart],
  );

  const loadPage = useCallback(
    (offset: number, append: boolean): Promise<number> =>
      loadWindow(offset, PAGE_LIMIT, append ? "append" : "replace"),
    [loadWindow],
  );

  // 侧栏次要计数（AI 标签/地点/回忆）：30000 条库后端合计约 160ms，
  // 不进首屏关键路径，空闲时再拉；操作后 refreshAll 会一并刷新。
  const refreshSecondary = useCallback(async () => {
    const [at, pl, me, pe] = await Promise.all([
      api.listAiTags().catch(() => [] as AiTagCount[]),
      api.listPlaces().catch(() => null),
      api.listMemories().catch(() => null),
      api.listPersons().catch(() => [] as Person[]),
    ]);
    setAiTags(at);
    if (pl) setPlaces(pl);
    if (me) setMemoriesCount(me.memories.length);
    setPersons(pe);
  }, []);

  // 欢迎页模型状态：模型不在安装包内，未下载时第 2 步承诺不成立，须明示入口
  useEffect(() => {
    if (stats?.total !== 0) return;
    let alive = true;
    api.getAiStatus().then((a) => { if (alive) setAiReady(a.clip_available && a.face_available); }).catch(() => {});
    return () => { alive = false; };
  }, [stats?.total]);

  const refreshAll = useCallback(async () => {
    try {
      const [s, t, sf, fo, al] = await Promise.all([
        api.getLibraryStats(),
        api.listTags(),
        api.listSmartFolders(),
        api.getFolders(),
        api.listAlbums().catch(() => [] as Album[]),
      ]);
      setAlbums(al);
      setStats(s);
      setTags(t);
      setSmartFolders(sf);
      setFolders(fo);
    } catch (e) {
      setError(`加载库信息失败：${String(e)}`);
    }
    void refreshSecondary();
  }, [refreshSecondary]);

  // initial load + reload when view / filters change（回顶部）
  // 仅改排序/数字筛选时保留选择集与详情，避免先选好再收窄范围丢工；
  // 视图/搜索词/chips 变化才清选择。
  const prevScopeKeyRef = useRef<string | null>(null);
  useEffect(() => {
    const scopeKey = JSON.stringify([stableDescriptor, query, chips]);
    if (prevScopeKeyRef.current !== scopeKey) {
      prevScopeKeyRef.current = scopeKey;
      setSelectedIds(new Set());
      lastSelectedIndexRef.current = null;
      setDetailAsset(null);
      setFocusedIndex(-1);
    }
    offsetRef.current = 0;
    setScrollResetToken((t) => t + 1);
    void loadPage(0, false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loadPage]);

  // 首屏：网格 loadPage 先行，侧栏统计等首帧后空闲再拉，
  // 避免 8 路后端查询与首屏分页抢 CPU（30000 条库统计约 122ms）。
  useEffect(() => {
    const ric = (window as Window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
      cancelIdleCallback?: (id: number) => void;
    }).requestIdleCallback;
    if (ric) {
      const id = ric(() => void refreshAll(), { timeout: 800 });
      return () =>
        (window as Window & { cancelIdleCallback?: (id: number) => void }).cancelIdleCallback?.(id);
    }
    const timer = window.setTimeout(() => void refreshAll(), 50);
    return () => window.clearTimeout(timer);
  }, [refreshAll]);

  useEffect(() => {
    if (view.type === "collection" && view.key === "pets") {
      api.getPetStatus().then(setPetStatus).catch(() => setPetStatus(null));
    }
  }, [view]);


  // 窗口状态记忆：恢复大小/位置/最大化，移动/缩放后防抖保存。
  // 权限：读取与 onResized/onMoved 在 core:default 内，写入已在
  // capabilities 补 allow-set-size/set-position/maximize。
  useEffect(() => {
    let cancelled = false;
    const unlisteners: (() => void)[] = [];
    let saveTimer: number | null = null;
    (async () => {
      try {
        const { getCurrentWindow, availableMonitors, currentMonitor } =
          await import("@tauri-apps/api/window");
        const { LogicalPosition, LogicalSize } = await import("@tauri-apps/api/dpi");
        const win = getCurrentWindow();
        const saved = parseWindowState(localStorage.getItem(WINDOW_STATE_KEY));
        if (!cancelled && !(saved?.maximized)) {
          // 工作区（扣除任务栏）钳制：默认尺寸/保存尺寸在高缩放下
          // 可能超过工作区，底部被任务栏遮挡（LogoStudio 同类问题）。
          // Monitor.workArea 为物理像素，除以 scaleFactor 转逻辑坐标。
          const monitors = await availableMonitors().catch(() => []);
          const logicalMonitors = monitors.map((m) => ({
            x: m.position.x / m.scaleFactor,
            y: m.position.y / m.scaleFactor,
            width: m.size.width / m.scaleFactor,
            height: m.size.height / m.scaleFactor,
          }));
          const workAreas = monitors.map((m) => ({
            x: m.workArea.position.x / m.scaleFactor,
            y: m.workArea.position.y / m.scaleFactor,
            width: m.workArea.size.width / m.scaleFactor,
            height: m.workArea.size.height / m.scaleFactor,
          }));
          const current = await currentMonitor().catch(() => null);
          const primaryWorkArea = current
            ? {
                x: current.workArea.position.x / current.scaleFactor,
                y: current.workArea.position.y / current.scaleFactor,
                width: current.workArea.size.width / current.scaleFactor,
                height: current.workArea.size.height / current.scaleFactor,
              }
            : workAreas[0];
          let rect: { x: number; y: number; width: number; height: number } | null = null;
          if (saved && isPositionVisible(saved.x, saved.y, logicalMonitors)) {
            const wa = pickWorkArea(saved, workAreas);
            rect = wa ? clampToWorkArea(saved, wa) : saved;
          } else if (primaryWorkArea) {
            // 首次启动（或旧位置已不在任何显示器上）：尺寸钳制进
            // 当前显示器工作区并居中；tauri.conf 的 center:true 兜底。
            rect = centerInWorkArea(
              saved?.width ?? DEFAULT_WINDOW_WIDTH,
              saved?.height ?? DEFAULT_WINDOW_HEIGHT,
              primaryWorkArea,
            );
          } else if (saved) {
            rect = saved;
          }
          if (rect && !cancelled) {
            await win.setSize(new LogicalSize(rect.width, rect.height)).catch(() => {});
            await win.setPosition(new LogicalPosition(rect.x, rect.y)).catch(() => {});
          }
        } else if (saved?.maximized && !cancelled) {
          await win.maximize().catch(() => {});
        }
        const scheduleSave = () => {
          if (saveTimer) window.clearTimeout(saveTimer);
          saveTimer = window.setTimeout(async () => {
            try {
              const maximized = await win.isMaximized();
              const prev = parseWindowState(localStorage.getItem(WINDOW_STATE_KEY));
              if (maximized) {
                // 最大化时只记标记，保留之前的窗口化大小/位置供还原
                const base = prev ?? { width: 1280, height: 800, x: 0, y: 0, maximized: false };
                safeSetItem(
                  WINDOW_STATE_KEY,
                  JSON.stringify({ ...base, maximized: true }),
                );
                return;
              }
              const scale = await win.scaleFactor();
              const size = await win.innerSize();
              const pos = await win.outerPosition();
              safeSetItem(
                WINDOW_STATE_KEY,
                JSON.stringify({
                  width: Math.round(size.width / scale),
                  height: Math.round(size.height / scale),
                  x: Math.round(pos.x / scale),
                  y: Math.round(pos.y / scale),
                  maximized: false,
                }),
              );
            } catch {
              // 保存失败不影响使用
            }
          }, 400);
        };
        unlisteners.push(await win.onResized(scheduleSave));
        unlisteners.push(await win.onMoved(scheduleSave));
        if (cancelled) unlisteners.forEach((fn) => fn());
      } catch {
        // 非 Tauri 环境：无窗口状态
      }
    })();
    return () => {
      cancelled = true;
      if (saveTimer) window.clearTimeout(saveTimer);
      unlisteners.forEach((fn) => fn());
    };
  }, []);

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

  // 扫描/索引结束刷新网格：保持当前窗口与滚动，不打断浏览
  const wasRunning = useRef(false);
  useEffect(() => {
    if (scan?.running) {
      wasRunning.current = true;
    } else if (wasRunning.current && scan && !scan.running) {
      wasRunning.current = false;
      void refreshRef.current();
    }
  }, [scan]);

  const wasIndexing = useRef(false);
  useEffect(() => {
    if (indexQueue?.state === "running" || indexQueue?.state === "paused") {
      wasIndexing.current = true;
    } else if (wasIndexing.current && indexQueue?.state === "idle") {
      wasIndexing.current = false;
      void refreshRef.current();
    }
  }, [indexQueue?.state]);

  /** 返回新增数量；0=已到末尾，-1=正忙（查看器据此保留跨页前进意图）。 */
  const loadMore = useCallback((): Promise<number> => {
    if (offsetRef.current >= total) return Promise.resolve(0);
    if (loadingMore || replaceInFlightRef.current) return Promise.resolve(-1);
    return loadPage(offsetRef.current, true);
  }, [total, loadingMore, loadPage]);

  const isGridViewEarly =
    view.type !== "duplicates" && view.type !== "settings" && view.type !== "persons" && view.type !== "recently_deleted" && view.type !== "places" && view.type !== "memories";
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
      lastSelectedIndexRef.current = null;
      setFocusedIndex(-1);
      setScrollResetToken((t) => t + 1);
      void loadPage(offset, false);
    },
    [loadPage],
  );

  /** 返回新增数量；0=已到开头，-1=正忙。 */
  const loadPrev = useCallback((): Promise<number> => {
    if (windowStartRef.current <= 0) return Promise.resolve(0);
    if (loadingPrev || replaceInFlightRef.current) return Promise.resolve(-1);
    const start = Math.max(0, windowStartRef.current - PAGE_LIMIT);
    const limit = windowStartRef.current - start;
    return loadWindow(start, limit, "prepend");
  }, [loadWindow, loadingPrev]);

  /** 导入确认后的统一执行路径：对话框导入与拖放导入共用。 */
  const runImport = async (paths: string[]) => {
    setImporting(true);
    try {
      const r = await api.importFolders(paths);
      await refreshAll();
      // 导入后切到「全部」并回顶部，避免停留在收藏/相簿等视图误以为没导入
      if (r.added > 0 && view.type !== "all") setView({ type: "all" });
      setScrollResetToken((t) => t + 1);
      await loadPage(0, false);
      if (r.errors.length > 0) setError(`导入部分失败：${r.errors.join("; ")}`);
      else if (r.added === 0 && r.updated === 0)
        showNotice(`没有新增素材：扫描 ${r.scanned} 项全部跳过（可能已导入过，或文件夹内无支持的图片/视频格式）`);
      else showNotice(`导入完成：新增 ${r.added} 项，更新 ${r.updated} 项，跳过 ${r.skipped} 项`);
    } catch (e) {
      setError(`导入失败：${String(e)}`);
    } finally {
      setImporting(false);
    }
  };

  const importFolders = async () => {
    try {
      const picked = await openDialog({
        directory: true,
        multiple: true,
        title: "选择要导入的文件夹",
      });
      if (!picked) return;
      const paths = Array.isArray(picked) ? picked : [picked];
      await runImport(paths);
    } catch (e) {
      setError(`导入失败：${String(e)}`);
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
  const selectingAllRef = useRef(false);
  const selectAllCurrentView = useCallback(async () => {
    if (selectingAllRef.current) return;
    selectingAllRef.current = true;
    setSelectingAll(true);
    const seqAtStart = loadSeqRef.current.current;
    try {
      const ids = await api.listAssetIds(buildFilter(0));
      // 期间切了视图/筛选则丢弃，避免把旧视图的选中集带进新视图
      if (loadSeqRef.current.current !== seqAtStart) return;
      setSelectedIds(new Set(ids));
    } catch (e) {
      setError(`全选失败：${String(e)}`);
    } finally {
      selectingAllRef.current = false;
      setSelectingAll(false);
    }
  }, [buildFilter]);

  // Ctrl+A / Cmd+A 全选当前视图（输入框/弹窗/查看器内不拦截）
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const scope = gridKeyScope({
        target: e.target,
        viewerOpen: viewerIndex !== null,
        dialogOpen: !!document.querySelector('[role="dialog"]'),
        menuOpen: !!menu,
        viewType: view.type,
        smartManageOpen: view.type === "smart" && view.folderId === -1,
      });
      // Esc 清除选择（此前嵌在 Ctrl+A 条件内永不触发，属死代码）
      if (e.key === "Escape" && scope === "grid" && selectedIds.size > 0 && !menu) {
        setSelectedIds(new Set());
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a" && scope === "grid") {
        e.preventDefault();
        void selectAllCurrentView();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selectAllCurrentView, view, viewerIndex, menu, selectedIds]);

  // 键盘体系：方向键焦点、空格/Enter 查看、F 收藏、Delete 删除、1-5 评分、
  // Ctrl+F 搜索、? 快捷键表、Ctrl+Z 撤销。输入框/查看器打开时不拦截。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement;
      const scope = gridKeyScope({
        target: e.target,
        viewerOpen: viewerIndex !== null,
        dialogOpen: !!document.querySelector('[role="dialog"]'),
        menuOpen: !!menu,
        viewType: view.type,
        smartManageOpen: view.type === "smart" && view.folderId === -1,
      });
      if (scope === "ignore") return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        // 人物/设置等无页眉视图里搜索框未挂载：先切回「全部」再聚焦，
        // 避免 Ctrl+F 被拦截成无操作。
        if (!searchInputRef.current) {
          setView({ type: "all" });
          window.setTimeout(() => { searchInputRef.current?.focus(); searchInputRef.current?.select(); }, 60);
        } else {
          searchInputRef.current.focus();
          searchInputRef.current.select();
        }
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        void runUndo();
        return;
      }
      if (scope !== "grid") return;
      const list = itemsRef.current;
      if (list.length === 0) return;
      const cols = Math.max(1, columnsRef.current);
      const focused = focusedIndex >= 0 ? list[Math.min(focusedIndex, list.length - 1)] : undefined;
      const targetIds = selectedIds.size > 0 ? [...selectedIds] : focused ? [focused.id] : [];
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      switch (e.key) {
        case "ArrowRight":
          e.preventDefault();
          setFocusedIndex((i) => (i < 0 ? 0 : Math.min(list.length - 1, i + 1)));
          break;
        case "ArrowLeft":
          e.preventDefault();
          setFocusedIndex((i) => (i < 0 ? 0 : Math.max(0, i - 1)));
          break;
        case "ArrowDown":
          e.preventDefault();
          setFocusedIndex((i) => {
            const next = Math.min(list.length - 1, i + cols);
            if (next >= list.length - cols) void loadMore();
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
              // 选中集已全部收藏时 F 为取消收藏，混合时统一收藏
              const known = list.filter((a) => selectedIds.has(a.id));
              const target = !(known.length > 0 && known.every((a) => a.favorite));
              void (async () => {
                try {
                  const prior = fieldMap(
                    await snapshotAssetFields(snapshotDeps, ids, new Map(list.map((a) => [a.id, a])), ["favorite"]),
                    "favorite",
                  );
                  for (const id of ids) await api.setFavorite(id, target);
                  await refreshGrid();
                  pushUndo(target ? `已收藏 ${ids.length} 项` : `已取消收藏 ${ids.length} 项`, async () => {
                    for (const { id, value } of restorePlan(ids, prior, target)) {
                      await api.setFavorite(id, value);
                    }
                    await refreshGrid();
                  });
                } catch (err) { setError(`收藏操作失败：${String(err)}`); }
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
            void (async () => {
              try {
                const prior = fieldMap(
                  await snapshotAssetFields(snapshotDeps, targetIds, new Map(list.map((a) => [a.id, a])), ["rating"]),
                  "rating",
                );
                for (const id of targetIds) await api.setRating(id, n);
                setItems((p) => p.map((a) => (targetIds.includes(a.id) ? { ...a, rating: n } : a)));
                pushUndo(`已评分 ${n} 星`, async () => {
                  for (const { id, value } of restorePlan(targetIds, prior, n)) {
                    await api.setRating(id, value);
                  }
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

  const detailRequestRef = useRef(0);
  const openDetail = async (asset: Asset) => {
    const request = ++detailRequestRef.current;
    setDetailAsset(asset);
    try {
      const full = await api.getAsset(asset.id);
      if (detailRequestRef.current === request) setDetailAsset(full);
    } catch {
      // keep the grid copy if the refresh fails
    }
  };

  const openViewer = (asset: Asset) => {
    const idx = itemsRef.current.findIndex((a) => a.id === asset.id);
    if (idx >= 0) setViewerIndex(idx);
  };

  const favInFlightRef = useRef(new Set<number>());
  const toggleFavorite = async (asset: Asset): Promise<boolean> => {
    if (favInFlightRef.current.has(asset.id)) return false;
    favInFlightRef.current.add(asset.id);
    const current = itemsRef.current.find((a) => a.id === asset.id)?.favorite ?? asset.favorite;
    try {
      await api.setFavorite(asset.id, !current);
      setItems((prev) => prev.map((a) => (a.id === asset.id ? { ...a, favorite: !current } : a)));
      if (detailAsset?.id === asset.id) setDetailAsset({ ...detailAsset, favorite: !current });
      return true;
    } catch (e) {
      setError(`收藏操作失败：${String(e)}`);
      return false;
    } finally {
      favInFlightRef.current.delete(asset.id);
    }
  };

  /**
   * 操作后刷新：重载当前窗口（保持页/滚动位置），不回第一页。
   * 序号在发起时领取，途中切视图时本次刷新会被新视图的加载取代。
   */
  const refreshGrid = useCallback(async () => {
    const seq = loadSeqRef.current.next();
    await refreshAll();
    const { offset, limit } = refreshWindow(windowStartRef.current, itemsRef.current.length, PAGE_LIMIT);
    await loadWindow(offset, limit, "replace", seq);
  }, [refreshAll, loadWindow]);
  refreshRef.current = refreshGrid;

  /** 拖放到侧栏相簿/标签：与右键菜单同一撤销口径（只撤销真正新增的）。 */
  const handleDropOnTarget = async (target: DropTarget, ids: number[]) => {
    try {
      if (target.type === "album") {
        const album = albums.find((a) => a.id === target.albumId);
        if (!album) return;
        const priorMembers = await snapshotPriorAlbumMembers(snapshotDeps, ids, album.id);
        await api.addToAlbum(album.id, ids);
        const added = newlyAdded(ids, priorMembers);
        await refreshGrid();
        if (added.length === 0) {
          showNotice(`所选 ${ids.length} 项已在相簿「${album.name}」中`);
        } else {
          pushUndo(`已将 ${added.length} 项加入相簿「${album.name}」`, async () => {
            await api.removeFromAlbum(album.id, added);
            await refreshGrid();
          });
        }
      } else {
        const tag = tags.find((t) => t.id === target.tagId);
        if (!tag) return;
        const priorByTag = await snapshotPriorTagMembership(snapshotDeps, ids, [tag.id]);
        await api.batchTag(ids, [tag.id]);
        const pairs = tagPairsToRemove(ids, [tag.id], priorByTag);
        await refreshGrid();
        if (pairs.length === 0) {
          showNotice(`所选 ${ids.length} 项已有标签「${tag.name}」`);
        } else {
          pushUndo(`已为 ${pairs.length} 项打标签「${tag.name}」`, async () => {
            for (const pair of pairs) {
              await api.removeTagFromAsset(pair.assetId, pair.tagId);
            }
            await refreshGrid();
          });
        }
      }
    } catch (err) {
      setError(`拖放归类失败：${String(err)}`);
    }
  };
  const dropHandlerRef = useRef(handleDropOnTarget);
  dropHandlerRef.current = handleDropOnTarget;

  /**
   * 网格指针拖拽起点：移动超阈值才进入拖拽（不干扰点击选择/双击打开），
   * 拖拽中 elementFromPoint 命中侧栏 [data-drop-target] 高亮，松手落点归类。
   */
  const onAssetPointerDown = (asset: Asset, e: React.PointerEvent) => {
    if (e.button !== 0 || viewerIndex !== null || menu) return;
    if (document.querySelector('[role="dialog"]')) return;
    const ids = dragIdsFor(asset.id, selectedIds);
    dragStateRef.current = {
      ids, startX: e.clientX, startY: e.clientY, active: false,
      target: null, thumb: thumbUrl(asset),
    };
    const onMove = (ev: PointerEvent) => {
      const st = dragStateRef.current;
      if (!st) return;
      if (!st.active) {
        if (!dragThresholdExceeded(st.startX, st.startY, ev.clientX, ev.clientY)) return;
        st.active = true;
        suppressClickRef.current = true;
        setDragCount(st.ids.length);
        document.body.style.userSelect = "none";
        document.body.style.cursor = "grabbing";
      }
      const ghost = dragGhostRef.current;
      if (ghost) {
        ghost.style.transform = `translate(${ev.clientX + 14}px, ${ev.clientY + 14}px)`;
      }
      const el = document.elementFromPoint(ev.clientX, ev.clientY);
      const host = el?.closest?.("[data-drop-target]") as HTMLElement | null;
      const target = parseDropTarget(host?.dataset.dropTarget);
      st.target = target;
      const key = target ? dropTargetKey(target) : null;
      setDropHighlight((prev) => (prev === key ? prev : key));
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      const st = dragStateRef.current;
      dragStateRef.current = null;
      document.body.style.userSelect = "";
      document.body.style.cursor = "";
      setDragCount(0);
      setDropHighlight(null);
      if (st?.active) {
        // 拖拽结束的 click 不应切换选择；若 click 落在侧栏则超时清除标记
        window.setTimeout(() => { suppressClickRef.current = false; }, 350);
        if (st.target) void dropHandlerRef.current(st.target, st.ids);
      }
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };

  // 文件/文件夹拖入窗口导入（Tauri drag-drop 事件；权限 core:event:allow-listen
  // 已在 core:default 内，无需新增 capability）。浏览器/mock 环境静默跳过。
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    (async () => {
      try {
        const { getCurrentWebview } = await import("@tauri-apps/api/webview");
        const fn = await getCurrentWebview().onDragDropEvent((event) => {
          if (event.payload.type === "enter" || event.payload.type === "over") {
            setFileDragOver(true);
          } else if (event.payload.type === "leave") {
            setFileDragOver(false);
          } else if (event.payload.type === "drop") {
            setFileDragOver(false);
            const paths = event.payload.paths;
            if (paths.length === 0) return;
            void (async () => {
              try {
                const classified = await api.classifyImportPaths(paths);
                if (classified.accepted.length === 0) {
                  setError(`无法导入：${classified.rejected.join("; ")}`);
                } else {
                  setPendingImport(classified);
                }
              } catch (err) {
                setError(`拖放导入分类失败：${String(err)}`);
              }
            })();
          }
        });
        if (cancelled) fn();
        else unlisten = fn;
      } catch {
        // 非 Tauri 环境（浏览器预览/截图 mock）：无文件拖入
      }
    })();
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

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
          label: multi ? (itemsRef.current.filter((a) => ids.includes(a.id)).every((a) => a.favorite) ? `取消收藏全部${suffix}` : `收藏全部${suffix}`) : asset.favorite ? "取消收藏" : "收藏",
          shortcut: "F",
          onClick: async () => {
            try {
              if (multi) {
                const prior = fieldMap(
                  await snapshotAssetFields(snapshotDeps, ids, new Map(itemsRef.current.map((a) => [a.id, a])), ["favorite"]),
                  "favorite",
                );
                const knownFav = itemsRef.current.filter((a) => ids.includes(a.id));
                const targetFav = !(knownFav.length > 0 && knownFav.every((a) => a.favorite));
                for (const id of ids) await api.setFavorite(id, targetFav);
                await refreshGrid();
                pushUndo(targetFav ? `已收藏 ${ids.length} 项` : `已取消收藏 ${ids.length} 项`, async () => {
                  for (const { id: fid, value } of restorePlan(ids, prior, targetFav)) {
                    await api.setFavorite(fid, value);
                  }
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
                    const priorMembers = await snapshotPriorAlbumMembers(snapshotDeps, ids, a.id);
                    await api.addToAlbum(a.id, ids);
                    const added = newlyAdded(ids, priorMembers);
                    await refreshGrid();
                    pushUndo(`已加入相簿「${a.name}」`, async () => {
                      if (added.length) await api.removeFromAlbum(a.id, added);
                      await refreshGrid();
                    });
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
                    const priorByTag = await snapshotPriorTagMembership(snapshotDeps, ids, [t.id]);
                    await api.batchTag(ids, [t.id]);
                    await refreshGrid();
                    pushUndo(`已打标签「${t.name}」`, async () => {
                      for (const pair of tagPairsToRemove(ids, [t.id], priorByTag)) {
                        await api.removeTagFromAsset(pair.assetId, pair.tagId);
                      }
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
                const prior = fieldMap(
                  await snapshotAssetFields(snapshotDeps, ids, new Map(itemsRef.current.map((a) => [a.id, a])), ["rating"]),
                  "rating",
                );
                for (const id of ids) await api.setRating(id, n);
                setItems((prev) => prev.map((a) => (ids.includes(a.id) ? { ...a, rating: n } : a)));
                pushUndo(n === 0 ? "已清除评分" : `已评分 ${n} 星`, async () => {
                  for (const { id: rid, value } of restorePlan(ids, prior, n)) {
                    await api.setRating(rid, value);
                  }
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
            try {
              const paths = multi ? await api.getAssetPaths(ids) : [asset.path];
              await navigator.clipboard.writeText(paths.join("\n"));
              showNotice(multi ? `已复制 ${paths.length} 条路径` : "已复制路径");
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
              const prior = fieldMap(
                await snapshotAssetFields(snapshotDeps, ids, new Map(itemsRef.current.map((a) => [a.id, a])), ["hidden"]),
                "hidden",
              );
              await api.setHidden(ids, toHidden);
              setSelectedIds(new Set());
              await refreshGrid();
              pushUndo(toHidden ? `已隐藏 ${ids.length} 项` : `已取消隐藏 ${ids.length} 项`, async () => {
                for (const [value, groupIds] of groupRestorePlan(restorePlan(ids, prior, toHidden))) {
                  await api.setHidden(groupIds, value);
                }
                await refreshGrid();
              });
            } catch (err) { setError(`隐藏操作失败：${String(err)}`); }
          },
        },
        ...(asset.kind === "image"
          ? [{
              label: (view.type === "collection" && view.key === "screenshots") || (!multi && asset.is_screenshot)
                ? `不是截屏（移出）${suffix}`
                : `标记为截屏${suffix}`,
              onClick: async () => {
                const member = !((view.type === "collection" && view.key === "screenshots") || (!multi && asset.is_screenshot));
                try {
                  await api.setScreenshotMembership(ids, member);
                  await refreshGrid();
                  pushUndo(member ? `已标记为截屏 ${ids.length} 项` : `已移出截屏 ${ids.length} 项`, async () => {
                    await api.setScreenshotMembership(ids, !member);
                    await refreshGrid();
                  });
                } catch (err) { setError(`截屏标记失败：${String(err)}`); }
              },
            }]
          : []),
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
      case "places": return "地点";
      case "memories": return "回忆";
      case "asset_ids": return view.name;
      default: return "全部";
    }
  };

  const isGridView =
    view.type !== "duplicates" && view.type !== "settings" && view.type !== "persons" && view.type !== "recently_deleted" && view.type !== "places" && view.type !== "memories";

  const navItem = (icon: React.ReactNode, label: string, active: boolean, onClick: () => void, count?: number, onContextMenu?: (e: React.MouseEvent) => void) => (
    <button
      key={label}
      type="button"
      aria-current={active ? "page" : undefined}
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
      <TitleBar />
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
          {(scan.phase === "扫描" || scan.phase === "导入" || scan.phase === "缩略图") && (
            <button
              type="button"
              className="shrink-0 rounded-full px-2.5 py-1 text-[13px] text-[#007AFF] transition hover:bg-black/[0.05]"
              onClick={async () => {
                try { await api.cancelTask("scan"); }
                catch (e) { setError(`取消扫描失败：${String(e)}`); }
              }}
            >
              取消
            </button>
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
          <button
            type="button"
            className="shrink-0 rounded-full px-2.5 py-1 text-[13px] text-[#007AFF] transition hover:bg-black/[0.05]"
            onClick={async () => {
              try { await api.cancelTask("index_queue"); }
              catch (e) { setError(`取消自动索引失败：${String(e)}`); }
            }}
          >
            取消本轮
          </button>
        </div>
      )}

      <div className="flex min-h-0 flex-1">
        {/* Sidebar — macOS source list */}
        <aside
          className="relative flex shrink-0 flex-col overflow-y-auto border-r border-black/[0.08] bg-[#F5F5F7]/90 px-3 pb-3 backdrop-blur-xl"
          style={{ width: sidebarWidth }}
          aria-label="侧栏导航"
        >
          <div
            role="separator"
            aria-orientation="vertical"
            aria-label="调整侧栏宽度"
            aria-valuenow={sidebarWidth}
            tabIndex={0}
            className="absolute bottom-0 right-0 top-0 z-10 w-1.5 cursor-col-resize touch-none transition hover:bg-[#007AFF]/30 focus:bg-[#007AFF]/30"
            onPointerDown={(e) => {
              e.preventDefault();
              const startX = e.clientX;
              const startW = sidebarWidth;
              const onMove = (ev: PointerEvent) =>
                setSidebarWidth(parseSidebarWidth(String(startW + ev.clientX - startX)));
              const onUp = (ev: PointerEvent) => {
                window.removeEventListener("pointermove", onMove);
                window.removeEventListener("pointerup", onUp);
                window.removeEventListener("pointercancel", onUp);
                changeSidebarWidth(startW + ev.clientX - startX);
              };
              window.addEventListener("pointermove", onMove);
              window.addEventListener("pointerup", onUp);
              window.addEventListener("pointercancel", onUp);
            }}
            onKeyDown={(e) => {
              if (e.key === "ArrowLeft") { e.preventDefault(); changeSidebarWidth(sidebarWidth - 8); }
              if (e.key === "ArrowRight") { e.preventDefault(); changeSidebarWidth(sidebarWidth + 8); }
            }}
          />
          <div className="px-2.5 pb-0.5 pt-3">
            {stats && (
              <p className="text-xs tabular-nums text-[#86868B]">
                {stats.total.toLocaleString()} 项 · {formatSize(stats.total_size)}
              </p>
            )}
          </div>

          <p className={sectionLabel}>图库</p>
          <nav className="space-y-px">
            {navItem(<IconGrid />, "全部", view.type === "all", () => setView({ type: "all" }), stats?.total)}
            {navItem(<IconImage />, "图片", view.type === "images", () => setView({ type: "images" }), stats?.images)}
            {navItem(<IconVideo />, "视频", view.type === "videos", () => setView({ type: "videos" }), stats?.videos)}
            {navItem(<IconHeart />, "收藏", view.type === "favorites", () => setView({ type: "favorites" }), stats?.favorites)}
            {navItem(<IconUser />, "人物", view.type === "persons" || view.type === "person", () => setView({ type: "persons" }), stats?.persons)}
            {navItem(<IconMapPin />, "地点", view.type === "places", () => setView({ type: "places" }), places.length || undefined)}
            {navItem(<IconSparkleHeart />, "回忆", view.type === "memories", () => setView({ type: "memories" }), memoriesCount)}
            {navItem(<IconPaw />, "宠物", view.type === "collection" && view.key === "pets", () => setView({ type: "collection", key: "pets", name: "宠物" }), stats?.pets)}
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
                <div key={t.id} data-drop-target={`tag:${t.id}`} className={`group flex h-[30px] items-center rounded-lg pr-1 transition duration-150 ${dropHighlight === `tag:${t.id}` ? "bg-[#007AFF]/15 shadow-[inset_0_0_0_1.5px_#007AFF]" : active ? "bg-black/[0.08]" : "hover:bg-black/[0.04]"}`}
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
                    className="rounded-full p-1 text-[#86868B] opacity-0 transition duration-150 hover:text-[#FF3B30] group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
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
                    if (tags.some((t) => t.name === newTagName.trim())) { showNotice(`已有标签「${newTagName.trim()}」，直接使用即可`); setNewTagName(""); return; }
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
                  if (tags.some((t) => t.name === newTagName.trim())) { showNotice(`已有标签「${newTagName.trim()}」，直接使用即可`); setNewTagName(""); return; }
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
              {(aiTagsExpanded ? aiTags : aiTags.slice(0, 8)).map((at) =>
                navItem(
                  <IconSparkles size={15} className="text-[#AF52DE]" />,
                  at.name,
                  view.type === "ai_tag" && view.name === at.name,
                  () => setView({ type: "ai_tag", name: at.name }),
                  at.count,
                ),
              )}
              {aiTags.length > 8 && (
                <button type="button" onClick={() => setAiTagsExpanded((v) => !v)} className="flex h-[30px] w-full items-center rounded-lg px-2.5 text-left text-[13px] text-[#007AFF] transition hover:bg-black/[0.04]">
                  {aiTagsExpanded ? "收起" : `展开全部 ${aiTags.length} 个 AI 标签`}
                </button>
              )}
            </nav>
          )}

          <p className={sectionLabel}>颜色标记</p>
          <nav className="space-y-px">
            {COLOR_MARKS.map((c) =>
              navItem(
                <span
                  className="block h-3 w-3 rounded-full ring-1 ring-black/10"
                  style={{ backgroundColor: c.hex }}
                />,
                `${c.label}色标记`,
                colorChip?.value === c.value,
                () => {
                  if (!isGridView) setView({ type: "all" });
                  const chip: Chip = { kind: "color", value: c.value, label: `${c.label}色标记` };
                  setChips((prev) =>
                    colorChip?.value === c.value ? removeChip(prev, chip) : addChip(prev, chip),
                  );
                },
              ),
            )}
          </nav>

          <p className={sectionLabel}>相簿</p>
          <div className="space-y-px">
            {albums.map((a) => {
              const active = view.type === "album" && view.albumId === a.id;
              return (
                <div key={a.id} data-drop-target={`album:${a.id}`} className={`group flex h-[30px] items-center rounded-lg pr-1 transition duration-150 ${dropHighlight === `album:${a.id}` ? "bg-[#007AFF]/15 shadow-[inset_0_0_0_1.5px_#007AFF]" : active ? "bg-black/[0.08]" : "hover:bg-black/[0.04]"}`}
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
                  <button type="button" title={`重命名相簿 ${a.name}`} className="shrink-0 rounded-full px-1 text-xs text-[#86868B] opacity-0 transition hover:text-[#007AFF] group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                    onClick={() => { setRenameAlbumTarget(a); setRenameAlbumName(a.name); }}>改名</button>
                  <button type="button" title={`删除相簿 ${a.name}`} aria-label={`删除相簿 ${a.name}`} className="shrink-0 rounded-full p-1 text-[#86868B] opacity-0 transition hover:text-[#FF3B30] group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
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
                    if (albums.some((a) => a.name === newAlbumName.trim())) { setError("已有同名相簿，请换个名称，避免分不清。"); return; }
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
                  if (albums.some((a) => a.name === newAlbumName.trim())) { setError("已有同名相簿，请换个名称，避免分不清。"); return; }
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
                  className="shrink-0 rounded-full p-0.5 text-[#86868B] opacity-0 transition hover:text-[#FF3B30] group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                  onClick={() => setRemoveFolderTarget(f)}>
                  <IconX size={11} />
                </button>
              </div>
            ))}
            <button type="button" onClick={importFolders} disabled={importing} className="mt-1.5 flex h-8 items-center gap-2 rounded-lg px-2.5 text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.04] disabled:opacity-40">
              <IconImport size={15} />
              <span>{importing ? "导入中…" : "导入文件夹"}</span>
            </button>
            <p className="px-2.5 pb-1 pt-3 text-[11px] font-semibold uppercase tracking-[0.06em] text-[#86868B]">外观</p>
            <div className="flex rounded-full bg-black/[0.06] p-0.5" role="group" aria-label="外观主题">
              {([
                ["light", "浅色"],
                ["dark", "深色"],
                ["system", "跟随系统"],
              ] as [ThemeMode, string][]).map(([mode, label]) => (
                <button
                  key={mode}
                  type="button"
                  aria-pressed={themeMode === mode}
                  onClick={() => setThemeMode(mode)}
                  className={`h-6 flex-1 whitespace-nowrap rounded-full px-1 text-xs transition duration-150 ${
                    themeMode === mode
                      ? "bg-[#EDEDF0] font-medium text-[#1D1D1F] shadow-[0_1px_4px_rgba(0,0,0,0.12)]"
                      : "text-[#86868B] hover:text-[#1D1D1F]"
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>
            <button type="button" onClick={() => setShowShortcuts(true)} className="mt-2 flex h-8 items-center gap-2 rounded-lg px-2.5 text-[13px] text-[#86868B] transition duration-150 hover:bg-black/[0.04] hover:text-[#1D1D1F]" title="查看键盘快捷键（?）">
              <span aria-hidden="true" className="flex h-4 w-4 items-center justify-center rounded border border-black/20 text-[11px] font-semibold">?</span>
              <span>键盘快捷键</span>
            </button>
          </div>
        </aside>

        {/* Main column */}
        <main className="relative flex min-w-0 flex-1 flex-col bg-white">
          {view.type !== "settings" && view.type !== "duplicates" && view.type !== "persons" && view.type !== "recently_deleted" && view.type !== "places" && view.type !== "memories" && !(view.type === "smart" && view.folderId === -1) && (
            <header className="relative z-20 border-b border-black/[0.08] bg-white/80 px-5 pb-3 pt-4 backdrop-blur-xl">
              <div className="flex items-center gap-3">
                {view.type === "asset_ids" && view.returnTo && (
                  <button type="button" onClick={() => setView({ type: view.returnTo! })} className="shrink-0 rounded-full bg-black/[0.05] px-3 py-1.5 text-[13px] text-[#007AFF] transition hover:bg-black/[0.08]" title={view.returnTo === "places" ? "返回地点列表" : "返回回忆列表"}>
                    ‹ {view.returnTo === "places" ? "地点" : "回忆"}
                  </button>
                )}
                <div className="min-w-0 shrink">
                  {/^(标签|智能文件夹|AI 标签|相簿)：/.test(viewTitle()) && (
                    <p className="text-[11px] leading-3 text-[#86868B]">{viewTitle().split("：")[0]}</p>
                  )}
                  <h2 className="truncate text-[22px] font-semibold leading-7 tracking-tight" title={viewTitle()}>{viewTitle().replace(/^(标签|智能文件夹|AI 标签|相簿)：/, "")}</h2>
                  <p className="text-xs tabular-nums text-[#86868B]">{loading ? "正在加载" : `${total.toLocaleString()} 项`}</p>
                </div>
                <div className="flex-1" />
                <form
                  className="relative w-64 min-w-[150px] shrink"
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (suggestOpen && suggestIndex >= 0 && suggestions[suggestIndex]) {
                      pickSuggestion(suggestions[suggestIndex].chip);
                      return;
                    }
                    setSuggestOpen(false);
                    setQuery(queryInput.trim());
                  }}
                >
                  <span className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-[#86868B]"><IconSearch size={14} /></span>
                  <input
                    ref={searchInputRef}
                    value={queryInput}
                    role="combobox"
                    aria-expanded={suggestOpen && suggestions.length > 0}
                    aria-controls="search-suggestions"
                    aria-activedescendant={
                      suggestOpen && suggestIndex >= 0 ? `search-suggestion-${suggestIndex}` : undefined
                    }
                    aria-label="搜索"
                    onChange={(e) => {
                      setQueryInput(e.target.value);
                      setSuggestOpen(true);
                      setSuggestIndex(-1);
                      if (!e.target.value) setQuery("");
                    }}
                    onFocus={() => setSuggestOpen(true)}
                    onBlur={() => window.setTimeout(() => setSuggestOpen(false), 120)}
                    onKeyDown={(e) => {
                      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                        if (suggestions.length === 0) return;
                        e.preventDefault();
                        setSuggestOpen(true);
                        setSuggestIndex((i) =>
                          nextSuggestionIndex(i, e.key === "ArrowDown" ? 1 : -1, suggestions.length),
                        );
                      } else if (e.key === "Escape" && suggestOpen) {
                        e.preventDefault();
                        e.stopPropagation();
                        setSuggestOpen(false);
                        setSuggestIndex(-1);
                      }
                    }}
                    placeholder="搜索（回车），或输入人物/地点/标签"
                    className={`h-8 w-full rounded-full bg-black/[0.06] pl-8 text-[13px] outline-none transition duration-150 placeholder:text-[#86868B] focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)] ${(queryInput || query) ? "pr-16" : "pr-9"}`}
                  />
                  {suggestOpen && suggestions.length > 0 && (
                    <ul
                      id="search-suggestions"
                      role="listbox"
                      aria-label="搜索建议"
                      className="absolute left-0 right-0 top-9 z-30 overflow-hidden rounded-xl bg-white/95 py-1 shadow-[0_10px_36px_rgba(0,0,0,0.18)] backdrop-blur-xl"
                    >
                      {suggestions.map((sg, i) => (
                        <li
                          key={chipKey(sg.chip)}
                          id={`search-suggestion-${i}`}
                          role="option"
                          aria-selected={i === suggestIndex}
                          className={`flex cursor-pointer items-center gap-2 px-3 py-[7px] text-[13px] ${
                            i === suggestIndex ? "bg-[#007AFF] text-white" : "text-[#1D1D1F]"
                          }`}
                          onMouseDown={(e) => { e.preventDefault(); pickSuggestion(sg.chip); }}
                          onMouseEnter={() => setSuggestIndex(i)}
                        >
                          <span className={`w-12 shrink-0 text-xs ${i === suggestIndex ? "text-white/80" : "text-[#86868B]"}`}>
                            {sg.category}
                          </span>
                          <span className="min-w-0 flex-1 truncate">{sg.label}</span>
                          {sg.detail && (
                            <span className={`shrink-0 text-xs tabular-nums ${i === suggestIndex ? "text-white/80" : "text-[#86868B]"}`}>
                              {sg.detail}
                            </span>
                          )}
                        </li>
                      ))}
                      <li className="px-3 pb-1 pt-1.5 text-[11px] text-[#86868B]">
                        ↑↓ 选择 · 回车添加筛选 · 直接回车搜索文字
                      </li>
                    </ul>
                  )}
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
                    title={listening ? "正在聆听…点击停止" : "语音搜索（说出描述，如「银行卡」）"}
                    aria-label={listening ? "停止语音搜索" : "语音搜索"}
                    aria-pressed={listening}
                    className={`absolute right-1.5 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center rounded-full transition ${listening ? "bg-[#FF3B30] text-white" : "text-[#86868B] hover:bg-black/[0.06] hover:text-[#1D1D1F]"}`}
                  >
                    <IconMic size={14} />
                  </button>
                </form>
                <Select value={sort} onChange={(e) => setSort(e.target.value)} title="排序" aria-label="排序方式" className="h-8 shrink-0 rounded-full bg-black/[0.06] px-3 text-[13px]">
                  <option value="taken_at_desc">拍摄时间 ↓</option>
                  <option value="taken_at_asc">拍摄时间 ↑</option>
                  <option value="created_at_desc">导入时间 ↓</option>
                  <option value="size_desc">大小 ↓</option>
                  <option value="size_asc">大小 ↑</option>
                  <option value="name_asc">名称 A–Z</option>
                </Select>
                <button type="button" onClick={() => setShowFilters((v) => !v)} title="筛选" aria-label="筛选" aria-expanded={showFilters} className={`relative flex h-8 w-8 shrink-0 items-center justify-center rounded-full transition duration-150 ${showFilters ? "bg-[#007AFF] text-white" : "bg-black/[0.06] text-[#1D1D1F] hover:bg-black/[0.09]"}`}>
                  <IconSliders size={15} />
                  {(chips.length > 0 || minSizeMB || maxSizeMB || minDuration || maxDuration) && (
                    <span className={`absolute right-1 top-1 h-1.5 w-1.5 rounded-full ${showFilters ? "bg-white" : "bg-[#FF3B30]"}`} />
                  )}
                </button>
                <label className="flex shrink-0 items-center gap-1.5 text-xs text-[#86868B] max-[1280px]:hidden" title="网格密度（也可 Ctrl+滚轮缩放）">
                  <span className="text-[10px]">小</span>
                  <input
                    type="range" min={72} max={360} step={4} value={gridCell}
                    aria-label="网格密度"
                    onChange={(e) => changeGridCell(Number(e.target.value))}
                    className="h-1 w-20 cursor-pointer accent-[#007AFF]"
                  />
                  <span className="text-[13px]">大</span>
                </label>
                <button type="button" disabled={items.length === 0} title="幻灯片播放当前已加载素材" onClick={() => setSlideshow({ assets: items, index: Math.max(0, Math.min(focusedIndex, items.length - 1)) })} className="h-8 shrink-0 rounded-full px-3 text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.05] disabled:opacity-40 max-[1100px]:hidden">
                  幻灯片
                </button>
                <button type="button" onClick={selectAllCurrentView} disabled={selectingAll || total === 0} title="全选当前筛选下的全部素材（Ctrl+A）" className="h-8 shrink-0 rounded-full px-3 max-[1024px]:hidden text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.05] disabled:opacity-40">
                  {selectingAll ? "全选中…" : "全选"}
                </button>
                <button type="button" onClick={importFolders} disabled={importing} className="flex h-8 shrink-0 items-center gap-1.5 rounded-full px-3 text-[13px] text-[#007AFF] transition duration-150 hover:bg-black/[0.05] disabled:opacity-40">
                  <IconImport size={15} />
                  <span>{importing ? "导入中…" : "导入"}</span>
                </button>
              </div>
              {(chips.length > 0 || minSizeMB || maxSizeMB || minDuration || maxDuration) && (
                <div className="mt-2.5 flex flex-wrap items-center gap-1.5" aria-label="已选筛选条件">
                  {chips.map((chip) => (
                    <span
                      key={chipKey(chip)}
                      className="inline-flex items-center gap-1 rounded-full bg-[#007AFF]/10 py-[3px] pl-2.5 pr-1 text-xs text-[#007AFF]"
                    >
                      <span className="opacity-70">{chipCategory(chip)}</span>
                      <span className="font-medium">{chip.label}</span>
                      <button
                        type="button"
                        aria-label={`移除筛选 ${chipCategory(chip)} ${chip.label}`}
                        className="flex h-5 w-5 items-center justify-center rounded-full transition hover:bg-[#007AFF]/20"
                        onClick={() => setChips((prev) => removeChip(prev, chip))}
                      >
                        <IconX size={10} />
                      </button>
                    </span>
                  ))}
                  {([
                    minSizeMB ? { label: `大小 ≥ ${minSizeMB} MB`, clear: () => setMinSizeMB("") } : null,
                    maxSizeMB ? { label: `大小 ≤ ${maxSizeMB} MB`, clear: () => setMaxSizeMB("") } : null,
                    minDuration ? { label: `时长 ≥ ${minDuration} 秒`, clear: () => setMinDuration("") } : null,
                    maxDuration ? { label: `时长 ≤ ${maxDuration} 秒`, clear: () => setMaxDuration("") } : null,
                  ].filter(Boolean) as { label: string; clear: () => void }[]).map((f) => (
                    <span key={f.label} className="inline-flex items-center gap-1 rounded-full bg-[#007AFF]/10 py-[3px] pl-2.5 pr-1 text-xs text-[#007AFF]">
                      <span className="font-medium">{f.label}</span>
                      <button type="button" aria-label={`移除筛选 ${f.label}`} className="flex h-5 w-5 items-center justify-center rounded-full transition hover:bg-[#007AFF]/20" onClick={f.clear}>
                        <IconX size={10} />
                      </button>
                    </span>
                  ))}
                  <button
                    type="button"
                    className="rounded-full px-2 py-[3px] text-xs text-[#86868B] transition hover:bg-black/[0.05] hover:text-[#1D1D1F]"
                    onClick={() => { setChips([]); setMinSizeMB(""); setMaxSizeMB(""); setMinDuration(""); setMaxDuration(""); }}
                  >
                    清除全部
                  </button>
                </div>
              )}
              {showFilters && (
                <div className="mt-3 flex flex-wrap items-end gap-x-4 gap-y-2 text-xs text-[#86868B]">
                  <label className="flex flex-col gap-1">类型
                    <Select
                      value={kindChip?.value ?? ""}
                      onChange={(e) => {
                        const v = e.target.value;
                        setChips((prev) => {
                          const rest = prev.filter((c) => c.kind !== "media_kind");
                          if (v !== "image" && v !== "video") return rest;
                          return addChip(rest, {
                            kind: "media_kind", value: v, label: v === "image" ? "图片" : "视频",
                          });
                        });
                      }}
                      className="w-28"
                    >
                      <option value="">不限</option>
                      <option value="image">图片</option>
                      <option value="video">视频</option>
                    </Select>
                  </label>
                  <label className="flex flex-col gap-1">收藏
                    <Select
                      value={favoriteChip ? "fav" : ""}
                      onChange={(e) =>
                        setChips((prev) =>
                          e.target.value === "fav"
                            ? addChip(prev, { kind: "favorite", label: "收藏" })
                            : prev.filter((c) => c.kind !== "favorite"),
                        )
                      }
                      className="w-28"
                    >
                      <option value="">不限</option>
                      <option value="fav">仅收藏</option>
                    </Select>
                  </label>
                  <label className="flex flex-col gap-1">评分
                    <Select
                      value={ratingChip ? String(ratingChip.min) : ""}
                      onChange={(e) => {
                        const n = Number(e.target.value);
                        setChips((prev) => {
                          const rest = prev.filter((c) => c.kind !== "rating");
                          return n >= 1 && n <= 5
                            ? addChip(rest, { kind: "rating", min: n, label: `${n} 星及以上` })
                            : rest;
                        });
                      }}
                      className="w-28"
                    >
                      <option value="">不限</option>
                      {[1, 2, 3, 4, 5].map((n) => (<option key={n} value={n}>{n} 星及以上</option>))}
                    </Select>
                  </label>
                  <label className="flex flex-col gap-1">颜色标记
                    <Select
                      value={colorChip?.value ?? ""}
                      onChange={(e) => {
                        const mark = COLOR_MARKS.find((c) => c.value === e.target.value);
                        setChips((prev) => {
                          const rest = prev.filter((c) => c.kind !== "color");
                          return mark
                            ? addChip(rest, { kind: "color", value: mark.value, label: `${mark.label}色标记` })
                            : rest;
                        });
                      }}
                      className="w-28"
                    >
                      <option value="">不限</option>
                      {COLOR_MARKS.map((c) => (
                        <option key={c.value} value={c.value}>{c.label}色</option>
                      ))}
                    </Select>
                  </label>
                  <label className="flex flex-col gap-1">日期 从
                    <Input type="date" value={dateChip?.from ?? ""} onChange={(e) => setDateRangeChip(e.target.value, dateChip?.to ?? "")} className="w-36" />
                  </label>
                  <label className="flex flex-col gap-1">日期 到
                    <Input type="date" value={dateChip?.to ?? ""} onChange={(e) => setDateRangeChip(dateChip?.from ?? "", e.target.value)} className="w-36" />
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
                  {((dateChip?.from && dateChip?.to && dateChip.from > dateChip.to) ||
                    (minSizeMB && maxSizeMB && Number(minSizeMB) > Number(maxSizeMB)) ||
                    (minDuration && maxDuration && Number(minDuration) > Number(maxDuration))) && (
                    <span className="pb-1.5 text-xs text-[#FF3B30]">区间下限大于上限，结果会为空，请调整。</span>
                  )}
                  <button type="button" className="pb-1.5 text-[13px] text-[#007AFF] hover:underline" onClick={() => {
                    setChips([]);
                    setMinSizeMB(""); setMaxSizeMB("");
                    setMinDuration(""); setMaxDuration("");
                    setQuery(""); setQueryInput("");
                  }}>清除筛选</button>
                </div>
              )}
            </header>
          )}

          {view.type === "collection" && view.key === "pets" && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-black/[0.06] bg-[#FFF8F0] px-5 py-2.5 text-[13px]">
              <span className="font-medium">AI 判定，可纠正</span>
              <span className="min-w-0 flex-1 text-[#6E6E73]">
                {petStatus
                  ? `${petStatus.note}（当前 ${petStatus.count} 项：AI 判定 ${petStatus.ai_count}、手动加入 ${petStatus.manual_count}、已移出误判 ${petStatus.excluded_count}）`
                  : "正在读取宠物判定状态…"}
              </span>
              <button
                type="button"
                disabled={petRefreshing}
                className="shrink-0 rounded-full bg-black/[0.06] px-3 py-1 text-[13px] transition hover:bg-black/[0.09] disabled:opacity-50"
                onClick={async () => {
                  setPetRefreshing(true);
                  try {
                    setPetStatus(await api.refreshPets());
                    await refreshAll();
                    await loadPage(0, false);
                  } catch (e) { setError(`重新判定失败：${String(e)}`); }
                  finally { setPetRefreshing(false); }
                }}
              >
                {petRefreshing ? "判定中…" : "重新判定"}
              </button>
            </div>
          )}
          {query && view.type !== "settings" && view.type !== "duplicates" && view.type !== "persons" && view.type !== "recently_deleted" && view.type !== "places" && view.type !== "memories" && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-black/[0.06] px-5 py-2.5 text-[13px]">
              <span className="min-w-0 flex-1 text-[#6E6E73]">
                {loading
                  ? "正在搜索…"
                  : semanticAll
                    ? `显示全部 ${total.toLocaleString()} 张（按相关度排序，含弱相关）`
                    : total > 0
                      ? `找到 ${total.toLocaleString()} 项相关素材${semanticHidden > 0 ? `，另有 ${semanticHidden.toLocaleString()} 张弱相关已隐藏` : ""}`
                      : `没有找到与「${query}」相关的素材${semanticHidden > 0 ? `（${semanticHidden.toLocaleString()} 张弱相关已隐藏）` : ""}`}
              </span>
              {view.type !== "all" && (
                <span className="shrink-0 text-xs text-[#86868B]">
                  仅在「{viewTitle()}」内搜索
                  <button type="button" className="ml-1.5 rounded-full bg-black/[0.06] px-2.5 py-1 text-[13px] text-[#1D1D1F] transition hover:bg-black/[0.09]" onClick={() => setView({ type: "all" })}>在全部中搜索</button>
                </span>
              )}
              {(semanticAll || semanticHidden > 0) && (
                <button
                  type="button"
                  aria-pressed={semanticAll}
                  className="shrink-0 rounded-full bg-black/[0.06] px-3 py-1 text-[13px] transition hover:bg-black/[0.09]"
                  onClick={() => setSemanticAll((v) => !v)}
                >
                  {semanticAll ? "只看相关" : "显示全部（按相关度排序）"}
                </button>
              )}
            </div>
          )}
          <div className="flex min-h-0 flex-1">
            <div className="min-w-0 flex-1">
              {view.type === "recently_deleted" ? (
                <RecentlyDeletedView onError={onError} onChanged={refreshAll} />
              ) : view.type === "duplicates" ? (
                <DuplicatesView onError={onError} onChanged={() => void refreshAll()} />
              ) : view.type === "settings" ? (
                <SettingsView onError={onError} onChanged={() => void refreshAll()} />
              ) : view.type === "smart" && view.folderId === -1 ? (
                <SmartFoldersView tags={tags} onOpen={(f) => setView({ type: "smart", folderId: f.id, name: f.name })} onError={onError} onChanged={() => void refreshAll()} />
              ) : view.type === "persons" ? (
                <PersonsView onOpenPerson={(id, name) => setView({ type: "person", personId: id, personName: name })} onError={onError} onOpenSettings={() => setView({ type: "settings" })} onChanged={() => void refreshAll()} />
              ) : view.type === "places" ? (
                <PlacesView onOpenPlace={(p) => { setQuery(""); setChips([]); setView({ type: "asset_ids", ids: p.asset_ids, name: p.name, returnTo: "places" }); }} onError={onError} />
              ) : view.type === "memories" ? (
                <MemoriesView onOpenMemory={(m) => { setQuery(""); setChips([]); setView({ type: "asset_ids", ids: m.asset_ids, name: m.title, returnTo: "memories" }); }} onError={onError} onChanged={() => void refreshAll()} />
              ) : loading && items.length === 0 ? (
                <div className="flex h-full items-center justify-center"><Spinner label="正在加载素材…" /></div>
              ) : stats !== null && stats.total === 0 && view.type === "all" && !query && chips.length === 0 ? (
                <div className="flex h-full flex-col items-center justify-center px-8">
                  <Logo className="mb-4 h-16 w-16 rounded-[14px]" />
                  <h3 className="text-[22px] font-semibold tracking-tight">欢迎使用 PicNest</h3>
                  <p className="mt-1.5 max-w-md text-center text-[13px] leading-relaxed text-[#86868B]">
                    照片留在原地，PicNest 只建索引。三步开始：
                  </p>
                  <ol className="mt-6 grid max-w-2xl grid-cols-1 gap-3 sm:grid-cols-3">
                    <li className="rounded-2xl bg-[#F5F5F7] p-4">
                      <p className="text-xs font-semibold text-[#007AFF]">第 1 步 · 导入</p>
                      <p className="mt-1.5 text-[13px] leading-relaxed">
                        选择照片文件夹，或把文件夹/图片直接拖进窗口。原文件不移动、不复制。
                      </p>
                      <button
                        type="button"
                        onClick={importFolders}
                        disabled={importing}
                        className="mt-3 rounded-full bg-[#0066D6] px-4 py-1.5 text-[13px] text-white transition hover:bg-[#0055B3] disabled:opacity-40"
                      >
                        {importing ? "导入中…" : "导入文件夹"}
                      </button>
                    </li>
                    <li className="rounded-2xl bg-[#F5F5F7] p-4">
                      <p className="text-xs font-semibold text-[#007AFF]">第 2 步 · 自动索引</p>
                      <p className="mt-1.5 text-[13px] leading-relaxed">
                        导入后自动生成缩略图并排队索引：AI 分类、人物、地点、图片文字与语义搜索在后台完成，可在顶部进度条暂停。
                        {aiReady === false && "AI 模型不在安装包内，需先在设置中下载（下载后自动补跑索引）。"}
                      </p>
                      {aiReady === false && (
                        <button type="button" onClick={() => setView({ type: "settings" })} className="mt-3 rounded-full bg-black/[0.06] px-4 py-1.5 text-[13px] transition hover:bg-black/[0.09]">
                          去设置下载模型
                        </button>
                      )}
                    </li>
                    <li className="rounded-2xl bg-[#F5F5F7] p-4">
                      <p className="text-xs font-semibold text-[#007AFF]">第 3 步 · 搜索</p>
                      <p className="mt-1.5 text-[13px] leading-relaxed">
                        用一句话找照片，或输入人物、地点、标签添加筛选条件组合查找。
                      </p>
                      <div className="mt-3 flex flex-wrap gap-1.5">
                        {["海边", "猫", "去年"].map((term) => (
                          <button
                            key={term}
                            type="button"
                            disabled
                            title="导入照片后可这样搜索"
                            className="cursor-not-allowed rounded-full bg-black/[0.06] px-3 py-1 text-xs opacity-50"
                          >
                            导入后试试「{term}」
                          </button>
                        ))}
                      </div>
                    </li>
                  </ol>
                </div>
              ) : (
                <VirtualGrid items={items} selectedIds={selectedIds} onAssetPointerDown={onAssetPointerDown} onToggleSelect={(id, additive, shift) => {
                    if (suppressClickRef.current) { suppressClickRef.current = false; return; }
                    toggleSelect(id, additive, shift);
                  }} onOpen={openViewer} onContextMenu={openAssetMenu} focusedId={items[focusedIndex]?.id ?? null} targetCell={gridCell} onTargetCellChange={changeGridCell} onFocusIndex={setFocusedIndex} onColumnsChange={(c) => { columnsRef.current = c; }} onLoadMore={loadMore} onLoadPrev={loadPrev} hasMore={windowStart + items.length < total} groupByMonth={groupByMonth} timeBuckets={timeBuckets} onJumpToOffset={jumpToOffset} scrollResetToken={scrollResetToken} loadingMore={loadingMore} totalCount={total} bottomInset={selectedIds.size > 0 ? 96 : 0} badgeText={(a) => (a.semantic_score != null ? "语义" : a.is_pet && a.pet_label ? a.pet_label : null)}
                  emptyAction={
                    query || chips.length > 0 || minSizeMB || maxSizeMB || minDuration || maxDuration
                      ? {
                          label: "清除搜索与筛选",
                          onClick: () => { setQuery(""); setQueryInput(""); setChips([]); setMinSizeMB(""); setMaxSizeMB(""); setMinDuration(""); setMaxDuration(""); },
                        }
                      : undefined
                  }
                  emptyText={
                    query && !semanticAll && semanticHidden > 0
                      ? `没有真正匹配「${query}」的照片，${semanticHidden.toLocaleString()} 张弱相关结果已隐藏。可点上方「显示全部（按相关度排序）」查看，或换个搜索词。`
                      : query || chips.length > 0
                      ? `没有同时满足全部条件的素材${query ? `（搜索「${query}」` : "（"}${chips.length ? `${query ? " + " : ""}${chips.length} 个筛选条件` : ""}）。试试移除上方某个筛选、换个搜索词，或确认素材已导入并完成自动索引。`
                      : view.type === "collection"
                      ? {
                          screenshots: "暂无截屏。按文件名/路径的 Screenshot、截屏等命名，或无相机信息且尺寸命中常见屏幕分辨率的 PNG 自动归入（启发式，宁可漏判）；误判可在详情或右键「不是截屏」移出，漏判可手动标记。",
                          selfies: "暂无自拍。仅当 EXIF 含前置镜头标识（front/前置/TrueDepth）时自动归入；多数照片不带此信息，所以这里可能一直为空。",
                          portraits: "暂无人像。仅当 EXIF 含人像模式标识（portrait/人像）时自动归入；无此信息的照片不会被猜测归入。",
                          panoramas: "暂无全景。宽高比达到 2.5:1 以上的图片会自动归入。",
                          animated: "暂无动图。GIF 文件会自动归入。",
                          recent: "暂无素材，导入文件夹后按导入时间显示。",
                          hidden: "暂无已隐藏素材。右键照片选择「隐藏」后会出现在这里，不会出现在普通视图和搜索中。",
                          pets: "暂无宠物照片。AI 判定需要语义模型（设置中下载 Chinese-CLIP 并运行语义索引）后点上方「重新判定」；也可以在任意照片详情或批量栏手动加入。",
                        }[view.key] ?? "没有找到素材。"
                      : view.type === "favorites"
                        ? "暂无收藏。单击选中照片后按 F，或右键选择「收藏」，收藏的照片会汇集在这里。"
                        : view.type === "images"
                          ? "暂无图片。导入文件夹后，图片会自动出现在这里（视频在「视频」中）。"
                          : view.type === "videos"
                            ? "暂无视频。导入文件夹后，视频会自动出现在这里，悬停可静音预览。"
                            : view.type === "tag"
                              ? `标签「${view.name}」下暂无素材。把网格照片拖到侧栏这个标签上，或右键「打标签」即可归入。`
                              : view.type === "ai_tag"
                                ? `AI 标签「${view.name}」下暂无素材。运行 AI 分类（设置）后，命中的照片会自动归入。`
                                : view.type === "album"
                                  ? `相簿「${view.name}」是空的。把网格照片拖到侧栏这个相簿上，或右键「加入相簿」即可添加；删除相簿不会删除照片。`
                                  : view.type === "person"
                                    ? "这个人物下暂无照片。人脸识别（设置）后，同一人的照片会自动汇集；误判可在批量栏移出。"
                                    : view.type === "smart"
                                      ? `智能文件夹「${view.name}」暂无命中素材。规则命中的照片会自动出现，修改规则后立即重新匹配。`
                                      : view.type === "asset_ids"
                                        ? "这里暂无素材（可能已被隐藏或移入最近删除）。"
                                        : "没有找到素材，试试导入文件夹或调整筛选。"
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
              loadedItems={items}
              onDone={async () => {
                setSelectedIds(new Set());
                await refreshGrid();
              }}
              onClear={() => setSelectedIds(new Set())}
              onError={onError}
              personContext={view.type === "person" ? { personId: view.personId, personName: view.personName ?? `人物 #${view.personId}` } : null}
              albums={albums}
              albumContext={view.type === "album" ? { albumId: view.albumId, albumName: view.name } : null}
              onUndoable={pushUndo}
              onNotice={showNotice}
              hiddenContext={view.type === "collection" && view.key === "hidden"}
              petsContext={view.type === "collection" && view.key === "pets"}
              screenshotsContext={view.type === "collection" && view.key === "screenshots"}
              onSlideshow={async (ids) => {
                try {
                  const loaded = items.filter((a) => ids.includes(a.id));
                  if (loaded.length === ids.length) {
                    setSlideshow({ assets: loaded, index: 0 });
                  } else {
                    const res = await api.listAssets({ ids, limit: Math.min(ids.length, 1000), sort: "taken_at_asc" });
                    if (ids.length > 1000) showNotice(`选中 ${ids.length.toLocaleString()} 项，幻灯片仅播放前 1000 项`);
                    if (res.items.length > 0) setSlideshow({ assets: res.items, index: 0 });
                    else setError("选中项无法加载，幻灯片未启动");
                  }
                } catch (e) { setError(`启动幻灯片失败：${String(e)}`); }
              }}
            />
          )}
        </main>
      </div>
      {dragCount > 0 && (
        <div
          ref={dragGhostRef}
          className="pointer-events-none fixed left-0 top-0 z-[70] flex items-center gap-2 rounded-xl bg-[#1D1D1F]/90 py-1.5 pl-1.5 pr-3 text-[13px] text-white shadow-[0_8px_32px_rgba(0,0,0,0.3)] backdrop-blur-xl"
          aria-hidden="true"
        >
          {dragStateRef.current?.thumb && (
            <img src={dragStateRef.current.thumb} alt="" className="h-9 w-9 rounded-lg object-cover" />
          )}
          <span>{dragCount} 项 · 拖到相簿或标签</span>
        </div>
      )}
      {fileDragOver && (
        <div className="pointer-events-none fixed inset-0 z-[65] flex items-center justify-center bg-[#007AFF]/10 backdrop-blur-[1px]">
          <div className="flex flex-col items-center gap-2 rounded-3xl border-2 border-dashed border-[#007AFF] bg-white/90 px-10 py-8 text-center shadow-[0_20px_60px_rgba(0,0,0,0.2)]">
            <IconImport size={28} className="text-[#007AFF]" />
            <p className="text-[15px] font-semibold">松开导入</p>
            <p className="text-[13px] text-[#86868B]">文件夹将加入库文件夹并监听；图片/视频文件直接入库</p>
          </div>
        </div>
      )}
      {notice && !toast && (
        <div className="fixed bottom-20 left-1/2 z-[55] -translate-x-1/2 rounded-full bg-[#1D1D1F]/90 px-4 py-2 text-[13px] text-white shadow-[0_8px_32px_rgba(0,0,0,0.3)] backdrop-blur-xl" role="status">
          {notice}
        </div>
      )}
      <ConfirmDialog
        open={pendingImport !== null}
        title="导入拖入的内容"
        message={
          <>
            <p>将导入 <b>{pendingImport?.accepted.length}</b> 项（文件夹加入库文件夹并监听，单文件直接入库，原文件不移动）：</p>
            <ul className="mt-2 max-h-32 overflow-y-auto rounded-[10px] bg-[#F5F5F7] p-2.5 text-xs leading-5 text-[#86868B]">
              {pendingImport?.accepted.slice(0, 8).map((path) => (
                <li key={path} className="truncate" title={path}>{path}</li>
              ))}
              {(pendingImport?.accepted.length ?? 0) > 8 && (
                <li>…等共 {pendingImport?.accepted.length} 项</li>
              )}
            </ul>
            {(pendingImport?.rejected.length ?? 0) > 0 && (
              <p className="mt-2 text-xs leading-5 text-[#B42318]">
                以下 {pendingImport?.rejected.length} 项将被跳过：{pendingImport?.rejected.join("; ")}
              </p>
            )}
          </>
        }
        confirmLabel="导入"
        onCancel={() => setPendingImport(null)}
        onConfirm={() => {
          const paths = pendingImport?.accepted ?? [];
          setPendingImport(null);
          if (paths.length) void runImport(paths);
        }}
      />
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
            ["Esc", "关闭查看器 / 菜单 / 弹窗 / 清除选择"],
            ["F", "收藏 / 取消收藏（查看器内同样可用）"],
            ["I（查看器内）", "显示 / 隐藏信息面板"],
            ["空格（查看器内视频）", "播放 / 暂停"],
            ["+ / − / 0（查看器内）", "放大 / 缩小 / 适应窗口"],
            ["Home / End（查看器内）", "第一张 / 最后一张（已加载范围）"],
            ["1 – 5", "评分（查看器内同样可用）"],
            ["Delete", "移入最近删除（查看器内同样可用）"],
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
            // 只撤销真正移动成功的（部分失败的原地不动，移回会自冲突）
            const movedIds: number[] = [];
            for (const [id, path] of originals) {
              try {
                if ((await api.getAsset(id)).path !== path) movedIds.push(id);
              } catch {
                movedIds.push(id);
              }
            }
            pushUndo(`已移动 ${menuMove.ids.length} 项`, async () => {
              const byDir = new Map<string, number[]>();
              for (const id of movedIds) {
                const dir = (originals.get(id) as string).replace(/[/\\][^/\\]*$/, "");
                byDir.set(dir, [...(byDir.get(dir) ?? []), id]);
              }
              for (const [dir, dirIds] of byDir) await api.batchMove(dirIds, dir);
              await refreshGrid();
            });
          } catch (err) { setError(`移动失败：${String(err)}`); }
        }}
      />
      <Dialog open={menuRename !== null} onClose={() => setMenuRename(null)} title="重命名" closable={!renameBusy} onEnter={() => { if (menuRenamePattern.trim() && !renameBusy) document.getElementById("menu-rename-confirm")?.click(); }}>
        <p className="mb-2 text-[13px] text-[#86868B]">
          将重命名选中的 {menuRename?.ids.length} 个真实文件。占位符：{"{n}"} 序号、{"{name}"} 原名、{"{date}"} 拍摄日期。
        </p>
        <Input className="w-full" value={menuRenamePattern} onChange={(e) => setMenuRenamePattern(e.target.value)} placeholder="{date}_{name}_{n}" />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" disabled={renameBusy} onClick={() => setMenuRename(null)}>取消</Button>
          <Button id="menu-rename-confirm" disabled={!menuRenamePattern.trim() || renameBusy} title={!menuRenamePattern.trim() ? "先输入命名规则" : undefined} onClick={async () => {
            if (!menuRename || renameBusy) return;
            setRenameBusy(true);
            try {
              const total = menuRename.ids.length;
              const r = await api.batchRename(menuRename.ids, menuRenamePattern);
              if (r.errors.length > 0) setError(`重命名部分失败：${r.errors.join("; ")}`);
              else showNotice(`已重命名 ${total} 项`);
              setMenuRename(null);
              await refreshGrid();
            } catch (err) { setError(`重命名失败：${String(err)}`); } finally { setRenameBusy(false); }
          }}>{renameBusy ? "重命名中…" : "确认重命名"}</Button>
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
      {slideshow && slideshow.assets.length > 0 && (
        <Slideshow assets={slideshow.assets} startIndex={slideshow.index} onClose={() => setSlideshow(null)} />
      )}
      {viewerIndex !== null && items[viewerIndex] && (
        <Viewer
          items={items}
          index={viewerIndex}
          total={total}
          windowStart={windowStart}
          hasMore={windowStart + items.length < total}
          onLoadMore={loadMore}
          onLoadPrev={loadPrev}
          onIndexChange={setViewerIndex}
          onClose={() => setViewerIndex(null)}
          onToggleFavorite={toggleFavorite}
          onDelete={(a) => setViewerDeleteTarget(a)}
          tags={tags}
          onAssetChanged={(updated) => {
            setItems((prev) => prev.map((a) => (a.id === updated.id ? updated : a)));
            if (detailAsset?.id === updated.id) setDetailAsset(updated);
          }}
          onAiTagClick={(name) => { setViewerIndex(null); setView({ type: "ai_tag", name }); }}
          onError={onError}
          onEdited={() => void refreshGrid()}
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
            // 删除后停留在下一张（末尾则上一张），连续清理不用反复进查看器
            const curIdx = itemsRef.current.findIndex((a) => a.id === deletedId);
            const nextId = itemsRef.current[curIdx + 1]?.id ?? itemsRef.current[curIdx - 1]?.id;
            setViewerDeleteTarget(null);
            await refreshGrid();
            const nextIdx = nextId != null ? itemsRef.current.findIndex((a) => a.id === nextId) : -1;
            setViewerIndex(nextIdx >= 0 ? nextIdx : null);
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
            if (view.type === "tag" && view.tagId === deletedId) {
              // 切视图的 effect 会加载新网格，这里只刷新侧栏，避免旧闭包刷新反超
              setView({ type: "all" });
              await refreshAll();
            } else {
              await refreshGrid();
            }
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
      <Dialog open={renameAlbumTarget !== null} onClose={() => setRenameAlbumTarget(null)} title="重命名相簿" closable={!renameBusy} onEnter={() => { if (renameAlbumName.trim() && !renameBusy) document.getElementById("album-rename-save")?.click(); }}>
        <Input className="w-full" value={renameAlbumName} onChange={(e) => setRenameAlbumName(e.target.value)} placeholder="相簿名称" />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="outline" disabled={renameBusy} onClick={() => setRenameAlbumTarget(null)}>取消</Button>
          <Button id="album-rename-save" disabled={!renameAlbumName.trim() || renameBusy} title={!renameAlbumName.trim() ? "先输入相簿名称" : undefined} onClick={async () => {
            if (!renameAlbumTarget || renameBusy) return;
            if (albums.some((a) => a.id !== renameAlbumTarget.id && a.name === renameAlbumName.trim())) { setError("已有同名相簿，请换个名称，避免分不清。"); return; }
            setRenameBusy(true);
            try {
              await api.renameAlbum(renameAlbumTarget.id, renameAlbumName.trim());
              if (view.type === "album" && view.albumId === renameAlbumTarget.id) {
                setView({ type: "album", albumId: renameAlbumTarget.id, name: renameAlbumName.trim() });
              }
              setRenameAlbumTarget(null);
              await refreshAll();
            } catch (err) { setError(`重命名相簿失败：${String(err)}`); } finally { setRenameBusy(false); }
          }}>{renameBusy ? "保存中…" : "保存"}</Button>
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
