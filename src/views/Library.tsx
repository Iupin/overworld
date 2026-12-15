// Clip library: grid of clips filtered by the rail's game, tags, text and favourites, sorted
// (by month sections for the date sorts); plays a clip in the Player, whose previous / next
// arrows follow the grid's order. Several clips can be selected (see `lib/selection`) and
// deleted at once. Reloads on clip-saved / library-changed and rescans the folder on window focus.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  getSettings,
  listClips,
  listTags,
  onClipLoudness,
  onClipSaved,
  onLibraryChanged,
  rescanLibrary,
  setOpenClip,
} from "../api";
import ClipCard from "../components/ClipCard";
import DeleteClipsDialog from "../components/DeleteClipsDialog";
import { CloseIcon, LibraryIcon, SearchIcon, StarIcon, TrashIcon } from "../components/Icons";
import Player from "../components/Player";
import Editor from "../editor/Editor";
import EditorToast, { type EditorToastMessage } from "../editor/EditorToast";
import TagEditor from "../components/TagEditor";
import { errorMessage } from "../lib/errors";
import { hotkeyLabel } from "../lib/hotkeys";
import { applyQuery, type SortKey } from "../lib/filter";
import { keepListening } from "../lib/listeners";
import { trackLoudness, waitNoticeDue } from "../lib/loudness";
import { monthSections } from "../lib/sections";
import { deleteResult, keepShown, NO_SELECTION, selectAll, selectRange, toggle, type Selection } from "../lib/selection";
import type { Clip, ClipDeleteOutcome } from "../types";

interface Props {
  /** The game selected in the rail; null = all clips. */
  gameId: string | null;
  /** Called when clips may have come or gone (a delete, or a rescan on window focus), so
   *  the game rail can reload its counts at once. (The backend also emits `library-changed`
   *  for these, which this view and the rail both listen to; this keeps the rail in step
   *  even if that event is missed.) */
  onLibraryMutated?: () => void;
}

const SORTS: { label: string; sort: SortKey; ascending: boolean }[] = [
  { label: "Newest", sort: "date", ascending: false },
  { label: "Oldest", sort: "date", ascending: true },
  { label: "Name (A–Z)", sort: "name", ascending: true },
  { label: "Name (Z–A)", sort: "name", ascending: false },
  { label: "Longest", sort: "duration", ascending: false },
  { label: "Shortest", sort: "duration", ascending: true },
];

/** Whether keys belong to the focused element (Ctrl+A selects its text, Escape is its own). */
const isTypingTarget = (target: EventTarget | null) =>
  target instanceof Element && target.closest("input, textarea, select, [contenteditable=''], [contenteditable='true']") !== null;

const upsert = (clips: Clip[], clip: Clip) =>
  clips.some((c) => c.id === clip.id) ? clips.map((c) => (c.id === clip.id ? clip : c)) : [clip, ...clips];

