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
  ...over,
});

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
  });
});
