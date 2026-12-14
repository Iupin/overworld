// The clip card's hover preview: after the pointer (or keyboard focus) rests on the card, a
// muted video of the clip appears over the thumbnail. With the pointer it scrubs — the
// pointer's position across the card picks the moment; with focus it plays. The video is
// created only when the preview starts and let go when it ends, only one preview is alive
// at a time, and nothing starts when the window is hidden or reduced motion is asked for.
// If the video fails, the thumbnail stays.

import { useCallback, useEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { clipVideoUrl } from "../lib/clipUrls";
import { claimPreview, PREVIEW_DELAY_MS } from "../lib/preview";
import type { Clip } from "../types";
import { isDocumentHidden, onVisibilityChange, prefersReducedMotion } from "../lib/visibility";

type Mode = "scrub" | "play";

export interface HoverPreview {
  active: boolean;
  mode: Mode;
  /** Where the scrub is, 0–1. */
  at: number;
  /** The preview video element while active, else null. */
  video: ReactNode;
  onPointerEnter: (e: PointerEvent<HTMLElement>) => void;
  onPointerMove: (e: PointerEvent<HTMLElement>) => void;
  onPointerLeave: () => void;
  startFromFocus: () => void;
  stopFocus: () => void;
  stop: () => void;
}

const fraction = (e: PointerEvent<HTMLElement>) => {
  const box = e.currentTarget.getBoundingClientRect();
  return box.width > 0 ? Math.min(1, Math.max(0, (e.clientX - box.left) / box.width)) : 0;
};

export function useHoverPreview(clip: Pick<Clip, "path" | "sizeBytes" | "durationMs">): HoverPreview {
  const { durationMs } = clip;
  const [active, setActive] = useState(false);
  const [mode, setMode] = useState<Mode>("scrub");
  const [ready, setReady] = useState(false);
  const [at, setAt] = useState(0);
  const failed = useRef(false);
  const timer = useRef(0);
  const release = useRef<(() => void) | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const wantedAt = useRef(0);
  const frame = useRef(0);
  /** The position last sought to (-1: none yet), so a finished seek only starts another when the pointer moved. */
  const sought = useRef(-1);

  const stop = useCallback(() => {
    window.clearTimeout(timer.current);
    timer.current = 0;
    cancelAnimationFrame(frame.current);
    release.current?.();
    release.current = null;
    setActive(false);
    setReady(false);
  }, []);

  const arm = useCallback(
    (how: Mode) => {
      if (failed.current || prefersReducedMotion() || isDocumentHidden()) return;
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => {
        timer.current = 0;
        if (isDocumentHidden()) return;
        release.current = claimPreview(stop);
        sought.current = -1;
        setMode(how);
        setActive(true);
      }, PREVIEW_DELAY_MS);
    },
    [stop],
  );

  // A hidden window stops the preview; leaving the page (unmount) too.
  useEffect(() => onVisibilityChange((visible) => !visible && stop()), [stop]);
  useEffect(() => stop, [stop]);

  // Lets go of the file when the preview ends: React removes the element, but the media
  // pipeline only closes the file once the source is cleared.
  useEffect(() => {
    if (!active) return;
    const video = videoRef.current;
    return () => {
      if (!video) return;
      video.pause?.();
      video.removeAttribute("src");
      try {
        video.load();
      } catch {
        // jsdom has no media pipeline.
      }
    };
  }, [active]);

  const seek = useCallback(() => {
    frame.current = 0;
    const video = videoRef.current;
    if (!video || video.readyState < 1 || video.seeking) return;
    if (Math.abs(wantedAt.current - sought.current) < 0.002) return;
    sought.current = wantedAt.current;
    const duration = Number.isFinite(video.duration) ? video.duration : durationMs / 1000;
    video.currentTime = Math.min(duration - 0.05, Math.max(0, wantedAt.current * duration));
  }, [durationMs]);

  const onPointerEnter = useCallback(
    (e: PointerEvent<HTMLElement>) => {
      if (e.pointerType === "touch") return;
      wantedAt.current = fraction(e);
      setAt(wantedAt.current);
      arm("scrub");
    },
    [arm],
  );

  const onPointerMove = useCallback(
    (e: PointerEvent<HTMLElement>) => {
      wantedAt.current = fraction(e);
      setAt(wantedAt.current);
      if (active && mode === "scrub" && !frame.current) frame.current = requestAnimationFrame(seek);
    },
    [active, mode, seek],
  );

  const video = active ? (
    <video
      ref={videoRef}
      className={ready ? "is-ready" : undefined}
      src={clipVideoUrl(clip)}
      muted
      playsInline
      preload="auto"
      loop={mode === "play"}
      autoPlay={mode === "play"}
      aria-hidden="true"
      tabIndex={-1}
      data-preview=""
      onLoadedMetadata={mode === "scrub" ? seek : undefined}
      onLoadedData={() => setReady(true)}
      onSeeked={() => {
        // A newer position may have arrived while seeking.
        if (mode === "scrub" && !frame.current) frame.current = requestAnimationFrame(seek);
      }}
      onError={() => {
        failed.current = true;
        stop();
      }}
    />
  ) : null;

  return {
    active,
    mode,
    at,
    video,
    onPointerEnter,
    onPointerMove,
    onPointerLeave: stop,
    startFromFocus: () => arm("play"),
    stopFocus: stop,
    stop,
  };
}
