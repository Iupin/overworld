// The update button's and "What's new"'s link to Rust (see src-tauri/src/updater): types,
// commands and the `update-state` event. Kept beside api.ts so that frozen contract stays as it is.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface UpdateInfo {
  version: string;
  currentVersion: string;
  /** Release notes (Markdown), if the manifest has any. */
  notes: string | null;
  /** Release date, RFC 3339. */
  date: string | null;
  /** Installer size in bytes. */
  size: number | null;
}

export type BusyReason = "recording" | "saving" | "exporting" | "moving" | "library";

export type UpdateState =
  | { state: "idle" }
  | { state: "checking" }
  | { state: "upToDate"; version: string }
  | { state: "available"; info: UpdateInfo }
  | { state: "downloading"; info: UpdateInfo; downloaded: number; total: number | null }
  | { state: "waiting"; info: UpdateInfo; reason: BusyReason; message: string }
  | { state: "installing"; info: UpdateInfo }
  | { state: "error"; message: string; info: UpdateInfo | null };

/** One version's release notes. */
export interface ReleaseNotes {
  version: string;
  notes: string;
}

export const UPDATE_STATE_EVENT = "update-state";

export const getUpdateState = () => invoke<UpdateState>("update_state");

/** Checks now; resolves with the state afterwards (an error shows as the `error` state). */
export const checkForUpdate = () => invoke<UpdateState>("update_check");

/** "Update now" (also Retry, and "Install now" while waiting). Progress arrives as events. */
export const installUpdate = () => invoke<void>("update_install");

/** "Later" while the install waits: it no longer installs by itself. Resolves with the state. */
export const postponeUpdate = () => invoke<UpdateState>("update_later");

/** The notes to show once at this start, or null. */
export const whatsNewAtStartup = () => invoke<ReleaseNotes | null>("whats_new_startup");

/** The notes of `version` were seen: they do not show at start again. */
export const whatsNewSeen = (version: string) => invoke<void>("whats_new_seen", { version });

/** The running version's notes (About); rejects with a plain message when offline. */
export const whatsNewCurrent = () => invoke<ReleaseNotes>("whats_new_current");

export const onUpdateState = (handler: (state: UpdateState) => void): Promise<UnlistenFn> =>
  listen<UpdateState>(UPDATE_STATE_EVENT, (e) => handler(e.payload));
