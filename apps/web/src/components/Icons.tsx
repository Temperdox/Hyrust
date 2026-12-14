// Small inline icons; no icon font or image assets.

export function VideoIcon({ title = "video" }: { title?: string }) {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-label={title}>
      <title>{title}</title>
      <rect x="1" y="3" width="14" height="10" rx="1.5" fill="currentColor" />
      <rect x="3" y="5" width="2" height="2" fill="#000" opacity="0.6" />
      <rect x="3" y="9" width="2" height="2" fill="#000" opacity="0.6" />
      <rect x="11" y="5" width="2" height="2" fill="#000" opacity="0.6" />
      <rect x="11" y="9" width="2" height="2" fill="#000" opacity="0.6" />
      <path d="M7 5.5v5l4-2.5z" fill="#000" opacity="0.7" />
    </svg>
  );
}

export function SoundIcon({ title = "has audio" }: { title?: string }) {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-label={title}>
      <title>{title}</title>
      <path d="M2 6h3l4-3v10l-4-3H2z" fill="currentColor" />
      <path d="M11 5.5a3 3 0 0 1 0 5M12.5 3.5a5.5 5.5 0 0 1 0 9" stroke="currentColor" strokeWidth="1.4" fill="none" strokeLinecap="round" />
    </svg>
  );
}

export function AnimationIcon({ title = "animation" }: { title?: string }) {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-label={title}>
      <title>{title}</title>
      <circle cx="8" cy="8" r="6.5" stroke="currentColor" strokeWidth="1.5" fill="none" />
      <path d="M6.5 5.5v5l4-2.5z" fill="currentColor" />
    </svg>
  );
}

export function InboxIcon({ title = "in inbox" }: { title?: string }) {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-label={title}>
      <title>{title}</title>
      <rect x="1" y="3.5" width="14" height="9.5" rx="1" fill="currentColor" />
      <path d="M1.5 4.5 8 9l6.5-4.5" stroke="#000" strokeWidth="1.2" fill="none" opacity="0.6" />
    </svg>
  );
}

export function TrashIcon({ title = "in trash" }: { title?: string }) {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-label={title}>
      <title>{title}</title>
      <path d="M3 4h10l-1 10H4zM6 2h4v2H6z" fill="currentColor" />
    </svg>
  );
}

// Rail and chrome icons.

const stroke = { fill: "none", stroke: "currentColor", strokeWidth: 1.8, strokeLinecap: "round" as const, strokeLinejoin: "round" as const };

export function LogoMark() {
  return (
    <svg viewBox="0 0 32 32" width="30" height="30" aria-hidden="true">
      <defs>
        <linearGradient id="hy-grad" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="#ff8a5c" />
          <stop offset="1" stopColor="#ff4f93" />
        </linearGradient>
      </defs>
      <rect x="4" y="4" width="9" height="24" rx="4.5" fill="url(#hy-grad)" />
      <rect x="19" y="4" width="9" height="24" rx="4.5" fill="url(#hy-grad)" />
      <rect x="4" y="12" width="24" height="8" rx="4" fill="url(#hy-grad)" opacity="0.9" />
    </svg>
  );
}

/** Nexus, the game library: a game pad. */
export function GamepadIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M7 8h10a4 4 0 0 1 3.9 3.1l.9 4.2a2.5 2.5 0 0 1-4.3 2.2L15.6 16H8.4l-1.9 1.5a2.5 2.5 0 0 1-4.3-2.2l.9-4.2A4 4 0 0 1 7 8z" />
      <path d="M8 11v3M6.5 12.5h3" />
      <circle cx="15.5" cy="11.5" r="1.05" fill="currentColor" stroke="none" />
      <circle cx="17.5" cy="13.5" r="1.05" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function GridIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <rect x="3" y="3" width="7.5" height="7.5" rx="2" />
      <rect x="13.5" y="3" width="7.5" height="7.5" rx="2" />
      <rect x="3" y="13.5" width="7.5" height="7.5" rx="2" />
      <rect x="13.5" y="13.5" width="7.5" height="7.5" rx="2" />
    </svg>
  );
}

