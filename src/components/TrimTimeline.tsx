// The Player's timeline: the playhead (a "Position" slider) and the two trim handles ("Trim
// start", "Trim end"), all keyboard sliders. A press on the track seeks there and scrubs while
// held; a handle drags (Escape puts it back) and the video shows the frame under it. The
// handles keep inside the clip and at least MIN_SPAN_S apart (see lib/trimRange).

import { useRef, type CSSProperties, type KeyboardEvent, type PointerEvent } from "react";
import { trackDrag } from "../editor/drag";
import { formatTime } from "../editor/format";
import { clock, moveEnd, moveStart, stepFor, timeAt, type TrimRange } from "../lib/trimRange";

interface Props {
  /** The clip's length in seconds. */
  duration: number;
  /** The playhead in seconds. */
  time: number;
  range: TrimRange;
  /** Whether the handles moved off the ends (the part outside them is shown cut). */
  trimmed: boolean;
  /** Seeking is off (the video has no source). */
  noSource: boolean;
  /** The handles do nothing (a trim or mix change runs). */
  locked: boolean;
  onSeek: (time: number) => void;
  /** The handles moved; `show` is the time of the handle that moved (the frame to show). */
  onRangeChange: (range: TrimRange, show: number) => void;
}

/** A position's keyboard step in seconds. */
const POSITION_STEP_S = 5;

const pct = (t: number, duration: number) => `${duration > 0 ? Math.min(100, Math.max(0, (t / duration) * 100)) : 0}%`;
/** Slider values with two decimals (handles move in tenths; drags give any value). */
const value = (t: number) => Number(t.toFixed(2));
/** Handle times are kept to the millisecond (repeated 0.1 s steps add up float noise). */
const ms = (t: number) => Math.round(t * 1000) / 1000;

export default function TrimTimeline({ duration, time, range, trimmed, noSource, locked, onSeek, onRangeChange }: Props) {
  const trackRef = useRef<HTMLDivElement>(null);
  const handlesOff = locked || noSource || duration <= 0;

  const at = (clientX: number) => {
    const box = trackRef.current?.getBoundingClientRect();
    return box ? timeAt(clientX, box, duration) : 0;
  };

  function scrub(e: PointerEvent<HTMLDivElement>) {
    if (e.button !== 0 || noSource) return;
    e.preventDefault();
    onSeek(at(e.clientX));
    trackDrag(e.currentTarget, e.pointerId, {
      move: (move) => onSeek(at(move.clientX)),
      end: () => {},
    });
  }

  function move(which: "start" | "end", to: number) {
    const next = which === "start" ? moveStart(range, ms(to)) : moveEnd(range, ms(to), duration);
    onRangeChange(next, which === "start" ? next.start : next.end);
  }

  function dragHandle(which: "start" | "end", e: PointerEvent<HTMLDivElement>) {
    // The track below would seek: the handle takes the press.
    e.stopPropagation();
    if (e.button !== 0 || handlesOff) return;
    e.preventDefault();
    e.currentTarget.focus();
    const before = range;
    trackDrag(e.currentTarget, e.pointerId, {
      move: (m) => move(which, at(m.clientX)),
      end: (how) => {
        if (how === "cancel") onRangeChange(before, which === "start" ? before.start : before.end);
      },
    });
  }

  function handleKey(which: "start" | "end", e: KeyboardEvent<HTMLDivElement>) {
    if (handlesOff) return;
    const now = which === "start" ? range.start : range.end;
    const step = stepFor(e.key, e.shiftKey);
    let to: number | null = step === null ? null : now + step;
    if (e.key === "Home") to = which === "start" ? 0 : range.start;
    if (e.key === "End") to = which === "start" ? range.end : duration;
    if (to === null) return;
    e.preventDefault();
    move(which, to);
  }

  function positionKey(e: KeyboardEvent<HTMLDivElement>) {
    if (noSource) return;
    let to: number | null = null;
    if (e.key === "ArrowRight" || e.key === "ArrowUp") to = time + POSITION_STEP_S;
    if (e.key === "ArrowLeft" || e.key === "ArrowDown") to = time - POSITION_STEP_S;
    if (e.key === "PageUp") to = time + 2 * POSITION_STEP_S;
    if (e.key === "PageDown") to = time - 2 * POSITION_STEP_S;
    if (e.key === "Home") to = 0;
    if (e.key === "End") to = duration;
    if (to === null) return;
    e.preventDefault();
    onSeek(Math.min(duration, Math.max(0, to)));
  }

  const startMax = Math.max(0, range.end - 1);
  const endMin = Math.min(duration, range.start + 1);
  const style = {
    "--start": pct(range.start, duration),
    "--end": pct(range.end, duration),
    "--time": pct(time, duration),
  } as CSSProperties;

  return (
    <div className={trimmed ? "ow-timeline is-trimmed" : "ow-timeline"} style={style}>
      <div
        ref={trackRef}
        className="ow-timeline-track"
        data-testid="player-timeline"
        aria-disabled={noSource || undefined}
        onPointerDown={scrub}
      >
        <span className="ow-timeline-rail" aria-hidden="true" />
        <span className="ow-timeline-played" aria-hidden="true" />
        <span className="ow-timeline-cut is-before" aria-hidden="true" />
        <span className="ow-timeline-cut is-after" aria-hidden="true" />
        <span className="ow-timeline-selection" aria-hidden="true" />
        <div
          role="slider"
          tabIndex={0}
          className="ow-timeline-playhead"
          aria-label="Position"
          aria-valuemin={0}
          aria-valuemax={value(duration)}
          aria-valuenow={value(time)}
          aria-valuetext={`${clock(time)} of ${clock(duration)}`}
          aria-disabled={noSource || undefined}
          onKeyDown={positionKey}
        />
        <div
          role="slider"
          tabIndex={0}
          className="ow-trim-handle is-start"
          aria-label="Trim start"
          aria-valuemin={0}
          aria-valuemax={value(startMax)}
          aria-valuenow={value(range.start)}
          aria-valuetext={formatTime(range.start)}
          aria-disabled={handlesOff}
          data-tip="Trim start (← →, Shift for 1 s)"
          onPointerDown={(e) => dragHandle("start", e)}
          onKeyDown={(e) => handleKey("start", e)}
        />
        <div
          role="slider"
          tabIndex={0}
          className="ow-trim-handle is-end"
          aria-label="Trim end"
          aria-valuemin={value(endMin)}
          aria-valuemax={value(duration)}
          aria-valuenow={value(range.end)}
          aria-valuetext={formatTime(range.end)}
          aria-disabled={handlesOff}
          data-tip="Trim end (← →, Shift for 1 s)"
          onPointerDown={(e) => dragHandle("end", e)}
          onKeyDown={(e) => handleKey("end", e)}
        />
      </div>
    </div>
  );
}