export default function Library({ gameId, onLibraryMutated }: Props) {
  const [clips, setClips] = useState<Clip[] | null>(null);
  const clipsRef = useRef(clips);
  clipsRef.current = clips;
  const [allTags, setAllTags] = useState<string[]>([]);
  const [hotkey, setHotkey] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [filterTags, setFilterTags] = useState<string[]>([]);
  // Text typed in the tag filter, applied live before it becomes a tag.
  const [tagText, setTagText] = useState("");
  const [sortIndex, setSortIndex] = useState(0);
  const [favouritesOnly, setFavouritesOnly] = useState(false);
  const [selection, setSelection] = useState<Selection>(NO_SELECTION);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [playingId, setPlayingId] = useState<number | null>(null);
  // The Player was reached with its previous / next arrow (or key).
  const [arrivedBy, setArrivedBy] = useState<"previous" | "next" | undefined>(undefined);
  // The playing clip is open in the Editor (in place of the Player; Back returns to it).
  const [editing, setEditing] = useState(false);
  // Shown in the Player after the Editor closed with its changes kept as a draft.
  const [draftNotice, setDraftNotice] = useState<string | null>(null);
  // What the Editor did once it is gone (an export, a kept draft).
  const [editorToast, setEditorToast] = useState<EditorToastMessage | null>(null);
  const toastSeq = useRef(0);
  const showToast = useCallback((t: Omit<EditorToastMessage, "id">) => setEditorToast({ ...t, id: ++toastSeq.current }), []);
  const expireToast = useCallback((id: number) => setEditorToast((t) => (t?.id === id ? null : t)), []);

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
        setLoadError(null);
        after?.();
      })
      .catch((e) => seq === loadSeq.current && setLoadError(errorMessage(e)));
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
    loadTags();
    getSettings()
      .then((s) => !cancelled && setHotkey(s.hotkey))
      .catch(() => {});

    const stopListening = keepListening([
      onClipSaved((clip) => {
        savedDuringLoad.current.push({ seq: loadSeq.current, clip });
        setClips((cs) => upsert(cs ?? [], clip));
      }),
      onLibraryChanged(() => {
        load(listClips);
        loadTags();
      }),
    ]);
    const onFocus = () => load(rescanLibrary, () => onMutatedRef.current?.());
    window.addEventListener("focus", onFocus);

    return () => {
      cancelled = true;
      loadSeq.current++;
      window.removeEventListener("focus", onFocus);
      stopListening();
    };
  }, [load, loadTags]);

  const { sort, ascending } = SORTS[sortIndex];
  const shown = useMemo(
    () =>
      clips ? applyQuery(clips, { gameId, tags: filterTags, tagText, text, sort, ascending, favourites: favouritesOnly }) : [],
    [clips, gameId, filterTags, tagText, text, sort, ascending, favouritesOnly],
  );
  const shownIds = useMemo(() => shown.map((c) => c.id), [shown]);
  const sections = useMemo(() => (sort === "date" ? monthSections(shown) : null), [shown, sort]);
  const playing = clips?.find((c) => c.id === playingId) ?? null;

  // Only clips the grid shows stay selected (see `lib/selection`).
  useEffect(() => setSelection((sel) => keepShown(sel, shownIds)), [shownIds]);
  const selected = selection.ids;
  const selecting = selected.size > 0;
  const shownIdsRef = useRef(shownIds);
  shownIdsRef.current = shownIds;
  const onSelect = useCallback((id: number, how: "toggle" | "range") => {
    setSelection((sel) => (how === "range" ? selectRange(sel, id, shownIdsRef.current) : toggle(sel, id)));
  }, []);
  const clearSelection = useCallback(() => setSelection(NO_SELECTION), []);

  // Ctrl+A selects everything shown, Escape clears: not while typing in a field, nor while the
  // Player, the Editor, a menu or a dialog has the keys.
  const keysFree = playingId === null && !confirmingDelete;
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

  // The Player's previous / next: the neighbours in the shown order. When the open clip is no
  // longer shown (deleted, filtered out, un-starred under the favourites filter) they are taken
  // from the place it had: the clip before it, and the one that took its place.
  const lastPlace = useRef(-1);
  const place = playingId === null ? -1 : shownIds.indexOf(playingId);
  if (place >= 0) lastPlace.current = place;
  else if (playingId === null) lastPlace.current = -1;
  const formerPlace = Math.min(lastPlace.current, shownIds.length);
  const previousId = place >= 0 ? shownIds[place - 1] : formerPlace > 0 ? shownIds[formerPlace - 1] : undefined;
  const nextId = place >= 0 ? shownIds[place + 1] : formerPlace >= 0 ? shownIds[formerPlace] : undefined;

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
  }, [showToast]);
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
  const closePlayer = useCallback(() => {
    setPlayingId(null);
    setArrivedBy(undefined);
    setEditing(false);
    setDraftNotice(null);
  }, []);
  const openClip = useCallback((id: number) => {
    setPlayingId(id);
    setArrivedBy(undefined);
  }, []);
  // Another clip in the Player: the Player is keyed on the clip, so this closes the one and
  // opens the other (its file let go, the backend told which clip is open, trim state reset).
  const goTo = (id: number | undefined, by: "previous" | "next") =>
    id === undefined
      ? undefined
      : () => {
          setPlayingId(id);
          setArrivedBy(by);
          setDraftNotice(null);
        };

  const deleting = useMemo(() => shown.filter((c) => selected.has(c.id)), [shown, selected]);
  const onBatchDeleted = useCallback(
    (outcomes: ClipDeleteOutcome[]) => {
      setConfirmingDelete(false);
      const gone = new Set(outcomes.filter((o) => o.deleted).map((o) => o.clipId));
      // What was not deleted stays selected, to try again.
      setSelection((sel) => ({ ids: new Set([...sel.ids].filter((id) => !gone.has(id))), anchor: null }));
      if (gone.size > 0) {
        setClips((cs) => cs && cs.filter((c) => !gone.has(c.id)));
        loadTags();
        onMutatedRef.current?.();
      }
      showToast(deleteResult(outcomes));
    },
    [loadTags, showToast],
  );
  const openEditor = useCallback((id: number) => {
    setPlayingId(id);
    setArrivedBy(undefined);
    setEditing(true);
    setDraftNotice(null);
  }, []);

  function renderCard(clip: Clip) {
    return (
      <ClipCard
        key={clip.id}
        clip={clip}
        allTags={allTags}
        onOpen={() => openClip(clip.id)}
        onEdit={() => openEditor(clip.id)}
        onChanged={onChanged}
        onDeleted={onDeleted}
        selected={selected.has(clip.id)}
        selecting={selecting}
        onSelect={(how) => onSelect(clip.id, how)}
      />
    );
  }

  const gameName = gameId === null ? null : (clips?.find((c) => c.gameId === gameId)?.gameName ?? null);
  const count = shown.length;

  return (
    <section className="ow-library">
      <h1 className="ow-sr-only">Library</h1>
      <div className="ow-library-head">
        <div className="ow-library-title">
          <h2>{gameName ?? "All clips"}</h2>
          {clips !== null && clips.length > 0 && (
            <span className="ow-library-count">
              {count} {count === 1 ? "clip" : "clips"}
            </span>
          )}
        </div>
        <div className="ow-toolbar" role="search" aria-label="Filters">
          <label className="ow-search-field">
            <SearchIcon size={16} />
            <input
              className="ow-input ow-search"
              type="search"
              aria-label="Search"
              placeholder="Search clips"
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
            data-tip={favouritesOnly ? "Show all clips" : "Show only favourites"}
            onClick={() => setFavouritesOnly((on) => !on)}
          >
            <StarIcon size={16} filled={favouritesOnly} />
            Favourites
          </button>
        </div>
      </div>

      {selecting && (
        <div className="ow-selection-bar" role="toolbar" aria-label="Selection">
          <span className="ow-selection-count" aria-live="polite">
            {selected.size} selected
          </span>
          <button type="button" className="ow-button ow-button-danger" onClick={() => setConfirmingDelete(true)}>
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

      {loadError && (
        <p className="ow-error" role="alert">
          Could not load clips: {loadError}
        </p>
      )}

      {clips === null ? (
        !loadError && <div aria-busy="true" />
      ) : clips.length === 0 ? (
        <div className="ow-empty">
          <span className="ow-empty-icon" aria-hidden="true">
            <LibraryIcon size={26} />
          </span>
          <p>No clips yet. Press {hotkey ? hotkeyLabel(hotkey) : "the save hotkey"} in a game to save one.</p>
        </div>
      ) : shown.length === 0 ? (
        <div className="ow-empty">
          <span className="ow-empty-icon" aria-hidden="true">
            {favouritesOnly ? <StarIcon size={24} /> : <SearchIcon size={24} />}
          </span>
          <p>{favouritesOnly ? "No favourites match. The star on a clip makes it one." : "No clips match."}</p>
        </div>
      ) : sections ? (
        // One grid per month; the cards are in the same order (Tab goes through them as before).
        sections.map((section) => (
          <section key={section.key} className="ow-month" aria-labelledby={`ow-month-${section.key}`}>
            <h3 className="ow-month-title" id={`ow-month-${section.key}`}>
              {section.label}
              <span className="ow-month-count">
                {" · "}
                {section.clips.length} {section.clips.length === 1 ? "clip" : "clips"}
              </span>
            </h3>
            <div className="ow-grid">{section.clips.map(renderCard)}</div>
          </section>
        ))
      ) : (
        <div className="ow-grid">{shown.map(renderCard)}</div>
      )}

      {confirmingDelete && deleting.length > 0 && (
        <DeleteClipsDialog
          ids={deleting.map((c) => c.id)}
          favourites={deleting.filter((c) => c.favourite).length}
          onCancel={() => setConfirmingDelete(false)}
          onDone={onBatchDeleted}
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
      {playing && !editing && (
        <Player
          key={playing.id}
          clip={playing}
          onPrevious={goTo(previousId, "previous")}
          onNext={goTo(nextId, "next")}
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
      <EditorToast toast={editorToast} onDone={expireToast} />
    </section>
  );
}
