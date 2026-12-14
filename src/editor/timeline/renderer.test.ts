import { afterEach, describe, expect, it, vi } from "vitest";
import { createEditorStore } from "../model/store";
import type { EditorMedia, EditProject } from "../types";
import { TimelineRenderer } from "./renderer";

const media: EditorMedia = {
  clipId: 1,
  durationS: 12,
  width: 1280,
  height: 720,
  fps: 30,
  videoPath: "v.mp4",
  tracks: [],
  filmstrip: null,
  project: null,
};
const project: EditProject = {
  version: 1,
  clipId: 1,
  segments: [
    { id: "a", start: 0, end: 4, speed: 1 },
    { id: "b", start: 6, end: 10, speed: 2 },
  ],
  zoom: [
    { id: "k", t: 7, scale: 2, cx: 0.5, cy: 0.5 },
    { id: "hidden", t: 5, scale: 1, cx: 0.5, cy: 0.5 },
  ],
  audio: [],
};

/** Frames that run only when asked to. */
function manualFrames() {
  const queue = new Map<number, () => void>();
  let id = 0;
  return {
    get pending() {
      return queue.size;
    },
    request: (cb: () => void) => (queue.set(++id, cb), id),
    cancel: (n: number) => void queue.delete(n),
    run() {
      const cbs = [...queue.values()];
      queue.clear();
      cbs.forEach((cb) => cb());
    },
  };
}

function lanes() {
  const root = document.createElement("div");
  root.innerHTML = `
    <div data-tl-seg="a"></div><div data-tl-seg="b"></div>
    <div data-tl-edge="end" data-tl-for="a"></div>
    <div data-tl-kf="k"></div><div data-tl-kf="hidden"></div>
    <div data-tl-playhead></div>`;
  document.body.append(root);
  return root;
}
const q = (root: HTMLElement, sel: string) => root.querySelector(sel) as HTMLElement;

describe("TimelineRenderer", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("places segments, handles, keyframes and the playhead from the view", () => {
    const store = createEditorStore(media, project);
    const r = new TimelineRenderer(store, undefined, manualFrames());
    const root = lanes();
    r.setRoot(root);
    r.start();
    store.dispatch({ type: "setView", view: { pxPerSecond: 50, scrollS: 1 } });
    store.dispatch({ type: "seek", t: 3 });
    r.flush();
    expect(q(root, '[data-tl-seg="a"]').style.transform).toBe("translateX(-50px)");
    expect(q(root, '[data-tl-seg="a"]').style.width).toBe("200px");
    expect(q(root, '[data-tl-seg="b"]').style.transform).toBe("translateX(150px)"); // t0 4 s
    expect(q(root, '[data-tl-seg="b"]').style.width).toBe("100px"); // 4 s at 2x
    expect(q(root, '[data-tl-edge="end"]').style.transform).toBe("translateX(150px)");
    expect(q(root, '[data-tl-kf="k"]').style.transform).toBe("translateX(175px)"); // source 7 -> 4.5 s
    expect(q(root, '[data-tl-kf="hidden"]').hidden).toBe(true); // in the removed 4..6
    expect(q(root, "[data-tl-playhead]").style.transform).toBe("translateX(100px)");
    r.stop();
  });

  it("paints a view set before it started (the first fit) without waiting for another change", () => {
    const store = createEditorStore(media, project);
    const r = new TimelineRenderer(store, undefined, manualFrames());
    const root = lanes();
    r.setRoot(root);
    store.dispatch({ type: "setView", view: { pxPerSecond: 80 } });
    r.flush();
    expect(q(root, '[data-tl-seg="a"]').style.width).toBe("320px");
    r.start();
    r.stop();
  });

  it("re-flows over a few frames after a delete, at once during a drag", () => {
    const store = createEditorStore(media, project);
    const frames = manualFrames();
    const r = new TimelineRenderer(store, undefined, frames);
    const root = lanes();
    r.setRoot(root);
    r.setWidth(1000);
    r.start();
    store.dispatch({ type: "setView", view: { pxPerSecond: 10, scrollS: 0 } });
    r.flush();
    store.dispatch({ type: "deleteSegment", id: "a" });
    r.flush();
    // the first frame of the re-flow: b still where it was
    expect(q(root, '[data-tl-seg="b"]').style.transform).toBe("translateX(40px)");
    r.stop();

    const store2 = createEditorStore(media, project);
    const r2 = new TimelineRenderer(store2, undefined, manualFrames());
    const root2 = lanes();
    r2.setRoot(root2);
    r2.setWidth(1000);
    r2.start();
    store2.dispatch({ type: "setView", view: { pxPerSecond: 10, scrollS: 0 } });
    r2.dragging = true;
    store2.dispatch({ type: "trimEnd", id: "a", end: 2, gesture: "g" });
    r2.flush();
    expect(root2.querySelectorAll('[data-tl-seg="b"]')[0]).toHaveStyle({ transform: "translateX(20px)" });
    r2.stop();
  });

  it("keeps one theme timer however often the page's style changes", async () => {
    vi.useFakeTimers();
    try {
      const store = createEditorStore(media, project);
      const r = new TimelineRenderer(store, undefined, manualFrames());
      r.start();
      const base = vi.getTimerCount();
      for (let i = 0; i < 30; i++) {
        document.documentElement.style.setProperty("--x", String(i));
        await Promise.resolve(); // the observer reports
      }
      expect(vi.getTimerCount() - base).toBeLessThanOrEqual(1);
      r.stop();
      expect(vi.getTimerCount()).toBe(base);
    } finally {
      document.documentElement.style.removeProperty("--x");
      vi.useRealTimers();
    }
  });

  it("redraws when the device pixel ratio changes (moved to another screen)", () => {
    const store = createEditorStore(media, project);
    const frames = manualFrames();
    const r = new TimelineRenderer(store, undefined, frames);
    r.setRoot(lanes());
    r.start();
    r.flush();
    frames.run();
    expect(frames.pending).toBe(0);
    window.dispatchEvent(new Event("resize")); // same ratio: nothing to do
    expect(frames.pending).toBe(0);
    const before = window.devicePixelRatio;
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: (before || 1) * 2 });
    try {
      window.dispatchEvent(new Event("resize"));
      expect(frames.pending).toBe(1);
    } finally {
      Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: before });
      r.stop();
    }
  });
});
