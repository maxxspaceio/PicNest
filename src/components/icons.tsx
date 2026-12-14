import React from "react";

// Inline Lucide-style line icons (1.5 stroke, currentColor). No emoji, no icon lib.
type P = { size?: number; className?: string };
function base(size: number, className: string, children: React.ReactNode) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" className={className} aria-hidden="true">
      {children}
    </svg>
  );
}
export const IconGrid = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="3" y="3" width="7" height="7" rx="1" /><rect x="14" y="3" width="7" height="7" rx="1" /><rect x="3" y="14" width="7" height="7" rx="1" /><rect x="14" y="14" width="7" height="7" rx="1" /></>);
export const IconImage = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="3" y="3" width="18" height="18" rx="2" /><circle cx="9" cy="9" r="2" /><path d="m21 15-4.5-4.5L6 21" /></>);
export const IconVideo = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="2" y="5" width="15" height="14" rx="2" /><path d="m17 10 5-3v10l-5-3" /></>);
export const IconHeart = ({ size = 16, className = "", filled = false }: P & { filled?: boolean }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill={filled ? "currentColor" : "none"} stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" className={className} aria-hidden="true">
    <path d="M19 14c1.5-1.5 3-3.3 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.8 0-3.4 1-4.5 2.5C10.9 4 9.3 3 7.5 3A5.5 5.5 0 0 0 2 8.5c0 2.2 1.5 4 3 5.5l7 7Z" />
  </svg>
);
export const IconUser = ({ size = 16, className = "" }: P) => base(size, className, <><circle cx="12" cy="8" r="4" /><path d="M4 21c0-4 3.6-6 8-6s8 2 8 6" /></>);
export const IconTag = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M12 2H2v10l9.3 9.3a1 1 0 0 0 1.4 0l8.6-8.6a1 1 0 0 0 0-1.4Z" /><circle cx="7" cy="7" r="1" fill="currentColor" /></>);
export const IconFolder = ({ size = 16, className = "" }: P) => base(size, className, <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />);
export const IconCopy = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="9" y="9" width="12" height="12" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" /></>);
export const IconSettings = ({ size = 16, className = "" }: P) => base(size, className, <><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.9 2.9l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1-1.6 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.9-2.9l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.6-1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.9-2.9l.1.1a1.7 1.7 0 0 0 1.9.3h0a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5h0a1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.9 2.9l-.1.1a1.7 1.7 0 0 0-.3 1.9v0a1.7 1.7 0 0 0 1.5 1h.1a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z" /></>);
export const IconSearch = ({ size = 16, className = "" }: P) => base(size, className, <><circle cx="11" cy="11" r="7" /><path d="m21 21-4.3-4.3" /></>);
export const IconPlus = ({ size = 16, className = "" }: P) => base(size, className, <path d="M12 5v14M5 12h14" />);
export const IconX = ({ size = 16, className = "" }: P) => base(size, className, <path d="M18 6 6 18M6 6l12 12" />);
export const IconCheck = ({ size = 16, className = "" }: P) => base(size, className, <path d="M20 6 9 17l-5-5" />);
export const IconSliders = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h13M21 18h-1" /><circle cx="16" cy="6" r="2" /><circle cx="10" cy="12" r="2" /><circle cx="19" cy="18" r="2" /></>);
export const IconImport = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M12 3v12m0 0 4-4m-4 4-4-4" /><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" /></>);
export const IconPlay = ({ size = 16, className = "" }: P) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden="true"><path d="M8 5.5v13l11-6.5Z" /></svg>
);
export const IconStar = ({ size = 16, className = "", filled = false }: P & { filled?: boolean }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill={filled ? "currentColor" : "none"} stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" className={className} aria-hidden="true">
    <path d="m12 3 2.7 5.6 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1L3.2 9.5l6.1-.9Z" />
  </svg>
);
export const IconChevronDown = ({ size = 14, className = "" }: P) => base(size, className, <path d="m6 9 6 6 6-6" />);

export const IconTrash = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M4 7h16M10 11v6M14 11v6M6 7l1 13a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1l1-13M9 7V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v3" /></>);

export const IconSparkles = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M12 3l1.7 4.6L18 9l-4.3 1.4L12 15l-1.7-4.6L6 9l4.3-1.4Z" /><path d="M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8Z" /></>);
export const IconAlbum = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M3 9h18M7 5v14" /></>);
export const IconMic = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="9" y="2" width="6" height="12" rx="3" /><path d="M5 10a7 7 0 0 0 14 0M12 19v3" /></>);
export const IconEyeOff = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M3 3l18 18" /><path d="M10.6 5.1A9.8 9.8 0 0 1 12 5c7 0 10 7 10 7a17.6 17.6 0 0 1-2.9 3.5M6.6 6.9C3.6 8.7 2 12 2 12s3 7 10 7c1.5 0 2.9-.3 4.1-.9" /><path d="M9.9 9.9a3 3 0 0 0 4.2 4.2" /></>);
export const IconClock = ({ size = 16, className = "" }: P) => base(size, className, <><circle cx="12" cy="12" r="9" /><path d="M12 7v5l3 2" /></>);
export const IconPanorama = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="2" y="7" width="20" height="10" rx="2" /><path d="m7 17 3-4 2.5 3L15 13l3 4" /></>);
export const IconScreenshot = ({ size = 16, className = "" }: P) => base(size, className, <><rect x="7" y="2" width="10" height="20" rx="2" /><path d="M11 18h2" /></>);
export const IconMapPin = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M12 21s-7-5.5-7-11a7 7 0 0 1 14 0c0 5.5-7 11-7 11Z" /><circle cx="12" cy="10" r="2.5" /></>);
export const IconSparkleHeart = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M12 20s-6-3.8-6-8.5A3.5 3.5 0 0 1 12 8a3.5 3.5 0 0 1 6 3.5C18 16.2 12 20 12 20Z" /><path d="M19 3v3M17.5 4.5h3" /></>);
export const IconPaw = ({ size = 16, className = "" }: P) => base(size, className, <><circle cx="5" cy="10" r="1.8" /><circle cx="9.5" cy="5.5" r="1.9" /><circle cx="14.5" cy="5.5" r="1.9" /><circle cx="19" cy="10" r="1.8" /><path d="M12 11c3.2 0 5.5 2.6 5.5 5.2 0 1.9-1.4 3-3.3 3-1 0-1.4-.3-2.2-.3s-1.2.3-2.2.3c-1.9 0-3.3-1.1-3.3-3C6.5 13.6 8.8 11 12 11Z" /></>);
export const IconInfo = ({ size = 16, className = "" }: P) => base(size, className, <><circle cx="12" cy="12" r="9" /><path d="M12 11v5" /><circle cx="12" cy="8" r="0.5" fill="currentColor" /></>);
export const IconChevronLeft = ({ size = 16, className = "" }: P) => base(size, className, <path d="m14 6-6 6 6 6" />);
export const IconChevronRight = ({ size = 16, className = "" }: P) => base(size, className, <path d="m10 6 6 6-6 6" />);
export const IconVolume = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M11 5 6 9H3v6h3l5 4Z" /><path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13" /></>);
export const IconVolumeX = ({ size = 16, className = "" }: P) => base(size, className, <><path d="M11 5 6 9H3v6h3l5 4Z" /><path d="m16 9 5 6M21 9l-5 6" /></>);
