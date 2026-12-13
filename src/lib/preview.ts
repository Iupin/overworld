// At most one hover preview is alive at a time: starting one stops the previous.

let stopCurrent: (() => void) | null = null;

/** Makes `stop` the live preview (stopping any other); returns the release for when it ends. */
export function claimPreview(stop: () => void): () => void {
  if (stopCurrent && stopCurrent !== stop) stopCurrent();
  stopCurrent = stop;
  return () => {
    if (stopCurrent === stop) stopCurrent = null;
  };
}

/** How long the pointer (or keyboard focus) rests on a card before its preview starts. */
export const PREVIEW_DELAY_MS = 450;
