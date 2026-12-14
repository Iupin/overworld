import { describe, expect, it } from "vitest";
import type { Game, RecorderStatus } from "../types";
import { desktopOf, isDesktopGame, monitorLabel, recordedGameId } from "./desktop";

const game = (id: string, name: string): Game => ({ id, name, installDir: "", source: "manual", steamAppId: null });

const buffering = (g: Game, desktop: boolean): RecorderStatus => ({
  state: "buffering",
  game: g,
  encoder: "nvenc",
  audio: true,
  micLive: false,
  missingAudio: [],
  desktop: desktop ? { monitorMissing: false } : null,
});

describe("desktop capture helpers", () => {
  it("labels a screen with its size and marks the primary", () => {
    expect(monitorLabel({ id: "a", name: "Display 1", width: 2560, height: 1440, primary: true })).toBe(
      "Display 1 — 2560 × 1440 (primary)",
    );
    expect(monitorLabel({ id: "b", name: "Display 2", width: 1920, height: 1080, primary: false })).toBe(
      "Display 2 — 1920 × 1080",
    );
  });

  it("knows the Desktop entry, also as a rescan names its folder", () => {
    expect(isDesktopGame("desktop")).toBe(true);
    expect(isDesktopGame("folder:desktop")).toBe(true);
    expect(isDesktopGame("steam:100")).toBe(false);
  });

  it("treats a desktop recording without a game as no game for the theme", () => {
    expect(recordedGameId(buffering(game("desktop", "Desktop"), true))).toBeNull();
    expect(recordedGameId(buffering(game("steam:100", "Ember Run"), true))).toBe("steam:100");
    expect(recordedGameId(buffering(game("steam:100", "Ember Run"), false))).toBe("steam:100");
    expect(recordedGameId({ state: "paused", game: game("steam:100", "Ember Run") })).toBe("steam:100");
    expect(recordedGameId({ state: "idle" })).toBeNull();
  });

  it("reads the desktop part of a status", () => {
    expect(desktopOf(buffering(game("desktop", "Desktop"), true))).toEqual({ monitorMissing: false });
    expect(desktopOf(buffering(game("steam:100", "Ember Run"), false))).toBeNull();
    expect(desktopOf({ state: "failed", message: "x" })).toBeNull();
    expect(desktopOf(null)).toBeNull();
  });
});
