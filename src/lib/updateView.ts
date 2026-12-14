// What the update button and its panel show for each update state (pure; see UpdateButton).

import type { UpdateState } from "./updates";

export type ButtonTone = "muted" | "accent" | "ok" | "error";

/** What a press does: check now, open the panel, try the waiting install now, or nothing. */
export type ButtonAction = "check" | "panel" | "install" | "none";

export interface ButtonView {
  tone: ButtonTone;
  /** The accessible name; the tooltip says the same. */
  label: string;
  tip: string;
  /** A dot on the icon: there is an update to act on. */
  badge: boolean;
  /** The gentle attention animation (CSS stops it for reduced motion and a hidden window). */
  attention: boolean;
  spinner: boolean;
  /** Download progress 0..1, or null. */
  progress: number | null;
  action: ButtonAction;
  /** The brief "You're up to date" line, while it shows. */
  confirmation: string | null;
}

export interface ButtonOptions {
  /** The "up to date" confirmation is still showing (a few seconds after a manual check). */
  confirming: boolean;
  /** The user chose "Later" for the available version: no attention animation. */
  snoozed: boolean;
}

export interface PanelView {
  title: string;
  /** "You have 1.0.0 · Released 20 Dec 2026 · 50 MB". */
  meta: string;
  notes: string | null;
  /** A line about the step: why it waits, what failed. */
  status: string | null;
  progress: number | null;
  /** Bytes so far, for the progress text. */
  downloaded: number | null;
  primary: string | null;
  secondary: string;
}

export function progressOf(s: UpdateState): number | null {
  if (s.state !== "downloading" || !s.total) return null;
  return Math.min(1, s.downloaded / s.total);
}

export function formatSize(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  if (mb >= 10) return `${Math.round(mb)} MB`;
  if (mb >= 1) return `${Math.round(mb * 10) / 10} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

const percent = (p: number) => `${Math.floor(p * 100)}%`;

export function buttonView(s: UpdateState, { confirming, snoozed }: ButtonOptions): ButtonView {
  const base: ButtonView = {
    tone: "muted",
    label: "Check for updates",
    tip: "",
    badge: false,
    attention: false,
    spinner: false,
    progress: null,
    action: "check",
    confirmation: null,
  };
  let v: ButtonView;
  switch (s.state) {
    case "idle":
      v = base;
      break;
    case "checking":
      v = { ...base, label: "Checking for updates…", spinner: true, action: "none" };
      break;
    case "upToDate": {
      const line = `You're up to date — version ${s.version}`;
      v = confirming
        ? { ...base, tone: "ok", label: line, confirmation: line }
        : { ...base, label: `Check for updates (version ${s.version} is the latest)` };
      break;
    }
    case "available":
      v = {
        ...base,
        tone: "accent",
        label: `Update available: Overworld ${s.info.version}`,
        badge: true,
        attention: !snoozed,
        action: "panel",
      };
      break;
    case "downloading": {
      const p = progressOf(s);
      v = {
        ...base,
        tone: "accent",
        label: `Downloading Overworld ${s.info.version}${p === null ? "…" : `: ${percent(p)}`}`,
        progress: p,
        action: "panel",
      };
      break;
    }
    case "waiting":
      v = {
        ...base,
        tone: "accent",
        label: `Overworld ${s.info.version} is ready. ${s.message}`,
        badge: true,
        action: "install",
      };
      break;
    case "installing":
      v = {
        ...base,
        tone: "accent",
        label: `Installing Overworld ${s.info.version}. Overworld will restart`,
        spinner: true,
        action: "none",
      };
      break;
    case "error":
      v = s.info
        ? { ...base, tone: "error", label: `Update failed: ${s.message}`, badge: true, action: "panel" }
        : { ...base, tone: "error", label: `Update check failed: ${s.message} Press to try again` };
      break;
  }
  return { ...v, tip: v.label };
}

function formatDate(iso: string | null): string | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  return d.toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
}

export function panelView(s: UpdateState): PanelView | null {
  if (s.state === "error" && !s.info) return null;
  if (!("info" in s) || !s.info) return null;
  const info = s.info;
  const date = formatDate(info.date);
  const meta = [
    `You have ${info.currentVersion}`,
    date && `Released ${date}`,
    info.size ? formatSize(info.size) : null,
  ]
    .filter(Boolean)
    .join(" · ");
  const base: PanelView = {
    title: `Overworld ${info.version} is available`,
    meta,
    notes: info.notes,
    status: null,
    progress: null,
    downloaded: null,
    primary: "Update now",
    secondary: "Later",
  };
  switch (s.state) {
    case "available":
      return base;
    case "downloading":
      return {
        ...base,
        title: `Downloading Overworld ${info.version}`,
        progress: progressOf(s),
        downloaded: s.downloaded,
        primary: null,
        secondary: "Hide",
      };
    case "waiting":
      return { ...base, title: `Overworld ${info.version} is ready to install`, status: s.message, primary: "Install now" };
    case "installing":
      return {
        ...base,
        title: `Installing Overworld ${info.version}`,
        status: "Overworld closes and restarts in the new version.",
        primary: null,
        secondary: "Hide",
      };
    case "error":
      return { ...base, title: "The update failed", status: s.message, primary: "Retry", secondary: "Close" };
    default:
      return null;
  }
}
