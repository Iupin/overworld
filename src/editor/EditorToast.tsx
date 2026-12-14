// A short toast for what the Editor did once it is gone (an export finished, the edit was kept
// as a draft). Shown by the Library; goes away by itself, its time running only while the
// window is shown (one finished in the tray is still there to see). Styled like the app's
// toasts, at the bottom centre so it never covers them; rendered on the body (see below).

import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { useDocumentVisible } from "../lib/visibility";
import { CheckIcon, CloseIcon, InfoIcon } from "../components/Icons";

export interface EditorToastMessage {
  id: number;
  title: string;
  body?: string;
  tone?: "ok" | "info";
}

export const EDITOR_TOAST_MS = 5000;

export default function EditorToast({ toast, onDone }: { toast: EditorToastMessage | null; onDone: (id: number) => void }) {
  const visible = useDocumentVisible();
  const left = useRef({ id: -1, ms: EDITOR_TOAST_MS });
  useEffect(() => {
    if (!toast) return;
    if (left.current.id !== toast.id) left.current = { id: toast.id, ms: EDITOR_TOAST_MS };
    if (!visible) return;
    const started = Date.now();
    const timer = window.setTimeout(() => onDone(toast.id), left.current.ms);
    return () => {
      window.clearTimeout(timer);
      left.current.ms = Math.max(0, left.current.ms - (Date.now() - started));
    };
  }, [toast, onDone, visible]);

  if (!toast) return null;
  // On the body, not in the Library: the Library hides its other content under the Player,
  // which is open whenever this toast shows.
  return createPortal(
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
    </div>,
    document.body,
  );
}
