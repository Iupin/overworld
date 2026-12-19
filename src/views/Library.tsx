// Clip library: grid of clips and screenshots (`lib/items`) filtered by the switch above it
// (videos / all / screenshots), the rail's game, tags, text and favourites, sorted (by month
// sections for the date sorts); plays a clip in the Player and shows a screenshot in the
// ScreenshotViewer, whose previous / next arrows follow the grid's order across both kinds.
// Several items can be selected (see `lib/selection`, keyed by kind and id) and deleted at
// once. Reloads on clip-saved / library-changed and rescans the folder on window focus.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  getSettings,
  listClips,
  listScreenshots,
  listTags,
  onClipLoudness,
  onClipSaved,
  onLibraryChanged,
  rescanLibrary,
  setOpenClip,
} from "../api";
import ClipCard from "../components/ClipCard";
import DeleteClipsDialog from "../components/DeleteClipsDialog";
import { FullscreenHost } from "../components/FullscreenHost";
import { CameraIcon, CloseIcon, LibraryIcon, SearchIcon, StarIcon, TagIcon, TrashIcon } from "../components/Icons";
import MediaSwitch from "../components/MediaSwitch";
import Player from "../components/Player";
import ScreenshotCard from "../components/ScreenshotCard";
import ScreenshotViewer from "../components/ScreenshotViewer";
import Editor from "../editor/Editor";
import { announce } from "../components/LiveRegion";
import TagEditor from "../components/TagEditor";
import ToastHost, { showToast } from "../components/ToastHost";
import { errorMessage } from "../lib/errors";
import { hotkeyLabel } from "../lib/hotkeys";
import { deleteSummary } from "../lib/deleteResult";
import type { ItemDeleteOutcome } from "../lib/deleteOutcomes";
import type { SortKey } from "../lib/filter";
import {
  applyItemQuery,
  clipItem,
  countText,
  hiddenByTagFilter,
  itemKey,
  kindCounts,
  parseItemKey,
  screenshotItem,
  screenshotsText,
  tagFilterActive,
  type Item,
  type ItemKey,
  type MediaFilter,
} from "../lib/items";
import { keepListening } from "../lib/listeners";
import { trackLoudness, waitNoticeDue } from "../lib/loudness";
import { monthSections } from "../lib/sections";
import { keepShown, NO_SELECTION, selectAll, selectRange, toggle, type Selection } from "../lib/selection";
import type { Clip, Screenshot } from "../types";

interface Props {
  /** The game selected in the rail; null = everything. */
  gameId: string | null;
  /** Called when clips may have come or gone (a delete, or a rescan on window focus), so
   *  the game rail can reload its counts at once. (The backend also emits `library-changed`
   *  for these, which this view and the rail both listen to; this keeps the rail in step
   *  even if that event is missed.) */
  onLibraryMutated?: () => void;
  /** A screenshot to open in the viewer, by its file (the "Screenshot saved" toast's Open).
   *  `seq` tells requests apart; `onOpenScreenshotDone` is called once, with how it ended:
   *  opened, missing (not in the first list loaded after asking again) or busy (another item
   *  is open; it is not replaced). */
  openScreenshot?: { path: string; seq: number } | null;
  onOpenScreenshotDone?: (outcome: "opened" | "missing" | "busy") => void;
}

const SORTS: { label: string; sort: SortKey; ascending: boolean }[] = [
  { label: "Newest", sort: "date", ascending: false },
  { label: "Oldest", sort: "date", ascending: true },
  { label: "Name (A–Z)", sort: "name", ascending: true },
  { label: "Name (Z–A)", sort: "name", ascending: false },
  { label: "Longest", sort: "duration", ascending: false },
  { label: "Shortest", sort: "duration", ascending: true },
];

/** Whether keys belong to the focused element (Ctrl+A selects its text, Escape is its own). A
 *  checkbox (a card's selection box) has no text: the keys stay the Library's. */
const isTypingTarget = (target: EventTarget | null) =>
  target instanceof Element &&
  target.closest("input:not([type=checkbox]), textarea, select, [contenteditable=''], [contenteditable='true']") !== null;

const upsert = <T extends { id: number }>(list: T[], item: T) =>
  list.some((c) => c.id === item.id) ? list.map((c) => (c.id === item.id ? item : c)) : [item, ...list];

const clipKey = (id: number) => itemKey("clip", id);
const shotKey = (id: number) => itemKey("screenshot", id);

