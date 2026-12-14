// Starting play in the Player: inside the trim handles once they moved (see lib/trimRange).

import { playFrom, type TrimRange } from "../lib/trimRange";

/** Plays `video`, from the start handle when the playhead is outside the selection. */
export function startPlay(video: HTMLVideoElement, range: TrimRange, trimmed: boolean): void {
  const from = playFrom(video.currentTime, range, trimmed);
  if (from !== null) video.currentTime = from;
  video.play().catch(() => {});
}

/** Plays or pauses `video`. */
export function togglePlay(video: HTMLVideoElement, range: TrimRange, trimmed: boolean): void {
  if (video.paused) startPlay(video, range, trimmed);
  else video.pause();
}
