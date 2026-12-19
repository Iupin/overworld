// Inline SVG icons (24×24 grid, stroked with currentColor). Decorative: always aria-hidden;
// the control that holds one carries the accessible name.

import type { ReactNode } from "react";

function Svg({ size = 18, children, fill = false }: { size?: number; children: ReactNode; fill?: boolean }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      aria-hidden="true"
      focusable="false"
      fill={fill ? "currentColor" : "none"}
      stroke={fill ? "none" : "currentColor"}
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {children}
    </svg>
  );
}

type IconProps = { size?: number };

export const LibraryIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="3" y="4" width="18" height="12" rx="2.5" />
    <path d="M10.5 8.2v3.6L13.6 10z" fill="currentColor" stroke="none" />
    <path d="M7 20h10" />
  </Svg>
);

export const SettingsIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4 7h10M18 7h2M4 17h4M12 17h8" />
    <circle cx="16" cy="7" r="2.2" />
    <circle cx="10" cy="17" r="2.2" />
  </Svg>
);

export const InfoIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <circle cx="12" cy="12" r="8.5" />
    <path d="M12 11v5" />
    <circle cx="12" cy="7.8" r="0.6" fill="currentColor" />
  </Svg>
);

export const GridIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="4" y="4" width="7" height="7" rx="1.8" />
    <rect x="13" y="4" width="7" height="7" rx="1.8" />
    <rect x="4" y="13" width="7" height="7" rx="1.8" />
    <rect x="13" y="13" width="7" height="7" rx="1.8" />
  </Svg>
);

export const RecordIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <circle cx="12" cy="12" r="8.5" />
    <circle cx="12" cy="12" r="3.6" fill="currentColor" stroke="none" />
  </Svg>
);

export const FolderIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M3.5 7.5a2 2 0 0 1 2-2h3.6l2 2h7.4a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" />
  </Svg>
);

export const TrashIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4.5 7h15M9.5 7V5.2h5V7M6.5 7l.8 11.2a1.8 1.8 0 0 0 1.8 1.6h5.8a1.8 1.8 0 0 0 1.8-1.6L17.5 7" />
    <path d="M10.3 11v5M13.7 11v5" />
  </Svg>
);

export const MoreIcon = ({ size }: IconProps) => (
  <Svg size={size} fill>
    <circle cx="6" cy="12" r="1.7" />
    <circle cx="12" cy="12" r="1.7" />
    <circle cx="18" cy="12" r="1.7" />
  </Svg>
);

export const PlayIcon = ({ size }: IconProps) => (
  <Svg size={size} fill>
    <path d="M8 5.8v12.4a1 1 0 0 0 1.5.86l10-6.2a1 1 0 0 0 0-1.72l-10-6.2A1 1 0 0 0 8 5.8z" />
  </Svg>
);

export const BackIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M14.5 5.5 8 12l6.5 6.5" />
  </Svg>
);

export const SearchIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <circle cx="10.8" cy="10.8" r="6" />
    <path d="m15.5 15.5 4 4" />
  </Svg>
);

export const MicIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="9" y="3.5" width="6" height="11" rx="3" />
    <path d="M5.8 11.5a6.2 6.2 0 0 0 12.4 0M12 17.7v2.8" />
  </Svg>
);

export const GamepadIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M7.5 7.5h9a4.5 4.5 0 0 1 4.4 5.5l-.9 3.9a2.3 2.3 0 0 1-4 1L14.5 16h-5L8 17.9a2.3 2.3 0 0 1-4-1L3.1 13a4.5 4.5 0 0 1 4.4-5.5z" />
    <path d="M8 10.5v3M6.5 12h3" />
    <circle cx="15.5" cy="11" r="0.7" fill="currentColor" />
    <circle cx="17" cy="13" r="0.7" fill="currentColor" />
  </Svg>
);

export const MonitorIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="3" y="4.5" width="18" height="12" rx="2" />
    <path d="M9 20h6M12 16.5V20" />
  </Svg>
);

export const SpeakerIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4.5 9.5h3l4.5-4v13l-4.5-4h-3z" />
    <path d="M15.5 9a4.2 4.2 0 0 1 0 6M18 6.5a7.8 7.8 0 0 1 0 11" />
  </Svg>
);

export const AppIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="4" y="5" width="16" height="14" rx="2.5" />
    <path d="M4 9h16" />
  </Svg>
);

export const KeyboardIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="3" y="6" width="18" height="12" rx="2.5" />
    <path d="M7 10h.01M10.5 10h.01M14 10h.01M17 10h.01M8 14h8" />
  </Svg>
);

export const DriveIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="3.5" y="13" width="17" height="6" rx="2" />
    <path d="M5.5 13l2.2-6.2A2 2 0 0 1 9.6 5.5h4.8a2 2 0 0 1 1.9 1.3L18.5 13" />
    <path d="M16.5 16h.01" />
  </Svg>
);

export const CheckIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="m5.5 12.5 4 4 9-9" />
  </Svg>
);