/** What the previous / next arrows are called: the kind of item they go to. */
const arrowLabel = (key: ItemKey | undefined, direction: "Previous" | "Next") =>
  key === undefined ? undefined : `${direction} ${parseItemKey(key).kind === "clip" ? "clip" : "screenshot"}`;

export default function Library({ gameId, onLibraryMutated, openScreenshot = null, onOpenScreenshotDone }: Props) {
  const [clips, setClips] = useState<Clip[] | null>(null);
  const clipsRef = useRef(clips);
  clipsRef.current = clips;
  // Screenshots: shown once loaded (the clips do not wait for them).
  const [shots, setShots] = useState<Screenshot[] | null>(null);
  const [shotsError, setShotsError] = useState<string | null>(null);
  const [screenshotHotkey, setScreenshotHotkey] = useState<string | null>(null);
  // How many loads of each list have landed: a list that came from a load (not from a local
  // change such as a hotkey save's upsert) is what tells that an item left the library.
  const [clipLoads, setClipLoads] = useState(0);
  const [shotLoads, setShotLoads] = useState(0);
  // The switch: what kinds are shown. The middle (everything) after every start.
  const [show, setShow] = useState<MediaFilter>("all");
  const [allTags, setAllTags] = useState<string[]>([]);
  const [hotkey, setHotkey] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [filterTags, setFilterTags] = useState<string[]>([]);
  // Text typed in the tag filter, applied live before it becomes a tag.
  const [tagText, setTagText] = useState("");
  const [sortIndex, setSortIndex] = useState(0);
  const [favouritesOnly, setFavouritesOnly] = useState(false);
  const [selection, setSelection] = useState<Selection<ItemKey>>(NO_SELECTION);
  // The selection's delete question: the items it asks about, fixed when it opens (a later
  // reload, such as the batch's own library-changed, does not change or close it).
  const [confirmingDelete, setConfirmingDelete] = useState<{ ids: number[]; screenshotIds: number[]; favourites: number } | null>(
    null,
  );
  // The item open in the Player (a clip) or the ScreenshotViewer (a screenshot).
  const [openKey, setOpenKey] = useState<ItemKey | null>(null);
  const opened = openKey === null ? null : parseItemKey(openKey);
  const playingId = opened?.kind === "clip" ? opened.id : null;
  const viewingId = opened?.kind === "screenshot" ? opened.id : null;
  const setPlayingId = useCallback((id: number | null) => setOpenKey(id === null ? null : clipKey(id)), []);
  // The Player was reached with its previous / next arrow (or key).
  const [arrivedBy, setArrivedBy] = useState<"previous" | "next" | undefined>(undefined);
  // The playing clip is open in the Editor (in place of the Player; Back returns to it).
  const [editing, setEditing] = useState(false);
  // Shown in the Player after the Editor closed with its changes kept as a draft.
  const [draftNotice, setDraftNotice] = useState<string | null>(null);

  // Only the latest load applies. Clips saved while a load is in flight may be missing from
  // its result, so they are kept until a load that started after them has landed.
  const loadSeq = useRef(0);
  const savedDuringLoad = useRef<{ seq: number; clip: Clip }[]>([]);
  const onMutatedRef = useRef(onLibraryMutated);
  onMutatedRef.current = onLibraryMutated;

  const load = useCallback((fetch: () => Promise<Clip[]>, after?: () => void) => {
    const seq = ++loadSeq.current;
    fetch()
      .then((list) => {
        if (seq !== loadSeq.current) return;
        const missed = savedDuringLoad.current
          .filter((s) => s.seq >= seq && !list.some((c) => c.id === s.clip.id))
          .map((s) => s.clip);
        savedDuringLoad.current = [];
        setClips([...missed, ...list]);
        setClipLoads((n) => n + 1);
        setLoadError(null);
        after?.();
      })
      .catch((e) => seq === loadSeq.current && setLoadError(errorMessage(e)));
  }, []);

  const shotsSeq = useRef(0);
  const loadShots = useCallback(() => {
    const seq = ++shotsSeq.current;
    listScreenshots()
      .then((list) => {
        if (seq !== shotsSeq.current) return;
        setShots(list);
        setShotLoads((n) => n + 1);
        setShotsError(null);
      })
      .catch((e) => seq === shotsSeq.current && setShotsError(errorMessage(e)));
  }, []);

  const loadTags = useCallback(() => {
    listTags()
      .then(setAllTags)
      // Autocomplete is a convenience; without it tags can still be typed.
      .catch(() => {});
  }, []);

  useEffect(() => {
    let cancelled = false;
    load(listClips);
    loadShots();
    loadTags();
    getSettings()
      .then((s) => {
        if (cancelled) return;
        setHotkey(s.hotkey);
        setScreenshotHotkey(s.screenshotHotkey ?? null);
      })
      .catch(() => {});

    const stopListening = keepListening([
      onClipSaved((clip) => {
        savedDuringLoad.current.push({ seq: loadSeq.current, clip });
        setClips((cs) => upsert(cs ?? [], clip));
      }),
      onLibraryChanged(() => {
        load(listClips);
        loadShots();
        loadTags();
      }),
    ]);
    // The rescan also finds screenshots added or removed outside the app.
    const onFocus = () =>
      load(rescanLibrary, () => {
        loadShots();
        onMutatedRef.current?.();
      });
    window.addEventListener("focus", onFocus);

    return () => {
      cancelled = true;
      loadSeq.current++;
      shotsSeq.current++;
      window.removeEventListener("focus", onFocus);
      stopListening();
    };
  }, [load, loadShots, loadTags]);

  const { sort, ascending } = SORTS[sortIndex];
  // Every item of the library (null until the clips are loaded).
  const items = useMemo<Item[] | null>(
    () => (clips ? [...clips.map(clipItem), ...(shots ?? []).map(screenshotItem)] : null),
    [clips, shots],
  );
  const query = useMemo(
    () => ({ gameId, tags: filterTags, tagText, text, sort, ascending, favourites: favouritesOnly, show }),
    [gameId, filterTags, tagText, text, sort, ascending, favouritesOnly, show],
  );
  const shown = useMemo(() => (items ? applyItemQuery(items, query) : []), [items, query]);
  const shownIds = useMemo(() => shown.map((i) => i.key), [shown]);
  const sections = useMemo(() => (sort === "date" ? monthSections(shown, (i) => i.data.createdAt) : null), [shown, sort]);
  const playing = playingId === null ? null : (clips?.find((c) => c.id === playingId) ?? null);
  const viewing = viewingId === null ? null : (shots?.find((s) => s.id === viewingId) ?? null);

  // Only items the grid shows stay selected (see `lib/selection`).
  useEffect(() => setSelection((sel) => keepShown(sel, shownIds)), [shownIds]);
  const selected = selection.ids;
  const selecting = selected.size > 0;
  const shownIdsRef = useRef(shownIds);
  shownIdsRef.current = shownIds;
  const onSelectKey = useCallback((key: ItemKey, how: "toggle" | "range") => {
    setSelection((sel) => (how === "range" ? selectRange(sel, key, shownIdsRef.current) : toggle(sel, key)));
  }, []);
  // The cards give their own id; the same callbacks for every card (they are memoised).
  const onSelectClip = useCallback((id: number, how: "toggle" | "range") => onSelectKey(clipKey(id), how), [onSelectKey]);
  const onSelectShot = useCallback((id: number, how: "toggle" | "range") => onSelectKey(shotKey(id), how), [onSelectKey]);
  const clearSelection = useCallback(() => setSelection(NO_SELECTION), []);
  // The count is said through the page's live region (always there), not by the bar, which
  // comes with its text.
  const saidCount = useRef(0);
  useEffect(() => {
    if (selected.size === saidCount.current) return;
    saidCount.current = selected.size;
    announce(selected.size === 0 ? "Selection cleared" : `${selected.size} selected`);
  }, [selected.size]);
  // Delete (the bar's button, or the key on a card): asks about the items selected and shown now.
  const shownRef = useRef(shown);
  shownRef.current = shown;
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const askDeleteSelection = useCallback(() => {
    const these = shownRef.current.filter((i) => selectedRef.current.has(i.key));
    if (these.length === 0) return;
    setConfirmingDelete({
      ids: these.filter((i) => i.kind === "clip").map((i) => i.data.id),
      screenshotIds: these.filter((i) => i.kind === "screenshot").map((i) => i.data.id),
      favourites: these.filter((i) => i.data.favourite).length,
    });
  }, []);

  // Ctrl+A selects everything shown, Escape clears: not while typing in a field, nor while the
  // Player, the viewer, the Editor, a menu or a dialog has the keys.
  const keysFree = openKey === null && confirmingDelete === null;
  useEffect(() => {
    if (!keysFree) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || isTypingTarget(e.target)) return;
      if (document.querySelector("[role=menu], [role=dialog], [role=alertdialog]")) return;
      if (e.key === "a" && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        setSelection(selectAll(shownIdsRef.current));
      } else if (e.key === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        setSelection((sel) => (sel.ids.size > 0 ? NO_SELECTION : sel));
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [keysFree]);

  // The Player's and the viewer's previous / next: the neighbours in the shown order, of either
  // kind. When the open item is no longer shown (deleted, filtered out, un-starred under the
  // favourites filter) they are taken from the place it had: the item before it, and the one
  // that took its place.
  const lastPlace = useRef(-1);
  const place = openKey === null ? -1 : shownIds.indexOf(openKey);
  if (place >= 0) lastPlace.current = place;
  else if (openKey === null) lastPlace.current = -1;
  const formerPlace = Math.min(lastPlace.current, shownIds.length);
  const previousKey = place >= 0 ? shownIds[place - 1] : formerPlace > 0 ? shownIds[formerPlace - 1] : undefined;
  const nextKey = place >= 0 ? shownIds[place + 1] : formerPlace >= 0 ? shownIds[formerPlace] : undefined;

  // Clip loudness normalisation: which clips are queued (cards and the Player show it), and a
  // failure or a wait (with its reason) the user asked for from a card's menu as a toast (the
  // Player shows its own).
  const playingRef = useRef(playingId);
  playingRef.current = playingId;
  // A clip's wait is told once, not at every retry (see `waitNoticeDue`).
  const waitTold = useRef(new Set<number>());
  useEffect(() => {
    const stopTracking = trackLoudness();
    const stopListening = keepListening([
      onClipLoudness((e) => {
        if (!e.asked) return;
        const due = waitNoticeDue(waitTold.current, e);
        if (e.clipId === playingRef.current) return;
        const name = clipsRef.current?.find((c) => c.id === e.clipId)?.name;
        if (e.phase === "failed") {
          showToast({
            title: "Could not normalise the loudness",
            body: [name, errorMessage({ message: e.message ?? "" })].filter(Boolean).join(": "),
            tone: "error",
          });
        } else if (due) {
          showToast({ title: "Not normalised yet", body: [name, e.message].filter(Boolean).join(": "), tone: "info" });
        }
      }),
    ]);
    return () => {
      stopListening();
      stopTracking();
    };
  }, []);
  // The clip open in the Player or the Editor is not normalised in the background meanwhile.
  useEffect(() => {
    setOpenClip(playingId).catch(() => {});
  }, [playingId]);
  useEffect(() => () => void setOpenClip(null).catch(() => {}), []);

  const onChanged = useCallback(
    (clip: Clip) => {
      setClips((cs) => (cs ? upsert(cs, clip) : cs));
      loadTags();
    },
    [loadTags],
  );
  const onDeleted = useCallback(
    (id: number) => {
      setClips((cs) => cs && cs.filter((c) => c.id !== id));
      loadTags();
      onMutatedRef.current?.();
    },
    [loadTags],
  );
  const onShotChanged = useCallback((shot: Screenshot) => setShots((ss) => (ss ? upsert(ss, shot) : ss)), []);
  const onShotDeleted = useCallback((id: number) => {
    setShots((ss) => ss && ss.filter((s) => s.id !== id));
    onMutatedRef.current?.();
  }, []);

  // Closing the Player or the viewer gives the focus back to the item's card (when it is
  // still there; after a delete the focus is placed elsewhere).
  const focusCardAfterClose = useRef<ItemKey | null>(null);
  const openKeyRef = useRef(openKey);
  openKeyRef.current = openKey;
  const closePlayer = useCallback(() => {
    focusCardAfterClose.current = openKeyRef.current;
    setOpenKey(null);
    setArrivedBy(undefined);
    setEditing(false);
    setDraftNotice(null);
  }, []);
  useEffect(() => {
    const key = focusCardAfterClose.current;
    focusCardAfterClose.current = null;
    if (openKey !== null || key === null) return;
    const root = libraryRef.current;
    const card = root?.querySelector<HTMLElement>(`.ow-card[data-item-key="${key}"]`);
    if (card) card.focus();
    // Its card is gone (the item left the library): not left on the page, the heading takes it.
    else if (!document.activeElement || document.activeElement === document.body)
      root?.querySelector<HTMLElement>(".ow-library-title h2")?.focus();
  }, [openKey]);
  // The open item left the library (its file deleted outside the app, then a reload): the
  // Player or viewer has nothing to show, so the library is not left "open" either (Ctrl+A
  // and Escape would stay with an overlay that is not there). Only a list that came after the
  // item was opened, and came from a load, counts: an item may be opened just before the list
  // has it (an edit kept as a new clip opens once the reload brings it), and a hotkey save's
  // upsert meanwhile is not a load.
  const loadsAtOpen = useRef<{ key: ItemKey | null; clips: number; shots: number }>({ key: null, clips: 0, shots: 0 });
  useEffect(() => {
    const atOpen = loadsAtOpen.current;
    if (atOpen.key !== openKey) {
      loadsAtOpen.current = { key: openKey, clips: clipLoads, shots: shotLoads };
      return;
    }
    if (opened === null) return;
    const list: { id: number }[] | null = opened.kind === "clip" ? clips : shots;
    const newer = opened.kind === "clip" ? clipLoads > atOpen.clips : shotLoads > atOpen.shots;
    if (list !== null && newer && !list.some((x) => x.id === opened.id)) closePlayer();
  }, [openKey, clips, shots, clipLoads, shotLoads, closePlayer]);
  const openClip = useCallback((id: number) => {
    setOpenKey(clipKey(id));
    setArrivedBy(undefined);
  }, []);
  const openShot = useCallback((id: number) => {
    setOpenKey(shotKey(id));
    setArrivedBy(undefined);
  }, []);
  // A just-saved screenshot asked for by its file: opened once it is in the list. When it is
  // not, the list is loaded once more (it may predate the save), and the first list that lands
  // after that, from whichever load, settles it: opened, or let go. An item already open is
  // not replaced (the Editor may hold unsaved work). (The App drops a request when the Library
  // is left or after a short time, so it never opens anything later unasked.)
  const onOpenDoneRef = useRef(onOpenScreenshotDone);
  onOpenDoneRef.current = onOpenScreenshotDone;
  const openRequestDone = useRef(-1);
  const openRequestReload = useRef<{ seq: number; loadsBefore: number } | null>(null);
  useEffect(() => {
    if (openScreenshot === null || openRequestDone.current === openScreenshot.seq) return;
    const done = (outcome: "opened" | "missing" | "busy") => {
      openRequestDone.current = openScreenshot.seq;
      onOpenDoneRef.current?.(outcome);
    };
    if (openKey !== null) return done("busy");
    if (shots === null) return;
    const want = openScreenshot.path.toLowerCase();
    const found = shots.find((s) => s.path.toLowerCase() === want);
    if (found) {
      openShot(found.id);
      return done("opened");
    }
    const reload = openRequestReload.current;
    if (reload === null || reload.seq !== openScreenshot.seq) {
      openRequestReload.current = { seq: openScreenshot.seq, loadsBefore: shotLoads };
      loadShots();
    } else if (shotLoads > reload.loadsBefore) done("missing");
  }, [openScreenshot, shots, shotLoads, openKey, openShot, loadShots]);
  // Another item in the Player or the viewer: both are keyed on the item, so this closes the
  // one and opens the other (a clip's file let go, the backend told which clip is open, trim
  // state reset).
  const goTo = (key: ItemKey | undefined, by: "previous" | "next") =>
    key === undefined
      ? undefined
      : () => {
          setOpenKey(key);
          setArrivedBy(by);
          setDraftNotice(null);
        };

  // After a delete the focus goes to the card that took the place of the first deleted clip
  // (else the one before it), when what opened the dialog went with the clips.
  const focusAfterDelete = useRef<ItemKey | null>(null);
  const libraryRef = useRef<HTMLElement>(null);
  const returnFocusAfterDelete = useCallback(() => {
    const root = libraryRef.current;
    const id = focusAfterDelete.current;
    focusAfterDelete.current = null;
    if (!root) return null;
    return (
      (id !== null ? root.querySelector<HTMLElement>(`.ow-card[data-item-key="${id}"]`) : null) ??
      root.querySelector<HTMLElement>(".ow-card") ??
      root.querySelector<HTMLElement>(".ow-library-title h2")
    );
  }, []);

  const onBatchDeleted = useCallback(
    (outcomes: ItemDeleteOutcome[]) => {
      setConfirmingDelete(null);
      const gone = new Set(outcomes.filter((o) => o.deleted).map((o) => itemKey(o.kind, o.id)));
      const order = shownIdsRef.current;
      const first = order.findIndex((id) => gone.has(id));
      focusAfterDelete.current =
        first < 0
          ? null
          : (order.slice(first + 1).find((id) => !gone.has(id)) ??
            order
              .slice(0, first)
              .reverse()
              .find((id) => !gone.has(id)) ??
            null);
      // What was not deleted stays selected, to try again.
      setSelection((sel) => ({ ids: new Set([...sel.ids].filter((id) => !gone.has(id))), anchor: null }));
      if (gone.size > 0) {
        setClips((cs) => cs && cs.filter((c) => !gone.has(clipKey(c.id))));
        setShots((ss) => ss && ss.filter((s) => !gone.has(shotKey(s.id))));
        loadTags();
        onMutatedRef.current?.();
      }
      showToast(deleteSummary(outcomes));
    },
    [loadTags],
  );
  const openEditor = useCallback(
    (id: number) => {
      setPlayingId(id);
      setArrivedBy(undefined);
      setEditing(true);
      setDraftNotice(null);
    },
    [setPlayingId],
  );

  function renderCard(item: Item) {
    if (item.kind === "screenshot") {
      return (
        <ScreenshotCard
          key={item.key}
          shot={item.data}
          onOpen={openShot}
          onChanged={onShotChanged}
          onDeleted={onShotDeleted}
          selected={selected.has(item.key)}
          selecting={selecting}
          onSelect={onSelectShot}
          onDeleteSelection={askDeleteSelection}
        />
      );
    }
    return (
      <ClipCard
        key={item.key}
        clip={item.data}
        allTags={allTags}
        onOpen={openClip}
        onEdit={openEditor}
        onChanged={onChanged}
        onDeleted={onDeleted}
        selected={selected.has(item.key)}
        selecting={selecting}
        onSelect={onSelectClip}
        onDeleteSelection={askDeleteSelection}
      />
    );
  }

  const gameName =
    gameId === null ? null : (items?.find((i) => i.data.gameId === gameId)?.data.gameName ?? null);
  // What the library holds, whatever the filters: which kinds the words are about. With only
  // one kind in the library, "All" speaks of that kind alone (no "0 screenshots").
  const inLibrary = useMemo(() => (items ? kindCounts(items) : { clips: 0, screenshots: 0 }), [items]);
  const scope: MediaFilter =
    show !== "all" ? show : inLibrary.screenshots === 0 ? "videos" : inLibrary.clips === 0 ? "screenshots" : "all";
  const shownCounts = useMemo(() => kindCounts(shown), [shown]);
  const hiddenByTags = useMemo(() => (items ? hiddenByTagFilter(items, query) : 0), [items, query]);
  const noun = scope === "videos" ? "clip" : scope === "screenshots" ? "screenshot" : "clip or screenshot";
  const nouns = scope === "videos" ? "clips" : scope === "screenshots" ? "screenshots" : "clips or screenshots";
  // Nothing of the switch's kinds in the whole library (not a filter's doing).
  const noneOfKind = items !== null && (scope === "videos" ? inLibrary.clips === 0 : scope === "screenshots" ? inLibrary.screenshots === 0 : items.length === 0);
  const saveHotkey = hotkey ? hotkeyLabel(hotkey) : "the save hotkey";
  // An empty library speaks of what the switch asks for.
  const emptyScope = items !== null && items.length === 0 ? show : scope;
  const emptyText =
    emptyScope === "screenshots"
      ? screenshotHotkey
        ? `No screenshots yet. Press ${hotkeyLabel(screenshotHotkey)} in a game to take one.`
        : "No screenshots yet. Choose a screenshot hotkey in Settings to take them."
      : emptyScope === "all" && screenshotHotkey
        ? `No clips or screenshots yet. Press ${saveHotkey} in a game to save a clip, or ${hotkeyLabel(screenshotHotkey)} for a screenshot.`
        : `No clips yet. Press ${saveHotkey} in a game to save one.`;
  const tagsHideAll = scope === "screenshots" && tagFilterActive(query);
  // The selected game's own items, whatever the filters: a game with screenshots only (or
  // clips only) says so under the other kind, rather than "No clips match.".
  const inGame = useMemo(
    () => (items && gameId !== null ? kindCounts(items.filter((i) => i.data.gameId === gameId)) : null),
    [items, gameId],
  );
  const filtering = text.trim() !== "" || tagFilterActive(query) || favouritesOnly;
  const gameHasOnlyOther =
    !filtering && inGame !== null && gameName !== null
      ? show === "videos" && inGame.clips === 0 && inGame.screenshots > 0
        ? `${gameName} has no clips yet, only screenshots.`
        : show === "screenshots" && inGame.screenshots === 0 && inGame.clips > 0
          ? `${gameName} has no screenshots yet, only clips.`
          : null
      : null;

  return (
    <section className="ow-library" ref={libraryRef}>
      <h1 className="ow-sr-only">Library</h1>
      <div className="ow-library-head">
        <div className="ow-library-title">
          {/* Takes the focus after a delete that left no clip shown. */}
          <h2 tabIndex={-1}>{gameName ?? "All"}</h2>
          {items !== null && items.length > 0 && (
            <span className="ow-library-count">
              {shown.length === 0 && hiddenByTags > 0 ? (
                // Nothing shown, only screenshots hidden: not "0 screenshots · 9 screenshots…".
                <span className="ow-library-note" data-tip="Screenshots have no tags">
                  {screenshotsText(hiddenByTags)} hidden by the tag filter
                </span>
              ) : (
                countText(shownCounts.clips, shownCounts.screenshots, scope)
              )}
              {hiddenByTags > 0 && shown.length > 0 && (
                <span className="ow-library-note" data-tip="Screenshots have no tags">
                  {" · "}
                  {screenshotsText(hiddenByTags)} hidden by the tag filter
                </span>
              )}
            </span>
          )}
        </div>
        <div className="ow-toolbar" role="search" aria-label="Filters">
          <MediaSwitch value={show} onChange={setShow} />
          <label className="ow-search-field">
            <SearchIcon size={16} />
            <input
              className="ow-input ow-search"
              type="search"
              aria-label="Search"
              placeholder={show === "screenshots" ? "Search screenshots" : show === "videos" ? "Search clips" : "Search everything"}
              value={text}
              onChange={(e) => setText(e.target.value)}
            />
          </label>
          <TagEditor
            tags={filterTags}
            suggestions={allTags}
            onChange={(tags) => {
              setFilterTags(tags);
              return true;
            }}
            label="Filter by tag"
            placeholder="Filter by tag"
            mode="filter"
            onDraftChange={setTagText}
          />
          <select
            className="ow-input ow-sort"
            aria-label="Sort"
            value={sortIndex}
            onChange={(e) => setSortIndex(Number(e.target.value))}
          >
            {SORTS.map((s, i) => (
              <option key={s.label} value={i}>
                {s.label}
              </option>
            ))}
          </select>
          <button
            type="button"
            className={favouritesOnly ? "ow-button ow-favourites-filter is-on" : "ow-button ow-favourites-filter"}
            aria-pressed={favouritesOnly}
            data-tip={favouritesOnly ? "Show everything" : "Show only favourites"}
            onClick={() => setFavouritesOnly((on) => !on)}
          >
            <StarIcon size={16} filled={favouritesOnly} />
            Favourites
          </button>
        </div>
      </div>

      {/* The bar's place is kept while nothing is selected, so the cards never move under the
          pointer when it comes or goes (see library.css). */}
      {items !== null && items.length > 0 && (
        <div className="ow-selection-slot">
          {selecting && (
            <div className="ow-selection-bar" role="group" aria-label="Selection">
              <span className="ow-selection-count">{selected.size} selected</span>
              <button type="button" className="ow-button ow-button-danger" onClick={askDeleteSelection}>
                <TrashIcon size={16} />
                Delete
              </button>
              <button type="button" className="ow-button" onClick={() => setSelection(selectAll(shownIds))}>
                Select all
              </button>
              <button type="button" className="ow-button ow-button-quiet" onClick={clearSelection}>
                <CloseIcon size={16} />
                Clear
              </button>
            </div>
          )}
        </div>
      )}

      {loadError && (
        <p className="ow-error" role="alert">
          Could not load clips: {loadError}
        </p>
      )}
      {shotsError && show !== "videos" && (
        <p className="ow-error" role="alert">
          Could not load screenshots: {shotsError}
        </p>
      )}

      {items === null || (show === "screenshots" && shots === null && !shotsError) ? (
        !loadError && <div aria-busy="true" />
      ) : noneOfKind ? (
        <div className="ow-empty">
          <span className="ow-empty-icon" aria-hidden="true">
            {emptyScope === "screenshots" ? <CameraIcon size={26} /> : <LibraryIcon size={26} />}
          </span>
          <p>{emptyText}</p>
        </div>
      ) : shown.length === 0 && gameHasOnlyOther ? (
        <div className="ow-empty">
          <span className="ow-empty-icon" aria-hidden="true">
            {show === "videos" ? <CameraIcon size={26} /> : <LibraryIcon size={26} />}
          </span>
          <p>{gameHasOnlyOther}</p>
        </div>
      ) : shown.length === 0 ? (
        <div className="ow-empty">
          <span className="ow-empty-icon" aria-hidden="true">
            {tagsHideAll ? <TagIcon size={24} /> : favouritesOnly ? <StarIcon size={24} /> : <SearchIcon size={24} />}
          </span>
          <p>
            {tagsHideAll
              ? "Screenshots have no tags. Clear the tag filter to see them."
              : favouritesOnly
                ? `No favourites match. The star on a ${noun} makes it one.`
                : `No ${nouns} match.`}
          </p>
        </div>
      ) : sections ? (
        // One grid per month; the cards are in the same order (Tab goes through them as before).
        sections.map((section) => {
          const inMonth = kindCounts(section.clips);
          return (
          <section key={section.key} className="ow-month" aria-labelledby={`ow-month-${section.key}`}>
            <h3 className="ow-month-title" id={`ow-month-${section.key}`}>
              {section.label}
              <span className="ow-month-count">
                {" · "}
                {countText(inMonth.clips, inMonth.screenshots)}
              </span>
            </h3>
            <div className="ow-grid">{section.clips.map(renderCard)}</div>
          </section>
          );
        })
      ) : (
        <div className="ow-grid">{shown.map(renderCard)}</div>
      )}

      {confirmingDelete && (
        <DeleteClipsDialog
          ids={confirmingDelete.ids}
          screenshotIds={confirmingDelete.screenshotIds}
          favourites={confirmingDelete.favourites}
          onCancel={() => setConfirmingDelete(null)}
          onDone={onBatchDeleted}
          returnFocus={returnFocusAfterDelete}
        />
      )}

      {playing && editing && (
        <Editor
          key={playing.id}
          clip={playing}
          onClose={({ draftKept, saveError, keptAsNew }) => {
            setEditing(false);
            if (keptAsNew !== undefined) {
              // A replace that could not recycle the original: the edit is a new clip, opened in
              // the Player once the list has it (the backend also says library-changed; reloading
              // here doesn't wait for it).
              setDraftNotice(null);
              load(listClips);
              onMutatedRef.current?.();
              if (keptAsNew.clipId !== null) setPlayingId(keptAsNew.clipId);
              showToast({ title: "Saved as a new clip", body: keptAsNew.message, tone: "info" });
              return;
            }
            if (saveError) setDraftNotice(`Your edit could not be saved as a draft: ${saveError}`);
            else setDraftNotice(draftKept ? "Your edit is kept as a draft; Edit picks it up again." : null);
            if (draftKept) showToast({ title: "Edit saved as a draft", body: "Edit picks it up where you left off.", tone: "info" });
          }}
          onExported={(result, { replaced, notNormalised }) => {
            // The list shows the result at once (a replaced clip keeps its id), and the Player opens it.
            onChanged(result);
            if (!replaced) onMutatedRef.current?.();
            setPlayingId(result.id);
            setEditing(false);
            setDraftNotice(null);
            showToast({
              title: replaced ? "Clip replaced" : "Edited clip saved",
              body: notNormalised
                ? `${result.name}. Its sound could not be normalised now; Normalise loudness is in its menu.`
                : result.name,
              tone: notNormalised ? "info" : undefined,
            });
          }}
        />
      )}
      {/* One host for the Player and the viewer: it stays while previous / next change the
          item (either kind), so full screen lasts; closing them unmounts it. */}
      {((playing && !editing) || viewing) && (
        <FullscreenHost>
          {playing && !editing && (
            <Player
              key={playing.id}
              clip={playing}
              onPrevious={goTo(previousKey, "previous")}
              onNext={goTo(nextKey, "next")}
              previousLabel={arrowLabel(previousKey, "Previous")}
              nextLabel={arrowLabel(nextKey, "Next")}
              arrivedBy={arrivedBy}
              onClose={closePlayer}
              onChanged={onChanged}
              onEdit={() => openEditor(playing.id)}
              notice={draftNotice}
              onDeleted={(id) => {
                closePlayer();
                onDeleted(id);
              }}
            />
          )}
          {viewing && (
            <ScreenshotViewer
              key={viewing.id}
              shot={viewing}
              onPrevious={goTo(previousKey, "previous")}
              onNext={goTo(nextKey, "next")}
              previousLabel={arrowLabel(previousKey, "Previous")}
              nextLabel={arrowLabel(nextKey, "Next")}
              arrivedBy={arrivedBy}
              onClose={closePlayer}
              onChanged={onShotChanged}
              onDeleted={(id) => {
                // The next item takes its place in the viewer (or the Player); at the end it closes.
                const after = nextKey;
                onShotDeleted(id);
                if (after === undefined) closePlayer();
                else {
                  setOpenKey(after);
                  setArrivedBy(undefined);
                }
              }}
            />
          )}
        </FullscreenHost>
      )}
      <ToastHost />
    </section>
  );
}
