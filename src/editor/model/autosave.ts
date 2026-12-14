// Draft autosave: the project is saved (editor_save_draft) a short while after the last change.
// Nothing is saved while the project is unchanged; when an edit returns to unchanged after a
// draft was kept, the draft is removed instead, so reopening the clip starts clean.
//
// Saves and discards run one after another (a discard asked for during a save runs after it,
// so it wins; a flush waits for the save in flight). A failed save keeps the project pending
// and is retried with backoff, and again by `flush`; `flush` says whether the edit is safe.

import type { EditProject } from "../types";

export const AUTOSAVE_DELAY_MS = 800;
export const AUTOSAVE_RETRY_DELAYS_MS = [2000, 5000, 15000, 30000];

export type FlushResult = { ok: true } | { ok: false; error: unknown };

export interface DraftAutosaveOptions {
  /** The project the editor opened with (not saved again). */
  initial: EditProject;
  /** Whether a draft for this clip exists already (the editor opened one). */
  hasDraft: boolean;
  save: (project: EditProject) => Promise<void>;
  discard: (clipId: number) => Promise<void>;
  delayMs?: number;
  /** Waits before each retry of a failed save; the last one repeats. */
  retryDelaysMs?: number[];
  onError?: (error: unknown) => void;
  /** A save succeeded (an earlier error is over). */
  onSaved?: () => void;
}

export interface DraftAutosave {
  /** Reports the current project; schedules a save when it changed. */
  update(project: EditProject, unchanged: boolean): void;
  /** Saves a pending change now and waits for every save in flight; says whether the edit is
   *  kept (ok) or could not be saved (the project stays pending). */
  flush(): Promise<FlushResult>;
  /** Whether a draft is kept on disk (as far as this session knows). */
  hasDraft(): boolean;
  /** Stops scheduling; operations already asked for (a flush on leaving) still finish. */
  dispose(): void;
}

export function createDraftAutosave(options: DraftAutosaveOptions): DraftAutosave {
  const delay = options.delayMs ?? AUTOSAVE_DELAY_MS;
  const retries = options.retryDelaysMs ?? AUTOSAVE_RETRY_DELAYS_MS;
  let last = options.initial;
  let draft = options.hasDraft;
  let pending: EditProject | null = null;
  let lastError: unknown = null;
  let failures = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;
  // Every save and discard runs on this chain, in order.
  let chain: Promise<void> = Promise.resolve();

  const clearTimer = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  const enqueue = (op: () => Promise<void>) => {
    chain = chain.then(op, op);
    return chain;
  };

  const saveOp = async () => {
    const project = pending;
    if (!project) return;
    pending = null;
    try {
      await options.save(project);
      draft = true;
      failures = 0;
      lastError = null;
      options.onSaved?.();
    } catch (e) {
      // Kept for the retry, unless a newer change (or a return to unchanged) came meanwhile.
      if (pending === null && last === project) pending = project;
      lastError = e;
      failures++;
      options.onError?.(e);
      if (pending && !disposed && timer === null) {
        const wait = retries[Math.min(failures - 1, retries.length - 1)] ?? delay;
        timer = setTimeout(() => {
          timer = null;
          if (!disposed) void enqueue(saveOp);
        }, wait);
      }
    }
  };

  const discardOp = async () => {
    // A newer change arrived after the discard was asked for: that one is saved instead.
    if (pending || !draft) return;
    try {
      await options.discard(last.clipId);
      draft = false;
    } catch (e) {
      options.onError?.(e);
    }
  };

  return {
    update(project, unchanged) {
      if (disposed || project === last) return;
      last = project;
      clearTimer();
      if (unchanged) {
        pending = null;
        failures = 0;
        void enqueue(discardOp);
        return;
      }
      pending = project;
      timer = setTimeout(() => {
        timer = null;
        if (!disposed) void enqueue(saveOp);
      }, delay);
    },
    async flush() {
      clearTimer();
      await enqueue(saveOp);
      return pending === null ? { ok: true } : { ok: false, error: lastError };
    },
    hasDraft: () => draft,
    dispose() {
      disposed = true;
      clearTimer();
    },
  };
}
