// What the timeline's parts share: the renderer (placing and drawing) and the context menu.

import { createContext, useContext } from "react";
import type { TimelineRenderer } from "./renderer";

export type MenuTarget = { kind: "segment"; id: string; t: number | null } | { kind: "keyframe"; id: string };

export interface TimelineApi {
  renderer: TimelineRenderer;
  /** Opens the context menu for a segment or keyframe at a window point. */
  openMenu(target: MenuTarget, x: number, y: number): void;
}

export const TimelineContext = createContext<TimelineApi | null>(null);

export function useTimeline(): TimelineApi {
  const api = useContext(TimelineContext);
  if (!api) throw new Error("useTimeline needs the Timeline");
  return api;
}

/** True for the keys that open a context menu from the keyboard. */
export const isMenuKey = (e: { key: string; shiftKey: boolean }) => e.key === "ContextMenu" || (e.shiftKey && e.key === "F10");
