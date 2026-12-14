// FFmpeg in the interface: the shared status (FfmpegProvider / useFfmpeg), the panel that
// explains it and shows the download (setup step, dialog, Settings), the dialog for an
// existing install, and the quiet banner shown until FFmpeg is there.

import { open as openExternal } from "@tauri-apps/plugin-shell";
import {
  createContext,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { errorMessage } from "../lib/errors";
import {
  cancelFfmpeg,
  downloadFfmpeg,
  getFfmpegState,
  isRunning,
  megabytes,
  onFfmpegState,
  pickCustomFfmpeg,
  progressOf,
  progressText,
  stateLine,
  useManagedFfmpeg,
  type FfmpegStatus,
} from "../lib/ffmpeg";
import { keepListening } from "../lib/listeners";

interface FfmpegContextValue {
  /** null until the first answer. */
  status: FfmpegStatus | null;
  /** FFmpeg is there (true until known, so nothing flashes a "needs FFmpeg" state). */
  ready: boolean;
  /** Opens the FFmpeg dialog (download progress, Retry, use my own). */
  openDialog: () => void;
}

const FfmpegContext = createContext<FfmpegContextValue>({ status: null, ready: true, openDialog: () => {} });

export const useFfmpeg = () => useContext(FfmpegContext);

/** The live FFmpeg status: the event, and one read in case the event came first. */
export function useFfmpegStatus(): FfmpegStatus | null {
  const [status, setStatus] = useState<FfmpegStatus | null>(null);
  const eventSeen = useRef(false);
  useEffect(() => {
    let cancelled = false;
    const stop = keepListening([
      onFfmpegState((s) => {
        eventSeen.current = true;
        setStatus(s);
      }),
    ]);
    getFfmpegState().then(
      (s) => !cancelled && !eventSeen.current && setStatus(s),
      () => {},
    );
    return () => {
      cancelled = true;
      stop();
    };
  }, []);
  return status;
}

export function FfmpegProvider({ status, openDialog, children }: { status: FfmpegStatus | null; openDialog: () => void; children: ReactNode }) {
  const ready = status === null || status.job.state === "checking" || status.current !== null;
  return <FfmpegContext.Provider value={{ status, ready, openDialog }}>{children}</FfmpegContext.Provider>;
}

function ExternalLink({ href, children }: { href: string; children: ReactNode }) {
  return (
    <a
      href={href}
      target="_blank"
      rel="noreferrer"
      onClick={(e) => {
        // The webview does not open new windows; hand the link to the browser.
        e.preventDefault();
        void openExternal(href);
      }}
    >
      {children}
    </a>
  );
}

/** The two-sentence explanation of what FFmpeg is and where it comes from. */
export function FfmpegExplainer({ status }: { status: FfmpegStatus }) {
  const { facts } = status;
  return (
    <p className="ow-ffmpeg-explainer">
      FFmpeg is a separate open-source program, published under the LGPL by the{" "}
      <ExternalLink href={facts.siteUrl}>FFmpeg project</ExternalLink>, that Overworld needs for recording and
      editing. Overworld downloads a build of it once from{" "}
      <ExternalLink href={facts.publisherUrl}>{facts.publisherUrl.replace(/^https:\/\//, "")}</ExternalLink> (about{" "}
      {megabytes(facts.downloadBytes)}) and keeps it in its own data folder.
    </p>
  );
}

interface PanelProps {
  status: FfmpegStatus;
  /** Starts the download when nothing is there and nothing runs (setup and the dialog). */
  autoStart?: boolean;
  /** Settings: also "Download the standard build" while the user's own file is in use. */
  settings?: boolean;
}

/** The explanation, the state with progress, and the actions. */
export function FfmpegPanel({ status, autoStart = false, settings = false }: PanelProps) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const started = useRef(false);
  const { job, current } = status;
  const running = isRunning(job);

  useEffect(() => {
    if (!autoStart || started.current || current || running || job.state !== "idle") return;
    started.current = true;
    downloadFfmpeg().catch((e) => setError(errorMessage(e)));
  }, [autoStart, current, running, job.state]);

  const act = (f: () => Promise<unknown>) => async () => {
    setError(null);
    setBusy(true);
    try {
      await f();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const progress = progressOf(job);
  const progressLine = progressText(job);
  const missingFfmpeg = !current;

  return (
    <div className="ow-ffmpeg-panel">
      <FfmpegExplainer status={status} />
      <div className="ow-ffmpeg-state" role="status" aria-live="polite">
        <p className={job.state === "failed" ? "ow-error" : "ow-ffmpeg-state-line"}>{stateLine(status)}</p>
        {job.state === "failed" && job.missing.length > 0 && (
          <ul className="ow-ffmpeg-missing" aria-label="Missing from that FFmpeg">
            {job.missing.map((m) => (
              <li key={m}>{m}</li>
            ))}
          </ul>
        )}
        {(job.state === "downloading" || job.state === "verifying") && (
          <div className="ow-update-progress">
            <div
              className="ow-update-bar"
              role="progressbar"
              aria-label="FFmpeg download"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={progress === null ? undefined : Math.floor(progress * 100)}
            >
              <span style={{ width: `${Math.round((job.state === "verifying" ? 1 : progress ?? 0) * 100)}%` }} />
            </div>
            {progressLine && <span className="ow-update-progress-text">{progressLine}</span>}
          </div>
        )}
        {status.notice && <p className="ow-ffmpeg-notice">{status.notice}</p>}
      </div>
      {error && (
        <p className="ow-error" role="alert">
          {error}
        </p>
      )}
      <div className="ow-ffmpeg-actions">
        {running && (
          <button type="button" className="ow-button" onClick={act(cancelFfmpeg)}>
            Cancel
          </button>
        )}
        {!running && missingFfmpeg && job.state !== "checking" && (
          <button type="button" className="ow-button ow-button-primary" disabled={busy} onClick={act(downloadFfmpeg)}>
            {job.state === "failed" ? "Retry" : "Download FFmpeg"}
          </button>
        )}
        {!running && settings && current?.kind === "custom" && (
          <button type="button" className="ow-button" disabled={busy} onClick={act(useManagedFfmpeg)}>
            Download the standard build
          </button>
        )}
        {!running && job.state !== "checking" && (
          <button type="button" className="ow-button" disabled={busy} onClick={act(pickCustomFfmpeg)}>
            Use my own ffmpeg.exe…
          </button>
        )}
      </div>
    </div>
  );
}

const FOCUSABLE = 'a[href], button:not(:disabled), [tabindex]:not([tabindex="-1"])';

/** The panel as a dialog (an existing install, or opened from the banner or the header).
 *  Closing it does not stop the download. Only the button and Escape close it. */
export function FfmpegDialog({ status, onClose }: { status: FfmpegStatus; onClose: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const titleId = useId();
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    box.current?.focus();
    return () => {
      if (before && before.isConnected) before.focus();
    };
  }, []);

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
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

  return (
    <div className="ow-whats-new-scrim">
      <div
        ref={box}
        className="ow-whats-new ow-ffmpeg-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <h2 className="ow-whats-new-title" id={titleId}>
          FFmpeg
        </h2>
        <FfmpegPanel status={status} />
        <div className="ow-whats-new-actions">
          <button type="button" className="ow-button" onClick={onClose}>
            {isRunning(status.job) ? "Continue in the background" : "Close"}
          </button>
        </div>
      </div>
    </div>
  );
}

/** A quiet strip under the header while FFmpeg is missing: what is off, and the way to get it. */
export function FfmpegBanner() {
  const { status, ready, openDialog } = useFfmpeg();
  if (!status || ready) return null;
  const running = isRunning(status.job);
  const progress = progressOf(status.job);
  const text = running
    ? `Downloading FFmpeg${progress === null ? "…" : ` — ${Math.floor(progress * 100)}%`}`
    : status.job.state === "failed"
      ? "The FFmpeg download did not finish. Recording, thumbnails and editing are off."
      : "FFmpeg is not installed. Recording, thumbnails and editing are off until it is.";
  return (
    <div className="ow-ffmpeg-banner" role="region" aria-label="FFmpeg">
      <span className="ow-ffmpeg-banner-text">{text}</span>
      <button
        type="button"
        className="ow-button ow-button-small"
        onClick={() => {
          if (!running && status.job.state !== "failed") void downloadFfmpeg().catch(() => {});
          openDialog();
        }}
      >
        {running ? "Show progress" : status.job.state === "failed" ? "Details" : "Download FFmpeg"}
      </button>
    </div>
  );
}

/** "Needs FFmpeg" for a thumbnail, the editor or a mix change, with the way to get it. */
export function FfmpegNeeded({ what }: { what: string }) {
  const { openDialog } = useFfmpeg();
  return (
    <div className="ow-ffmpeg-needed">
      <p>{what} needs FFmpeg, which is not installed yet.</p>
      <button type="button" className="ow-button" onClick={openDialog}>
        Get FFmpeg
      </button>
    </div>
  );
}
