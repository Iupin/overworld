// Clip playback in a modal, with the choice of which audio tracks are in the clip's mix, and
// Delete (with the same confirmation as the card).

import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { deleteClip, setClipMix } from "../api";
import { errorMessage } from "../lib/errors";
import type { Clip } from "../types";

interface Props {
  clip: Clip;
  onClose: () => void;
  /** Receives the clip returned by setClipMix. */
  onChanged: (clip: Clip) => void;
  /** Called after the clip was deleted (the player is then closed by its owner). */
  onDeleted?: (id: number) => void;
}

export default function Player({ clip, onClose, onChanged, onDeleted }: Props) {
  const videoRef = useRef<HTMLVideoElement>(null);
  // Bumped after each remix: the file on disk was rewritten, so the source must not be cached.
  const [version, setVersion] = useState(0);
  // While the mix is rebuilt the video lets go of the file: Windows refuses to rewrite a file
  // that is open elsewhere. Where to pick up again once the source is back.
  const [released, setReleased] = useState(false);
  const resume = useRef<{ time: number; paused: boolean } | null>(null);
  // The ticks being saved; null when the clip's own `inMix` values are shown.
  const [pending, setPending] = useState<number[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The video failed to load (file gone, unreadable, or outside what the app may read).
  const [unplayable, setUnplayable] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);

  async function confirmDelete() {
    setDeleting(true);
    setError(null);
    try {
      releaseFile();
      await deleteClip(clip.id);
      onDeleted?.(clip.id);
    } catch (e) {
      setError(errorMessage(e));
      setReleased(false);
    } finally {
      setDeleting(false);
    }
  }

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [onClose]);

  const ticked = pending ?? clip.tracks.filter((t) => t.inMix).map((t) => t.index);

  async function toggle(index: number, on: boolean) {
    const next = on ? [...ticked, index].sort((a, b) => a - b) : ticked.filter((i) => i !== index);
    setPending(next);
    setError(null);
    releaseFile();
    try {
      const updated = await setClipMix(clip.id, next);
      onChanged(updated);
      setUnplayable(false);
      setVersion((v) => v + 1);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setPending(null);
      setReleased(false); // the source comes back: the new version on success, else the old one
    }
  }

  function releaseFile() {
    const video = videoRef.current;
    if (!video) return;
    resume.current = { time: video.currentTime, paused: video.paused };
    video.pause();
    video.removeAttribute("src");
    video.load();
    setReleased(true);
  }

  function onLoadedMetadata() {
    const video = videoRef.current;
    const at = resume.current;
    if (!video || !at) return;
    resume.current = null;
    video.currentTime = at.time;
    // Pausing now also stops autoplay from starting it again.
    if (at.paused) video.pause();
    else video.play().catch(() => {});
  }

  return (
    <div className="ow-modal-backdrop" onClick={onClose}>
      <div
        className="ow-player"
        role="dialog"
        aria-modal="true"
        aria-label={clip.name}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="ow-player-head">
          <h2 className="ow-player-title">{clip.name}</h2>
          <div className="ow-row">
            <button
              type="button"
              className="ow-button ow-button-danger"
              disabled={confirmingDelete}
              onClick={() => setConfirmingDelete(true)}
            >
              Delete
            </button>
            <button type="button" className="ow-button" onClick={onClose}>
              Close
            </button>
          </div>
        </div>
        {confirmingDelete && (
          <div className="ow-card-actions" role="group" aria-label="Confirm delete">
            <span>Delete this clip? It goes to the Recycle Bin if the drive has one.</span>
            <button
              type="button"
              className="ow-button ow-button-primary"
              disabled={deleting}
              onClick={() => void confirmDelete()}
            >
              Delete
            </button>
            <button type="button" className="ow-button" disabled={deleting} onClick={() => setConfirmingDelete(false)}>
              Cancel
            </button>
          </div>
        )}
        {unplayable && (
          <p className="ow-error" role="alert">
            This clip could not be played: <span className="ow-path">{clip.path}</span>
          </p>
        )}
        <video
          ref={videoRef}
          className="ow-player-video"
          src={released ? undefined : `${convertFileSrc(clip.path)}?v=${version}`}
          controls
          autoPlay
          hidden={unplayable}
          onLoadedMetadata={() => {
            setUnplayable(false);
            onLoadedMetadata();
          }}
          // While the file is let go for a remix there is no source; that is not a failure.
          onError={() => !released && setUnplayable(true)}
        />
        {clip.tracks.length > 0 && (
          <fieldset className="ow-tracks">
            <legend className="ow-label">Audio in this clip</legend>
            {clip.tracks.map((t) => (
              <label key={t.index} className="ow-track">
                <input
                  type="checkbox"
                  checked={ticked.includes(t.index)}
                  disabled={pending !== null}
                  onChange={(e) => void toggle(t.index, e.target.checked)}
                />
                {t.label}
              </label>
            ))}
            {pending !== null && (
              <span className="ow-muted" role="status">
                Updating audio…
              </span>
            )}
          </fieldset>
        )}
        {error && (
          <p className="ow-error" role="alert">
            {confirmingDelete ? "Could not delete the clip" : "Could not change the audio"}: {error}
          </p>
        )}
      </div>
    </div>
  );
}
