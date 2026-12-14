// Typed wrappers for the clip editor's Tauri commands and event (same conventions as src/api.ts).
// Rejected promises carry an `AppError` ({ kind, message }).

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Clip } from "../types";
import type { EditorExportProgress, EditorMedia, EditProject } from "./types";

/** Prepares the preview media for a clip (idempotent, cached per clip). */
export const openEditor = (id: number) => invoke<EditorMedia>("editor_open", { id });

/** Autosave: one draft per clip. */
export const saveEditorDraft = (project: EditProject) => invoke<void>("editor_save_draft", { project });

export const discardEditorDraft = (clipId: number) => invoke<void>("editor_discard_draft", { clipId });

/**
 * Renders the edit and adds it to the library (or replaces the original). Resolves with the clip.
 * `ticket` names this export for cancelEditorExport: a fresh one per export (nextExportTicket).
 */
export const exportEdit = (project: EditProject, name: string, replaceOriginal: boolean, ticket: number) =>
  invoke<Clip>("editor_export", { project, name, replaceOriginal, ticket });

/** Cancels the export with `ticket`, also one asked for that has not started yet; never another. */
export const cancelEditorExport = (ticket: number) => invoke<void>("editor_cancel_export", { ticket });

/** Frees the cached preview media for that clip. */
export const closeEditor = (clipId: number) => invoke<void>("editor_close", { clipId });

export const EDITOR_EVENTS = {
  exportProgress: "editor-export-progress",
} as const;

export const onEditorExportProgress = (handler: (progress: EditorExportProgress) => void): Promise<UnlistenFn> =>
  listen<EditorExportProgress>(EDITOR_EVENTS.exportProgress, (e) => handler(e.payload));
