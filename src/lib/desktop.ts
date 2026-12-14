// Desktop capture: the "Desktop" library entry (clips saved with no game detected) and the
// screen picker's labels.

import type { Monitor, RecorderStatus } from "../types";

/** The library id of clips saved in desktop capture with no game detected (Rust `desktop::DESKTOP_GAME_ID`). */
export const DESKTOP_GAME_ID = "desktop";

/** Whether a library game id is the Desktop entry (also as a rescan names its folder when the
 *  library has no row for it). */
export const isDesktopGame = (gameId: string): boolean =>
  gameId === DESKTOP_GAME_ID || gameId === `folder:${DESKTOP_GAME_ID}`;

/** "Display 2 — 2560 × 1440 (primary)". */
export const monitorLabel = (m: Monitor): string =>
  `${m.name} — ${m.width} × ${m.height}${m.primary ? " (primary)" : ""}`;

/** The id of the game being recorded, for the theme lock; null without one. A desktop
 *  recording with no game detected counts as no game (the theme is chosen as without one). */
export const recordedGameId = (s: RecorderStatus): string | null =>
  (s.state === "buffering" || s.state === "paused") && !(s.state === "buffering" && s.desktop && isDesktopGame(s.game.id))
    ? s.game.id
    : null;

/** The desktop part of a status, when a whole screen is being recorded. */
export const desktopOf = (s: RecorderStatus | null) => (s?.state === "buffering" ? (s.desktop ?? null) : null);
