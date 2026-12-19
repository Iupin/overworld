// Typed wrappers for every Tauri command and event. The UI talks to Rust only through here.
// Rejected promises carry an `AppError` ({ kind, message }).

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  About,
  AudioApp,
  AudioDevice,
  Clip,
  ClipDeleteOutcome,
  ClipLoudnessEvent,
  ClipSaveFailed,
  GameCount,
  GameDeleteResult,
  ImportPreview,
  ImportProgress,
  ImportSummary,
  MicLevel,
  MicTestEnded,
  Monitor,
  RecorderStatus,
  Screenshot,
  ScreenshotDeleteOutcome,
  ScreenshotFailed,
  ScreenshotSaved,
  Settings,
  Theme,
} from "./types";

// ---- Commands ----

export const getSettings = () => invoke<Settings>("get_settings");

export const completeSetup = (
  clipsDir: string,
  hotkey: string,
  clipSeconds: number,
  microphone: string | null,
) => invoke<Settings>("complete_setup", { clipsDir, hotkey, clipSeconds, microphone });

export const listMicrophones = () => invoke<AudioDevice[]>("list_microphones");

export const listAudioApps = () => invoke<AudioApp[]>("list_audio_apps");

export const updateSettings = (settings: Settings) =>
  invoke<Settings>("update_settings", { settings });

/**
 * Unregisters the save hotkey while a new one is being recorded, so its keys reach the
 * window instead of saving a clip. Always follow with `resumeHotkey` (a successful
 * `updateSettings` with a new hotkey also ends the suspension).
 */
export const suspendHotkey = () => invoke<void>("suspend_hotkey");

/** Registers the suspended save hotkey again; rejects with `hotkeyTaken` if another program took it. */
export const resumeHotkey = () => invoke<void>("resume_hotkey");

/** Adds the program the current game is captured from to the ignored executables. */
export const ignoreCurrentGame = () => invoke<Settings>("ignore_current_game");

export const moveClipsDir = (newDir: string, moveFiles: boolean) =>
  invoke<Settings>("move_clips_dir", { newDir, moveFiles });

export const pickFolder = () => invoke<string | null>("pick_folder");

export const getStatus = () => invoke<RecorderStatus>("get_status");

/** The screens desktop capture can record, for the screen picker. */
export const listMonitors = () => invoke<Monitor[]>("list_monitors");

export const getTheme = (gameId: string | null) => invoke<Theme>("get_theme", { gameId });

export const saveClipNow = () => invoke<Clip>("save_clip_now");

export const listClips = () => invoke<Clip[]>("list_clips");

export const listGames = () => invoke<GameCount[]>("list_games");

/** Stores the order of the games in the sidebar: `ids` are the games shown, top to bottom. */
export const setGameOrder = (ids: string[]) => invoke<void>("set_game_order", { ids });

export const listTags = () => invoke<string[]>("list_tags");

export const renameClip = (id: number, name: string) => invoke<Clip>("rename_clip", { id, name });

export const setClipTags = (id: number, tags: string[]) =>
  invoke<Clip>("set_clip_tags", { id, tags });

/** `tracks`: the 1-based indices of the clip's source tracks to include in the mix. */
export const setClipMix = (id: number, tracks: number[]) =>
  invoke<Clip>("set_clip_mix", { id, tracks });

/**
 * Quick trim: cuts the clip to `startMs..endMs` without re-encoding. The cut starts at the key
 * frame at or before `startMs` (at most about a second earlier); resolves with the clip as it
 * is now (its real length). Rejects with a message for the user (busy, too short, ...).
 */
export const trimClip = (clipId: number, startMs: number, endMs: number) =>
  invoke<Clip>("trim_clip", { clipId, startMs, endMs });

/**
 * The "Normalise" action: queues the clip's loudness normalisation (it runs in the
 * background; `onClipLoudness` tells how it goes). `released`: the player that has the clip
 * open let go of its file for this (otherwise the clip waits until the player closes).
 */
export const normaliseClip = (id: number, released: boolean) =>
  invoke<void>("normalise_clip", { id, released });

