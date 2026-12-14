// A modal dialog over the Editor: focus moves in and stays in (Tab cycles), keys never reach the
// editor's shortcuts (they stop at the dialog), Escape closes when closing is allowed, and focus
// returns where it was on close. Plus a confirmation built on it.

import { useEffect, useRef, type KeyboardEvent, type ReactNode } from "react";
import LiveRegion from "../components/LiveRegion";
import { useSuspendEditorShortcuts } from "./useEditorShortcuts";

const FOCUSABLE = 'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

interface DialogProps {
  labelledBy: string;
  describedBy?: string;
  /** Escape; omit while closing is not allowed (an export running). */
  onEscape?: () => void;
  role?: "dialog" | "alertdialog";
  className?: string;
  children: ReactNode;
}

export function Dialog({ labelledBy, describedBy, onEscape, role = "dialog", className, children }: DialogProps) {
  const box = useRef<HTMLDivElement>(null);
  useSuspendEditorShortcuts(true);

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    const el = box.current;
    const first = el?.querySelector<HTMLElement>("[data-autofocus]") ?? el?.querySelector<HTMLElement>(FOCUSABLE);
    (first ?? el)?.focus();
    // Focus that fell out (its button went away or got disabled) comes back in on Tab.
    const onTab = (e: globalThis.KeyboardEvent) => {
      const box_ = box.current;
      if (e.key !== "Tab" || !box_ || box_.contains(document.activeElement)) return;
      e.preventDefault();
      (box_.querySelector<HTMLElement>(FOCUSABLE) ?? box_).focus();
    };
    document.addEventListener("keydown", onTab, true);
    return () => {
      document.removeEventListener("keydown", onTab, true);
      if (before && before.isConnected) before.focus();
    };
  }, []);

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    // The editor's shortcuts listen on the document: nothing typed here goes there.
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onEscape?.();
      return;
    }
    if (e.key !== "Tab") return;
    const items = Array.from(box.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []);
    if (items.length === 0) {
      e.preventDefault();
      return;
    }
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = e.shiftKey ? (at <= 0 ? items.length - 1 : at - 1) : at === items.length - 1 ? 0 : at + 1;
    e.preventDefault();
    items[next].focus();
  }

  return (
    <div className="ow-editor-scrim" onPointerDown={(e) => e.target === e.currentTarget && e.preventDefault()}>
      <div
        ref={box}
        className={className ? `ow-editor-dialog ${className}` : "ow-editor-dialog"}
        role={role}
        aria-modal="true"
        aria-labelledby={labelledBy}
        aria-describedby={describedBy}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <LiveRegion />
        {children}
      </div>
    </div>
  );
}

interface ConfirmProps {
  title: string;
  body: ReactNode;
  confirmLabel: string;
  cancelLabel?: string;
  onConfirm: () => void;
  onCancel: () => void;
}

/** "Discard changes?" and the like: the safe choice has the focus. */
export function ConfirmDialog({ title, body, confirmLabel, cancelLabel = "Cancel", onConfirm, onCancel }: ConfirmProps) {
  return (
    <Dialog role="alertdialog" labelledBy="ow-confirm-title" describedBy="ow-confirm-body" onEscape={onCancel} className="ow-editor-confirm">
      <h3 id="ow-confirm-title" className="ow-editor-dialog-title">
        {title}
      </h3>
      <p id="ow-confirm-body" className="ow-editor-dialog-text">
        {body}
      </p>
      <div className="ow-editor-dialog-actions">
        <button type="button" className="ow-button" data-autofocus onClick={onCancel}>
          {cancelLabel}
        </button>
        <button type="button" className="ow-button ow-button-danger-fill" onClick={onConfirm}>
          {confirmLabel}
        </button>
      </div>
    </Dialog>
  );
}
