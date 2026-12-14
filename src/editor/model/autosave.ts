// Draft autosave: the project is saved (editor_save_draft) a short while after the last change.
// Nothing is saved while the project is unchanged; when an edit returns to unchanged after a
// draft was kept, the draft is removed instead, so reopening the clip starts clean.

import type { EditProject } from "../types";

export const AUTOSAVE_DELAY_MS = 800;

export interface DraftAutosaveOptions {
  /** The project the editor opened with (not saved again). */
  initial: EditProject;
  /** Whether a draft for this clip exists already (the editor opened one). */
  hasDraft: boolean;
  save: (project: EditProject) => Promise<void>;
  discard: (clipId: number) => Promise<void>;
  delayMs?: number;
  onError?: (error: unknown) => void;
}

export interface DraftAutosave {
  /** Reports the current project; schedules a save when it changed. */
  update(project: EditProject, unchanged: boolean): void;
  /** Saves a pending change now (leaving the editor). */
  flush(): Promise<void>;
  /** Whether a draft is kept on disk (as far as this session knows). */
  hasDraft(): boolean;
  /** Stops; nothing is saved afterwards. */
  dispose(): void;
}

export function createDraftAutosave(options: DraftAutosaveOptions): DraftAutosave {
  const delay = options.delayMs ?? AUTOSAVE_DELAY_MS;
  let last = options.initial;
  let draft = options.hasDraft;
  let pending: EditProject | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  const clearTimer = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };

  async function saveNow(): Promise<void> {
    clearTimer();
    const project = pending;
    pending = null;
    if (!project || disposed) return;
    try {
      await options.save(project);
      draft = true;
    } catch (e) {
      options.onError?.(e);
    }
  }

  return {
    update(project, unchanged) {
      if (disposed || project === last) return;
      last = project;
      if (unchanged) {
        pending = null;
        clearTimer();
        if (draft) {
          draft = false;
          options.discard(project.clipId).catch((e) => options.onError?.(e));
        }
        return;
      }
      pending = project;
      clearTimer();
      timer = setTimeout(() => void saveNow(), delay);
    },
    flush: () => saveNow(),
    hasDraft: () => draft,
    dispose() {
      disposed = true;
      pending = null;
      clearTimer();
    },
  };
}