/** Clips queued for normalisation or being normalised now. */
export const normaliseQueue = () => invoke<number[]>("normalise_queue");

/** The clip open in the player (null: none); it is not normalised while open. */
export const setOpenClip = (id: number | null) => invoke<void>("set_open_clip", { id });

/** Whether the clip has an unfinished Editor edit (a trim discards it). */
export const editorHasDraft = (clipId: number) => invoke<boolean>("editor_has_draft", { clipId });

export const deleteClip = (id: number) => invoke<void>("delete_clip", { id });
/** Deletes several clips (files to the Recycle Bin); one outcome per clip, in order. A clip
 *  that cannot be deleted is skipped and left whole. Refused (nothing deleted) while the
 *  clips folder is being moved, and while the app is still starting. */
export const deleteClips = (ids: number[]) => invoke<ClipDeleteOutcome[]>("delete_clips", { ids });
/** A game's "Delete all…": deletes the clips `ids` and the screenshots `screenshotIds` the
 *  confirmation counted that are still of game `gameId`. Favourites are never deleted (the
 *  backend decides, on the item as it is then): they come back as skipped with the reason
 *  "favourite". The result is read through `lib/deleteOutcomes` (`gameDeleteOutcomes`). */
export const deleteGameClips = (gameId: string, ids: number[], screenshotIds: number[]) =>
  invoke<GameDeleteResult>("delete_game_clips", { gameId, ids, screenshotIds });
/** Makes the clip a favourite or no longer one; returns it as it is now. */
export const setClipFavourite = (id: number, favourite: boolean) =>
  invoke<Clip>("set_clip_favourite", { id, favourite });

export const revealClip = (id: number) => invoke<void>("reveal_clip", { id });

export const rescanLibrary = () => invoke<Clip[]>("rescan_library");

// ---- Screenshots in the library ----

/** Every screenshot, newest first. */
export const listScreenshots = () => invoke<Screenshot[]>("list_screenshots");

/** Renames the screenshot's file (same rules as `renameClip`); returns it as it is now. */
export const renameScreenshot = (id: number, name: string) => invoke<Screenshot>("rename_screenshot", { id, name });

/** Makes the screenshot a favourite or no longer one; returns it as it is now. */
export const setScreenshotFavourite = (id: number, favourite: boolean) =>
  invoke<Screenshot>("set_screenshot_favourite", { id, favourite });

/** Deletes screenshots (files to the Recycle Bin, thumbnails removed); one outcome per
 *  screenshot. Read through `lib/deleteOutcomes` (`screenshotDeleteOutcomes`). */
export const deleteScreenshots = (ids: number[]) => invoke<ScreenshotDeleteOutcome[]>("delete_screenshots", { ids });

/** Puts the screenshot on the clipboard as an image. */
export const copyScreenshot = (id: number) => invoke<void>("copy_screenshot", { id });

// ---- Import from Medal ----

/** Medal's clips folder from Medal's own settings; null when Medal is not found. */
export const medalDetect = () => invoke<string | null>("medal_detect");

/** What importing `folder` would do. Rejects with "[import-folder] ..." for a folder that cannot be used. */
export const medalImportPreview = (folder: string) => invoke<ImportPreview>("medal_import_preview", { folder });

/** Imports `folder`'s new clips; resolves when it ends (also when cancelled). Progress through
 *  `onMedalImportProgress`. Rejects with "[import-space] ...", "[import-busy] ..." or, when
 *  `expectList` (the preview read Medal's list) and the list cannot be read now, "[import-list] ...". */
export const medalImportStart = (folder: string, expectList: boolean) =>
  invoke<ImportSummary>("medal_import_start", { folder, expectList });

/** Stops a running import; nothing of the clip being copied is left. */
export const medalImportCancel = () => invoke<void>("medal_import_cancel");

export const MEDAL_IMPORT_PROGRESS = "medal-import-progress";

export const onMedalImportProgress = (handler: (progress: ImportProgress) => void) =>
  listen<ImportProgress>(MEDAL_IMPORT_PROGRESS, (e) => handler(e.payload));

