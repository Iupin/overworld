// The library's multi-select: which clips are selected and the anchor of a Shift range, and
// what the batch delete's confirmation says (its result: `deleteResult`). Pure.
//
// The rule: only clips the grid shows can be selected. When the filter, the game or the sort's
// favourites switch hides a selected clip, it leaves the selection (a later filter change does
// not bring it back), and a clip that leaves the library (deleted elsewhere, a rescan) too. So
// Delete only ever deletes clips the user can see.

export interface Selection {
  ids: ReadonlySet<number>;
  /** The last clip toggled: a Shift range starts there. */
  anchor: number | null;
}

export const NO_SELECTION: Selection = { ids: new Set(), anchor: null };

/** Ctrl+click (or the checkbox): `id` in or out; it becomes the anchor. */
export function toggle(sel: Selection, id: number): Selection {
  const ids = new Set(sel.ids);
  if (!ids.delete(id)) ids.add(id);
  return { ids, anchor: id };
}

/** Shift+click: every clip from the anchor to `id` in the shown order is selected (added to
 *  what is selected); the anchor stays. Without an anchor still shown it is a toggle. */
export function selectRange(sel: Selection, id: number, shown: readonly number[]): Selection {
  const from = sel.anchor === null ? -1 : shown.indexOf(sel.anchor);
  const to = shown.indexOf(id);
  if (from < 0 || to < 0) return toggle(sel, id);
  const [lo, hi] = from <= to ? [from, to] : [to, from];
  return { ids: new Set([...sel.ids, ...shown.slice(lo, hi + 1)]), anchor: sel.anchor };
}

/** Ctrl+A / "Select all": everything shown. */
export function selectAll(shown: readonly number[]): Selection {
  return { ids: new Set(shown), anchor: null };
}

/** The selection with only the clips still shown (see the rule above); the same object when
 *  nothing changes. */
export function keepShown(sel: Selection, shown: readonly number[]): Selection {
  const visible = new Set(shown);
  const anchorGone = sel.anchor !== null && !visible.has(sel.anchor);
  if (!anchorGone && [...sel.ids].every((id) => visible.has(id))) return sel;
  return { ids: new Set([...sel.ids].filter((id) => visible.has(id))), anchor: anchorGone ? null : sel.anchor };
}

/** The delete confirmation: its title and, if favourites are among them, the warning. */
export function deletePrompt(selected: number, favourites: number): { title: string; warning: string | null } {
  return {
    title: selected === 1 ? "Delete 1 clip?" : `Delete ${selected} clips?`,
    warning:
      favourites === 0
        ? null
        : selected === 1
          ? "This clip is a favourite."
          : favourites === selected
            ? `All ${selected} are favourites.`
            : `${favourites} of these ${favourites === 1 ? "is a favourite" : "are favourites"}.`,
  };
}
