// Applies a Theme to the --ow-* CSS variables on the document root.

import { convertFileSrc } from "@tauri-apps/api/core";
import type { Theme } from "./types";

export function applyTheme(t: Theme): void {
  const style = document.documentElement.style;
  style.setProperty("--ow-dominant", t.dominant);
  style.setProperty("--ow-accent", t.accent);
  style.setProperty("--ow-surface", t.surface);
  style.setProperty("--ow-text", t.text);
  // Quoted: the asset URL keeps characters such as "(" and ")" that end an unquoted url().
  style.setProperty("--ow-hero", t.heroPath ? `url("${convertFileSrc(t.heroPath)}")` : "none");
}
