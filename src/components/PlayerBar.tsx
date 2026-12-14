// The Player's own control bar, under the video (in place of the browser's controls): the
// timeline with the playhead and the two trim handles, then play/pause, time / length,
// mute and volume, Trim and Reset once a handle moved, and full screen. It follows the
// video's own events; while the trim handles are off their ends it stops play at the end
// handle (each frame where the webview reports frames, else at every time update).

import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { PauseIcon, PlayFilledIcon } from "../editor/icons";
import { formatDuration } from "../lib/filter";
import { clock, type TrimRange } from "../lib/trimRange";
import { togglePlay } from "./playback";
import { ExitFullscreenIcon, FullscreenIcon, MutedIcon, VolumeIcon, VolumeLowIcon } from "./playerIcons";
import TrimTimeline from "./TrimTimeline";

interface Props {
  videoRef: RefObject<HTMLVideoElement>;
  /** The clip's length in seconds. */
  duration: number;
  /** The handles (at the ends of the clip until one moves). */
  range: TrimRange;
  /** Whether a handle is off its end: Trim and Reset show, play keeps inside the handles. */
  trimmed: boolean;
  /** The video has no source (let go for a rewrite, or unplayable): play and seeking are off. */
  noSource: boolean;
  /** A trim or mix change runs: the handles and Trim do nothing. */
  locked: boolean;
  /** New handles (`null`: back at the ends). */
  onRangeChange: (range: TrimRange | null) => void;
  /** Trim was pressed. */
  onTrim: () => void;
  /** The question before a trim that discards an Editor draft is open. */
  confirming: boolean;
  onConfirm: () => void;
  onCancelConfirm: () => void;
  fullscreen: boolean;
  onFullscreen: () => void;
  playButtonRef: RefObject<HTMLButtonElement>;
}

interface Media {
  time: number;
  paused: boolean;
  volume: number;
  muted: boolean;
}

function mediaOf(video: HTMLVideoElement | null): Media {
  return {
    time: video?.currentTime ?? 0,
    paused: video?.paused ?? true,
    volume: video?.volume ?? 1,
    muted: video?.muted ?? false,
  };
}

