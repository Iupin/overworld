// "Import from Medal…" (Settings → Storage): a small modal in four steps. Find the folder
// (Medal's own settings, or browse / paste), a preview of what the import would do, the
// import with a progress bar and Cancel, and a summary that stays until the user closes it.
// Like `WhatsNew`: focus moves in and stays in (Tab cycles), Escape closes (not while copying),
// and focus returns where it was. Nothing in Medal's folder is ever changed (copy only).
//
// A running import and its outcome live in this module, not in the dialog: if the dialog goes
// away (Settings is left), opening it again shows the running import, or the summary that
// arrived meanwhile until it is closed.

import { useEffect, useId, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from "react";
import {
  medalDetect,
  medalImportCancel,
  medalImportPreview,
  medalImportStart,
  onMedalImportProgress,
  pickFolder,
} from "../api";
import { errorMessage } from "../lib/errors";
import { formatBytes, previewView, summaryView } from "../lib/medalImport";
import type { ImportIssue, ImportPreview, ImportProgress, ImportSummary } from "../types";
import LiveRegion, { announce } from "./LiveRegion";

const FOCUSABLE = 'a[href], button:not(:disabled), input:not(:disabled), [tabindex]:not([tabindex="-1"])';

type Step = { kind: "folder" } | { kind: "preview"; preview: ImportPreview };

interface Running {
  preview: ImportPreview;
  progress: ImportProgress | null;
  cancelling: boolean;
}

type Outcome = { kind: "summary"; summary: ImportSummary } | { kind: "refused"; preview: ImportPreview; message: string };

interface Session {
  running: Running | null;
  /** How the last import ended, until the dialog shows it and it is closed. */
  outcome: Outcome | null;
}

let session: Session = { running: null, outcome: null };
const listeners = new Set<() => void>();
function setSession(next: Session) {
  session = next;
  listeners.forEach((l) => l());
}
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};
const getSession = () => session;

/** Tests only: forget any import. */
export function resetMedalImportSession() {
  setSession({ running: null, outcome: null });
}

/** Runs an import; its progress and outcome go to the session (not to a dialog). */
async function runImport(preview: ImportPreview) {
  setSession({ running: { preview, progress: null, cancelling: false }, outcome: null });
  let stop: (() => void) | null = null;
  try {
    stop = await onMedalImportProgress((progress) => {
      if (session.running) setSession({ ...session, running: { ...session.running, progress } });
    });
  } catch {
    // No progress events: the import still runs and ends with its summary.
  }
  let outcome: Outcome;
  try {
    const summary = await medalImportStart(preview.folder, preview.indexFound);
    outcome = { kind: "summary", summary };
    announce(summaryView(summary).headline);
  } catch (e) {
    outcome = { kind: "refused", preview, message: errorMessage(e) };
  } finally {
    stop?.();
  }
  setSession({ running: null, outcome });
}

