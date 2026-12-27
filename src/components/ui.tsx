import React, { useEffect, useRef, useState } from "react";
import { IconStar, IconX } from "./icons";

// Apple Photos / macOS style primitives.
type ButtonProps = React.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "default" | "secondary" | "outline" | "ghost" | "destructive";
  size?: "sm" | "md" | "icon";
};

export function Button({ variant = "default", size = "md", className = "", ...props }: ButtonProps) {
  const variants: Record<string, string> = {
    default: "bg-[#0066D6] text-white hover:bg-[#0055B3] active:bg-[#004A99]",
    secondary: "bg-black/[0.06] text-[#1D1D1F] hover:bg-black/[0.09]",
    outline: "bg-white text-[#007AFF] shadow-[inset_0_0_0_0.5px_rgba(0,0,0,0.12)] hover:bg-[#F5F5F7]",
    ghost: "text-[#007AFF] hover:bg-black/[0.05]",
    destructive: "bg-[#D92D20] text-white hover:bg-[#B42318]",
  };
  const sizes: Record<string, string> = {
    sm: "h-7 px-3 text-[13px]",
    md: "h-8 px-4 text-[13px]",
    icon: "h-8 w-8 p-0",
  };
  return (
    <button
      className={`inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-full font-normal transition duration-150 ease-out disabled:cursor-not-allowed disabled:opacity-40 ${variants[variant]} ${sizes[size]} ${className}`}
      {...props}
    />
  );
}

export function Input(props: React.InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      {...props}
      className={`h-8 min-w-0 rounded-lg bg-black/[0.06] px-3 text-[13px] text-[#1D1D1F] outline-none transition duration-150 placeholder:text-[#86868B] focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)] ${props.className ?? ""}`}
    />
  );
}

export function Select(props: React.SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <select
      {...props}
      className={`h-8 rounded-lg bg-black/[0.06] px-2 text-[13px] text-[#1D1D1F] outline-none transition duration-150 focus:bg-white focus:shadow-[0_0_0_3px_rgba(0,122,255,0.25)] ${props.className ?? ""}`}
    />
  );
}

const TAG_DOTS: Record<string, string> = {
  red: "bg-[#FF3B30]", orange: "bg-[#FF9500]", yellow: "bg-[#FFCC00]",
  green: "bg-[#34C759]", blue: "bg-[#007AFF]", purple: "bg-[#AF52DE]",
  indigo: "bg-[#5856D6]", slate: "bg-[#8E8E93]",
};

export function Badge({ children, color = "slate", onRemove, className = "" }: {
  children: React.ReactNode; color?: string; onRemove?: () => void; className?: string;
}) {
  return (
    <span className={`inline-flex items-center gap-1.5 rounded-full bg-black/[0.06] py-[3px] pl-2.5 pr-2.5 text-xs text-[#1D1D1F] ${className}`}>
      <span className={`h-1.5 w-1.5 rounded-full ${TAG_DOTS[color] ?? TAG_DOTS.slate}`} />
      {children}
      {onRemove && (
        <button type="button" onClick={onRemove} className="-my-1 -mr-1.5 flex h-6 w-6 items-center justify-center rounded-full text-[#86868B] hover:text-[#1D1D1F]" aria-label="移除标签" title="移除标签">
          <IconX size={11} />
        </button>
      )}
    </span>
  );
}

// 弹窗栈：嵌套弹窗（如编辑器内的放弃确认）时只有最上层响应 Esc/Tab
const dialogStack: symbol[] = [];

