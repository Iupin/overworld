// Applies a Theme to the --ow-* CSS variables on the document root.
//
// The colours are registered custom properties (see styles/tokens.css), so a change
// cross-fades. The hero artwork cross-fades between two layers: the new image goes on the
// hidden layer (--ow-hero-a / --ow-hero-b) and `data-hero-layer` on <html> names the shown one.

import { convertFileSrc } from "@tauri-apps/api/core";
import type { Theme } from "./types";

export function applyTheme(t: Theme): void {
  const root = document.documentElement;
  const style = root.style;
  style.setProperty("--ow-dominant", t.dominant);
  style.setProperty("--ow-accent", t.accent);
  style.setProperty("--ow-surface", t.surface);
  style.setProperty("--ow-text", t.text);
  // Quoted: the asset URL keeps characters such as "(" and ")" that end an unquoted url().
  const hero = t.heroPath ? `url("${convertFileSrc(t.heroPath)}")` : "none";
  style.setProperty("--ow-hero", hero);

  const shown = root.dataset.heroLayer === "b" ? "b" : "a";
  if (root.dataset.heroLayer && style.getPropertyValue(`--ow-hero-${shown}`) === hero) return;
  const next = root.dataset.heroLayer ? (shown === "a" ? "b" : "a") : "a";
  style.setProperty(`--ow-hero-${next}`, hero);
  root.dataset.heroLayer = next;
}
