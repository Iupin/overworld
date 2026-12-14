import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

const listen = vi.fn();
vi.mock("@tauri-apps/api/event", () => ({ listen: (...args: unknown[]) => listen(...args) }));

import {
  cancelEditorExport,
  closeEditor,
  discardEditorDraft,
  EDITOR_EVENTS,
  exportEdit,
  onEditorExportProgress,
  openEditor,
  saveEditorDraft,
} from "./api";
import type { EditProject } from "./types";

const project: EditProject = {
  version: 1,
  clipId: 7,
  segments: [{ id: "a", start: 0, end: 10, speed: 1 }],
  zoom: [],
  audio: [{ index: 1, included: true, gainDb: 0 }],
};

describe("editor api", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
    listen.mockReset();
  });

  it("calls the editor commands by their contract names with camelCase arguments", async () => {
    await openEditor(7);
    expect(invoke).toHaveBeenLastCalledWith("editor_open", { id: 7 });
    await saveEditorDraft(project);
    expect(invoke).toHaveBeenLastCalledWith("editor_save_draft", { project });
    await discardEditorDraft(7);
    expect(invoke).toHaveBeenLastCalledWith("editor_discard_draft", { clipId: 7 });
    await exportEdit(project, "Run (edited)", true, 1_800_000_000_001);
    expect(invoke).toHaveBeenLastCalledWith("editor_export", {
      project,
      name: "Run (edited)",
      replaceOriginal: true,
      ticket: 1_800_000_000_001,
    });
    await cancelEditorExport(1_800_000_000_001);
    expect(invoke).toHaveBeenLastCalledWith("editor_cancel_export", { ticket: 1_800_000_000_001 });
    await closeEditor(7);
    expect(invoke).toHaveBeenLastCalledWith("editor_close", { clipId: 7 });
  });

  it("delivers the export progress payload", async () => {
    let registered: ((e: { payload: unknown }) => void) | undefined;
    listen.mockImplementation((_event: string, cb: (e: { payload: unknown }) => void) => {
      registered = cb;
      return Promise.resolve(() => {});
    });
    const handler = vi.fn();
    await onEditorExportProgress(handler);
    expect(listen).toHaveBeenCalledWith(EDITOR_EVENTS.exportProgress, expect.any(Function));
    expect(EDITOR_EVENTS.exportProgress).toBe("editor-export-progress");
    registered?.({ payload: { clipId: 7, fraction: 0.5, etaS: 3 } });
    expect(handler).toHaveBeenCalledWith({ clipId: 7, fraction: 0.5, etaS: 3 });
  });
});