export default function MedalImport({ onClose }: { onClose: () => void }) {
  const current = useSyncExternalStore(subscribe, getSession);
  const box = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const fieldId = useId();
  const [step, setStep] = useState<Step>({ kind: "folder" });
  const [folder, setFolder] = useState("");
  /** null while Medal's settings are read. */
  const [detected, setDetected] = useState<"found" | "missing" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    return () => {
      if (before && before.isConnected) before.focus();
    };
  }, []);

  useEffect(() => {
    let live = true;
    medalDetect()
      .then((found) => {
        if (!live) return;
        setDetected(found ? "found" : "missing");
        if (found) setFolder((f) => f || found);
      })
      .catch(() => live && setDetected("missing"));
    return () => {
      live = false;
    };
  }, []);

  // A refused import goes back to its preview with the reason.
  useEffect(() => {
    if (current.outcome?.kind !== "refused") return;
    setStep({ kind: "preview", preview: current.outcome.preview });
    setError(current.outcome.message);
    setSession({ ...session, outcome: null });
  }, [current.outcome]);

  const importing = current.running !== null;
  const summary = current.outcome?.kind === "summary" ? current.outcome.summary : null;
  const shown = importing ? "importing" : summary ? "summary" : step.kind;

  // Focus goes to each step's first control.
  useEffect(() => {
    box.current?.querySelector<HTMLElement>("[data-autofocus]")?.focus();
  }, [shown, detected]);

  /** Closes the dialog; a summary on show is then done with. */
  function close() {
    if (summary) setSession({ ...session, outcome: null });
    onClose();
  }

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (!importing) close();
      return;
    }
    if (e.key !== "Tab") return;
    const items = Array.from(box.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []);
    if (items.length === 0) return;
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = e.shiftKey ? (at <= 0 ? items.length - 1 : at - 1) : at === items.length - 1 ? 0 : at + 1;
    e.preventDefault();
    items[next].focus();
  }

  async function browse() {
    try {
      const dir = await pickFolder();
      if (dir) setFolder(dir);
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  async function look() {
    const dir = folder.trim();
    if (!dir) return;
    setBusy(true);
    setError(null);
    try {
      const preview = await medalImportPreview(dir);
      setStep({ kind: "preview", preview });
      announce(previewView(preview).headline);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }

  function start(preview: ImportPreview) {
    setError(null);
    void runImport(preview);
  }

  function cancel() {
    if (session.running) setSession({ ...session, running: { ...session.running, cancelling: true } });
    void medalImportCancel();
  }

  return (
    <div className="ow-whats-new-scrim">
      <div
        ref={box}
        className="ow-whats-new ow-medal-import"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <LiveRegion />
        <h2 className="ow-whats-new-title" id={titleId}>
          Import from Medal
        </h2>

        {shown === "folder" && (
          <>
            <div className="ow-whats-new-body ow-medal-body">
              <p className="ow-setting-desc">
                Copies the clips Medal saved on this PC into your library, each under its game. Nothing in
                Medal's folder is changed, and clips already imported are not copied again.
              </p>
              <label className="ow-setting-label" htmlFor={fieldId}>
                Medal clips folder
              </label>
              <div className="ow-folder">
                <input
                  id={fieldId}
                  className="ow-input ow-medal-folder"
                  value={folder}
                  spellCheck={false}
                  placeholder={detected === null ? "Looking for Medal…" : "Paste or browse to Medal's clips folder"}
                  onChange={(e) => setFolder(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void look();
                  }}
                  data-autofocus={detected === "missing" ? true : undefined}
                />
                <button type="button" className="ow-button" onClick={() => void browse()}>
                  Browse
                </button>
              </div>
              {detected === "found" && <p className="ow-setting-desc">Found from Medal's settings. You can choose another folder.</p>}
              {detected === "missing" && (
                <p className="ow-setting-desc">Medal's folder was not found. Browse to it or paste its path.</p>
              )}
              {error && (
                <p className="ow-error" role="alert">
                  {error}
                </p>
              )}
            </div>
            <div className="ow-whats-new-actions">
              <button type="button" className="ow-button" onClick={close}>
                Cancel
              </button>
              <button
                type="button"
                className="ow-button ow-button-primary"
                disabled={busy || folder.trim() === ""}
                onClick={() => void look()}
                data-autofocus={detected === "found" ? true : undefined}
              >
                Next
              </button>
            </div>
          </>
        )}

        {shown === "preview" && step.kind === "preview" && (
          <PreviewStep
            preview={step.preview}
            error={error}
            onBack={() => {
              setError(null);
              setStep({ kind: "folder" });
            }}
            onImport={() => start(step.preview)}
          />
        )}

        {current.running && <Progress step={current.running} onCancel={cancel} />}

        {shown === "summary" && summary && (
          <>
            <Summary summary={summary} />
            <div className="ow-whats-new-actions">
              <button type="button" className="ow-button ow-button-primary" onClick={close} data-autofocus>
                Close
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

function PreviewStep({
  preview,
  error,
  onBack,
  onImport,
}: {
  preview: ImportPreview;
  error: string | null;
  onBack: () => void;
  onImport: () => void;
}) {
  const view = previewView(preview);
  return (
    <>
      <div className="ow-whats-new-body ow-medal-body" tabIndex={0} role="region" aria-label="Import preview">
        <p className="ow-medal-headline">{view.headline}</p>
        <p className="ow-setting-desc ow-path">{preview.folder}</p>
        {view.space && <p>{view.space}</p>}
        {view.lines.map((line) => (
          <p key={line}>{line}</p>
        ))}
        {preview.skipped.length > 0 && <IssueList issues={preview.skipped} label="Clips that will be skipped" />}
        {view.cloud && <p className="ow-medal-cloud">{view.cloud}</p>}
        {view.problem && (
          <p className="ow-error" role="alert">
            {view.problem}
          </p>
        )}
        {error && (
          <p className="ow-error" role="alert">
            {error}
          </p>
        )}
      </div>
      <div className="ow-whats-new-actions">
        <button type="button" className="ow-button" onClick={onBack} data-autofocus={view.canImport ? undefined : true}>
          Back
        </button>
        {preview.newClips > 0 && (
          <button
            type="button"
            className="ow-button ow-button-primary"
            disabled={!view.canImport}
            onClick={onImport}
            data-autofocus={view.canImport ? true : undefined}
          >
            Import {preview.newClips} {preview.newClips === 1 ? "clip" : "clips"}
          </button>
        )}
      </div>
    </>
  );
}

function Progress({
  step,
  onCancel,
}: {
  step: { preview: ImportPreview; progress: ImportProgress | null; cancelling: boolean };
  onCancel: () => void;
}) {
  const p = step.progress;
  const total = p?.total ?? step.preview.newClips;
  const done = p?.done ?? 0;
  const fraction = p && p.bytesTotal > 0 ? p.bytesDone / p.bytesTotal : total > 0 ? done / total : 0;
  const percent = Math.min(100, Math.floor(fraction * 100));
  const text = step.cancelling
    ? "Cancelling…"
    : done >= total
      ? "Finishing…"
      : `Copying clip ${done + 1} of ${total}`;
  return (
    <>
      <div className="ow-medal-body">
        <p>{text}</p>
        <div className="ow-update-progress">
          <div
            className="ow-update-bar"
            role="progressbar"
            aria-label="Import progress"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent}
            aria-valuetext={`${text}, ${percent}%`}
          >
            <span style={{ width: `${percent}%` }} />
          </div>
          <span className="ow-update-progress-text">
            {p ? `${formatBytes(p.bytesDone)} of ${formatBytes(p.bytesTotal)}` : `${percent}%`}
          </span>
        </div>
        <p className="ow-setting-desc">
          You can keep using Overworld meanwhile. While a game is being recorded, copying runs at low priority.
        </p>
      </div>
      <div className="ow-whats-new-actions">
        <button type="button" className="ow-button" onClick={onCancel} disabled={step.cancelling} data-autofocus>
          Cancel import
        </button>
      </div>
    </>
  );
}

function Summary({ summary }: { summary: ImportSummary }) {
  const view = summaryView(summary);
  const lists: Record<string, ReactNode> = {
    [`${summary.skipped.length} skipped:`]: <IssueList issues={summary.skipped} label="Skipped clips" />,
    [`${summary.failed.length} failed:`]: <IssueList issues={summary.failed} label="Clips that failed" />,
  };
  return (
    <div className="ow-whats-new-body ow-medal-body" tabIndex={0} role="region" aria-label="Import summary">
      <h3 className="ow-medal-headline">{view.headline}</h3>
      {view.lines.map((line) => (
        <div key={line}>
          <p className={line.includes("Medal's cloud") ? "ow-medal-cloud" : undefined}>{line}</p>
          {lists[line]}
        </div>
      ))}
    </div>
  );
}

function IssueList({ issues, label }: { issues: ImportIssue[]; label: string }) {
  return (
    <ul className="ow-medal-issues" aria-label={label}>
      {issues.map((i) => (
        <li key={`${i.file}\u0000${i.reason}`}>
          <span className="ow-path">{i.file}</span> <span className="ow-muted">{i.reason}</span>
        </li>
      ))}
    </ul>
  );
}
