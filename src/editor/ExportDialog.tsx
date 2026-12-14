// Export: name the result, choose whether it replaces the original, see what will be made,
// then follow the render (progress, time left, Cancel). The editor can't be changed meanwhile
// (the dialog is modal). Success hands the clip to the owner; a failure shows the backend's
// message here and leaves the project as it was; a cancel says nothing changed.

import { useEffect, useRef, useState, type FormEvent } from "react";
import { errorMessage, hasErrorMarker, keptAsNewClipId } from "../lib/errors";
import { canNormalise } from "../lib/loudness";
import type { Clip } from "../types";
import { cancelEditorExport, exportEdit, onEditorExportProgress } from "./api";
import { Dialog } from "./Dialog";
import { cleanFileName, formatTime } from "./format";
import { ExportIcon } from "./icons";
import { selectProject, selectTotal, type EditorClipInfo, type EditorStore } from "./model/store";
import { releasePreviewSource, restorePreviewSource } from "./preview/release";

export interface ExportDialogProps {
  clip: Clip;
  media: EditorClipInfo;
  store: EditorStore;
  /** Runs before the render starts (saves the draft so nothing is pending). */
  beforeExport?: () => Promise<unknown>;
  onClose: () => void;
  /** `notNormalised`: the normalising phase ran but the result's sound was not normalised (e.g.
   *  too little free space on the clip's drive); the user is told it can be done later. */
  onExported: (clip: Clip, result: { replaced: boolean; notNormalised?: boolean }) => void;
  /**
   * A replace was kept as a new clip (the original could not be recycled): leave the editor
   * and open that clip. Gets the backend's message (naming it) and its id.
   */
  onKeptAsNew?: (kept: { message: string; clipId: number | null }) => void;
}

type Phase = "form" | "running" | "cancelling" | "kept";

export const editedName = (name: string) => `${name} (edited)`;

/** "about 12 s left", "about 3 min left"; null when unknown. */
export function formatEta(etaS: number | null): string | null {
  if (etaS === null || !Number.isFinite(etaS) || etaS < 0) return null;
  if (etaS < 1) return "almost done";
  if (etaS < 60) return `about ${Math.ceil(etaS)} s left`;
  return `about ${Math.round(etaS / 60)} min left`;
}

// The backend starts these errors with fixed markers (errors.ts strips them from the text):
//   [export-cancelled]                   the export was cancelled
//   [export-busy]                        another export is running
//   [export-folder-moving]               the clips folder is being moved (export later)
//   [export-unchanged]                   nothing to export
//   [export-kept-as-new] [clip <id>]     replacing, the original could not go to the Recycle
//                                        Bin: the edit was kept as new clip <id> (not a failure)

// Every export gets its own ticket, which its cancel names: a cancel can only ever stop the
// export it was meant for, also one that has not reached the backend yet. Seeded from the
// clock so tickets stay unique across a reload of the page.
let lastTicket = Date.now();
const nextExportTicket = () => ++lastTicket;

const isCancelledError = (e: unknown) => hasErrorMarker(e, "export-cancelled");
const isBusy = (e: unknown) => hasErrorMarker(e, "export-busy");
const isFolderMoving = (e: unknown) => hasErrorMarker(e, "export-folder-moving");
const isUnchangedError = (e: unknown) => hasErrorMarker(e, "export-unchanged");
const isKeptAsNew = (e: unknown) => hasErrorMarker(e, "export-kept-as-new");

