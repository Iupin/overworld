// In-app toasts at the bottom right: a short "Clip saved" that goes away by itself, and the
// last failed save, which stays until dismissed or a clip is saved (Windows may hide its own
// notification during a game; this one waits for the user).

import { useEffect } from "react";
import { AlertIcon, CheckIcon, CloseIcon } from "./Icons";

export interface SavedToast {
  id: number;
  clipName: string;
  gameName: string;
}

/** How long a "Clip saved" toast stays. */
export const SAVED_TOAST_MS = 4500;

interface Props {
  saved: SavedToast | null;
  onSavedExpired: (id: number) => void;
  saveError: string | null;
  onDismissSaveError: () => void;
}

export default function Toasts({ saved, onSavedExpired, saveError, onDismissSaveError }: Props) {
  useEffect(() => {
    if (!saved) return;
    const timer = window.setTimeout(() => onSavedExpired(saved.id), SAVED_TOAST_MS);
    return () => window.clearTimeout(timer);
  }, [saved, onSavedExpired]);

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
