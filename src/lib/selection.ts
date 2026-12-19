// The library's multi-select: which clips are selected and the anchor of a Shift range, and
// what the batch delete's confirmation says (its result: `deleteResult`). Pure.
//
// The rule: only clips the grid shows can be selected. When the filter, the game or the sort's
// favourites switch hides a selected clip, it leaves the selection (a later filter change does
// not bring it back), and a clip that leaves the library (deleted elsewhere, a rescan) too. So
// Delete only ever deletes clips the user can see.

import { countText } from "./items";

// Keyed by clip id, or by item key in the library, where clips and screenshots are selected
// together ("clip:3", "screenshot:3": see `lib/items`).
export interface Selection<K = number> {
  ids: ReadonlySet<K>;
  /** The last item toggled: a Shift range starts there. */
  anchor: K | null;
}

export const NO_SELECTION: Selection<never> = { ids: new Set(), anchor: null };

/** Ctrl+click (or the checkbox): `id` in or out; it becomes the anchor. */
export function toggle(sel: Selection<number>, id: number): Selection<number>;
export function toggle(sel: Selection<string>, id: string): Selection<string>;
export function toggle<K>(sel: Selection<K>, id: K): Selection<K> {
  return toggleKey(sel, id);
}
function toggleKey<K>(sel: Selection<K>, id: K): Selection<K> {
  const ids = new Set(sel.ids);
  if (!ids.delete(id)) ids.add(id);
  return { ids, anchor: id };
}

/** Shift+click: every clip from the anchor to `id` in the shown order is selected (added to
 *  what is selected); the anchor stays. Without an anchor still shown it is a toggle. */
export function selectRange(sel: Selection<number>, id: number, shown: readonly number[]): Selection<number>;
export function selectRange(sel: Selection<string>, id: string, shown: readonly string[]): Selection<string>;
export function selectRange<K>(sel: Selection<K>, id: K, shown: readonly K[]): Selection<K> {
  const from = sel.anchor === null ? -1 : shown.indexOf(sel.anchor);
  const to = shown.indexOf(id);
  if (from < 0 || to < 0) return toggleKey(sel, id);
  const [lo, hi] = from <= to ? [from, to] : [to, from];
  return { ids: new Set([...sel.ids, ...shown.slice(lo, hi + 1)]), anchor: sel.anchor };
}

/** Ctrl+A / "Select all": everything shown. */
export function selectAll(shown: readonly number[]): Selection<number>;
export function selectAll(shown: readonly string[]): Selection<string>;
export function selectAll<K>(shown: readonly K[]): Selection<K> {
  return { ids: new Set(shown), anchor: null };
}

/** The selection with only the clips still shown (see the rule above); the same object when
 *  nothing changes. */
export function keepShown(sel: Selection<number>, shown: readonly number[]): Selection<number>;
export function keepShown(sel: Selection<string>, shown: readonly string[]): Selection<string>;
export function keepShown<K>(sel: Selection<K>, shown: readonly K[]): Selection<K> {
  const visible = new Set(shown);
  const anchorGone = sel.anchor !== null && !visible.has(sel.anchor);
  if (!anchorGone && [...sel.ids].every((id) => visible.has(id))) return sel;
  return { ids: new Set([...sel.ids].filter((id) => visible.has(id))), anchor: anchorGone ? null : sel.anchor };
}

/** The delete confirmation: its title and, if favourites are among them, the warning.
 *  `selected` items, `favourites` of them favourites, `screenshots` of them screenshots. */
export function deletePrompt(
  selected: number,
  favourites: number,
  screenshots = 0,
): { title: string; warning: string | null } {
  const clips = selected - screenshots;
  return {
    title: `Delete ${countText(clips, screenshots, screenshots > 0 ? "screenshots" : "videos", " and ")}?`,
    warning:
      favourites === 0
        ? null
        : selected === 1
          ? screenshots === 1
            ? "This screenshot is a favourite."
            : "This clip is a favourite."
          : favourites === selected
            ? `All ${selected} are favourites.`
            : `${favourites} of these ${favourites === 1 ? "is a favourite" : "are favourites"}.`,
  };
}