export default function ExportDialog({ clip, media, store, beforeExport, onClose, onExported, onKeptAsNew }: ExportDialogProps) {
  const [name, setName] = useState(() => editedName(clip.name));
  const [touched, setTouched] = useState(false);
  const [replace, setReplace] = useState(false);
  const [phase, setPhase] = useState<Phase>("form");
  const [error, setError] = useState<{ title: string; message: string } | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [keptId, setKeptId] = useState<number | null>(null);
  const [progress, setProgress] = useState<{ fraction: number; etaS: number | null; normalising: boolean } | null>(null);
  const [invalid, setInvalid] = useState(false);
  const cancelled = useRef(false);
  /** An export is under way (from the click to its end): a second start is ignored. */
  const starting = useRef(false);
  /** The ticket of the export under way (see nextExportTicket). */
  const ticket = useRef<number | null>(null);
  const mounted = useRef(true);
  const nameRef = useRef<HTMLInputElement>(null);
  const submitRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const keptRef = useRef<HTMLButtonElement>(null);
  const wasRunning = useRef(false);
  /** The export reported its normalising phase. */
  const sawNormalising = useRef(false);
  // Set again on every mount: StrictMode (development) unmounts and remounts once.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const cleaned = cleanFileName(name.trim());
  const state = store.getState();
  const total = selectTotal(state);
  const project = selectProject(state);
  const included = media.tracks.filter((t) => project.audio.find((a) => a.index === t.index)?.included ?? true);

  function onReplace(on: boolean) {
    setReplace(on);
    if (!touched) setName(on ? clip.name : editedName(clip.name));
  }

  async function start(e?: FormEvent) {
    e?.preventDefault();
    if (starting.current) return;
    const trimmed = name.trim();
    if (!trimmed) {
      setInvalid(true);
      nameRef.current?.focus();
      return;
    }
    starting.current = true;
    const mine = nextExportTicket();
    ticket.current = mine;
    setInvalid(false);
    setError(null);
    setNote(null);
    setProgress(null);
    sawNormalising.current = false;
    setPhase("running");
    cancelled.current = false;
    let unlisten: (() => void) | null = null;
    let released = false;
    // Cancel pressed before the render started: stop here (the backend has nothing to cancel yet).
    const stopIfCancelled = () => {
      if (!cancelled.current) return false;
      if (mounted.current) {
        setNote("Export cancelled. Nothing was changed.");
        setPhase("form");
      }
      return true;
    };
    try {
      unlisten = await onEditorExportProgress((p) => {
        if (p.clipId !== clip.id || !mounted.current) return;
        if (p.normalising === true) sawNormalising.current = true;
        setProgress({ fraction: p.fraction, etaS: p.etaS, normalising: p.normalising === true });
      }).catch(() => null);
      if (!mounted.current || stopIfCancelled()) return;
      await beforeExport?.();
      if (!mounted.current || stopIfCancelled()) return;
      // Replacing: the preview lets go of the original so it can go to the Recycle Bin.
      if (replace) {
        releasePreviewSource(store);
        released = true;
      }
      const result = await exportEdit(selectProject(store.getState()), trimmed, replace, mine);
      if (!mounted.current) return;
      onExported(result, { replaced: replace, notNormalised: sawNormalising.current && canNormalise(result) });
    } catch (err) {
      if (released) restorePreviewSource(store);
      if (!mounted.current) return;
      if (isKeptAsNew(err)) {
        setNote(errorMessage(err));
        setKeptId(keptAsNewClipId(err));
        setPhase("kept");
        return;
      }
      if (cancelled.current || isCancelledError(err)) setNote("Export cancelled. Nothing was changed.");
      else if (isBusy(err)) setError({ title: "Another export is running", message: errorMessage(err) });
      else if (isFolderMoving(err)) setError({ title: "The clips folder is being moved", message: errorMessage(err) });
      else if (isUnchangedError(err)) setError({ title: "Nothing to export", message: errorMessage(err) });
      else setError({ title: "The export failed", message: errorMessage(err) });
      setPhase("form");
    } finally {
      unlisten?.();
      starting.current = false;
    }
  }

  // Focus never falls out of the dialog: Cancel export while running, then back to Export.
  useEffect(() => {
    if (phase === "running") cancelRef.current?.focus();
    else if (phase === "kept") keptRef.current?.focus();
    else if (phase === "form" && wasRunning.current) submitRef.current?.focus();
    if (phase === "running" || phase === "cancelling") wasRunning.current = true;
  }, [phase]);

  function cancel() {
    cancelled.current = true;
    setPhase("cancelling");
    // Once, for this export's ticket: the backend stops it if it runs, or as soon as it starts.
    if (ticket.current === null) return;
    cancelEditorExport(ticket.current).catch((err) => {
      if (mounted.current) setError({ title: "Could not cancel", message: errorMessage(err) });
    });
  }

  const running = phase === "running" || phase === "cancelling";
  const leaveKept = () => (onKeptAsNew ? onKeptAsNew({ message: note ?? "", clipId: keptId }) : onClose());
  const percent = Math.round(Math.min(Math.max(progress?.fraction ?? 0, 0), 1) * 100);
  const eta = formatEta(progress?.etaS ?? null);

  return (
    <Dialog labelledBy="ow-export-title" onEscape={running ? undefined : phase === "kept" ? leaveKept : onClose} className="ow-export">
      <h3 id="ow-export-title" className="ow-editor-dialog-title">
        <ExportIcon size={18} />
        Export the edit
      </h3>
      <form className="ow-export-form" onSubmit={(ev) => void start(ev)} noValidate>
        <label className="ow-export-field">
          <span className="ow-export-label">Name</span>
          <input
            ref={nameRef}
            className="ow-input"
            value={name}
            disabled={running || phase === "kept"}
            data-autofocus
            aria-invalid={invalid}
            aria-describedby={invalid ? "ow-export-name-error ow-export-name-hint" : "ow-export-name-hint"}
            onChange={(ev) => {
              setName(ev.target.value);
              setTouched(true);
              setInvalid(!ev.target.value.trim());
            }}
          />
        </label>
        <p id="ow-export-name-hint" className="ow-export-hint">
          The clip's name is also its file name: characters Windows doesn't allow are removed, and a name already
          taken gets a number.
          {name.trim() && cleaned !== name.trim() && <> It will be saved as “{cleaned}”.</>}
        </p>
        {invalid && (
          <p id="ow-export-name-error" className="ow-export-invalid" role="alert">
            Enter a name for the clip.
          </p>
        )}

        <label className="ow-export-switch">
          <input
            type="checkbox"
            role="switch"
            className="ow-switch"
            checked={replace}
            disabled={running || phase === "kept"}
            onChange={(ev) => onReplace(ev.target.checked)}
          />
          <span>Replace the original clip</span>
        </label>
        {replace && (
          <p className="ow-export-warning">
            The original file is moved to the Recycle Bin once the export has succeeded. Until then it stays as it is.
          </p>
        )}

        <dl className="ow-facts-compact ow-export-summary">
          <dt>New length</dt>
          <dd>
            {formatTime(total)}
            <span className="ow-editor-was"> (was {formatTime(media.durationS)})</span>
          </dd>
          <dt>Audio</dt>
          <dd>
            {media.tracks.length === 0
              ? "None (video only)"
              : included.length === 0
                ? "No tracks (video only)"
                : included.map((t) => t.label).join(", ")}
          </dd>
          <dt>Tags</dt>
          <dd>{clip.tags.length > 0 ? `Kept: ${clip.tags.join(", ")}` : "Tags are kept"}</dd>
        </dl>

        {running && (
          <div className="ow-export-progress">
            <div
              className="ow-export-bar"
              role="progressbar"
              aria-label="Export progress"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={percent}
            >
              <div className="ow-export-bar-fill" style={{ transform: `scaleX(${percent / 100})` }} />
            </div>
            <p className="ow-export-status" role="status">
              {phase === "cancelling"
                ? "Cancelling…"
                : !progress
                  ? "Starting…"
                  : progress.normalising
                    ? `Normalising the loudness… ${Math.min(percent, 99)}%`
                    : percent >= 99
                    ? "Finishing… checking the new file"
                    : `${percent}%${eta ? ` · ${eta}` : ""}`}
            </p>
            <p className="ow-export-hint">
              Cancel works until the new clip is being saved. Pressed later, the export finishes
              {replace ? " and the original is in the Recycle Bin." : "."}
            </p>
          </div>
        )}

        {error && (
          <div className="ow-export-error" role="alert">
            <strong>{error.title}</strong>
            <span>{error.message}</span>
          </div>
        )}
        {note && phase === "kept" ? (
          <div className="ow-export-kept" role="alert">
            <strong>Saved as a new clip</strong>
            <span>{note}</span>
          </div>
        ) : (
          note && (
            <p className="ow-export-note" role="status">
              {note}
            </p>
          )
        )}

        <div className="ow-editor-dialog-actions">
          {phase === "kept" ? (
            <button ref={keptRef} type="button" className="ow-button ow-button-primary" onClick={leaveKept}>
              {keptId !== null ? "Open the new clip" : "Back to the library"}
            </button>
          ) : running ? (
            // Cancel export takes Cancel's place; where Export was there is a disabled button, so
            // the second click of a double-click on Export lands on nothing.
            <>
              <button ref={cancelRef} type="button" className="ow-button" disabled={phase === "cancelling"} onClick={cancel}>
                Cancel export
              </button>
              <button type="button" className="ow-button ow-button-primary" disabled>
                Exporting…
              </button>
            </>
          ) : (
            <>
              <button type="button" className="ow-button" onClick={onClose}>
                Cancel
              </button>
              <button ref={submitRef} type="submit" className="ow-button ow-button-primary" disabled={!name.trim()}>
                {replace ? "Export and replace" : "Export"}
              </button>
            </>
          )}
        </div>
      </form>
    </Dialog>
  );
}
