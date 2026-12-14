// A short toast for what the Editor did once it is gone (an export finished, the edit was kept
// as a draft). Shown by the Library; goes away by itself. Styled like the app's toasts, at the
// bottom centre so it never covers them.

import { useEffect } from "react";
import { CheckIcon, CloseIcon, InfoIcon } from "../components/Icons";

export interface EditorToastMessage {
  id: number;
  title: string;
  body?: string;
  tone?: "ok" | "info";
}

export const EDITOR_TOAST_MS = 5000;

export default function EditorToast({ toast, onDone }: { toast: EditorToastMessage | null; onDone: (id: number) => void }) {
  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => onDone(toast.id), EDITOR_TOAST_MS);
    return () => window.clearTimeout(timer);
  }, [toast, onDone]);

  if (!toast) return null;
  return (
    <div className="ow-toasts ow-editor-toasts">
      <div className="ow-toast" role="status" key={toast.id}>
        <span className={toast.tone === "info" ? "ow-toast-icon ow-toast-icon-info" : "ow-toast-icon"} aria-hidden="true">
          {toast.tone === "info" ? <InfoIcon size={16} /> : <CheckIcon size={16} />}
        </span>
        <span className="ow-toast-text">
          <span className="ow-toast-title">{toast.title}</span>
          {toast.body && <span className="ow-toast-body">{toast.body}</span>}
        </span>
        <button type="button" className="ow-icon-button" aria-label="Dismiss" data-tip="Dismiss" onClick={() => onDone(toast.id)}>
          <CloseIcon size={16} />
        </button>
      </div>
    </div>
  );
}
