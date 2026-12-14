import { describe, expect, it } from "vitest";
import { buttonView, formatSize, panelView, progressOf } from "./updateView";
import type { UpdateInfo, UpdateState } from "./updates";

const info: UpdateInfo = {
  version: "1.0.1",
  currentVersion: "1.0.0",
  notes: "## New\n- Faster",
  date: "2026-12-20T10:00:00Z",
  size: 52_428_800,
};

const quiet = { confirming: false, snoozed: false };

describe("buttonView", () => {
  it("is muted and checks when nothing is known", () => {
    const v = buttonView({ state: "idle" }, quiet);
    expect(v).toMatchObject({ tone: "muted", action: "check", badge: false, attention: false, spinner: false });
    expect(v.label).toBe("Check for updates");
  });

  it("spins while a check runs and does nothing on press", () => {
    const v = buttonView({ state: "checking" }, quiet);
    expect(v).toMatchObject({ spinner: true, action: "none", tone: "muted" });
    expect(v.label).toBe("Checking for updates…");
  });

  it("confirms up to date briefly, then reads like idle with the version", () => {
    const s: UpdateState = { state: "upToDate", version: "1.0.0" };
    expect(buttonView(s, { ...quiet, confirming: true })).toMatchObject({
      tone: "ok",
      confirmation: "You're up to date — version 1.0.0",
    });
    const later = buttonView(s, quiet);
    expect(later).toMatchObject({ tone: "muted", action: "check", confirmation: null });
    expect(later.label).toBe("Check for updates (version 1.0.0 is the latest)");
  });

  it("stands out when an update is available, until snoozed", () => {
    const s: UpdateState = { state: "available", info };
    expect(buttonView(s, quiet)).toMatchObject({ tone: "accent", badge: true, attention: true, action: "panel" });
    expect(buttonView(s, quiet).label).toBe("Update available: Overworld 1.0.1");
    // "Later" stops the animation; the badge stays.
    expect(buttonView(s, { ...quiet, snoozed: true })).toMatchObject({ badge: true, attention: false });
  });

  it("shows download progress", () => {
    const v = buttonView({ state: "downloading", info, downloaded: 26_214_400, total: 52_428_800 }, quiet);
    expect(v).toMatchObject({ tone: "accent", progress: 0.5, action: "panel", attention: false });
    expect(v.label).toBe("Downloading Overworld 1.0.1: 50%");
  });

  it("waits with the gate's reason and installs on press", () => {
    const v = buttonView(
      { state: "waiting", info, reason: "recording", message: "Will install when recording stops" },
      quiet,
    );
    expect(v).toMatchObject({ tone: "accent", badge: true, action: "install" });
    expect(v.label).toBe("Overworld 1.0.1 is ready. Will install when recording stops");
  });

  it("does nothing while installing", () => {
    const v = buttonView({ state: "installing", info }, quiet);
    expect(v).toMatchObject({ spinner: true, action: "none" });
    expect(v.label).toBe("Installing Overworld 1.0.1. Overworld will restart");
  });

  it("shows an error plainly and retries", () => {
    const check = buttonView({ state: "error", message: "Could not reach GitHub.", info: null }, quiet);
    expect(check).toMatchObject({ tone: "error", action: "check" });
    expect(check.label).toBe("Update check failed: Could not reach GitHub. Press to try again");
    const download = buttonView({ state: "error", message: "Signature check failed.", info }, quiet);
    expect(download).toMatchObject({ tone: "error", action: "panel" });
  });

  it("keeps the tooltip and the accessible name in step", () => {
    for (const s of [
      { state: "idle" },
      { state: "checking" },
      { state: "available", info },
      { state: "installing", info },
    ] as UpdateState[]) {
      const v = buttonView(s, quiet);
      expect(v.tip).toBe(v.label);
    }
  });
});

describe("panelView", () => {
  it("offers Update now and Later for an available update", () => {
    const p = panelView({ state: "available", info });
    expect(p).toMatchObject({ title: "Overworld 1.0.1 is available", primary: "Update now", secondary: "Later" });
    expect(p?.meta).toBe("You have 1.0.0 · Released 20 Dec 2026 · 50 MB");
  });

  it("has no panel without an update or an error", () => {
    expect(panelView({ state: "idle" })).toBeNull();
    expect(panelView({ state: "checking" })).toBeNull();
    expect(panelView({ state: "upToDate", version: "1.0.0" })).toBeNull();
  });

  it("says why it waits and offers to try now", () => {
    const p = panelView({ state: "waiting", info, reason: "exporting", message: "Will install when the export finishes" });
    expect(p).toMatchObject({ status: "Will install when the export finishes", primary: "Install now" });
  });

  it("offers Retry after a failed download", () => {
    const p = panelView({ state: "error", message: "Signature check failed.", info });
    expect(p).toMatchObject({ title: "The update failed", status: "Signature check failed.", primary: "Retry" });
  });

  it("leaves out what the manifest does not say", () => {
    const p = panelView({ state: "available", info: { ...info, date: null, size: null } });
    expect(p?.meta).toBe("You have 1.0.0");
  });
});

describe("helpers", () => {
  it("formats sizes", () => {
    expect(formatSize(52_428_800)).toBe("50 MB");
    expect(formatSize(1_572_864)).toBe("1.5 MB");
    expect(formatSize(900)).toBe("1 KB");
  });

  it("computes progress, unknown without a total", () => {
    expect(progressOf({ state: "downloading", info, downloaded: 10, total: 40 })).toBe(0.25);
    expect(progressOf({ state: "downloading", info, downloaded: 10, total: null })).toBeNull();
    expect(progressOf({ state: "downloading", info, downloaded: 90, total: 40 })).toBe(1);
    expect(progressOf({ state: "idle" })).toBeNull();
  });
});
