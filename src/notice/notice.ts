// The in-game card's content and its timing, in plain DOM (the notification window is a
// small page of its own, without React). One card at a time: a new notice replaces the card
// and restarts its timer, except a save's outcome, which completes its "Saving clip…" card
// in place. Once the card has left, nothing is left running on the page.

import { formatDuration } from "../lib/filter";
import type { InGameNotice } from "../types";

/** Length of the exit animation (see notice.css). */
export const EXIT_MS = 320;

const SVG_NS = "http://www.w3.org/2000/svg";

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string) {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function svg(viewBox: string, parts: [string, Record<string, string>][]): SVGSVGElement {
  const root = document.createElementNS(SVG_NS, "svg");
  root.setAttribute("viewBox", viewBox);
  root.setAttribute("aria-hidden", "true");
  for (const [tag, attrs] of parts) {
    const part = document.createElementNS(SVG_NS, tag);
    for (const [k, v] of Object.entries(attrs)) part.setAttribute(k, v);
    root.append(part);
  }
  return root;
}

/** The app mark (as in the title bar), in the theme's accent. */
const appMark = () =>
  svg("0 0 24 24", [
    ["rect", { x: "1.5", y: "1.5", width: "21", height: "21", rx: "6.5", fill: "var(--ow-accent)" }],
    ["circle", { cx: "12", cy: "12", r: "5.6", fill: "none", stroke: "var(--ow-on-accent)", "stroke-width": "2.2" }],
    ["circle", { cx: "12", cy: "12", r: "2", fill: "var(--ow-on-accent)" }],
  ]);

const stroke = { fill: "none", stroke: "currentColor", "stroke-width": "2.2", "stroke-linecap": "round", "stroke-linejoin": "round" };
const checkIcon = () => svg("0 0 24 24", [["path", { d: "m5.5 12.5 4 4 9-9", ...stroke }]]);
const alertIcon = () =>
  svg("0 0 24 24", [
    ["path", { d: "M12 4.2 2.9 19.5h18.2z", ...stroke }],
    ["path", { d: "M12 10v4.2", ...stroke }],
  ]);

/** A small ring turning while a save runs (still with reduced motion; see notice.css). */
const spinner = () => {
  const mark = svg("0 0 24 24", [
    ["circle", { cx: "12", cy: "12", r: "8", fill: "none", stroke: "currentColor", "stroke-width": "2.6", opacity: "0.25" }],
    ["path", { d: "M12 4a8 8 0 0 1 8 8", ...stroke, "stroke-width": "2.6" }],
  ]);
  mark.classList.add("ow-notice-spinner");
  return mark;
};

const KIND_CLASSES = { saved: "is-saved", failed: "is-failed", saving: "is-saving" } as const;

/** Sets what depends on the notice's kind and id: state class, role, colours and time. */
function applyState(card: HTMLElement, notice: InGameNotice) {
  card.classList.remove(...Object.values(KIND_CLASSES));
  card.classList.add(KIND_CLASSES[notice.kind]);
  card.setAttribute("role", notice.kind === "failed" ? "alert" : "status");
  card.dataset.id = String(notice.id);
  const t = notice.theme;
  for (const [name, value] of [
    ["--ow-dominant", t.dominant],
    ["--ow-accent", t.accent],
    ["--ow-surface", t.surface],
    ["--ow-text", t.text],
  ]) {
    card.style.setProperty(name, value);
  }
  card.style.setProperty("--ow-notice-show", `${notice.showMs}ms`);
}

/** The title, game, length and message of `notice`. */
function renderText(notice: InGameNotice): HTMLElement {
  const text = el("div", "ow-notice-text");
  const title = el("div", "ow-notice-title");
  const icon = el("span", "ow-notice-icon");
  icon.append(notice.kind === "failed" ? alertIcon() : notice.kind === "saving" ? spinner() : checkIcon());
  title.append(icon, el("span", "", notice.title));
  text.append(title);
  const detail = [notice.gameName, notice.durationMs !== null ? formatDuration(notice.durationMs) : null]
    .filter((part): part is string => !!part)
    .join(" · ");
  if (detail) text.append(el("div", "ow-notice-detail", detail));
  if (notice.message) text.append(el("div", "ow-notice-message", notice.message));
  return text;
}

/**
 * Turns a shown card into `notice` in place: the artwork, wash and mark stay (no flicker,
 * no new entrance); the text, state and colours change and the time-left line starts again.
 */
export function updateNotice(card: HTMLElement, notice: InGameNotice) {
  applyState(card, notice);
  card.querySelector(".ow-notice-text")?.replaceWith(renderText(notice));
  // A new element starts its animation again (for the outcome's time).
  card.querySelector(".ow-notice-progress")?.replaceWith(el("div", "ow-notice-progress"));
}

/** The card for `notice`. `src` turns a file path into a URL the page can load. */
export function renderNotice(notice: InGameNotice, src: (path: string) => string): HTMLElement {
  const card = el("div", "ow-notice");
  applyState(card, notice);
  const t = notice.theme;
  if (t.heroPath) {
    const wash = el("div", "ow-notice-wash");
    wash.style.backgroundImage = `url("${src(t.heroPath)}")`;
    card.append(wash);
  }

  const art = el("div", "ow-notice-art");
  const artPath = t.coverPath ?? t.heroPath;
  if (artPath) {
    const img = document.createElement("img");
    img.alt = "";
    img.src = src(artPath);
    img.addEventListener("error", () => img.replaceWith(appMark()), { once: true });
    art.append(img);
  } else {
    art.append(appMark());
  }

  const brand = el("div", "ow-notice-brand");
  brand.append(appMark());

  card.append(art, renderText(notice), brand, el("div", "ow-notice-progress"));
  return card;
}

/**
 * Shows notices in `root`: one card, animated in, out after `showMs`, then removed. A
 * notice that `replaces` the saving card still shown completes that card in place.
 */
export function createNoticeController(root: HTMLElement, src: (path: string) => string) {
  let leaveTimer: number | undefined;
  let removeTimer: number | undefined;

  const clear = () => {
    window.clearTimeout(leaveTimer);
    window.clearTimeout(removeTimer);
    leaveTimer = removeTimer = undefined;
  };

  /** The card `notice` completes in place: the saving card it names, still shown. */
  const toComplete = (notice: InGameNotice): HTMLElement | null => {
    if (notice.replaces === null) return null;
    const current = root.querySelector<HTMLElement>(":scope > .ow-notice");
    const completes =
      current?.dataset.id === String(notice.replaces) &&
      current.classList.contains("is-saving") &&
      !current.classList.contains("is-leaving");
    return completes ? current : null;
  };

  return {
    show(notice: InGameNotice) {
      clear();
      let card = toComplete(notice);
      if (card) {
        updateNotice(card, notice);
      } else {
        card = renderNotice(notice, src);
        root.replaceChildren(card);
      }
      const shown = card;
      leaveTimer = window.setTimeout(() => {
        leaveTimer = undefined;
        shown.classList.add("is-leaving");
        removeTimer = window.setTimeout(() => {
          removeTimer = undefined;
          shown.remove();
        }, EXIT_MS);
      }, notice.showMs);
    },
  };
}

/**
 * Starts the notification page: listens for notices, then tells the app it is ready
 * (`notice-ready`); each card shown is confirmed with `notice-shown` and its id. The app
 * uses a Windows notification instead whenever a confirmation does not arrive in time.
 */
export async function startNoticePage(
  root: HTMLElement,
  src: (path: string) => string,
  listen: (handler: (notice: InGameNotice) => void) => Promise<unknown>,
  emit: (event: string, payload?: unknown) => unknown,
): Promise<void> {
  const controller = createNoticeController(root, src);
  await listen((notice) => {
    controller.show(notice);
    void emit("notice-shown", notice.id);
  });
  void emit("notice-ready");
}
