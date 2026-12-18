import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { InGameNotice, Theme } from "../types";
import { EXIT_MS, createNoticeController, renderNotice, startNoticePage } from "./notice";

const theme: Theme = {
  gameId: "steam:1",
  dominant: "#f6c453",
  accent: "#ffb547",
  surface: "#2a1f0b",
  text: "#f2f2f2",
  heroPath: "C:\\cache\\hero.jpg",
  coverPath: "C:\\cache\\cover.jpg",
  logoPath: null,
};

const saved = (over: Partial<InGameNotice> = {}): InGameNotice => ({
  id: 1,
  kind: "saved",
  title: "Clip saved",
  gameName: "Ember Run",
  durationMs: 30_000,
  message: null,
  theme,
  showMs: 3600,
  replaces: null,
  ...over,
});

const saving = (over: Partial<InGameNotice> = {}): InGameNotice =>
  saved({ kind: "saving", title: "Saving clip…", durationMs: null, showMs: 60_000, ...over });

const src = (p: string) => `asset://${p}`;

describe("renderNotice", () => {
  it("shows the title, the game and the clip length in the game's colours", () => {
    const card = renderNotice(saved(), src);
    expect(card.getAttribute("role")).toBe("status");
    expect(card.classList.contains("is-saved")).toBe(true);
    expect(card.textContent).toContain("Clip saved");
    expect(card.textContent).toContain("Ember Run");
    expect(card.textContent).toContain("0:30");
    expect(card.style.getPropertyValue("--ow-accent")).toBe("#ffb547");
    expect(card.style.getPropertyValue("--ow-surface")).toBe("#2a1f0b");
    const art = card.querySelector<HTMLImageElement>(".ow-notice-art img");
    expect(art?.src).toBe("asset://C:\\cache\\cover.jpg");
  });

  it("falls back to the app mark when there is no artwork or it fails to load", () => {
    const plain = renderNotice(saved({ theme: { ...theme, coverPath: null, heroPath: null } }), src);
    expect(plain.querySelector(".ow-notice-art img")).toBeNull();
    expect(plain.querySelector(".ow-notice-art svg")).not.toBeNull();

    const broken = renderNotice(saved(), src);
    broken.querySelector("img")?.dispatchEvent(new Event("error"));
    expect(broken.querySelector(".ow-notice-art img")).toBeNull();
    expect(broken.querySelector(".ow-notice-art svg")).not.toBeNull();
  });

  it("shows a failure in the danger style with its message", () => {
    const card = renderNotice(
      saved({ kind: "failed", title: "Clip not saved", durationMs: null, message: "Recording is off" }),
      src,
    );
    expect(card.classList.contains("is-failed")).toBe(true);
    expect(card.getAttribute("role")).toBe("alert");
    expect(card.textContent).toContain("Clip not saved");
    expect(card.textContent).toContain("Recording is off");
    expect(card.textContent).not.toContain("0:00");
  });

  it("shows a save in progress with the game, a busy mark and no time left", () => {
    const card = renderNotice(saving(), src);
    expect(card.classList.contains("is-saving")).toBe(true);
    expect(card.getAttribute("role")).toBe("status");
    expect(card.textContent).toContain("Saving clip…");
    expect(card.textContent).toContain("Ember Run");
    expect(card.textContent).not.toContain("0:");
    expect(card.querySelector(".ow-notice-icon .ow-notice-spinner")).not.toBeNull();
    expect(card.querySelector(".ow-notice-progress")).not.toBeNull();
  });

  it("puts text in as text, never as markup", () => {
    const card = renderNotice(saved({ gameName: "<img src=x onerror=alert(1)>" }), src);
    expect(card.querySelectorAll("img").length).toBe(1);
    expect(card.textContent).toContain("<img src=x");
  });
});

