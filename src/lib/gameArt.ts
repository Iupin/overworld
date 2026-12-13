// Per-game artwork for icons (the sidebar's game tiles and the clip cards' game badge): the
// cover from the game's cached theme, else its hero. The same images the theme uses; read
// through getTheme, which for a game that is not running only reads the theme cache (never
// the network). Shared by every icon of a game, so a library of many clips asks once.

import { useEffect, useSyncExternalStore } from "react";
import { getTheme } from "../api";
import type { Theme } from "../types";

/** Path of each game's artwork; null = none (yet). */
const art = new Map<string, string | null>();
const pending = new Set<string>();
const listeners = new Set<() => void>();

const notify = () => listeners.forEach((l) => l());

/** The image a theme offers for an icon: its cover, else its hero. */
export const artOf = (t: Theme): string | null => t.coverPath ?? t.heroPath ?? null;

/** Records the artwork a game's theme carries (e.g. the live theme of a running game). */
export function rememberThemeArt(t: Theme): void {
  const path = artOf(t);
  if (t.gameId === null || path === null || art.get(t.gameId) === path) return;
  art.set(t.gameId, path);
  notify();
}

/** Asks for a game's artwork unless it is known; `again` also asks when it was missing. */
export function requestGameArt(gameId: string, again = false): void {
  if (pending.has(gameId) || typeof art.get(gameId) === "string") return;
  if (art.has(gameId) && !again) return;
  pending.add(gameId);
  getTheme(gameId)
    // A theme for another id (the default theme) means no artwork is cached yet.
    .then((t) => {
      const path = t.gameId === gameId ? artOf(t) : null;
      if (art.get(gameId) !== path || !art.has(gameId)) {
        art.set(gameId, path);
        notify();
      }
    })
    // A failed read leaves the monogram; asked again at the next reload.
    .catch(() => {})
    .finally(() => pending.delete(gameId));
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The game's artwork path, or null (show the monogram). */
export function useGameArt(gameId: string): string | null {
  const path = useSyncExternalStore(subscribe, () => art.get(gameId) ?? null);
  useEffect(() => requestGameArt(gameId), [gameId]);
  return path;
}

/** Forgets everything (tests). */
export function resetGameArt(): void {
  art.clear();
  pending.clear();
}
