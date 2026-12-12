// Clip playback in a modal, with the choice of which audio tracks are in the clip's mix.

import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { setClipMix } from "../api";
import { errorMessage } from "../lib/errors";
import type { Clip } from "../types";

interface Props {
  clip: Clip;
  onClose: () => void;
  /** Receives the clip returned by setClipMix. */
  onChanged: (clip: Clip) => void;
}

export default function Player({ clip, onClose, onChanged }: Props) {
  const videoRef = useRef<HTMLVideoElement>(null);
  // Bumped after each remix: the file on disk was rewritten, so the source must not be cached.
  const [version, setVersion] = useState(0);
  const resumeAt = useRef<number | null>(null);
  // The ticks being saved; null when the clip's own `inMix` values are shown.
  const [pending, setPending] = useState<number[] | null>(null);
  const [error, setError] = useState<string | null>(null);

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
    try {
      const updated = await setClipMix(clip.id, next);
      resumeAt.current = videoRef.current?.currentTime ?? null;
      onChanged(updated);
      setVersion((v) => v + 1);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setPending(null);
    }
  }

  function onLoadedMetadata() {
    const video = videoRef.current;
    if (video && resumeAt.current !== null) {
      video.currentTime = resumeAt.current;
      resumeAt.current = null;
    }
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
          <button type="button" className="ow-button" onClick={onClose}>
            Close
          </button>
        </div>
        <video
          ref={videoRef}
          className="ow-player-video"
          src={`${convertFileSrc(clip.path)}?v=${version}`}
          controls
          autoPlay
          onLoadedMetadata={onLoadedMetadata}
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
            Could not change the audio: {error}
          </p>
        )}
      </div>
    </div>
  );
}