export function ImportIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M12 3v12M7 10l5 5 5-5" />
      <path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" />
    </svg>
  );
}

export function InboxTrayIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M3 13h5l1.5 2.5h5L16 13h5" />
      <path d="M5 5h14l2 8v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6z" />
    </svg>
  );
}

export function ArchiveBoxIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <rect x="3" y="4" width="18" height="4" rx="1" />
      <path d="M5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4" />
    </svg>
  );
}

export function TrashCanIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3" />
    </svg>
  );
}

export function RefreshIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M20 12a8 8 0 1 1-2.3-5.7" />
      <path d="M20 4v5h-5" />
    </svg>
  );
}

export function LogoutIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M10 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h4M15 8l5 4-5 4M20 12H9" />
    </svg>
  );
}

export function PlusIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" {...stroke} strokeWidth="2.2">
      <path d="M12 5v14M5 12h14" />
    </svg>
  );
}

export function SunIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" {...stroke}>
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2v2M12 20v2M2 12h2M20 12h2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
    </svg>
  );
}

export function MoonIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" {...stroke}>
      <path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z" />
    </svg>
  );
}

export function ChartIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M4 20V10M10 20V4M16 20v-7M22 20H2" />
    </svg>
  );
}

export function GripIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="currentColor">
      <circle cx="9" cy="6" r="1.8" />
      <circle cx="15" cy="6" r="1.8" />
      <circle cx="9" cy="12" r="1.8" />
      <circle cx="15" cy="12" r="1.8" />
      <circle cx="9" cy="18" r="1.8" />
      <circle cx="15" cy="18" r="1.8" />
    </svg>
  );
}

export function KeyIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <circle cx="8" cy="14" r="4" />
      <path d="M11 11l9-9M16 4l3 3M13 7l3 3" />
    </svg>
  );
}

export function BellIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0" />
    </svg>
  );
}

export function GearIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <circle cx="12" cy="12" r="3" />
      <path d="M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1" />
    </svg>
  );
}

export function PlayIcon({ size = 12 }: { size?: number } = {}) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" fill="currentColor">
      <path d="M8.2 5.4C7.1 4.75 5.8 5.5 5.8 6.8V17.2C5.8 18.5 7.1 19.25 8.2 18.6L17.8 13.4C19.0 12.75 19.0 11.25 17.8 10.6Z" />
    </svg>
  );
}

export function PauseIcon() {
  return (
    <svg viewBox="0 0 24 24" width="12" height="12" aria-hidden="true" fill="currentColor">
      <rect x="5" y="4" width="5" height="16" rx="1.5" />
      <rect x="14" y="4" width="5" height="16" rx="1.5" />
    </svg>
  );
}

export function DotsIcon() {
  return (
    <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" fill="currentColor">
      <circle cx="5" cy="12" r="2.2" />
      <circle cx="12" cy="12" r="2.2" />
      <circle cx="19" cy="12" r="2.2" />
    </svg>
  );
}

export function ChevronIcon() {
  return (
    <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" {...stroke} strokeWidth="2.4">
      <path d="M9 5l7 7-7 7" />
    </svg>
  );
}

/** A chevron pointing down: a scrolled list has more below. */
export function ChevronDownIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" {...stroke} strokeWidth="2.2">
      <path d="M6 9l6 6 6-6" />
    </svg>
  );
}

/** A chevron pointing up: folds the rail's admin group away. */
export function ChevronUpIcon() {
  return (
    <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" {...stroke} strokeWidth="2.2">
      <path d="M6 15l6-6 6 6" />
    </svg>
  );
}

export function CalendarCheckIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M3 20V7.5A2.5 2.5 0 0 1 5.5 5h11A2.5 2.5 0 0 1 19 7.5V11M3 20h8" />
      <path d="M7 3v4M12 3v4M15 3v4" />
      <path d="M7 11h2M11 11h2M15 11h2M7 15h2M11 15h2" />
      <circle cx="18" cy="17" r="4.5" />
      <path d="M16 17l1.5 1.5 2.5-3" />
    </svg>
  );
}

