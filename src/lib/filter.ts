// Pure filtering and sorting of clips.

import type { Clip } from "../types";

export type SortKey = "date" | "name" | "duration";

export interface Query {
  gameId: string | null;
  tags: string[];
  text: string;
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

/** Clips of `q.gameId` (any game when null) that carry every tag in `q.tags` and whose name
 *  contains `q.text`, sorted by `q.sort`. Tags and text match case-insensitively. */
export function applyQuery(clips: Clip[], q: Query): Clip[] {
  const text = q.text.trim().toLocaleLowerCase();
  const tags = q.tags.map((t) => t.toLocaleLowerCase());
  const compare = COMPARE[q.sort];
  const direction = q.ascending ? 1 : -1;

  return clips
    .filter((c) => q.gameId === null || c.gameId === q.gameId)
    .filter((c) => {
      const own = c.tags.map((t) => t.toLocaleLowerCase());
      return tags.every((t) => own.includes(t));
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