export function Dialog({ open, onClose, title, children, closable = true, onEnter }: {
  open: boolean; onClose: () => void; title: string; children: React.ReactNode;
  /** busy 等状态下禁止 Esc/遮罩/× 关闭，避免操作在后台继续而状态不明 */
  closable?: boolean;
  /** 输入框内回车提交（与侧栏新建的回车习惯一致） */
  onEnter?: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const closableRef = useRef(closable);
  closableRef.current = closable;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const onEnterRef = useRef(onEnter);
  onEnterRef.current = onEnter;
  useEffect(() => {
    if (!open) return;
    const token = Symbol("dialog");
    dialogStack.push(token);
    const isTop = () => dialogStack[dialogStack.length - 1] === token;
    const prevFocus = document.activeElement as HTMLElement | null;
    // 打开时把焦点移入弹窗（已有 autoFocus/默认焦点设置的组件会随后覆盖）
    const id = window.setTimeout(() => {
      const root = ref.current;
      if (!root || root.contains(document.activeElement)) return;
      const first = root.querySelector<HTMLElement>(
        "input:not([disabled]), textarea:not([disabled]), select:not([disabled]), button:not([disabled])",
      );
      (first ?? root).focus();
    }, 0);
    const onKey = (e: KeyboardEvent) => {
      if (!isTop()) return;
      if (e.key === "Escape") {
        e.stopPropagation();
        if (closableRef.current) onCloseRef.current();
        return;
      }
      if (e.key === "Tab") {
        // 焦点陷阱：Tab 不跑到弹窗背后的界面
        const root = ref.current;
        if (!root) return;
        const items = Array.from(root.querySelectorAll<HTMLElement>(
          "button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])",
        )).filter((el) => el.offsetParent !== null || el === document.activeElement);
        if (items.length === 0) { e.preventDefault(); return; }
        const first = items[0];
        const last = items[items.length - 1];
        if (e.shiftKey && (document.activeElement === first || !root.contains(document.activeElement))) {
          e.preventDefault(); last.focus();
        } else if (!e.shiftKey && (document.activeElement === last || !root.contains(document.activeElement))) {
          e.preventDefault(); first.focus();
        }
        return;
      }
      if (e.key === "Enter" && (e.target as HTMLElement)?.tagName === "INPUT" && onEnterRef.current) {
        e.preventDefault();
        onEnterRef.current();
        return;
      }
      // 回车不触发弹窗内的破坏性操作（取消按钮为默认焦点时回车只会取消）
      if (e.key === "Enter" && (e.target as HTMLElement)?.tagName !== "INPUT" && (e.target as HTMLElement)?.tagName !== "TEXTAREA") {
        const el = e.target as HTMLElement;
        if (el?.dataset?.destructive === "true") e.preventDefault();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      const i = dialogStack.indexOf(token);
      if (i >= 0) dialogStack.splice(i, 1);
      window.clearTimeout(id);
      window.removeEventListener("keydown", onKey, true);
      // 关闭后把焦点还给打开弹窗的元素
      if (prevFocus && document.contains(prevFocus)) prevFocus.focus();
    };
  }, [open ]);
  if (!open) return null;
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/30 backdrop-blur-[2px]" onClick={(e) => { if (e.target === e.currentTarget && closable) onClose(); }}>
      <div ref={ref} role="dialog" aria-modal="true" aria-label={title} tabIndex={-1} className="mx-4 max-h-[calc(100vh-2rem)] w-full max-w-md overflow-y-auto rounded-2xl bg-white/95 p-5 shadow-[0_20px_60px_rgba(0,0,0,0.25)] backdrop-blur-xl">
        <div className="mb-3 flex items-center justify-between">
          <h2 className="text-[15px] font-semibold tracking-tight text-[#1D1D1F]">{title}</h2>
          {closable && (
            <button onClick={onClose} className="-mr-1 flex h-7 w-7 items-center justify-center rounded-full bg-black/[0.06] text-[#86868B] transition hover:text-[#1D1D1F]" aria-label="关闭" title="关闭（Esc）">
              <IconX size={12} />
            </button>
          )}
        </div>
        {children}
      </div>
    </div>
  );
}

export function Stars({ value, onChange, size = "md", disabled = false }: {
  value: number; onChange?: (v: number) => void; size?: "sm" | "md" | "lg"; disabled?: boolean;
}) {
  const px = size === "lg" ? 22 : size === "sm" ? 13 : 16;
  return (
    <div className="flex items-center gap-0.5" aria-label={`评分 ${value} 星`}>
      {[1, 2, 3, 4, 5].map((n) => (
        <button
          key={n} type="button" disabled={!onChange || disabled}
          onClick={() => onChange?.(n === value ? 0 : n)}
          className={`flex items-center justify-center p-1 leading-none transition duration-150 ${n <= value ? "text-[#FF9500]" : "text-black/15"} ${onChange ? "cursor-pointer hover:scale-110" : "cursor-default"}`}
          aria-label={`${n} 星`} aria-pressed={n === value}
          title={`${n} 星（再点一次取消）`}
        >
          <IconStar size={px} filled={n <= value} />
        </button>
      ))}
    </div>
  );
}

export function Spinner({ label }: { label?: string }) {
  return (
    <span className="inline-flex items-center gap-2 text-[13px] text-[#86868B]">
      <span className="inline-block h-4 w-4 animate-spin rounded-full border-2 border-black/10 border-t-[#007AFF]" />
      {label}
    </span>
  );
}

export function ErrorBar({ message, onDismiss }: { message: string; onDismiss: () => void }) {
  // 悬浮于内容与弹窗之上：弹窗内操作失败也能看见，且不顶动布局
  return (
    <div role="alert" className="fixed left-1/2 top-12 z-[70] flex max-w-[min(720px,calc(100vw-2rem))] -translate-x-1/2 items-start justify-between gap-3 rounded-xl border border-black/[0.08] bg-[#FFF2F2] px-4 py-2.5 text-[13px] leading-relaxed text-[#B42318] shadow-[0_12px_40px_rgba(0,0,0,0.18)]">
      <span className="min-w-0 break-words">{message}</span>
      <button onClick={onDismiss} className="-mr-1 flex h-6 w-6 shrink-0 items-center justify-center rounded-full hover:bg-black/[0.06]" aria-label="关闭错误提示" title="关闭">
        <IconX size={13} />
      </button>
    </div>
  );
}


/**
 * Apple 风格确认弹窗：取消为默认焦点（回车只会取消），
 * 破坏性按钮红色且需显式点击，Esc 取消。
 */
export function ConfirmDialog({
  open, title, message, confirmLabel, destructive = false, busy = false, onCancel, onConfirm,
}: {
  open: boolean;
  title: string;
  message: React.ReactNode;
  confirmLabel: string;
  destructive?: boolean;
  busy?: boolean;
  onCancel: () => void;
  onConfirm: () => void | Promise<void>;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [innerBusy, setInnerBusy] = useState(false);
  const effectiveBusy = busy || innerBusy;
  useEffect(() => {
    if (open) {
      const id = window.setTimeout(() => cancelRef.current?.focus(), 0);
      return () => window.clearTimeout(id);
    }
  }, [open ]);
  if (!open) return null;
  return (
    <Dialog open={open} onClose={onCancel} title={title} closable={!effectiveBusy}>
      <div className="text-[13px] leading-relaxed text-[#1D1D1F]">{message}</div>
      <div className="mt-5 flex justify-end gap-2">
        <button
          ref={cancelRef}
          type="button"
          onClick={onCancel}
          disabled={effectiveBusy}
          className="inline-flex h-8 shrink-0 items-center justify-center rounded-full bg-black/[0.06] px-4 text-[13px] text-[#1D1D1F] transition duration-150 hover:bg-black/[0.09] focus:shadow-[0_0_0_3px_rgba(0,122,255,0.35)] focus:outline-none disabled:opacity-40"
        >
          取消
        </button>
        <Button
          type="button"
          variant={destructive ? "destructive" : "default"}
          disabled={effectiveBusy}
          data-destructive={destructive ? "true" : undefined}
          onClick={async () => {
            if (effectiveBusy) return;
            setInnerBusy(true);
            try { await onConfirm(); } finally { setInnerBusy(false); }
          }}
        >
          {effectiveBusy ? "处理中…" : confirmLabel}
        </Button>
      </div>
    </Dialog>
  );
}
