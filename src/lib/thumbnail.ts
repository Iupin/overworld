// A clip's thumbnail as a URL the webview loads afresh whenever the clip's file changed.
// The webview reuses an image it has already shown for the same URL (without asking again),
// and a thumbnail can come back under an earlier name: a clip replaced twice by the editor
// gets its first thumbnail's name again. The file's size and length mark its version.

import { convertFileSrc } from "@tauri-apps/api/core";
import type { Clip } from "../types";

export function thumbnailUrl(clip: Pick<Clip, "thumbnailPath" | "sizeBytes" | "durationMs">): string | null {
  if (!clip.thumbnailPath) return null;
  return `${convertFileSrc(clip.thumbnailPath)}?v=${clip.sizeBytes}-${clip.durationMs}`;
}
