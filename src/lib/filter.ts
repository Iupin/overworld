// Pure filtering and sorting of clips.

import type { Clip } from "../types";
import { applyItemQuery, clipItem } from "./items";

export type SortKey = "date" | "name" | "duration";

export interface Query {
  gameId: string | null;
  tags: string[];
  text: string;
  /** Text typed in the tag filter, not yet a tag: clips with a tag containing it. */
  tagText?: string;
  /** Only favourite clips. */
  favourites?: boolean;
  sort: SortKey;
  ascending: boolean;
}

/** Clips of `q.gameId` (any game when null), only favourites with `q.favourites`, that carry every tag in `q.tags` (and, with
 *  `q.tagText`, a tag containing it) and whose name contains `q.text`, sorted by `q.sort`.
 *  Tags and text match case-insensitively. (The library's items of both kinds: `applyItemQuery`.) */
export function applyQuery(clips: Clip[], q: Query): Clip[] {
  return applyItemQuery(clips.map(clipItem), { ...q, show: "videos" }).map((i) => i.data as Clip);
}

/** Milliseconds as minutes:seconds, rounded to the nearest second: 65000 -> "1:05". */
export function formatDuration(ms: number): string {
  const total = Number.isFinite(ms) && ms > 0 ? Math.round(ms / 1000) : 0;
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}
