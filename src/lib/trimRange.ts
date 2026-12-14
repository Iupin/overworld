// The Player's trim selection: two handles on the clip's timeline, in seconds. The handles
// stay inside the clip and at least MIN_SPAN_S apart; play keeps inside them once they moved.

export interface TrimRange {
  start: number;
  end: number;
}

/** The shortest selection (the backend refuses a shorter trim too). */
export const MIN_SPAN_S = 1;

/** Below this a handle counts as at its end (drag and rounding noise). */
const AT_END_S = 0.001;

export const fullRange = (duration: number): TrimRange => ({ start: 0, end: duration });

/** Whether either handle is off its end of the clip. */
export const isTrimmed = (range: TrimRange, duration: number) =>
  range.start > AT_END_S || range.end < duration - AT_END_S;

/** The range with its start at `to`, kept in `0..end - MIN_SPAN_S` (0 if the clip is too short). */
export function moveStart(range: TrimRange, to: number): TrimRange {
  const latest = Math.max(0, range.end - MIN_SPAN_S);
  return { ...range, start: Math.min(Math.max(0, to), latest) };
}

/** The range with its end at `to`, kept in `start + MIN_SPAN_S..duration` (the clip's end if too short). */
export function moveEnd(range: TrimRange, to: number, duration: number): TrimRange {
  const earliest = Math.min(duration, range.start + MIN_SPAN_S);
  return { ...range, end: Math.max(Math.min(duration, to), earliest) };
}

/** A handle's keyboard step in seconds: arrows 0.1 s (1 s with Shift), Page Up/Down 1 s. */
export function stepFor(key: string, shift: boolean): number | null {
  const fine = shift ? 1 : 0.1;
  switch (key) {
    case "ArrowRight":
    case "ArrowUp":
      return fine;
    case "ArrowLeft":
    case "ArrowDown":
      return -fine;
    case "PageUp":
      return 1;
    case "PageDown":
      return -1;
    default:
      return null;
  }
}

/** The time under `clientX` on a timeline box (clamped to the clip). */
export function timeAt(clientX: number, box: { left: number; width: number }, duration: number): number {
  if (!(box.width > 0) || !(duration > 0)) return 0;
  const fraction = Math.min(1, Math.max(0, (clientX - box.left) / box.width));
  return fraction * duration;
}

/** How close to the end handle play counts as finished (it then starts over at the start). */
const END_SLACK_S = 0.05;

/**
 * Where play starts when asked at `time`: the start handle when the handles moved and the
 * playhead is outside them (or at the end one); `null` to play on from where it is.
 */
export function playFrom(time: number, range: TrimRange, trimmed: boolean): number | null {
  if (!trimmed) return null;
  if (time < range.start || time >= range.end - END_SLACK_S) return range.start;
  return null;
}

/** "m:ss", from an hour "h:mm:ss"; rounded down like a player's clock. */
export function clock(seconds: number): string {
  const total = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}
