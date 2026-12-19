// Clip playback as a full view over the stage: the video large at the left; at the right the
// track mixer (which audio tracks are in the clip's mix), the clip's details and actions,
// with Delete behind the same confirmation as the card. Under the video our own control bar
// (PlayerBar) with the quick trim: two handles on the timeline and a Trim button.
//
// A mix change or a trim rewrites the file, so the video lets go of it meanwhile (Windows
// refuses to rewrite a file that is open elsewhere). The frame keeps its size throughout: its
// box comes from the clip's aspect ratio, and the last frame is held over it until the new
// file has loaded (at the old position after a mix change, at its start after a trim).
// "Normalise" (in the details, for a clip whose loudness is not normalised yet) lets go of the
// file the same way while the background job normalises this clip, then plays the new file.
//
// Over the video, shown while the pointer moves there (or they have focus): a star (top right)
// that makes the clip a favourite, and arrows at the left and right edges that go to the
// previous / next clip of the Library's shown order (as do the plain Left / Right keys, unless
// the focus is in a control that uses them). Going is refused while the clip is busy, and asks
// first when the trim handles were moved but not applied. The Library keys the Player on the
// clip, so going to another clip is a close and an open; full screen is the Library's host
// (FullscreenHost), so it lasts across them.

import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { flushSync } from "react-dom";
import {
  deleteClip,
  editorHasDraft,
  normaliseClip,
  revealClip,
  setClipFavourite,
  setClipMix,
  setOpenClip,
  trimClip,
} from "../api";
import { errorMessage, hasErrorMarker } from "../lib/errors";
import { clipVideoUrl, thumbnailUrl } from "../lib/clipUrls";
import { formatDuration } from "../lib/filter";
import { canNormalise, loudnessText, useNormalising, waitForLoudness } from "../lib/loudness";
import { fullRange, isTrimmed, type TrimRange } from "../lib/trimRange";
import { onVisibilityChange } from "../lib/visibility";
import type { Clip } from "../types";
import { ScissorsIcon } from "../editor/icons";
import { useFullscreen } from "./FullscreenHost";
import {
  AppIcon,
  BackIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  FolderIcon,
  GamepadIcon,
  MicIcon,
  SpeakerIcon,
  StarIcon,
  TrashIcon,
} from "./Icons";
import LiveRegion, { announce } from "./LiveRegion";
import { togglePlay } from "./playback";
import PlayerBar from "./PlayerBar";

interface Props {
  clip: Clip;
  onClose: () => void;
  /** Receives the clip returned by setClipMix. */
  onChanged: (clip: Clip) => void;
  /** Called after the clip was deleted (the player is then closed by its owner). */
  onDeleted?: (id: number) => void;
  /** Opens the clip in the Editor (shown in place of the player). */
  onEdit?: () => void;
  /** A short note for the details panel (e.g. that an edit is kept as a draft). */
  notice?: string | null;
  /** Opens the item before / after this one in the Library's shown order (a clip, or a
   *  screenshot in the viewer); none at the ends. */
  onPrevious?: () => void;
  onNext?: () => void;
  /** The arrows' names, for what they go to; "Previous clip" / "Next clip" by default. */
  previousLabel?: string;
  nextLabel?: string;
  /** This Player was opened by going to the previous / next clip: the focus goes to that
   *  arrow (the Player itself at the end of the list) and the clip is announced. */
  arrivedBy?: "previous" | "next";
}

type Direction = "previous" | "next";

/** How long the arrows and the star stay after the pointer stopped moving over the video. */
const POINTER_IDLE_MS = 2500;
/** The announcement waits this long, so the new Player's live region is in the tree first. */
const ANNOUNCE_DELAY_MS = 150;

