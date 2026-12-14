import React, { useEffect, useLayoutEffect, useRef, useState } from "react";

export interface MenuItem {
  label: string;
  danger?: boolean;
  disabled?: boolean;
  shortcut?: string;
  /** 子菜单（悬停展开） */
  children?: MenuItem[];
  onClick?: () => void;
}

export interface MenuState {
  x: number;
  y: number;
  items: MenuItem[];
}

/** macOS 风格右键菜单：毛玻璃、圆角、子菜单悬停展开、Esc/点击外部关闭。 */
export default function ContextMenu({
  menu,
  onClose,
}: {
  menu: MenuState | null;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);
  const [openSub, setOpenSub] = useState<number | null>(null);
  const subTimer = useRef<number | null>(null);
  const scheduleSub = (v: number | null, delay: number) => {
    if (subTimer.current) window.clearTimeout(subTimer.current);
    subTimer.current = window.setTimeout(() => setOpenSub(v), delay);
  };

  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  useEffect(() => {
    if (!menu) return;
    setOpenSub(null);
    const id = window.setTimeout(() => {
      ref.current?.querySelector<HTMLButtonElement>("button:not([disabled])")?.focus();
    }, 0);
    const close = () => onCloseRef.current();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) close();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("mousedown", onDown);
    window.addEventListener("blur", close);
    return () => {
      window.clearTimeout(id);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("blur", close);
    };
  }, [menu]);

  // 贴边修正：菜单超出窗口时向内收
  useLayoutEffect(() => {
    if (!menu || !ref.current) return;
    const r = ref.current.getBoundingClientRect();
    let { x, y } = menu;
    if (x + r.width > window.innerWidth - 8) x = Math.max(8, window.innerWidth - r.width - 8);
    if (y + r.height > window.innerHeight - 8) y = Math.max(8, window.innerHeight - r.height - 8);
    setPos({ x, y });
  }, [menu]);

  if (!menu) return null;

  const renderItems = (items: MenuItem[], depth: number) =>
    items.map((item, i) => {
      if (item.label === "-") {
        return <div key={i} className="mx-3 my-1 h-px bg-black/[0.08]" />;
      }
      const hasSub = !!item.children && item.children.length > 0;
      return (
        <div
          key={i}
          className="relative"
          onMouseEnter={() => depth === 0 && scheduleSub(hasSub ? i : null, hasSub ? 120 : 250)}
        >
          <button
            type="button"
            disabled={item.disabled}
            onClick={() => {
              if (hasSub) return;
              item.onClick?.();
              onClose();
            }}
            className={`flex h-[26px] w-full items-center gap-4 whitespace-nowrap rounded-[5px] px-2.5 text-left text-[13px] transition duration-75 disabled:opacity-35 ${
              item.danger
                ? "text-[#FF3B30] hover:bg-[#FF3B30] hover:text-white"
                : "text-[#1D1D1F] hover:bg-[#007AFF] hover:text-white"
            }`}
          >
            <span className="flex-1">{item.label}</span>
            {item.shortcut && <span className="text-xs opacity-50">{item.shortcut}</span>}
            {hasSub && <span className="text-[10px] opacity-60">›</span>}
          </button>
          {hasSub && openSub === i && depth === 0 && (
            <div className={`absolute z-10 max-h-[70vh] min-w-[180px] overflow-y-auto rounded-[10px] border border-black/[0.08] bg-white/90 p-1 shadow-[0_10px_36px_rgba(0,0,0,0.18)] backdrop-blur-xl ${(pos?.y ?? menu.y) > window.innerHeight * 0.55 ? "bottom-[-5px]" : "top-[-5px]"} ${(pos?.x ?? menu.x) + 420 > window.innerWidth ? "right-full" : "left-full"}`}>
              {renderItems(item.children!, depth + 1)}
            </div>
          )}
        </div>
      );
    });

  return (
    <div
      ref={ref}
      role="menu"
      className="fixed z-[60] min-w-[210px] rounded-[10px] border border-black/[0.08] bg-white/90 p-1 shadow-[0_10px_36px_rgba(0,0,0,0.18)] backdrop-blur-xl"
      style={{ left: pos?.x ?? menu.x, top: pos?.y ?? menu.y }}
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={(e) => {
        const root = ref.current;
        if (!root) return;
        const btns = Array.from(root.querySelectorAll<HTMLButtonElement>("button:not([disabled])"))
          .filter((b) => b.offsetParent !== null);
        const idx = btns.indexOf(document.activeElement as HTMLButtonElement);
        if (e.key === "ArrowDown") { e.preventDefault(); btns[(idx + 1) % btns.length]?.focus(); }
        else if (e.key === "ArrowUp") { e.preventDefault(); btns[(idx - 1 + btns.length) % btns.length]?.focus(); }
        else if (e.key === "ArrowRight") {
          const label = (document.activeElement as HTMLElement)?.textContent ?? "";
          const i = menu.items.findIndex((it) => it.children && label.startsWith(it.label));
          if (i >= 0) { e.preventDefault(); setOpenSub(i); window.setTimeout(() => {
            const sub = root.querySelectorAll<HTMLButtonElement>("button:not([disabled])");
            const arr = Array.from(sub).filter((b) => b.offsetParent !== null);
            arr[idx + 1]?.focus();
          }, 0); }
        } else if (e.key === "ArrowLeft" && openSub !== null) {
          e.preventDefault(); setOpenSub(null);
        } else if (e.key === "Tab") {
          e.preventDefault(); onClose();
        }
      }}
    >
      {renderItems(menu.items, 0)}
    </div>
  );
}
