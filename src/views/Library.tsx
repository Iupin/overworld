// Clip library: grid of clips filtered by the rail's game, tags and text, sorted; plays a clip
// in the Player. Reloads on clip-saved / library-changed and rescans the folder on window focus.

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
import { LibraryIcon, SearchIcon } from "../components/Icons";
import Player from "../components/Player";
import Editor from "../editor/Editor";
import EditorToast, { type EditorToastMessage } from "../editor/EditorToast";
import TagEditor from "../components/TagEditor";
import { errorMessage } from "../lib/errors";
import { hotkeyLabel } from "../lib/hotkeys";
import { applyQuery, type SortKey } from "../lib/filter";
import { keepListening } from "../lib/listeners";
import { trackLoudness, waitNoticeDue } from "../lib/loudness";
import type { Clip } from "../types";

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
  const [playingId, setPlayingId] = useState<number | null>(null);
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
    () => (clips ? applyQuery(clips, { gameId, tags: filterTags, tagText, text, sort, ascending }) : []),
    [clips, gameId, filterTags, tagText, text, sort, ascending],
  );
  const playing = clips?.find((c) => c.id === playingId) ?? null;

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
    setEditing(false);
    setDraftNotice(null);
  }, []);
  const openEditor = useCallback((id: number) => {
    setPlayingId(id);
    setEditing(true);
    setDraftNotice(null);
  }, []);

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
        </div>
      </div>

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
            <SearchIcon size={24} />
          </span>
          <p>No clips match.</p>
        </div>
      ) : (
        <div className="ow-grid">
          {shown.map((clip) => (
            <ClipCard
              key={clip.id}
              clip={clip}
              allTags={allTags}
              onOpen={() => setPlayingId(clip.id)}
              onEdit={() => openEditor(clip.id)}
              onChanged={onChanged}
              onDeleted={onDeleted}
            />
          ))}
        </div>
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
