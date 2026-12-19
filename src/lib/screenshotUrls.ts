// A screenshot's image and thumbnail as URLs for the webview (Tauri's asset protocol). The
// file's size marks its version: a screenshot is never rewritten in place, but a path can be
// used again after a delete. The card only ever loads the thumbnail, never the full PNG.

import { convertFileSrc } from "@tauri-apps/api/core";
import type { Screenshot } from "../types";

export function screenshotThumbnailUrl(shot: Pick<Screenshot, "thumbnailPath" | "sizeBytes">): string | null {
  if (!shot.thumbnailPath) return null;
  return `${convertFileSrc(shot.thumbnailPath)}?v=${shot.sizeBytes}`;
}

export function screenshotImageUrl(shot: Pick<Screenshot, "path" | "sizeBytes">): string {
  return `${convertFileSrc(shot.path)}?v=${shot.sizeBytes}`;
}
