// Whether the save and screenshot hotkeys work. A mouse-button hotkey is watched through Raw
// Input; if Windows refuses that at start-up or setup the setting is still saved, and this says
// why it does not work.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";

export interface HotkeyStatus {
  /** Why the save hotkey does not work; null when it works. */
  problem: string | null;
  /** Why the screenshot hotkey does not work; null when it works or none is set. */
  screenshotProblem?: string | null;
}

const UNKNOWN: HotkeyStatus = { problem: null, screenshotProblem: null };

export const HOTKEY_STATUS_EVENT = "hotkey-status";

export const getHotkeyStatus = () => invoke<HotkeyStatus>("hotkey_status");

export const onHotkeyStatus = (handler: (status: HotkeyStatus) => void): Promise<UnlistenFn> =>
  listen<HotkeyStatus>(HOTKEY_STATUS_EVENT, (e) => handler(e.payload));

const complete = (s: HotkeyStatus): HotkeyStatus => ({
  problem: s.problem ?? null,
  screenshotProblem: s.screenshotProblem ?? null,
});

/** The hotkeys' current problems (null where a hotkey works), kept up to date. */
export function useHotkeyStatus(): HotkeyStatus {
  const [status, setStatus] = useState<HotkeyStatus>(UNKNOWN);
  useEffect(() => {
    let live = true;
    let unlisten: UnlistenFn | null = null;
    // Through a promise chain, so a failure (also a synchronous one) only leaves it unknown.
    Promise.resolve()
      .then(() => onHotkeyStatus((s) => live && setStatus(complete(s))))
      .then((u) => (live ? (unlisten = u) : u()))
      .catch(() => undefined);
    Promise.resolve()
      .then(getHotkeyStatus)
      .then((s) => live && setStatus(complete(s)))
      .catch(() => undefined);
    return () => {
      live = false;
      unlisten?.();
    };
  }, []);
  return status;
}

/** The save hotkey's current problem (null when it works), kept up to date. */
export function useHotkeyProblem(): string | null {
  return useHotkeyStatus().problem;
}
