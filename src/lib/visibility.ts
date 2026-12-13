// Whether the window can be seen, and whether the user asked for less motion. The app mostly
// sits hidden or behind a game: timers and animations check these before doing any work.

import { useEffect, useState } from "react";

export const isDocumentHidden = () => document.visibilityState === "hidden";

/** Calls `onChange(visible)` on every visibility change; returns the unsubscribe. */
export function onVisibilityChange(onChange: (visible: boolean) => void): () => void {
  const handler = () => onChange(!isDocumentHidden());
  document.addEventListener("visibilitychange", handler);
  return () => document.removeEventListener("visibilitychange", handler);
}

export function useDocumentVisible(): boolean {
  const [visible, setVisible] = useState(() => !isDocumentHidden());
  useEffect(() => onVisibilityChange(setVisible), []);
  return visible;
}

export function prefersReducedMotion(): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}
