// A game's icon: its artwork cropped to the tile, else (no artwork, or the image fails to
// load) its monogram.

import { convertFileSrc } from "@tauri-apps/api/core";
import { useState, type CSSProperties } from "react";
import { useGameArt } from "../lib/gameArt";
import { hueFor, initials } from "../lib/monogram";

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

export default function GameIcon({ id, name, className = "" }: Props) {
  const path = useGameArt(id);
  const [failed, setFailed] = useState<string | null>(null);
  if (!path || failed === path) return <Monogram id={id} name={name} className={className} />;
  return (
    <span className={`ow-monogram ow-game-art ${className}`} style={{ "--hue": hueFor(id) } as CSSProperties} aria-hidden="true">
      <img src={convertFileSrc(path)} alt="" draggable={false} onError={() => setFailed(path)} />
    </span>
  );
}