/** Longest the last frame is held once the source is back, if the video never reports back. */
const HOLD_LIMIT_MS = 6000;
/** How long "Normalise" waits for the job before it gives the video back (the job goes on). */
export const NORMALISE_WAIT_MS = 5 * 60 * 1000;

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function formatSize(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

/** Whether Space belongs to the focused element (it then does not play or pause). */
function spaceIsTheControls(target: EventTarget | null): boolean {
  return (
    target instanceof Element &&
    target.closest(
      "button, input, select, textarea, a[href], [role=slider], [contenteditable=''], [contenteditable='true']",
    ) !== null
  );
}

/** Whether Left / Right belong to the focused element (sliders, fields, switches, menus): they
 *  then do not go to another clip. */
function arrowsAreTheControls(target: EventTarget | null): boolean {
  return (
    target instanceof Element &&
    target.closest(
      "input, select, textarea, [role=slider], [role=menu], [role=menuitem], [contenteditable=''], [contenteditable='true']",
    ) !== null
  );
}

function trackIcon(label: string): ReactNode {
  const l = label.toLowerCase();
  if (l === "game") return <GamepadIcon size={18} />;
  if (l.includes("microphone")) return <MicIcon size={18} />;
  if (l.includes("system")) return <SpeakerIcon size={18} />;
  return <AppIcon size={18} />;
}

export default function Player({
  clip,
  onClose,
  onChanged,
  onDeleted,
  onEdit,
  notice,
  onPrevious,
  onNext,
  previousLabel = "Previous clip",
  nextLabel = "Next clip",
  arrivedBy,
}: Props) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  const holdRef = useRef<HTMLCanvasElement>(null);
  const screenRef = useRef<HTMLDivElement>(null);
  const playButtonRef = useRef<HTMLButtonElement>(null);
  // Bumped after each remix or trim: the file on disk was rewritten, so the source must not be cached.
  // It follows the clip file's own version in the URL (see clipUrls.ts), which tells a
  // replaced or remixed file apart across Player openings too.
  const [version, setVersion] = useState(0);
  // While the mix is rebuilt the video lets go of the file. Where to pick up again once the
  // source is back.
  const [released, setReleased] = useState(false);
  const resume = useRef<{ time: number; paused: boolean } | null>(null);
  // Set once the reloaded video was moved to the resume position; the held frame goes when
  // that seek lands.
  const awaitingSeek = useRef(false);
  // The last frame is shown over the video until the reloaded file is at the old position.
  const [holding, setHolding] = useState(false);
  // The clip's shape, from the video once known; keeps the frame's box while there is no source.
  const [ratio, setRatio] = useState(16 / 9);
  // The ticks being saved; null when the clip's own `inMix` values are shown.
  const [pending, setPending] = useState<number[] | null>(null);
  const [toggling, setToggling] = useState<number | null>(null);
  // "trimmed": the file was trimmed, but the library entry was not updated.
  const [error, setError] = useState<{ kind: "mix" | "delete" | "trim" | "trimmed" | "normalise"; message: string } | null>(null);
  // The "Normalise" action runs (the file is let go until it ends).
  const [normalising, setNormalising] = useState(false);
  // Why the clip was not normalised now (it will be later, or it was given up).
  const [normaliseNote, setNormaliseNote] = useState<string | null>(null);
  // Queued or being normalised in the background (e.g. just saved); the action waits.
  const queued = useNormalising().has(clip.id);
  // The video's own length once known (the library's until then).
  const [mediaDuration, setMediaDuration] = useState<number | null>(null);
  // The trim handles; null while they are at the ends.
  const [range, setRange] = useState<TrimRange | null>(null);
  const [trimming, setTrimming] = useState(false);
  const [confirmingTrim, setConfirmingTrim] = useState(false);
  // Read by the Escape handler, which is attached once.
  const confirmingTrimRef = useRef(false);
  confirmingTrimRef.current = confirmingTrim;
  const checkingDraft = useRef(false);
  // Once a trim is done the Editor draft it discarded is gone (its note goes too).
  const [draftGone, setDraftGone] = useState(false);
  // The focus was on Trim, which goes once the trim is done: it moves to Play.
  const refocusPlay = useRef(false);
  // On the Library's full-screen host, which stays while previous / next change the clip.
  const { fullscreen, toggle: toggleFullscreen } = useFullscreen(screenRef);
  // The video failed to load (file gone, unreadable, or outside what the app may read).
  const [unplayable, setUnplayable] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [revealError, setRevealError] = useState<string | null>(null);
  const [favouriteError, setFavouriteError] = useState<string | null>(null);
  // Going to another clip was asked while the trim handles are moved: the question is shown.
  const [leaving, setLeaving] = useState<Direction | null>(null);
  const leavingRef = useRef(leaving);
  leavingRef.current = leaving;
  const stayRef = useRef<HTMLButtonElement>(null);
  const previousRef = useRef<HTMLButtonElement>(null);
  const nextRef = useRef<HTMLButtonElement>(null);
  // The pointer moved over the video lately: the arrows show. A Player reached with an arrow
  // starts with them shown (the pointer that clicked it is still there), until it rests.
  const [pointerActive, setPointerActive] = useState(arrivedBy !== undefined);
  const pointerTimer = useRef(0);
  useEffect(() => {
    if (arrivedBy) pointerTimer.current = window.setTimeout(() => setPointerActive(false), POINTER_IDLE_MS);
    return () => window.clearTimeout(pointerTimer.current);
    // Once, for the clip it arrived at (the Player is keyed on it).
  }, []);
  // Whether this Player is still open, and the clip it shows (read by late callbacks).
  const mountedRef = useRef(true);
  const clipIdRef = useRef(clip.id);
  clipIdRef.current = clip.id;
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  async function confirmDelete() {
    setDeleting(true);
    setError(null);
    try {
      releaseFile();
      await deleteClip(clip.id);
      onDeleted?.(clip.id);
    } catch (e) {
      setError({ kind: "delete", message: errorMessage(e) });
      setReleased(false);
    } finally {
      setDeleting(false);
    }
  }

  // Focus moves into the player once, when it opens. Callers may pass a new onClose on every
  // render; re-running this on each would pull focus away from the control in use.
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  // Left / Right go to another clip; read by the key handler, which is attached once.
  const arrowKey = useRef<(e: KeyboardEvent) => void>(() => {});
  useEffect(() => {
    const arrow = arrivedBy === "previous" ? previousRef.current : arrivedBy === "next" ? nextRef.current : null;
    (arrow ?? dialogRef.current)?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        arrowKey.current(e);
        return;
      }
      if (e.key !== "Escape") return;
      // The trim question is answered "Cancel", as a click on the background does.
      if (confirmingTrimRef.current) setConfirmingTrim(false);
      else if (leavingRef.current) setLeaving(null);
      // In full screen Escape only leaves it (where the webview lets the page see the key).
      else if (document.fullscreenElement) void document.exitFullscreen?.().catch(() => {});
      else onCloseRef.current();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  // Says which clip this is when it was reached with an arrow.
  useEffect(() => {
    if (!arrivedBy) return;
    const said = `${arrivedBy === "next" ? "Next" : "Previous"} clip: ${clip.name}`;
    const timer = window.setTimeout(() => announce(said), ANNOUNCE_DELAY_MS);
    return () => window.clearTimeout(timer);
    // Once, for the clip it arrived at (the Player is keyed on it).
  }, []);

  useEffect(() => {
    if (leaving) stayRef.current?.focus();
  }, [leaving]);

  // Hidden to the tray or minimised: play stops (nobody is watching).
  useEffect(
    () =>
      onVisibilityChange((visible) => {
        if (!visible) videoRef.current?.pause();
      }),
    [],
  );

  useEffect(() => {
    if (!refocusPlay.current) return;
    refocusPlay.current = false;
    playButtonRef.current?.focus();
  });

  // The held frame goes when the new file has loaded (or failed). Only as a last resort, if the
  // source is back and the video never reports at all, it goes after a while; the remix itself
  // may take as long as it needs.
  useEffect(() => {
    if (!holding || released || unplayable) return;
    const timer = window.setTimeout(() => setHolding(false), HOLD_LIMIT_MS);
    return () => window.clearTimeout(timer);
  }, [holding, released, unplayable]);

  const ticked = pending ?? clip.tracks.filter((t) => t.inMix).map((t) => t.index);

  async function toggle(index: number, on: boolean) {
    // The switches do nothing while a change runs or a trim is being confirmed (aria-disabled,
    // so focus stays on them), so changes never overlap and the result is always the last
    // choice.
    if (pending !== null || trimming || confirmingTrim) return;
    const next = on ? [...ticked, index].sort((a, b) => a - b) : ticked.filter((i) => i !== index);
    setPending(next);
    setToggling(index);
    setError(null);
    releaseFile();
    try {
      const updated = await setClipMix(clip.id, next);
      onChanged(updated);
      setUnplayable(false);
      setVersion((v) => v + 1);
    } catch (e) {
      setError({ kind: "mix", message: errorMessage(e) });
    } finally {
      setPending(null);
      setToggling(null);
      setReleased(false); // the source comes back: the new version on success, else the old one
    }
  }

  /** Draws the current frame onto the hold canvas; false when there is no frame to draw. */
  function holdFrame(video: HTMLVideoElement): boolean {
    const canvas = holdRef.current;
    if (!canvas || !video.videoWidth || !video.videoHeight) return false;
    canvas.width = video.videoWidth;
    canvas.height = video.videoHeight;
    try {
      const context = canvas.getContext("2d");
      if (!context) return false;
      context.drawImage(video, 0, 0);
      return true;
    } catch {
      return false;
    }
  }

  function releaseFile() {
    const video = videoRef.current;
    if (!video) return;
    resume.current = { time: video.currentTime, paused: video.paused };
    awaitingSeek.current = false;
    video.pause();
    // Rendered at once: a rewrite that fails quickly must not have its "source back" batched
    // into the same render, which would leave the attribute removed below for good.
    flushSync(() => {
      setHolding(holdFrame(video));
      setReleased(true);
    });
    video.removeAttribute("src");
    video.load();
  }

  /** The video's own length, once it reports one. */
  function readDuration() {
    const d = videoRef.current?.duration;
    if (d !== undefined && Number.isFinite(d) && d > 0) setMediaDuration(d);
  }

  function onLoadedMetadata() {
    const video = videoRef.current;
    if (!video) return;
    setUnplayable(false);
    readDuration();
    if (video.videoWidth > 0 && video.videoHeight > 0) setRatio(video.videoWidth / video.videoHeight);
    const at = resume.current;
    if (!at) return;
    resume.current = null;
    awaitingSeek.current = at.time > 0;
    video.currentTime = at.time;
    // Pausing now also stops autoplay from starting it again.
    if (at.paused) video.pause();
    else video.play().catch(() => {});
  }

  function onLoadedData() {
    if (!awaitingSeek.current) setHolding(false);
  }

  function onSeeked() {
    if (!awaitingSeek.current) return;
    awaitingSeek.current = false;
    setHolding(false);
  }

  const duration = mediaDuration ?? clip.durationMs / 1000;
  const selection = range ?? fullRange(duration);
  const trimmed = range !== null && isTrimmed(range, duration);
  const mixBusy = pending !== null;
  const noSource = released || unplayable;
  // A rewrite of the file runs (or the clip is going): nothing else may start one.
  const locked = mixBusy || trimming || deleting || normalising;
  // The latest handles and lock, for a trim that starts after an await (the draft check).
  const live = useRef({ selection, locked, mixBusy });
  live.current = { selection, locked, mixBusy };

  function togglePlayback() {
    const video = videoRef.current;
    if (video && !noSource) togglePlay(video, selection, trimmed);
  }

  /** Trim was pressed: asks first if that discards an Editor draft. */
  async function requestTrim() {
    if (locked || checkingDraft.current || !trimmed) return;
    checkingDraft.current = true;
    let draft: boolean;
    try {
      draft = await editorHasDraft(clip.id);
    } catch {
      // Not known: ask rather than lose an edit without a word.
      draft = true;
    } finally {
      checkingDraft.current = false;
    }
    if (draft) setConfirmingTrim(true);
    else void runTrim();
  }

  async function runTrim() {
    // As they are now: the handles may have moved while the draft was checked.
    const { selection: cut, locked: busy, mixBusy: mixing } = live.current;
    if (busy) {
      // An audio change started while the draft was checked: say why nothing happens.
      if (mixing) {
        setConfirmingTrim(false);
        setError({ kind: "trim", message: "an audio change started first. Press Trim again when it has finished." });
      }
      return;
    }
    setConfirmingTrim(false);
    setTrimming(true);
    setError(null);
    refocusPlay.current = false;
    releaseFile();
    try {
      const updated = await trimClip(clip.id, Math.round(cut.start * 1000), Math.round(cut.end * 1000));
      // The new file plays from its start (its times are no longer the old ones).
      resume.current = { time: 0, paused: resume.current?.paused ?? true };
      refocusPlay.current = dialogRef.current?.querySelector(".ow-trim-actions")?.contains(document.activeElement) ?? false;
      onChanged(updated);
      setUnplayable(false);
      setVersion((v) => v + 1);
      setMediaDuration(null);
      setRange(null);
      setDraftGone(true);
      // The real length: the start may have moved back to a key frame.
      announce(`Trimmed. The clip is now ${formatDuration(updated.durationMs)} long.`);
    } catch (e) {
      if (hasErrorMarker(e, "trim-library")) {
        // The file is the trimmed one; only its library entry is out of date. It plays from
        // its start, like any trimmed clip.
        resume.current = { time: 0, paused: resume.current?.paused ?? true };
        setUnplayable(false);
        setVersion((v) => v + 1);
        setMediaDuration(null);
        setRange(null);
        setDraftGone(true);
        setError({ kind: "trimmed", message: errorMessage(e) });
      } else {
        setError({ kind: "trim", message: errorMessage(e) });
      }
    } finally {
      setTrimming(false);
      setReleased(false); // the source comes back: the trimmed file on success, else the old one
    }
  }

  async function normalise() {
    if (locked) return;
    const id = clip.id;
    // The wait may end (or time out) after this Player was closed or replaced by another
    // clip's: then nothing of it may act, least of all tell the backend which clip is open.
    const stillShown = () => mountedRef.current && clipIdRef.current === id;
    setNormalising(true);
    setError(null);
    setNormaliseNote(null);
    releaseFile();
    // Before asking, so the ending cannot be missed.
    const ended = waitForLoudness(id, NORMALISE_WAIT_MS);
    try {
      await normaliseClip(id, true);
      const event = await ended;
      if (!stillShown()) return;
      if (event === null) {
        setNormaliseNote("Normalising is taking longer than expected; it goes on in the background.");
        // The player takes its file back: the job must not count on the release any more.
        setOpenClip(id).catch(() => {});
      } else if (event.phase === "queued" || event.phase === "dropped") {
        // It has to wait (in use elsewhere, no room on the drive…) or was given up: the clip
        // plays as it is.
        if (event.message) setNormaliseNote(event.message);
      } else if (event.phase === "failed") {
        setError({ kind: "normalise", message: errorMessage({ message: event.message ?? "" }) });
      } else if (event.phase === "done") {
        // The file may be a new one (the library reloads the clip with its loudness).
        setUnplayable(false);
        setVersion((v) => v + 1);
        announce("Loudness normalised.");
      }
    } catch (e) {
      if (stillShown()) setError({ kind: "normalise", message: errorMessage(e) });
    } finally {
      if (stillShown()) {
        setNormalising(false);
        setReleased(false); // the source comes back: the normalised file, else the old one
      }
    }
  }

  function showInFolder() {
    setRevealError(null);
    revealClip(clip.id).catch((e) => setRevealError(errorMessage(e)));
  }

  async function toggleFavourite() {
    const id = clip.id;
    setFavouriteError(null);
    try {
      const updated = await setClipFavourite(id, !clip.favourite);
      if (mountedRef.current && clipIdRef.current === id) onChanged(updated);
    } catch (e) {
      if (mountedRef.current && clipIdRef.current === id) setFavouriteError(errorMessage(e));
    }
  }

  // Another clip may be opened only while nothing runs on this one and no question is open.
  const canGo = !locked && !confirmingTrim && !confirmingDelete && leaving === null;
  const goTo = (direction: Direction) => (direction === "previous" ? onPrevious : onNext);

  /** An arrow or key asked for the previous / next clip. */
  function go(direction: Direction) {
    if (!canGo || checkingDraft.current || !goTo(direction)) return;
    // Handles moved but not applied: ask before they are lost.
    if (trimmed) setLeaving(direction);
    else goTo(direction)?.();
  }

  function leave() {
    const direction = leaving;
    setLeaving(null);
    if (direction) goTo(direction)?.();
  }

  arrowKey.current = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.ctrlKey || e.altKey || e.shiftKey || e.metaKey || arrowsAreTheControls(e.target)) return;
    // Not while a menu or another dialog (over this one) is open.
    const dialogs = Array.from(document.querySelectorAll("[role=dialog], [role=alertdialog]"));
    if (document.querySelector("[role=menu]") || dialogs.some((d) => d !== dialogRef.current)) return;
    const direction: Direction = e.key === "ArrowLeft" ? "previous" : "next";
    if (!goTo(direction)) return;
    e.preventDefault();
    go(direction);
  };

  function onFramePointerMove() {
    setPointerActive(true);
    window.clearTimeout(pointerTimer.current);
    pointerTimer.current = window.setTimeout(() => setPointerActive(false), POINTER_IDLE_MS);
  }

  function onFramePointerLeave() {
    window.clearTimeout(pointerTimer.current);
    setPointerActive(false);
  }

  function arrow(direction: Direction) {
    if (!goTo(direction)) return null;
    const label = direction === "previous" ? previousLabel : nextLabel;
    return (
      <button
        ref={direction === "previous" ? previousRef : nextRef}
        type="button"
        className={`ow-player-nav is-${direction}`}
        aria-label={label}
        data-tip={label}
        aria-disabled={!canGo}
        onClick={() => go(direction)}
        onDoubleClick={(e) => e.stopPropagation()}
      >
        {direction === "previous" ? <ChevronLeftIcon size={26} /> : <ChevronRightIcon size={26} />}
      </button>
    );
  }

  // A plain primary click that starts and ends on the empty background (around the video and
  // the panels, not on them or the title) closes the player, like Back. A press that starts
  // elsewhere (the video's scrubber, a text selection) never counts. While the delete
  // confirmation or a menu is open, the click only dismisses that.
  const pressOnEmpty = useRef(false);
  const isEmpty = (target: EventTarget | null) =>
    target instanceof HTMLElement && target.matches(".ow-player, .ow-player-body, .ow-player-stage");
  function onBackgroundPointerDown(e: ReactPointerEvent<HTMLDivElement>) {
    const plain = e.button === 0 && !e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey;
    pressOnEmpty.current = plain && isEmpty(e.target) && !document.querySelector("[role=menu]");
  }
  function onBackgroundPointerUp(e: ReactPointerEvent<HTMLDivElement>) {
    // The click of a press that ends on a panel goes to the common ancestor: not empty space.
    if (!isEmpty(e.target)) pressOnEmpty.current = false;
  }
  function onBackgroundClick(e: ReactMouseEvent<HTMLDivElement>) {
    const pressed = pressOnEmpty.current;
    pressOnEmpty.current = false;
    if (!pressed || !isEmpty(e.target) || e.button !== 0) return;
    if (confirmingDelete || confirmingTrim || leaving) {
      setConfirmingDelete(false);
      setConfirmingTrim(false);
      setLeaving(null);
      return;
    }
    onClose();
  }

  const errorText =
    error === null
      ? null
      : error.kind === "trimmed"
        ? error.message
        : `${
            error.kind === "delete"
              ? "Could not delete the clip"
              : error.kind === "trim"
                ? "Could not trim the clip"
                : error.kind === "normalise"
                  ? "Could not normalise the loudness"
                  : "Could not change the audio"
          }: ${error.message}`;
  const fullscreenErrors = [
    revealError,
    favouriteError && `Could not change the favourite: ${favouriteError}`,
    errorText,
  ].filter((line): line is string => Boolean(line));

  // What the trim question's "Go to the next …" goes to.
  const leavingTo = (leaving === "previous" ? previousLabel : nextLabel).toLowerCase().includes("screenshot") ? "screenshot" : "clip";
  const date = new Date(clip.createdAt * 1000);
  // A clip imported from Medal: no audio-track switches and no Editor (the backend refuses both).
  const imported = clip.origin === "medal";

  return (
    <div
      ref={dialogRef}
      className="ow-player"
      role="dialog"
      aria-modal="true"
      aria-label={clip.name}
      tabIndex={-1}
      onPointerDown={onBackgroundPointerDown}
      onPointerUp={onBackgroundPointerUp}
      onClick={onBackgroundClick}
      onKeyDown={(e) => {
        if (e.key !== " " || e.ctrlKey || e.altKey || e.metaKey || spaceIsTheControls(e.target)) return;
        e.preventDefault();
        togglePlayback();
      }}
    >
      {/* Announcements (e.g. the editor's toast) while this modal hides everything else. */}
      <LiveRegion />
      <div className="ow-player-head">
        <button
          type="button"
          className="ow-icon-button ow-player-back"
          aria-label="Close"
          data-tip="Back to the library (Esc)"
          onClick={onClose}
        >
          <BackIcon size={18} />
        </button>
        <div className="ow-player-heading">
          <h2 className="ow-player-title">{clip.name}</h2>
          <span className="ow-player-sub">
            {clip.gameName} · {dateFormat.format(date)}
            {imported && <span className="ow-origin-mark">Imported from Medal</span>}
          </span>
        </div>
      </div>

      <div className="ow-player-body">
        <div className="ow-player-stage">
          <div
            ref={screenRef}
            className={fullscreen ? "ow-player-screen is-fullscreen" : "ow-player-screen"}
            style={{ "--ratio": ratio } as CSSProperties}
          >
          <div
            className={pointerActive ? "ow-video-frame is-pointer-active" : "ow-video-frame"}
            data-testid="video-frame"
            style={{ "--ratio": ratio } as CSSProperties}
            onPointerMove={onFramePointerMove}
            onPointerLeave={onFramePointerLeave}
          >
            <video
              ref={videoRef}
              className="ow-player-video"
              src={released ? undefined : clipVideoUrl(clip, version)}
              poster={thumbnailUrl(clip) ?? undefined}
              autoPlay
              hidden={unplayable}
              onClick={togglePlayback}
              onDoubleClick={toggleFullscreen}
              onLoadedMetadata={onLoadedMetadata}
              onDurationChange={readDuration}
              onLoadedData={onLoadedData}
              onSeeked={onSeeked}
              // While the file is let go for a remix there is no source; that is not a failure.
              // The frame keeps its box (and a held last frame) and says so inside it.
              onError={() => {
                if (released) return;
                setUnplayable(true);
              }}
            />
            <canvas ref={holdRef} className="ow-video-hold" hidden={!holding} aria-hidden="true" />
            {unplayable && (
              <p className="ow-error ow-video-error" role="alert">
                This clip could not be played: <span className="ow-path">{clip.path}</span>
              </p>
            )}
            {(mixBusy || trimming || normalising) && (
              <span className="ow-video-busy" role="status">
                <span className="ow-spinner" aria-hidden="true" />
                {trimming ? "Trimming…" : normalising ? "Normalising loudness…" : "Updating mix…"}
              </span>
            )}
            {arrow("previous")}
            {arrow("next")}
            <button
              type="button"
              className={clip.favourite ? "ow-star ow-player-star is-on" : "ow-star ow-player-star"}
              aria-label={clip.favourite ? `Remove ${clip.name} from favourites` : `Add ${clip.name} to favourites`}
              data-tip={clip.favourite ? "Remove from favourites" : "Add to favourites"}
              onDoubleClick={(e) => e.stopPropagation()}
              onClick={() => void toggleFavourite()}
            >
              <StarIcon size={18} filled={clip.favourite} />
            </button>
          </div>
          <PlayerBar
            videoRef={videoRef}
            duration={duration}
            range={selection}
            trimmed={trimmed}
            noSource={noSource}
            locked={locked}
            onRangeChange={setRange}
            onTrim={() => void requestTrim()}
            confirming={confirmingTrim}
            onConfirm={() => void runTrim()}
            onCancelConfirm={() => setConfirmingTrim(false)}
            fullscreen={fullscreen}
            onFullscreen={toggleFullscreen}
            playButtonRef={playButtonRef}
          />
          {/* Full screen hides the side panel: its errors show over the screen instead. */}
          {fullscreen && fullscreenErrors.length > 0 && (
            <div className="ow-fullscreen-errors">
              {fullscreenErrors.map((line) => (
                <p key={line} className="ow-error" role="alert">
                  {line}
                </p>
              ))}
            </div>
          )}
          {leaving && (
            <div className="ow-confirm ow-leave-confirm" role="group" aria-label="Leave the trim selection">
              <span>Your trim selection is not applied. Go to the {leaving} {leavingTo} anyway?</span>
              <div className="ow-row">
                <button ref={stayRef} type="button" className="ow-button ow-button-small" onClick={() => setLeaving(null)}>
                  Stay
                </button>
                <button type="button" className="ow-button ow-button-small ow-button-primary" onClick={leave}>
                  Go to the {leaving} {leavingTo}
                </button>
              </div>
            </div>
          )}
          </div>
        </div>

        <aside className="ow-player-side" aria-label="Clip details">
          {clip.tracks.length > 0 && !imported && (
            <fieldset className="ow-panel" aria-busy={mixBusy || trimming}>
              <legend className="ow-panel-title ow-sr-only">Audio in this clip</legend>
              <span className="ow-panel-title" aria-hidden="true">
                Audio tracks
              </span>
              <div className="ow-tracks">
                {clip.tracks.map((t) => {
                  const on = ticked.includes(t.index);
                  return (
                    <label key={t.index} className={on ? "ow-track is-on" : "ow-track"}>
                      <span className="ow-track-icon" aria-hidden="true">
                        {trackIcon(t.label)}
                      </span>
                      <span className="ow-track-label">{t.label}</span>
                      <input
                        type="checkbox"
                        className="ow-switch"
                        checked={on}
                        aria-disabled={mixBusy || trimming || confirmingTrim}
                        aria-busy={toggling === t.index}
                        onChange={(e) => void toggle(t.index, e.target.checked)}
                      />
                    </label>
                  );
                })}
              </div>
              <p className="ow-panel-note">Changes rewrite the clip's sound; the video is kept.</p>
            </fieldset>
          )}

          <section className="ow-panel" aria-label="Details">
            <span className="ow-panel-title" aria-hidden="true">
              Details
            </span>
            <dl className="ow-facts-compact">
              <dt>Length</dt>
              <dd>{formatDuration(clip.durationMs)}</dd>
              <dt>Size</dt>
              <dd>{formatSize(clip.sizeBytes)}</dd>
              <dt>Saved</dt>
              <dd>{dateFormat.format(date)}</dd>
              {(clip.loudness || canNormalise(clip)) && (
                <>
                  <dt>Loudness</dt>
                  <dd className="ow-loudness">
                    <span>{normalising ? "Normalising…" : queued ? "Waiting to normalise" : loudnessText(clip)}</span>
                    {canNormalise(clip) && !normalising && (
                      // Also while queued: a queued clip waits while it is open here, and this
                      // lets go of the file so it runs now.
                      <button
                        type="button"
                        className="ow-button ow-button-small"
                        disabled={locked}
                        data-tip="Bring this clip's sound to the same loudness as other clips"
                        onClick={() => void normalise()}
                      >
                        Normalise
                      </button>
                    )}
                  </dd>
                </>
              )}
              {clip.tags.length > 0 && (
                <>
                  <dt>Tags</dt>
                  <dd className="ow-tags">
                    {clip.tags.map((tag) => (
                      <span key={tag} className="ow-tag ow-tag-static">
                        {tag}
                      </span>
                    ))}
                  </dd>
                </>
              )}
            </dl>
            {confirmingDelete ? (
              <div className="ow-confirm ow-confirm-danger" role="group" aria-label="Confirm delete">
                <span>Delete this clip? It goes to the Recycle Bin if the drive has one.</span>
                <div className="ow-row">
                  <button
                    type="button"
                    className="ow-button ow-button-small"
                    disabled={deleting}
                    onClick={() => setConfirmingDelete(false)}
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="ow-button ow-button-small ow-button-danger-fill"
                    disabled={deleting}
                    onClick={() => void confirmDelete()}
                  >
                    Delete
                  </button>
                </div>
              </div>
            ) : (
              <div className="ow-player-actions">
                {onEdit && !imported && (
                  <button type="button" className="ow-button" onClick={onEdit} disabled={locked}>
                    <ScissorsIcon size={16} />
                    Edit
                  </button>
                )}
                <button type="button" className="ow-button" onClick={showInFolder} disabled={trimming}>
                  <FolderIcon size={16} />
                  Show in folder
                </button>
                <button
                  type="button"
                  className="ow-button ow-button-danger"
                  onClick={() => setConfirmingDelete(true)}
                  disabled={trimming}
                >
                  <TrashIcon size={16} />
                  Delete
                </button>
              </div>
            )}
            {normaliseNote && (
              <p className="ow-panel-note" role="status">
                {normaliseNote}
              </p>
            )}
            {notice && !draftGone && (
              <p className="ow-panel-note" role="status">
                {notice}
              </p>
            )}
            {!fullscreen && revealError && (
              <p className="ow-error" role="alert">
                {revealError}
              </p>
            )}
            {!fullscreen && favouriteError && (
              <p className="ow-error" role="alert">
                Could not change the favourite: {favouriteError}
              </p>
            )}
          </section>

          {!fullscreen && errorText && (
            <p className="ow-error" role="alert">
              {errorText}
            </p>
          )}
        </aside>
      </div>
    </div>
  );
}
