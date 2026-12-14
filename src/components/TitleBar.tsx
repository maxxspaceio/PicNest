import React, { useEffect, useState } from "react";
import logoUrl from "../assets/logo.svg";

/**
 * 自定义标题栏（窗口 decorations:false）：
 * 左侧 logo + PicNest，空白区 data-tauri-drag-region 可拖拽、
 * 双击最大化/还原（Tauri 内置脚本处理），右侧 Windows 风格
 * 最小化 / 最大化-还原 / 关闭按钮（关闭红色悬停）。
 * 查看器/幻灯片为 fixed 全屏层，会覆盖本栏，不重复显示。
 */
export default function TitleBar() {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    (async () => {
      try {
        const { getCurrentWindow } = await import("@tauri-apps/api/window");
        const win = getCurrentWindow();
        const sync = async () => {
          const m = await win.isMaximized().catch(() => false);
          if (!cancelled) setMaximized(m);
        };
        await sync();
        unlisten = await win.onResized(() => void sync());
        if (cancelled) unlisten();
      } catch {
        // 非 Tauri 环境（浏览器预览）：按钮点击无操作
      }
    })();
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const act = async (fn: (win: import("@tauri-apps/api/window").Window) => Promise<void>) => {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await fn(getCurrentWindow());
    } catch {
      // 非 Tauri 环境忽略
    }
  };

  const btn =
    "flex h-10 w-[46px] items-center justify-center text-[#1D1D1F] transition-colors";
  const btnHover = "hover:bg-black/[0.06] active:bg-black/[0.1]";

  return (
    <header
      data-tauri-drag-region="deep"
      className="flex h-10 shrink-0 select-none items-stretch border-b border-black/[0.08] bg-[#F5F5F7]/90 backdrop-blur-xl"
    >
      <div className="flex items-center gap-2 pl-3">
        <img src={logoUrl} alt="" className="pointer-events-none h-5 w-5 rounded-[5px]" />
        <span className="text-[13px] font-semibold tracking-tight">PicNest</span>
      </div>
      <div className="flex-1" />
      <div className="flex items-stretch" data-tauri-drag-region="false">
        <button
          type="button"
          aria-label="最小化"
          title="最小化"
          className={`${btn} ${btnHover}`}
          onClick={() => void act((w) => w.minimize())}
        >
          <svg width="11" height="11" viewBox="0 0 11 11" aria-hidden="true">
            <line x1="0" y1="5.5" x2="11" y2="5.5" stroke="currentColor" strokeWidth="1" />
          </svg>
        </button>
        <button
          type="button"
          aria-label={maximized ? "还原" : "最大化"}
          title={maximized ? "还原" : "最大化"}
          className={`${btn} ${btnHover}`}
          onClick={() => void act((w) => w.toggleMaximize())}
        >
          {maximized ? (
            <svg width="11" height="11" viewBox="0 0 11 11" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1">
              <rect x="2.5" y="0.5" width="8" height="8" />
              <path d="M8.5 10.5h-8v-8" />
            </svg>
          ) : (
            <svg width="11" height="11" viewBox="0 0 11 11" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1">
              <rect x="0.5" y="0.5" width="10" height="10" />
            </svg>
          )}
        </button>
        <button
          type="button"
          aria-label="关闭"
          title="关闭"
          className={`${btn} hover:bg-[#E81123] hover:text-white active:bg-[#BF0F1D] active:text-white`}
          onClick={() => void act((w) => w.close())}
        >
          <svg width="11" height="11" viewBox="0 0 11 11" aria-hidden="true" stroke="currentColor" strokeWidth="1">
            <line x1="0" y1="0" x2="11" y2="11" />
            <line x1="11" y1="0" x2="0" y2="11" />
          </svg>
        </button>
      </div>
    </header>
  );
}
