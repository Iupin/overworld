// Clip playback as a full view over the stage: the video large at the left; at the right the
// track mixer (which audio tracks are in the clip's mix), the clip's details and actions,
// with Delete behind the same confirmation as the card.
//
// A mix change rewrites the file, so the video lets go of it meanwhile (Windows refuses to
// rewrite a file that is open elsewhere). The frame keeps its size throughout: its box comes
// from the clip's aspect ratio, and the last frame is held over it until the new file has
// loaded at the old position.

import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { deleteClip, revealClip, setClipMix } from "../api";
import { errorMessage } from "../lib/errors";
import { clipVideoUrl, thumbnailUrl } from "../lib/clipUrls";
import { formatDuration } from "../lib/filter";
import type { Clip } from "../types";
import { ScissorsIcon } from "../editor/icons";
import { AppIcon, BackIcon, FolderIcon, GamepadIcon, MicIcon, SpeakerIcon, TrashIcon } from "./Icons";
import LiveRegion from "./LiveRegion";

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
}

/** Longest the last frame is held once the source is back, if the video never reports back. */
const HOLD_LIMIT_MS = 6000;

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function formatSize(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

function trackIcon(label: string): ReactNode {
  const l = label.toLowerCase();
  if (l === "game") return <GamepadIcon size={18} />;
  if (l.includes("microphone")) return <MicIcon size={18} />;
  if (l.includes("system")) return <SpeakerIcon size={18} />;
  return <AppIcon size={18} />;
}

export default function Player({ clip, onClose, onChanged, onDeleted, onEdit, notice }: Props) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  const holdRef = useRef<HTMLCanvasElement>(null);
  // Bumped after each remix: the file on disk was rewritten, so the source must not be cached.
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
  const [error, setError] = useState<{ kind: "mix" | "delete"; message: string } | null>(null);
  // The video failed to load (file gone, unreadable, or outside what the app may read).
  const [unplayable, setUnplayable] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [revealError, setRevealError] = useState<string | null>(null);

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
  useEffect(() => {
    dialogRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCloseRef.current();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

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
    // The switches do nothing while a change runs (aria-disabled, so focus stays on them), so
    // changes never overlap and the result is always the last choice.
    if (pending !== null) return;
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
    setHolding(holdFrame(video));
    video.pause();
    video.removeAttribute("src");
    video.load();
    setReleased(true);
  }

  function onLoadedMetadata() {
    const video = videoRef.current;
    if (!video) return;
    setUnplayable(false);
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

  function showInFolder() {
    setRevealError(null);
    revealClip(clip.id).catch((e) => setRevealError(errorMessage(e)));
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
    if (confirmingDelete) {
      setConfirmingDelete(false);
      return;
    }
    onClose();
  }

  const date = new Date(clip.createdAt * 1000);
  const mixBusy = pending !== null;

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
          </span>
        </div>
      </div>

      <div className="ow-player-body">
        <div className="ow-player-stage">
          <div
            className="ow-video-frame"
            data-testid="video-frame"
            style={{ "--ratio": ratio } as CSSProperties}
          >
            <video
              ref={videoRef}
              className="ow-player-video"
              src={released ? undefined : clipVideoUrl(clip, version)}
              poster={thumbnailUrl(clip) ?? undefined}
              controls
              autoPlay
              hidden={unplayable}
              onLoadedMetadata={onLoadedMetadata}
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
            {mixBusy && (
              <span className="ow-video-busy" role="status">
                <span className="ow-spinner" aria-hidden="true" />
                Updating mix…
              </span>
            )}
          </div>
        </div>

        <aside className="ow-player-side" aria-label="Clip details">
          {clip.tracks.length > 0 && (
            <fieldset className="ow-panel" aria-busy={mixBusy}>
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
                        aria-disabled={mixBusy}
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
                {onEdit && (
                  <button type="button" className="ow-button" onClick={onEdit} disabled={mixBusy || deleting}>
                    <ScissorsIcon size={16} />
                    Edit
                  </button>
                )}
                <button type="button" className="ow-button" onClick={showInFolder}>
                  <FolderIcon size={16} />
                  Show in folder
                </button>
                <button type="button" className="ow-button ow-button-danger" onClick={() => setConfirmingDelete(true)}>
                  <TrashIcon size={16} />
                  Delete
                </button>
              </div>
            )}
            {notice && (
              <p className="ow-panel-note" role="status">
                {notice}
              </p>
            )}
            {revealError && (
              <p className="ow-error" role="alert">
                {revealError}
              </p>
            )}
          </section>

          {error && (
            <p className="ow-error" role="alert">
              {error.kind === "delete" ? "Could not delete the clip" : "Could not change the audio"}: {error.message}
            </p>
          )}
        </aside>
      </div>
    </div>
  );
}