export const AlertIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M12 4.2 2.9 19.5h18.2z" />
    <path d="M12 10v4.2" />
    <circle cx="12" cy="17" r="0.6" fill="currentColor" />
  </Svg>
);

export const CloseIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M6.5 6.5l11 11M17.5 6.5l-11 11" />
  </Svg>
);

export const EyeOffIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4 4l16 16" />
    <path d="M9.9 5.3A9.6 9.6 0 0 1 12 5c5 0 8.5 4.4 9.5 7a12 12 0 0 1-2.6 3.7M6.4 6.9A12 12 0 0 0 2.5 12c1 2.6 4.5 7 9.5 7a9.4 9.4 0 0 0 4.4-1.1" />
    <path d="M10 10.2a2.6 2.6 0 0 0 3.7 3.7" />
  </Svg>
);

export const PlusIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M12 5.5v13M5.5 12h13" />
  </Svg>
);

/** The app mark: a rounded tile with a "save the moment" notch. */
export const AppMark = ({ size = 18 }: IconProps) => (
  <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" focusable="false">
    <rect x="1.5" y="1.5" width="21" height="21" rx="6.5" fill="var(--ow-accent)" />
    <circle cx="12" cy="12" r="5.6" fill="none" stroke="var(--ow-on-accent)" strokeWidth="2.2" />
    <circle cx="12" cy="12" r="2" fill="var(--ow-on-accent)" />
  </svg>
);

// Window caption glyphs, drawn on a 10×10 grid like the system's.
function Caption({ children }: { children: ReactNode }) {
  return (
    <svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true" focusable="false" fill="none" stroke="currentColor" strokeWidth="1">
      {children}
    </svg>
  );
}

export const MinimiseGlyph = () => (
  <Caption>
    <path d="M0 5.5h10" />
  </Caption>
);
export const MaximiseGlyph = () => (
  <Caption>
    <rect x="0.5" y="0.5" width="9" height="9" rx="1" />
  </Caption>
);
export const RestoreGlyph = () => (
  <Caption>
    <rect x="0.5" y="2.5" width="7" height="7" rx="1" />
    <path d="M2.5 2.5V1.5a1 1 0 0 1 1-1h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-1" />
  </Caption>
);
export const CloseGlyph = () => (
  <Caption>
    <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" />
  </Caption>
);

/** A five-pointed star: favourites. `filled` for a favourite. */
export const StarIcon = ({ size, filled = false }: IconProps & { filled?: boolean }) => (
  <Svg size={size}>
    <path
      d="M12 3.6l2.6 5.3 5.8.8-4.2 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8-4.2-4.1 5.8-.8z"
      fill={filled ? "currentColor" : "none"}
    />
  </Svg>
);

/** Chevrons: the player's previous / next clip. */
export const ChevronLeftIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M14.5 5.5 8 12l6.5 6.5" />
  </Svg>
);

export const ChevronRightIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M9.5 5.5 16 12l-6.5 6.5" />
  </Svg>
);

export const TagIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M3.8 12.2V5.3a1.5 1.5 0 0 1 1.5-1.5h6.9l8 8a1.5 1.5 0 0 1 0 2.1l-6.8 6.8a1.5 1.5 0 0 1-2.1 0z" />
    <circle cx="8.3" cy="8.3" r="1.3" />
  </Svg>
);

export const TextIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4.5 19.5h4l10-10a2.1 2.1 0 0 0-3-3l-10 10z" />
    <path d="M13.5 8.5l2.9 2.9" />
  </Svg>
);

/** A down arrow in a circle: the update button. */
export const UpdateIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <circle cx="12" cy="12" r="8.5" />
    <path d="M12 7.5v8M8.6 12.4 12 15.8l3.4-3.4" />
  </Svg>
);

/** Arrows for "Move up" / "Move down" (the sidebar's game order). */
export const ArrowUpIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M12 19V5M6.5 10.5 12 5l5.5 5.5" />
  </Svg>
);

export const ArrowDownIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M12 5v14M6.5 13.5 12 19l5.5-5.5" />
  </Svg>
);

/** A video camera: videos (the library's switch, left of it). */
export const VideoIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="3" y="6.5" width="12.5" height="11" rx="2.2" />
    <path d="M15.5 10.6l4.6-2.7a.6.6 0 0 1 .9.5v7.2a.6.6 0 0 1-.9.5l-4.6-2.7z" />
  </Svg>
);

/** A photo camera: screenshots (the library's switch, right of it; a screenshot's badge). */
export const CameraIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4.5 8.2a1.7 1.7 0 0 1 1.7-1.7h2.2l1.4-2h4.4l1.4 2h2.2a1.7 1.7 0 0 1 1.7 1.7v9.1a1.7 1.7 0 0 1-1.7 1.7H6.2a1.7 1.7 0 0 1-1.7-1.7z" />
    <circle cx="12" cy="12.6" r="3.4" />
  </Svg>
);

/** A copy symbol: "Copy image". */
export const CopyIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="8.5" y="8.5" width="11" height="11" rx="2" />
    <path d="M15.5 8.5V6.5a2 2 0 0 0-2-2h-7a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h2" />
  </Svg>
);
