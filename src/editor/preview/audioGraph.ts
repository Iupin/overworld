// Web Audio routing for the preview's track elements: element -> GainNode -> speakers, so a
// track can be boosted up to +12 dB (an element's own volume stops at 1). The context runs only
// while the preview plays: resume() on play, suspend() on pause (also when the window is
// hidden). A context created before any user gesture starts suspended (browser autoplay rule);
// play is always started by a gesture, and the first pointer or key press also resumes it if
// play is wanted. Without Web Audio the element volume stands in (no boost).
//
// The asset protocol answers with CORS headers for the app's origin, so the elements load with
// crossOrigin="anonymous" and their sound is not muted by the context.

import type { AudioOutput } from "./engine";

/** What is used of an AudioContext (fakeable). */
export interface AudioContextLike {
  readonly state: string;
  readonly destination: unknown;
  createMediaElementSource(el: HTMLMediaElement): { connect(node: unknown): unknown; disconnect(): void };
  createGain(): { gain: { value: number }; connect(node: unknown): unknown; disconnect(): void };
  resume(): Promise<void>;
  suspend(): Promise<void>;
  close(): Promise<void>;
}

export interface AudioGraph extends AudioOutput {
  dispose(): void;
}

function defaultContext(): AudioContextLike | null {
  const Ctor = (window as unknown as { AudioContext?: new () => AudioContextLike }).AudioContext;
  if (!Ctor) return null;
  try {
    return new Ctor();
  } catch {
    return null;
  }
}

export function createAudioGraph(
  elements: Map<number, HTMLMediaElement>,
  createContext: () => AudioContextLike | null = defaultContext,
): AudioGraph {
  const ctx = createContext();
  const gains = new Map<number, ReturnType<AudioContextLike["createGain"]>>();
  const sources: ReturnType<AudioContextLike["createMediaElementSource"]>[] = [];
  if (ctx) {
    for (const [index, el] of elements) {
      try {
        const source = ctx.createMediaElementSource(el);
        const gain = ctx.createGain();
        source.connect(gain);
        gain.connect(ctx.destination);
        sources.push(source);
        gains.set(index, gain);
      } catch {
        // This element plays directly; its volume stands in.
      }
    }
  }

  // Whether sound is wanted (the preview plays).
  let running = false;
  const resume = () => {
    running = true;
    if (ctx && ctx.state === "suspended") ctx.resume().catch(() => {});
  };
  const suspend = () => {
    running = false;
    if (ctx && ctx.state === "running") ctx.suspend().catch(() => {});
  };
  // The first gesture grants the page audio; from then on resume() works by itself.
  const onGesture = () => {
    removeGestureListeners();
    if (running && ctx && ctx.state === "suspended") ctx.resume().catch(() => {});
  };
  const removeGestureListeners = () => {
    document.removeEventListener("pointerdown", onGesture, true);
    document.removeEventListener("keydown", onGesture, true);
  };
  if (ctx) {
    document.addEventListener("pointerdown", onGesture, true);
    document.addEventListener("keydown", onGesture, true);
  }

  return {
    setGain(index, gain) {
      const node = gains.get(index);
      if (node) {
        node.gain.value = gain;
        return;
      }
      const el = elements.get(index);
      if (el) el.volume = Math.min(1, Math.max(0, gain));
    },
    resume,
    suspend,
    dispose() {
      removeGestureListeners();
      for (const n of [...sources, ...gains.values()]) {
        try {
          n.disconnect();
        } catch {
          // already disconnected
        }
      }
      gains.clear();
      ctx?.close().catch(() => {});
    },
  };
}
