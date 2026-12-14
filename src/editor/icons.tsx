// The editor's own icons, drawn like src/components/Icons.tsx (24×24, stroked with
// currentColor, always aria-hidden: the control carries the accessible name).

import type { ReactNode } from "react";

function Svg({ size = 18, children }: { size?: number; children: ReactNode }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      aria-hidden="true"
      focusable="false"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {children}
    </svg>
  );
}

type IconProps = { size?: number };

export const UndoIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M9 14 4 9l5-5" />
    <path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" />
  </Svg>
);

export const RedoIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="m15 14 5-5-5-5" />
    <path d="M20 9H9.5a5.5 5.5 0 0 0 0 11H13" />
  </Svg>
);

export const PlayFilledIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M7 4.8v14.4a.8.8 0 0 0 1.2.7l11.3-7.2a.8.8 0 0 0 0-1.4L8.2 4.1a.8.8 0 0 0-1.2.7z" fill="currentColor" />
  </Svg>
);

export const PauseIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="6" y="4.5" width="4" height="15" rx="1" fill="currentColor" />
    <rect x="14" y="4.5" width="4" height="15" rx="1" fill="currentColor" />
  </Svg>
);

export const FrameBackIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M6 5v14" />
    <path d="M18 6.5v11a.7.7 0 0 1-1.1.6L9.5 12.6a.7.7 0 0 1 0-1.2l7.4-5.5a.7.7 0 0 1 1.1.6z" fill="currentColor" />
  </Svg>
);

export const FrameForwardIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M18 5v14" />
    <path d="M6 6.5v11a.7.7 0 0 0 1.1.6l7.4-5.5a.7.7 0 0 0 0-1.2L7.1 5.9a.7.7 0 0 0-1.1.6z" fill="currentColor" />
  </Svg>
);

export const ScissorsIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <circle cx="6" cy="6.5" r="2.8" />
    <circle cx="6" cy="17.5" r="2.8" />
    <path d="M8.3 8.2 20 18.5M8.3 15.8 20 5.5" />
  </Svg>
);

export const ExportIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M12 15V3.5" />
    <path d="m7.5 8 4.5-4.5L16.5 8" />
    <path d="M5 13.5V19a1.5 1.5 0 0 0 1.5 1.5h11A1.5 1.5 0 0 0 19 19v-5.5" />
  </Svg>
);

export const KeyframeIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="m12 4 7 8-7 8-7-8z" />
    <path d="M12 9v6M9 12h6" />
  </Svg>
);

export const MagnetIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M6 4v8a6 6 0 0 0 12 0V4" />
    <path d="M6 8h3M15 8h3" />
    <path d="M9 4v8a3 3 0 0 0 6 0V4" />
  </Svg>
);

export const ZoomInIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <circle cx="10.5" cy="10.5" r="6" />
    <path d="m20 20-5-5M8 10.5h5M10.5 8v5" />
  </Svg>
);

export const ZoomOutIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <circle cx="10.5" cy="10.5" r="6" />
    <path d="m20 20-5-5M8 10.5h5" />
  </Svg>
);

export const FitIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4 12h16" />
    <path d="m7 9-3 3 3 3M17 9l3 3-3 3" />
    <path d="M4 5v2M20 5v2M4 17v2M20 17v2" />
  </Svg>
);

export const FilmIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="3.5" y="5" width="17" height="14" rx="2" />
    <path d="M7.5 5v14M16.5 5v14M3.5 9.5h4M3.5 14.5h4M16.5 9.5h4M16.5 14.5h4" />
  </Svg>
);

export const ZoomFrameIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <rect x="3.5" y="5" width="17" height="14" rx="2" />
    <rect x="9" y="9" width="8" height="6" rx="1" />
  </Svg>
);