export default function PlayerBar(props: Props) {
  const { videoRef, duration, range, trimmed, noSource, locked, onRangeChange, fullscreen, onFullscreen, playButtonRef } = props;
  const [media, setMedia] = useState<Media>(() => mediaOf(videoRef.current));
  const barRef = useRef<HTMLDivElement>(null);
  const actionsRef = useRef<HTMLDivElement>(null);
  const trimRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const wasConfirming = useRef(false);
  const refocusStart = useRef(false);

  // The event handlers below are attached once; they read the latest props from here.
  const live = useRef({ range, trimmed, noSource });
  live.current = { range, trimmed, noSource };

  /** Stops play at the end handle; true if it did. */
  function stopAtEnd(video: HTMLVideoElement): boolean {
    const { range: r, trimmed: on } = live.current;
    if (!on || video.paused || video.currentTime < r.end) return false;
    video.pause();
    video.currentTime = r.end;
    return true;
  }

  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    const onTime = () => {
      // While the file is let go the element reports 0; the bar keeps the last position.
      if (live.current.noSource) return;
      stopAtEnd(video);
      setMedia((m) => ({ ...m, time: video.currentTime }));
    };
    const onPlayState = () => setMedia((m) => ({ ...m, paused: video.paused }));
    const onVolume = () => setMedia((m) => ({ ...m, volume: video.volume, muted: video.muted }));
    const events: [string, () => void][] = [
      ["timeupdate", onTime],
      ["seeked", onTime],
      ["loadedmetadata", onTime],
      ["play", onPlayState],
      ["playing", onPlayState],
      ["pause", onPlayState],
      ["volumechange", onVolume],
    ];
    for (const [name, handler] of events) video.addEventListener(name, handler);
    return () => {
      for (const [name, handler] of events) video.removeEventListener(name, handler);
    };
    // Attached once; the handlers read the latest props from `live`.
  }, [videoRef]);

  // While playing: the playhead every frame, and the stop at the end handle on the frame.
  useEffect(() => {
    const video = videoRef.current;
    if (!video || media.paused || typeof video.requestVideoFrameCallback !== "function") return;
    let id = 0;
    const step = () => {
      if (!live.current.noSource) {
        stopAtEnd(video);
        setMedia((m) => ({ ...m, time: video.currentTime }));
      }
      id = video.requestVideoFrameCallback(step);
    };
    id = video.requestVideoFrameCallback(step);
    return () => video.cancelVideoFrameCallback(id);
  }, [videoRef, media.paused]);

  // The draft question takes the focus (on Cancel) when it opens; when it closes with the
  // focus inside it (Cancel, Escape), the focus goes back to Trim instead of the page.
  useEffect(() => {
    if (props.confirming && !wasConfirming.current) {
      cancelRef.current?.focus();
    } else if (!props.confirming && wasConfirming.current) {
      const active = document.activeElement;
      if (!active || active === document.body) trimRef.current?.focus();
    }
    wasConfirming.current = props.confirming;
  }, [props.confirming]);

  // After Reset the buttons are gone; the focus goes to the start handle instead of the page.
  useEffect(() => {
    if (!refocusStart.current) return;
    refocusStart.current = false;
    barRef.current?.querySelector<HTMLElement>(".ow-trim-handle.is-start")?.focus();
  });

  function seek(time: number) {
    const video = videoRef.current;
    if (!video || noSource) return;
    video.currentTime = time;
    setMedia((m) => ({ ...m, time }));
  }

  function changeRange(next: TrimRange, show: number) {
    const video = videoRef.current;
    // A handle shows its frame: play stops while it moves.
    if (video && !video.paused) video.pause();
    onRangeChange(next);
    seek(show);
  }

  function reset() {
    refocusStart.current = actionsRef.current?.contains(document.activeElement) ?? false;
    onRangeChange(null);
  }

  function setVolume(volume: number) {
    const video = videoRef.current;
    if (!video) return;
    video.volume = volume;
    if (volume > 0 && video.muted) video.muted = false;
    setMedia((m) => ({ ...m, volume, muted: video.muted }));
  }

  function toggleMute() {
    const video = videoRef.current;
    if (!video) return;
    video.muted = !video.muted;
    setMedia((m) => ({ ...m, muted: video.muted }));
  }

  const playing = !media.paused && !noSource;
  const shownVolume = media.muted ? 0 : media.volume;
  const span = Math.max(0, range.end - range.start);

  return (
    <div ref={barRef} className="ow-player-bar" role="group" aria-label="Playback">
      <TrimTimeline
        duration={duration}
        time={Math.min(media.time, duration)}
        range={range}
        trimmed={trimmed}
        noSource={noSource}
        locked={locked}
        onSeek={seek}
        onRangeChange={changeRange}
      />
      <div className="ow-player-bar-row">
        <button
          ref={playButtonRef}
          type="button"
          className="ow-icon-button ow-player-play"
          aria-label={playing ? "Pause" : "Play"}
          data-tip={playing ? "Pause (Space)" : "Play (Space)"}
          disabled={noSource}
          onClick={() => {
            const video = videoRef.current;
            if (video) togglePlay(video, range, trimmed);
          }}
        >
          {playing ? <PauseIcon size={18} /> : <PlayFilledIcon size={18} />}
        </button>
        <span className="ow-player-time" data-testid="player-time">
          {clock(Math.min(media.time, duration))}
          <span className="ow-player-time-total"> / {clock(duration)}</span>
        </span>
        <div className="ow-player-volume">
          <button
            type="button"
            className="ow-icon-button"
            aria-label={media.muted ? "Unmute" : "Mute"}
            data-tip={media.muted ? "Unmute" : "Mute"}
            onClick={toggleMute}
          >
            {media.muted || media.volume === 0 ? (
              <MutedIcon size={18} />
            ) : media.volume < 0.5 ? (
              <VolumeLowIcon size={18} />
            ) : (
              <VolumeIcon size={18} />
            )}
          </button>
          <input
            type="range"
            className="ow-range ow-player-volume-range"
            aria-label="Volume"
            min={0}
            max={1}
            step={0.05}
            value={shownVolume}
            style={{ "--fill": `${shownVolume * 100}%` } as CSSProperties}
            onChange={(e) => setVolume(Number(e.target.value))}
          />
        </div>
        <span className="ow-player-bar-gap" />
        {trimmed && (
          <div ref={actionsRef} className="ow-trim-actions">
            <button
              type="button"
              className="ow-button ow-button-small ow-button-quiet"
              aria-label="Reset the trim"
              data-tip="Put the handles back at the ends"
              disabled={locked}
              onClick={reset}
            >
              Reset
            </button>
            <button
              ref={trimRef}
              type="button"
              className="ow-button ow-button-small ow-button-primary ow-trim-button"
              aria-disabled={locked}
              data-tip="Cut the clip to the selection (no quality loss; starts on the key frame at or just before the start handle)"
              onClick={() => !locked && props.onTrim()}
            >
              Trim to {formatDuration(span * 1000)}
            </button>
            {props.confirming && (
              <div className="ow-confirm ow-trim-confirm" role="group" aria-label="Confirm trim">
                <span>This clip has unfinished edits in the Editor. Trimming discards them.</span>
                <div className="ow-row">
                  <button
                    ref={cancelRef}
                    type="button"
                    className="ow-button ow-button-small"
                    onClick={props.onCancelConfirm}
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="ow-button ow-button-small ow-button-primary"
                    aria-disabled={locked}
                    onClick={() => !locked && props.onConfirm()}
                  >
                    Trim
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
        <button
          type="button"
          className="ow-icon-button"
          aria-label={fullscreen ? "Exit full screen" : "Full screen"}
          data-tip={fullscreen ? "Exit full screen (Esc)" : "Full screen (double-click the video)"}
          onClick={onFullscreen}
        >
          {fullscreen ? <ExitFullscreenIcon size={18} /> : <FullscreenIcon size={18} />}
        </button>
      </div>
    </div>
  );
}
