// A short toast for what the Editor did once it is gone (an export finished, the edit was kept
// as a draft), and for a loudness normalisation asked for from a clip's menu that failed. Shown through the ToastHost (one toast at a time); goes away by itself, its time running only while the
// window is shown (one finished in the tray is still there to see). Styled like the app's
// toasts, at the bottom centre so it never covers them; rendered on the body (see below).
// Screen readers hear it through a live region (LiveRegion): the innermost one, which is the
// Player's while the Player (a modal dialog) is open; this component keeps the Library's.

import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import LiveRegion, { announce } from "../components/LiveRegion";
import { useDocumentVisible } from "../lib/visibility";
import { AlertIcon, CheckIcon, CloseIcon, InfoIcon } from "../components/Icons";

export interface EditorToastMessage {
  id: number;
  title: string;
  body?: string;
  tone?: "ok" | "info" | "error";
}

export const EDITOR_TOAST_MS = 5000;
/** The announcement waits this long, so a region mounted with the toast (the Player's) is in
 *  the accessibility tree before its text changes. */
const ANNOUNCE_DELAY_MS = 150;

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

  const said = useRef(-1);
  useEffect(() => {
    if (!toast || said.current === toast.id) return;
    const timer = window.setTimeout(() => {
      said.current = toast.id;
      announce(toast.body ? `${toast.title}. ${toast.body}` : toast.title);
    }, ANNOUNCE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [toast]);

  // The region stays mounted (one shape whatever the toast), so it never jumps above the
  // Player's in the order of regions.
  // The toast is on the body, not in the Library: the Library hides its other content under
  // the Player, which is open whenever this toast shows. Not a live region itself (see above).
  const shown =
    toast &&
    createPortal(
      <div className="ow-toasts ow-editor-toasts">
        <div className={toast.tone === "error" ? "ow-toast ow-toast-error" : "ow-toast"} key={toast.id}>
          <span className={toast.tone === "info" ? "ow-toast-icon ow-toast-icon-info" : "ow-toast-icon"} aria-hidden="true">
            {toast.tone === "info" ? <InfoIcon size={16} /> : toast.tone === "error" ? <AlertIcon size={16} /> : <CheckIcon size={16} />}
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
  return (
    <>
      <LiveRegion />
      {shown}
    </>
  );
}
