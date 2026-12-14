// The Player bar's own icons, drawn like Icons.tsx (24×24, stroked with currentColor, always
// aria-hidden: the control carries the accessible name). Play and pause come from the editor.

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

const Speaker = () => <path d="M4 9.5h3.2L12 5.5v13l-4.8-4H4z" fill="currentColor" />;

export const VolumeIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <Speaker />
    <path d="M15.5 9a4 4 0 0 1 0 6" />
    <path d="M18 6.5a7.5 7.5 0 0 1 0 11" />
  </Svg>
);

export const VolumeLowIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <Speaker />
    <path d="M15.5 9a4 4 0 0 1 0 6" />
  </Svg>
);

export const MutedIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <Speaker />
    <path d="M16 9.5l5 5M21 9.5l-5 5" />
  </Svg>
);

export const FullscreenIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5" />
  </Svg>
);

export const ExitFullscreenIcon = ({ size }: IconProps) => (
  <Svg size={size}>
    <path d="M9 4v5H4M20 9h-5V4M15 20v-5h5M4 15h5v5" />
  </Svg>
);