describe("createNoticeController", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("shows one card, replaces it on a second notice and re-times it", () => {
    const root = document.createElement("div");
    const controller = createNoticeController(root, src);
    controller.show(saved({ id: 1 }));
    vi.advanceTimersByTime(2000);
    controller.show(saved({ id: 2, gameName: "Night Harbor" }));
    expect(root.querySelectorAll(".ow-notice").length).toBe(1);
    expect(root.textContent).toContain("Night Harbor");

    // The first card's timer no longer applies: still shown 3 s after the second notice.
    vi.advanceTimersByTime(3000);
    expect(root.querySelector(".ow-notice.is-leaving")).toBeNull();
    vi.advanceTimersByTime(600);
    expect(root.querySelector(".ow-notice.is-leaving")).not.toBeNull();
    vi.advanceTimersByTime(EXIT_MS);
    // Gone: nothing is left on the page and no timer is pending.
    expect(root.children.length).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("completes the saving card in place and times it from the outcome", () => {
    const root = document.createElement("div");
    const controller = createNoticeController(root, src);
    controller.show(saving({ id: 4 }));
    const card = root.querySelector(".ow-notice") as HTMLElement;
    const art = card.querySelector(".ow-notice-art img");
    const progress = card.querySelector(".ow-notice-progress");
    vi.advanceTimersByTime(2500); // the save takes its time
    controller.show(saved({ id: 5, replaces: 4 }));

    // The same card (no second card, no new entrance), now the outcome.
    expect(root.querySelectorAll(".ow-notice").length).toBe(1);
    expect(root.querySelector(".ow-notice")).toBe(card);
    expect(card.querySelector(".ow-notice-art img")).toBe(art);
    expect(card.classList.contains("is-saving")).toBe(false);
    expect(card.classList.contains("is-saved")).toBe(true);
    expect(card.dataset.id).toBe("5");
    expect(card.textContent).toContain("Clip saved");
    expect(card.textContent).toContain("0:30");
    expect(card.textContent).not.toContain("Saving clip…");
    expect(card.querySelector(".ow-notice-spinner")).toBeNull();
    // The time-left line starts again, for the outcome's time.
    const restarted = card.querySelector(".ow-notice-progress");
    expect(restarted).not.toBeNull();
    expect(restarted).not.toBe(progress);
    expect(card.style.getPropertyValue("--ow-notice-show")).toBe("3600ms");

    vi.advanceTimersByTime(3500);
    expect(card.classList.contains("is-leaving")).toBe(false);
    vi.advanceTimersByTime(100);
    expect(card.classList.contains("is-leaving")).toBe(true);
    vi.advanceTimersByTime(EXIT_MS);
    expect(root.children.length).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("completes a saving card as a failure in the danger style", () => {
    const root = document.createElement("div");
    const controller = createNoticeController(root, src);
    controller.show(saving({ id: 1 }));
    controller.show(saved({ id: 2, replaces: 1, kind: "failed", title: "Clip not saved", durationMs: null, message: "Recording has stopped" }));
    const card = root.querySelector(".ow-notice") as HTMLElement;
    expect(root.querySelectorAll(".ow-notice").length).toBe(1);
    expect(card.classList.contains("is-failed")).toBe(true);
    expect(card.classList.contains("is-saving")).toBe(false);
    expect(card.getAttribute("role")).toBe("alert");
    expect(card.textContent).toContain("Recording has stopped");
  });

  it("shows the outcome as a new card when its saving card is no longer there", () => {
    const root = document.createElement("div");
    const controller = createNoticeController(root, src);
    // Another notice (e.g. a screenshot) took the saving card's place.
    controller.show(saving({ id: 1 }));
    controller.show(saved({ id: 2, title: "Screenshot saved", durationMs: null }));
    const screenshot = root.querySelector(".ow-notice");
    controller.show(saved({ id: 3, replaces: 1 }));
    expect(root.querySelectorAll(".ow-notice").length).toBe(1);
    expect(root.querySelector(".ow-notice")).not.toBe(screenshot);
    expect(root.textContent).toContain("Clip saved");

    // The saving card had already started to leave: a new card too.
    controller.show(saving({ id: 4 }));
    vi.advanceTimersByTime(60_000);
    const leaving = root.querySelector(".ow-notice.is-leaving");
    expect(leaving).not.toBeNull();
    controller.show(saved({ id: 5, replaces: 4 }));
    expect(root.querySelector(".ow-notice")).not.toBe(leaving);
    expect(root.querySelector(".ow-notice.is-leaving")).toBeNull();
    expect(root.querySelectorAll(".ow-notice").length).toBe(1);
  });
});

describe("startNoticePage", () => {
  it("says it is ready only once it listens, and confirms each card it shows", async () => {
    const calls: string[] = [];
    let handler: ((n: InGameNotice) => void) | undefined;
    let resolveListen: () => void = () => {};
    const listen = (h: (n: InGameNotice) => void) =>
      new Promise<void>((resolve) => {
        handler = h;
        resolveListen = () => {
          calls.push("listening");
          resolve();
        };
      });
    const emit = (event: string, payload?: unknown) => {
      calls.push(payload === undefined ? event : `${event}:${String(payload)}`);
    };
    const root = document.createElement("div");
    const started = startNoticePage(root, src, listen, emit);
    expect(calls).toEqual([]); // not ready before the listener is in place
    resolveListen();
    await started;
    expect(calls).toEqual(["listening", "notice-ready"]);
    handler?.(saved({ id: 7 }));
    expect(root.querySelector(".ow-notice")).not.toBeNull();
    expect(calls).toEqual(["listening", "notice-ready", "notice-shown:7"]);
    // A saving card's outcome is confirmed under its own id.
    handler?.(saving({ id: 8 }));
    handler?.(saved({ id: 9, replaces: 8 }));
    expect(calls.slice(-2)).toEqual(["notice-shown:8", "notice-shown:9"]);
    expect(root.querySelectorAll(".ow-notice").length).toBe(1);
  });
});
