# Screenshots in the library, and a videos / all / screenshots switch

Date: 2026-12-19. Target release: 1.4.0.

## Intent

Screenshots are saved as PNG files under `<clips folder>\<game>\Screenshots\` but are invisible
in the app. They become library items shown under their game, next to clips. A three-position
switch at the top of the library chooses what is shown: videos only (left), everything
(middle, the default), screenshots only (right).

## Owner decisions

- The switch has three states, left / middle / right; middle is the default.
- A video icon sits left of the switch and a camera icon right of it; the control must make
  clear that it has three positions.
- A click moves the switch to the position nearest the pointer; it never cycles.
- "Delete all" on a game in the sidebar deletes its screenshots as well as its clips.

## Approaches

1. **A `screenshots` table of their own (chosen).** Everything that iterates over clips
   (normalisation, thumbnails backfill, trim, editor, Medal import, track handling) stays
   untouched; the frontend merges two lists.
2. A `kind` column on `clips`. One list, but every clip query and every video-only feature
   needs a guard, and a miss means ffmpeg run on a PNG.
3. No database, list the folders on demand. No place for favourites or names that survive a
   folder move.

## Backend

Schema 5 (one migration, `SCHEMA_V5`):

```sql
CREATE TABLE screenshots (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  game_id INTEGER NOT NULL REFERENCES games(id),
  name TEXT NOT NULL,
  created_at INTEGER NOT NULL,      -- unix seconds
  size_bytes INTEGER NOT NULL,
  width INTEGER NOT NULL DEFAULT 0,
  height INTEGER NOT NULL DEFAULT 0,
  thumbnail_path TEXT,
  favourite INTEGER NOT NULL DEFAULT 0
);
```

- **Saving** a screenshot adds its row (game row created when missing), then emits the
  existing `screenshot-saved` and also `library-changed`.
- **Rescan** (start, window focus, manual): adds `*.png` directly inside
  `<game folder>\Screenshots\` that have no row (`created_at` from the file name's timestamp
  when it parses, otherwise the file's modified time; `name` = file stem), and removes rows
  whose file is gone. Existing screenshots on disk are therefore imported at the first start.
  Rows are repointed by a clips-folder move the same way clip rows are.
- **Thumbnails**: a small JPEG per screenshot in the thumbs folder (distinct file names from
  clip thumbnails), made after the row exists and never in the way of the screenshot's own
  feedback; missing ones are made by the existing backfill round. A card must never have to
  load the full PNG.
- **A game with only screenshots** is listed. `GameCount` gains `screenshots` (count).

Commands (names and shapes are the contract with the frontend; camelCase over the wire):

| Command | Arguments | Returns |
|---|---|---|
| `list_screenshots` | – | `Screenshot[]`, newest first |
| `rename_screenshot` | `id`, `name` | `Screenshot` (renames the file like `rename_clip` does, same validation and collision rules) |
| `set_screenshot_favourite` | `id`, `favourite` | `Screenshot` |
| `delete_screenshots` | `ids` | the same result type as `delete_clips` (per-item outcomes; Recycle Bin; thumbnail removed) |
| `delete_game_clips` | `gameId`, `ids`, **`screenshotIds`** (new) | as today plus the screenshots' outcomes; both id lists are upper bounds intersected with the game in the backend; favourites of both kinds are kept by the backend |
| `copy_screenshot` | `id` | – ; puts the image on the clipboard as a bitmap |
| `list_games` | – | `GameCount[]` with `screenshots` |

`Screenshot`: `id`, `path`, `gameId`, `gameName`, `name`, `createdAt`, `sizeBytes`, `width`,
`height`, `thumbnailPath` (nullable), `favourite`.

The result type of the delete commands must let the frontend tell a clip outcome from a
screenshot outcome (ids of the two tables overlap).

Events: `library-changed` after any change to screenshot rows. No new event names.

## Frontend

- **Switch** (`MediaSwitch`): a track with three marked stops and a knob; video icon left,
  camera icon right (new inline SVG icons). A click on the track goes to the stop nearest the
  pointer; a click on an icon goes to that end; the knob can be dragged and snaps; Left/Right
  move it, Home/End jump. `role="radiogroup"` semantics with the three options named
  "Videos", "All", "Screenshots"; a tooltip per stop. State lives in the library view and is
  the middle after every app start.
- **Items**: the library works on one list of items, `{ kind: 'clip' | 'screenshot', … }`,
  keyed by kind + id. Filter by switch, game, text and favourites; sort by date and name work
  on both; the duration sort puts screenshots last. Month sections, selection (Ctrl/Shift
  click, Ctrl+A, Delete) and the counts cover both kinds. While a tag filter is active
  screenshots are hidden (screenshots have no tags in this version).
- **Screenshot card**: thumbnail, name, date, a camera badge where a clip shows its duration,
  the favourite star (hover) and the selection checkbox as on clips. Menu: Open, Rename,
  Favourite, Copy image, Show in folder, Delete. No video-only actions.
- **Viewer**: opening a screenshot shows it large (fit to the window, the full PNG through the
  asset protocol) in the same place the player opens, with the star, name, Copy image, Show
  in folder, Delete, and the same previous/next arrows and Left/Right keys. Previous/next
  walk the shown order across both kinds: the player hands over to the viewer and back.
- **Heading and counts**: "12 clips · 5 screenshots" (a kind with zero is left out); empty
  states for each switch position.
- **Sidebar**: games with only screenshots appear; the count label covers both kinds; the
  menu item reads "Delete all…" and its confirmation names both counts and says favourites
  are kept. Total = clips + screenshots.
- **Deleting a selection** with both kinds calls `delete_clips` and `delete_screenshots` and
  shows one merged summary; the favourites warning counts both kinds.
- The "Screenshot saved" toast stays; its action may open the screenshot in the library.

## Non-goals

Tags on screenshots; editing or cropping; other formats than PNG; remembering the switch
between app starts; changing where screenshots are saved.

## Left to the builders

How thumbnails are produced (image decoding in Rust or ffmpeg), the clipboard mechanism, the
exact look of the switch within the existing style, internal type and module names.
