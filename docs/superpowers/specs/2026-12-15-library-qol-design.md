# Library quality-of-life: month sections, favourites, multi-select, delete all, game order — design

Owner's request (2026-12-15) and decisions.

## 1. Month sections

- With the sort "Newest" or "Oldest", the library grid is divided by the month a clip was made
  (the clip's created time, local time): a heading per month ("December 2026") with the number
  of clips shown in it, in the sort's direction. Months with no clip after filtering are not
  shown. With any other sort (name, duration) the grid is flat as today.
- Headings are real headings for assistive technology; keyboard movement through the grid and
  hover previews work as today across sections. Large libraries stay smooth (no regression in
  the grid's rendering cost).

## 2. Favourites

- A clip can be a favourite (stored in the library database; survives rescans, moves, trim,
  remix, normalisation; imported clips can be favourites too).
- A star button in the top-right corner of the clip thumbnail: shown only while the pointer is
  over the card (or the card has keyboard focus). A favourite clip additionally shows a small
  filled star at all times. Clicking the star toggles it without opening the clip.
- The same star in the top-right corner of the playing video in the preview.
- A "Favourites" toggle beside the sort box filters the grid to favourites.
- Context menu of a clip: "Add to favourites" / "Remove from favourites".

## 3. Multi-select and delete

- A checkbox in the top-left corner of a thumbnail on hover (always shown while a selection
  exists). Ctrl+click toggles a clip, Shift+click selects the range from the last toggled clip
  in the shown order; Escape clears; Ctrl+A selects everything shown.
- While clips are selected a bar shows "N selected" with **Delete**, **Select all** (everything
  shown) and **Clear**. Plain click on a card while a selection exists toggles it instead of
  opening the clip.
- Delete asks once ("Delete 12 clips?"). If the selection contains favourites, the dialog shows
  a highlighted warning ("3 of these are favourites") — they are deleted too when confirmed.
- Deleting moves the files to the Recycle Bin, exactly as a single delete does. A clip that
  cannot be deleted (in use, being normalised/trimmed/exported) is skipped and reported:
  "Deleted 10 of 12 clips" with the reason; nothing is half-deleted. The existing gates
  (library move/rescan, Medal import, loudness jobs) are respected.

## 4. Delete all clips of a game

- Right-click a game icon in the sidebar → "Delete all clips…". The confirmation names the game
  and the counts. **Favourites are kept**: "Delete 12 clips of <game>? 3 favourites are kept."
  If every clip is a favourite, the action says so and deletes nothing.
- Same deletion rules and reporting as section 3. Screenshots are not touched. A game left
  with no clips disappears from the sidebar as it does today. Not offered on "All clips".

## 5. Game order in the sidebar

- Game icons can be dragged up or down; the order is stored and kept across restarts. The
  context menu has "Move up" / "Move down" (also the keyboard route). "All clips" stays at the
  top. A game seen for the first time goes to the bottom. Until the user reorders anything the
  order is today's.

## Approaches

Favourite as a column on the clip and the order as a position on the game (chosen: one
migration, simple queries) rather than a reserved tag or a settings-file list (tags are
user-visible; a settings list drifts from the database). Batch deletion is one backend command
returning per-clip outcomes (chosen) rather than N single deletes from the UI (no single
report, many refreshes).

## Non-goals

Bulk tagging/moving, favourites for screenshots, undo beyond the Recycle Bin, sorting by
favourite.
