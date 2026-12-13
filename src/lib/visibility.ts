// Whether the window can be seen, and whether the user asked for less motion. The app mostly
// sits hidden or behind a game: timers and animations check these before doing any work.

import { useEffect, useState } from "react";

// WebView2 keeps `document.visibilityState` at "visible" while the window is hidden to the tray
// or minimised, so the app also reports that itself (`main-window-shown`, see App).
let windowShown = true;
let windowReports = 0;
const windowListeners = new Set<() => void>();

/** Records whether the main window can be seen, as reported by the app. */
export function setWindowShown(shown: boolean): void {
  windowReports++;
  if (windowShown === shown) return;
  windowShown = shown;
  for (const listener of [...windowListeners]) listener();
}

/**
 * Counts reports made through `setWindowShown`, so a slower check that started earlier can tell
 * that a newer report arrived meanwhile and must not overwrite it.
 */
export const windowShownReports = () => windowReports;

/** Back to the start state (shown, no reports). For tests. */
export function resetWindowShown(): void {
  windowShown = true;
  windowReports = 0;
}

export const isDocumentHidden = () => document.visibilityState === "hidden" || !windowShown;

/** Calls `onChange(visible)` on every visibility change; returns the unsubscribe. */
export function onVisibilityChange(onChange: (visible: boolean) => void): () => void {
  const handler = () => onChange(!isDocumentHidden());
  document.addEventListener("visibilitychange", handler);
  windowListeners.add(handler);
  return () => {
    document.removeEventListener("visibilitychange", handler);
    windowListeners.delete(handler);
  };
}

export function useDocumentVisible(): boolean {
  const [visible, setVisible] = useState(() => !isDocumentHidden());
  useEffect(() => onVisibilityChange(setVisible), []);
  return visible;
}

export function prefersReducedMotion(): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}
