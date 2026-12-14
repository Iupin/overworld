// A clip's media (its video and thumbnail) as URLs the webview loads afresh whenever the
// clip's file changed. The webview reuses what it has already loaded for the same URL (an
// image without asking again; video data from its media cache), and a file can change under
// the same path: a replacing export puts the edit at the original's path, a mix change
// rewrites the file, and a clip replaced twice gets its first thumbnail's name again. The
// file's size and length mark its version (the asset protocol ignores the query).
// The Clip carries no modification time, so a rewrite that keeps both is not told apart.

import { convertFileSrc } from "@tauri-apps/api/core";
import type { Clip } from "../types";

type Version = Pick<Clip, "sizeBytes" | "durationMs">;

/** `?v=<size>-<length>[-<extra>]`: the clip file's version, then an optional counter. */
function query(clip: Version, extra?: number): string {
  return `?v=${clip.sizeBytes}-${clip.durationMs}${extra === undefined ? "" : `-${extra}`}`;
}

export function thumbnailUrl(clip: Pick<Clip, "thumbnailPath"> & Version): string | null {
  if (!clip.thumbnailPath) return null;
  return `${convertFileSrc(clip.thumbnailPath)}${query(clip)}`;
}

/** The clip's video; `extra` is appended to the version (the Player counts its remixes). */
export function clipVideoUrl(clip: Pick<Clip, "path"> & Version, extra?: number): string {
  return `${convertFileSrc(clip.path)}${query(clip, extra)}`;
}
