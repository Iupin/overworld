// A game's icon: its artwork cropped to the tile, else (no artwork, or the image fails to
// load) its monogram. The Desktop entry (clips saved with no game) shows a screen instead and
// has no artwork to ask for.

import { convertFileSrc } from "@tauri-apps/api/core";
import { useState, type CSSProperties } from "react";
import { isDesktopGame } from "../lib/desktop";
import { useGameArt } from "../lib/gameArt";
import { hueFor, initials } from "../lib/monogram";
import { MonitorIcon } from "./Icons";

interface Props {
  id: string;
  name: string;
  className?: string;
}

export function Monogram({ id, name, className = "" }: Props) {
  return (
    <span className={`ow-monogram ${className}`} style={{ "--hue": hueFor(id) } as CSSProperties} aria-hidden="true">
      {initials(name)}
    </span>
  );
}

function DesktopIcon({ className = "" }: { className?: string }) {
  return (
    <span className={`ow-monogram ow-desktop-icon ${className}`} aria-hidden="true">
      <MonitorIcon size={20} />
    </span>
  );
}

function ArtIcon({ id, name, className = "" }: Props) {
  const path = useGameArt(id);
  const [failed, setFailed] = useState<string | null>(null);
  if (!path || failed === path) return <Monogram id={id} name={name} className={className} />;
  return (
    <span className={`ow-monogram ow-game-art ${className}`} style={{ "--hue": hueFor(id) } as CSSProperties} aria-hidden="true">
      <img src={convertFileSrc(path)} alt="" draggable={false} onError={() => setFailed(path)} />
    </span>
  );
}

export default function GameIcon(props: Props) {
  return isDesktopGame(props.id) ? <DesktopIcon className={props.className} /> : <ArtIcon {...props} />;
}
