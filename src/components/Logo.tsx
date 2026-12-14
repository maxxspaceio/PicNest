/**
 * PicNest 正式 logo（C 巢眼镜头，#4F46E5）内联 SVG 组件。
 * 不用 <img src>：Vite 会把小 SVG 内联成 data: URI，
 * 而 Tauri CSP 的 img-src 未放行 data:，生产包里会显示破图。
 * 内联 SVG 不走 img-src，dev 与生产构建均可显示。
 * 源文件同 src-tauri/icons/icon.svg，改 logo 时两处同步。
 */
export default function Logo({ className }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 1024 1024"
      className={className}
      role="img"
      aria-label="PicNest"
    >
      <rect x="0" y="0" width="1024" height="1024" rx="224" fill="#4F46E5" />
      <circle
        cx="512"
        cy="512"
        r="300"
        fill="none"
        stroke="#FFFFFF"
        strokeWidth="66"
        strokeDasharray="1518 367"
        transform="rotate(-35 512 512)"
      />
      <circle
        cx="512"
        cy="512"
        r="225"
        fill="none"
        stroke="#C7D2FE"
        strokeWidth="58"
        strokeDasharray="1139 275"
        transform="rotate(145 512 512)"
      />
      <circle
        cx="512"
        cy="512"
        r="150"
        fill="none"
        stroke="#FFFFFF"
        strokeWidth="50"
        strokeDasharray="811 131"
        transform="rotate(-125 512 512)"
      />
      <circle cx="512" cy="512" r="56" fill="#FFFFFF" />
      <circle cx="512" cy="512" r="24" fill="#4F46E5" />
    </svg>
  );
}
