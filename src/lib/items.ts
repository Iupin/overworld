// The library's items: clips and screenshots in one list. Each is keyed by its kind and id
// ("clip:3", "screenshot:3"; the two tables' ids overlap). Filtering by the switch, the game,
// text, tags and favourites, and sorting both kinds together. Pure.

import type { Clip, Screenshot } from "../types";
import type { Query } from "./filter";

export type ItemKind = "clip" | "screenshot";

/** The switch above the library: videos only (left), everything (middle), screenshots only (right). */
export type MediaFilter = "videos" | "all" | "screenshots";

/** "clip:3" | "screenshot:3". */
export type ItemKey = string;

export type Item =
  | { kind: "clip"; key: ItemKey; data: Clip }
  | { kind: "screenshot"; key: ItemKey; data: Screenshot };

export const itemKey = (kind: ItemKind, id: number): ItemKey => `${kind}:${id}`;

export function parseItemKey(key: ItemKey): { kind: ItemKind; id: number } {
  const at = key.indexOf(":");
  return { kind: key.slice(0, at) as ItemKind, id: Number(key.slice(at + 1)) };
}

export const clipItem = (clip: Clip): Item => ({ kind: "clip", key: itemKey("clip", clip.id), data: clip });
export const screenshotItem = (shot: Screenshot): Item => ({ kind: "screenshot", key: itemKey("screenshot", shot.id), data: shot });

export interface ItemQuery extends Query {
  show: MediaFilter;
}

/** Whether a tag filter is in use (chosen tags, or text typed in the tag field). Screenshots
 *  have no tags: they are hidden meanwhile. */
export const tagFilterActive = (q: Pick<Query, "tags" | "tagText">) => q.tags.length > 0 || (q.tagText ?? "").trim() !== "";

const byName = (a: Item, b: Item) => a.data.name.localeCompare(b.data.name, undefined, { numeric: true, sensitivity: "base" });
// Same place: a clip before a screenshot, then by id (the same order every time).
const tieBreak = (a: Item, b: Item) => (a.kind === b.kind ? a.data.id - b.data.id : a.kind === "clip" ? -1 : 1);

function compare(q: Pick<Query, "sort" | "ascending">): (a: Item, b: Item) => number {
  const direction = q.ascending ? 1 : -1;
  switch (q.sort) {
    case "name":
      return (a, b) => direction * byName(a, b) || tieBreak(a, b);
    case "duration":
      // Screenshots have no length: after the clips either way, newest first among them.
      return (a, b) => {
        if (a.kind === "clip" && b.kind === "clip") return direction * (a.data.durationMs - b.data.durationMs) || tieBreak(a, b);
        if (a.kind !== b.kind) return a.kind === "clip" ? -1 : 1;
        return b.data.createdAt - a.data.createdAt || tieBreak(a, b);
      };
    default:
      return (a, b) => direction * (a.data.createdAt - b.data.createdAt) || tieBreak(a, b);
  }
}

/** The items the library shows for `q`: of the switch's kinds, of `q.gameId` (any game when
 *  null), only favourites with `q.favourites`, clips carrying every tag in `q.tags` (and, with
 *  `q.tagText`, a tag containing it; screenshots are hidden while a tag filter is in use), and
 *  whose name contains `q.text`; sorted by `q.sort`. Tags and text match case-insensitively. */
export function applyItemQuery(items: readonly Item[], q: ItemQuery): Item[] {
  const text = q.text.trim().toLocaleLowerCase();
  const tags = q.tags.map((t) => t.toLocaleLowerCase());
  const tagText = (q.tagText ?? "").trim().toLocaleLowerCase();
  const byTags = tagFilterActive(q);
  return items
    .filter((i) => (i.kind === "clip" ? q.show !== "screenshots" : q.show !== "videos"))
    .filter((i) => q.gameId === null || i.data.gameId === q.gameId)
    .filter((i) => !q.favourites || i.data.favourite)
    .filter((i) => {
      if (!byTags) return true;
      if (i.kind !== "clip") return false;
      const own = i.data.tags.map((t) => t.toLocaleLowerCase());
      return tags.every((t) => own.includes(t)) && (!tagText || own.some((t) => t.includes(tagText)));
    })
    .filter((i) => i.data.name.toLocaleLowerCase().includes(text))
    .sort(compare(q));
}

/** How many screenshots the tag filter alone hides (they would be shown without it). */
export function hiddenByTagFilter(items: readonly Item[], q: ItemQuery): number {
  if (!tagFilterActive(q) || q.show === "videos") return 0;
  return applyItemQuery(items, { ...q, tags: [], tagText: "" }).filter((i) => i.kind === "screenshot").length;
}

export function kindCounts(items: readonly Item[]): { clips: number; screenshots: number } {
  const clips = items.filter((i) => i.kind === "clip").length;
  return { clips, screenshots: items.length - clips };
}

export const clipsText = (n: number) => `${n} ${n === 1 ? "clip" : "clips"}`;
export const screenshotsText = (n: number) => `${n} ${n === 1 ? "screenshot" : "screenshots"}`;

/** "12 clips · 5 screenshots": a kind with none is left out. With none of either, 0 of what
 *  `show` asks for ("0 clips" for videos, the default). */
export function countText(clips: number, screenshots: number, show: MediaFilter = "videos", separator = " · "): string {
  const parts = [clips > 0 && clipsText(clips), screenshots > 0 && screenshotsText(screenshots)].filter(Boolean);
  if (parts.length > 0) return parts.join(separator);
  if (show === "screenshots") return screenshotsText(0);
  if (show === "all") return [clipsText(0), screenshotsText(0)].join(separator);
  return clipsText(0);
}
