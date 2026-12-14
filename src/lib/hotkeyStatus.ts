// Whether the save hotkey works. A mouse-button hotkey is watched through Raw Input; if
// Windows refuses that at start-up or setup the setting is still saved, and this says why it
// does not work.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";

export interface HotkeyStatus {
  /** Why the saved hotkey does not work; null when it works. */
  problem: string | null;
}

export const HOTKEY_STATUS_EVENT = "hotkey-status";

export const getHotkeyStatus = () => invoke<HotkeyStatus>("hotkey_status");

export const onHotkeyStatus = (handler: (status: HotkeyStatus) => void): Promise<UnlistenFn> =>
  listen<HotkeyStatus>(HOTKEY_STATUS_EVENT, (e) => handler(e.payload));

/** The current hotkey problem (null when the hotkey works), kept up to date. */
export function useHotkeyProblem(): string | null {
  const [problem, setProblem] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    let unlisten: UnlistenFn | null = null;
    // Through a promise chain, so a failure (also a synchronous one) only leaves it unknown.
    Promise.resolve()
      .then(() => onHotkeyStatus((s) => live && setProblem(s.problem)))
      .then((u) => (live ? (unlisten = u) : u()))
      .catch(() => undefined);
    Promise.resolve()
      .then(getHotkeyStatus)
      .then((s) => live && setProblem(s.problem))
      .catch(() => undefined);
    return () => {
      live = false;
      unlisten?.();
    };
  }, []);
  return problem;
}
