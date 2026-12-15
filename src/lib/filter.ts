// Pure filtering and sorting of clips.

import type { Clip } from "../types";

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

const byName = (a: Clip, b: Clip) =>
  a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });

const COMPARE: Record<SortKey, (a: Clip, b: Clip) => number> = {
  date: (a, b) => a.createdAt - b.createdAt,
  name: byName,
  duration: (a, b) => a.durationMs - b.durationMs,
};

/** Clips of `q.gameId` (any game when null), only favourites with `q.favourites`, that carry every tag in `q.tags` (and, with
 *  `q.tagText`, a tag containing it) and whose name contains `q.text`, sorted by `q.sort`.
 *  Tags and text match case-insensitively. */
export function applyQuery(clips: Clip[], q: Query): Clip[] {
  const text = q.text.trim().toLocaleLowerCase();
  const tags = q.tags.map((t) => t.toLocaleLowerCase());
  const tagText = (q.tagText ?? "").trim().toLocaleLowerCase();
  const compare = COMPARE[q.sort];
  const direction = q.ascending ? 1 : -1;

  return clips
    .filter((c) => q.gameId === null || c.gameId === q.gameId)
    .filter((c) => !q.favourites || c.favourite)
    .filter((c) => {
      const own = c.tags.map((t) => t.toLocaleLowerCase());
      return tags.every((t) => own.includes(t)) && (!tagText || own.some((t) => t.includes(tagText)));
    })
    .filter((c) => c.name.toLocaleLowerCase().includes(text))
    .sort((a, b) => direction * compare(a, b) || a.id - b.id);
}

/** Milliseconds as minutes:seconds, rounded to the nearest second: 65000 -> "1:05". */
export function formatDuration(ms: number): string {
  const total = Number.isFinite(ms) && ms > 0 ? Math.round(ms / 1000) : 0;
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}