export const getAbout = () => invoke<About>("get_about");

/**
 * Starts the microphone test with the saved settings (stopping one already running). Resolves
 * with the test's id once the microphone and the output are open; rejects with a message for
 * the user (no microphone, device in use, no output device). Levels arrive through
 * `onMicLevel`, the end through `onMicTestEnded`.
 */
export const startMicTest = () => invoke<number>("start_mic_test");

export const stopMicTest = () => invoke<void>("stop_mic_test");
/** Tries a gate threshold in the running microphone test without saving it (while the slider is dragged). */
export const previewMicThreshold = (thresholdDb: number) => invoke<void>("preview_mic_threshold", { thresholdDb });

// ---- Events ----

export const EVENTS = {
  statusChanged: "status-changed",
  themeChanged: "theme-changed",
  clipSaved: "clip-saved",
  clipSaveFailed: "clip-save-failed",
  libraryChanged: "library-changed",
  recordingRestarted: "recording-restarted",
  mainWindowShown: "main-window-shown",
  micLevel: "mic-level",
  micTestEnded: "mic-test-ended",
  screenshotSaved: "screenshot-saved",
  screenshotFailed: "screenshot-failed",
  screenshotNothing: "screenshot-nothing",
  clipLoudness: "clip-loudness",
  gameOrderChanged: "game-order-changed",
} as const;

function subscribe<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(event, (e) => handler(e.payload));
}

export const onStatusChanged = (handler: (status: RecorderStatus) => void) =>
  subscribe(EVENTS.statusChanged, handler);

export const onThemeChanged = (handler: (theme: Theme) => void) =>
  subscribe(EVENTS.themeChanged, handler);

export const onClipSaved = (handler: (clip: Clip) => void) => subscribe(EVENTS.clipSaved, handler);

export const onClipSaveFailed = (handler: (failure: ClipSaveFailed) => void) =>
  subscribe(EVENTS.clipSaveFailed, handler);

/** Whether the main window can be seen; WebView2 does not report hiding or minimising. */
export const onMainWindowShown = (handler: (shown: boolean) => void) =>
  subscribe<boolean>(EVENTS.mainWindowShown, handler);

export const onLibraryChanged = (handler: () => void) =>
  subscribe<null>(EVENTS.libraryChanged, () => handler());

/** The user changed the order of the games in the sidebar (`listGames` has it). */
export const onGameOrderChanged = (handler: () => void) =>
  subscribe<null>(EVENTS.gameOrderChanged, () => handler());

/** A running recording restarted because a video setting changed; its buffer starts again. */
export const onRecordingRestarted = (handler: () => void) =>
  subscribe<null>(EVENTS.recordingRestarted, () => handler());

export const onMicLevel = (handler: (level: MicLevel) => void) => subscribe(EVENTS.micLevel, handler);

export const onMicTestEnded = (handler: (ended: MicTestEnded) => void) =>
  subscribe(EVENTS.micTestEnded, handler);

/** The screenshot hotkey saved a screenshot. */
export const onScreenshotSaved = (handler: (saved: ScreenshotSaved) => void) =>
  subscribe(EVENTS.screenshotSaved, handler);

/** A screenshot could not be saved; the message starts "Screenshot not saved: ". */
export const onScreenshotFailed = (handler: (failed: ScreenshotFailed) => void) =>
  subscribe(EVENTS.screenshotFailed, handler);

/** The screenshot hotkey was pressed while nothing is being recorded. */
export const onScreenshotNothing = (handler: () => void) =>
  subscribe<null>(EVENTS.screenshotNothing, () => handler());

/** A clip's loudness normalisation was queued, started, finished, failed or dropped. */
export const onClipLoudness = (handler: (event: ClipLoudnessEvent) => void) =>
  subscribe(EVENTS.clipLoudness, handler);

/** Shows a saved screenshot (its `ScreenshotSaved.path`) selected in Explorer. */
export const revealScreenshot = (path: string) => invoke<void>("reveal_screenshot", { path });