export function RoundKeyIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <circle cx="15.5" cy="8.5" r="5" />
      <circle cx="15.5" cy="8.5" r="1.4" />
      <path d="M12 12L4 20M4 20l1.8 1.8M7.3 18.4l1.8 1.8M10 15.7l1.8 1.8" />
    </svg>
  );
}

export function UsersIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <circle cx="9" cy="8" r="3.5" />
      <path d="M2.5 20c.6-3.6 3.3-6 6.5-6s5.9 2.4 6.5 6" />
      <circle cx="17" cy="9" r="2.6" />
      <path d="M16.2 14.1c2.8.3 4.8 2.4 5.3 5.4" />
    </svg>
  );
}

/// A page of lines with a clock on its corner: the audit log.
export function AuditIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M11 21H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v5" />
      <path d="M8 8h5M8 12h3" />
      <circle cx="16.5" cy="16.5" r="4.5" />
      <path d="M16.5 14.5v2.2l1.4 1" />
    </svg>
  );
}

export function DuplicatesIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <rect x="3" y="7" width="12" height="12" rx="2" />
      <path d="M9 7V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-2" />
      <path d="M6.5 13.5l2 2 3.5-4" />
    </svg>
  );
}

export function QualityIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="M7 16v-3h3v-3h3V7h4" />
    </svg>
  );
}

export function BarChartIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M2 21h20" />
      <path d="M4 21v-5h3.5v5M10.25 21v-8h3.5v8M16.5 21V10H20v11" />
      <path d="M4 10l5-5 3 3 7-7M15.5 1H19v3.5" />
    </svg>
  );
}

export function CogIcon() {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" {...stroke}>
      <path d="M21.9 10.4 L21.9 13.6 L19.1 14.0 L18.5 15.6 L20.1 17.9 L17.9 20.1 L15.6 18.5 L14.0 19.1 L13.6 21.9 L10.4 21.9 L10.0 19.1 L8.4 18.5 L6.1 20.1 L3.9 17.9 L5.5 15.6 L4.9 14.0 L2.1 13.6 L2.1 10.4 L4.9 10.0 L5.5 8.4 L3.9 6.1 L6.1 3.9 L8.4 5.5 L10.0 4.9 L10.4 2.1 L13.6 2.1 L14.0 4.9 L15.6 5.5 L17.9 3.9 L20.1 6.1 L18.5 8.4 L19.1 10.0Z" />
      <circle cx="12" cy="12" r="3.5" />
    </svg>
  );
}

export function DownloadIcon({ size = 16 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" {...stroke} strokeWidth={2}>
      <path d="M12 3.5v11.5M7.5 10.5L12 15l4.5-4.5M4.5 15.5v2a2.5 2.5 0 0 0 2.5 2.5h10a2.5 2.5 0 0 0 2.5-2.5v-2" />
    </svg>
  );
}

export function HeartIcon({ size = 14, filled = false }: { size?: number; filled?: boolean }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      aria-hidden="true"
      fill={filled ? "currentColor" : "none"}
      stroke={filled ? "none" : "currentColor"}
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M12 20.3C12 20.3 3.4 15.1 3.4 9.1C3.4 5.9 5.9 3.8 8.6 3.8C10.3 3.8 11.4 4.7 12 6.0C12.6 4.7 13.7 3.8 15.4 3.8C18.1 3.8 20.6 5.9 20.6 9.1C20.6 15.1 12 20.3 12 20.3Z" />
    </svg>
  );
}

export function StarIcon({ size = 12 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true">
      <path d="M12 2.8L14.85 8.55L21.2 9.48L16.6 13.95L17.68 20.28L12 17.3L6.32 20.28L7.4 13.95L2.8 9.48L9.15 8.55Z" fill="currentColor" />
    </svg>
  );
}

export function EditIcon({ size = 14 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" {...stroke} strokeWidth={2}>
      <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" />
    </svg>
  );
}

export function ExternalIcon({ size = 12 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" {...stroke} strokeWidth={2}>
      <path d="M14 4h6v6M10 14L20 4M18 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h5" />
    </svg>
  );
}
