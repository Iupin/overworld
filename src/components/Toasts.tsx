// In-app toasts at the bottom right: a short "Clip saved" that goes away by itself, a notice
// that the recording restarted with new video settings (also going away by itself), and the
// last failed save, which stays until dismissed or a clip is saved (Windows may hide its own
// notification during a game; this one waits for the user). The screenshot hotkey has one
// toast of its own: "Screenshot saved" with Show in folder and "Nothing is being recorded" go
// away by themselves; "Screenshot not saved" stays until dismissed or replaced.

import { useEffect } from "react";
import { AlertIcon, CheckIcon, CloseIcon, InfoIcon } from "./Icons";

export interface SavedToast {
  id: number;
  clipName: string;
  gameName: string;
}

/** The screenshot hotkey's latest outcome. */
export type ScreenshotToast =
  | { id: number; kind: "saved"; path: string; gameName: string; note?: string }
  | { id: number; kind: "failed"; message: string }
  | { id: number; kind: "nothing" };

/** How long a "Clip saved" (and "Screenshot saved") toast stays. */
export const SAVED_TOAST_MS = 4500;
/** How long the "Recording restarted" toast stays. */
export const RESTARTED_TOAST_MS = 6000;

interface Props {
  saved: SavedToast | null;
  onSavedExpired: (id: number) => void;
  /** Id of the latest restart notice, or null when none shows. */
  restarted?: number | null;
  onRestartedExpired?: (id: number) => void;
  saveError: string | null;
  onDismissSaveError: () => void;
  screenshot?: ScreenshotToast | null;
  onScreenshotExpired?: (id: number) => void;
  /** "Show in folder" on a saved screenshot. */
  onShowScreenshot?: (path: string) => void;
  /** "Open" on a saved screenshot: it opens in the library's viewer (with the toast's id). */
  onOpenScreenshot?: (path: string, id: number) => void;
}

const SCREENSHOT_FAILED_PREFIX = "Screenshot not saved: ";

export default function Toasts({
  saved,
  onSavedExpired,
  restarted = null,
  onRestartedExpired,
  saveError,
  onDismissSaveError,
  screenshot = null,
  onScreenshotExpired,
  onShowScreenshot,
  onOpenScreenshot,
}: Props) {
  useEffect(() => {
    if (!screenshot || screenshot.kind === "failed" || !onScreenshotExpired) return;
    const timer = window.setTimeout(() => onScreenshotExpired(screenshot.id), SAVED_TOAST_MS);
    return () => window.clearTimeout(timer);
  }, [screenshot, onScreenshotExpired]);

  useEffect(() => {
    if (!saved) return;
    const timer = window.setTimeout(() => onSavedExpired(saved.id), SAVED_TOAST_MS);
    return () => window.clearTimeout(timer);
  }, [saved, onSavedExpired]);

  useEffect(() => {
    if (restarted === null || !onRestartedExpired) return;
    const timer = window.setTimeout(() => onRestartedExpired(restarted), RESTARTED_TOAST_MS);
    return () => window.clearTimeout(timer);
  }, [restarted, onRestartedExpired]);

  return (
    <div className="ow-toasts">
      {saved && (
        <div className="ow-toast" role="status" key={saved.id}>
          <span className="ow-toast-icon" aria-hidden="true">
            <CheckIcon size={16} />
          </span>
          <span className="ow-toast-text">
            <span className="ow-toast-title">Clip saved</span>
            <span className="ow-toast-body">
              {saved.clipName} · {saved.gameName}
            </span>
          </span>
          <button
            type="button"
            className="ow-icon-button"
            aria-label="Dismiss"
            data-tip="Dismiss"
            onClick={() => onSavedExpired(saved.id)}
          >
            <CloseIcon size={16} />
          </button>
        </div>
      )}
      {restarted !== null && (
        <div className="ow-toast" role="status" key={`restarted-${restarted}`}>
          <span className="ow-toast-icon" aria-hidden="true">
            <InfoIcon size={16} />
          </span>
          <span className="ow-toast-text">
            <span className="ow-toast-title">Recording restarted with the new settings</span>
            <span className="ow-toast-body">The buffer starts again from now.</span>
          </span>
          <button
            type="button"
            className="ow-icon-button"
            aria-label="Dismiss"
            data-tip="Dismiss"
            onClick={() => onRestartedExpired?.(restarted)}
          >
            <CloseIcon size={16} />
          </button>
        </div>
      )}
      {screenshot?.kind === "saved" && (
        <div className="ow-toast" role="status" key={`shot-${screenshot.id}`}>
          <span className="ow-toast-icon" aria-hidden="true">
            <CheckIcon size={16} />
          </span>
          <span className="ow-toast-text">
            <span className="ow-toast-title">Screenshot saved</span>
            <span className="ow-toast-body">{screenshot.note ?? screenshot.gameName}</span>
          </span>
          {onOpenScreenshot && (
            <button
              type="button"
              className="ow-button ow-button-small"
              onClick={() => onOpenScreenshot(screenshot.path, screenshot.id)}
            >
              Open
            </button>
          )}
          <button
            type="button"
            className="ow-button ow-button-small"
            onClick={() => onShowScreenshot?.(screenshot.path)}
          >
            Show in folder
          </button>
          <button
            type="button"
            className="ow-icon-button"
            aria-label="Dismiss"
            data-tip="Dismiss"
            onClick={() => onScreenshotExpired?.(screenshot.id)}
          >
            <CloseIcon size={16} />
          </button>
        </div>
      )}
      {screenshot?.kind === "nothing" && (
        <div className="ow-toast" role="status" key={`shot-${screenshot.id}`}>
          <span className="ow-toast-icon" aria-hidden="true">
            <InfoIcon size={16} />
          </span>
          <span className="ow-toast-text">
            <span className="ow-toast-title">Nothing is being recorded</span>
          </span>
        </div>
      )}
      {screenshot?.kind === "failed" && (
        <p className="ow-toast ow-toast-error" role="alert" key={`shot-${screenshot.id}`}>
          <span className="ow-toast-icon" aria-hidden="true">
            <AlertIcon size={16} />
          </span>
          <span className="ow-toast-text">
            <span className="ow-toast-title">Screenshot not saved</span>
            <span className="ow-toast-body">
              {screenshot.message.startsWith(SCREENSHOT_FAILED_PREFIX)
                ? screenshot.message.slice(SCREENSHOT_FAILED_PREFIX.length)
                : screenshot.message}
            </span>
          </span>
          <button
            type="button"
            className="ow-button ow-button-small"
            onClick={() => onScreenshotExpired?.(screenshot.id)}
          >
            Dismiss
          </button>
        </p>
      )}
      {saveError && (
        <p className="ow-toast ow-toast-error ow-save-error" role="alert">
          <span className="ow-toast-icon" aria-hidden="true">
            <AlertIcon size={16} />
          </span>
          <span className="ow-toast-text">
            <span className="ow-toast-title">Clip not saved</span>
            <span className="ow-toast-body">{saveError}</span>
          </span>
          <button type="button" className="ow-button ow-button-small" onClick={onDismissSaveError}>
            Dismiss
          </button>
        </p>
      )}
    </div>
  );
}
