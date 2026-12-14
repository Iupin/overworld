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
