// A modal confirmation (the batch deletes' "Delete 12 clips?", a game's "Delete all clips"):
// on the body over a scrim, an alertdialog named by its title and described by its body. Focus
// moves in (to the element marked `data-autofocus`, with the focus ring, else the dialog) and stays in (Tab cycles),
// Escape closes unless busy (the dialog itself holds the focus then), and focus returns where it was when it closes (or, when
// that is gone, e.g. a button that went with the deleted clips, to `returnFocus`). Nothing typed in it
// reaches the page's own keys (the Library's Escape and Ctrl+A).

import { useEffect, useId, useRef, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import LiveRegion from "./LiveRegion";

const FOCUSABLE =
  'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

interface Props {
  title: ReactNode;
  /** Extra class on the dialog box. */
  className?: string;
  /** An action runs: Escape does nothing. */
  busy?: boolean;
  /** The content is still coming (e.g. being counted). */
  loading?: boolean;
  /** Escape (when not busy). */
  onEscape: () => void;
  /** When it changes, the `data-autofocus` element takes the focus again (content that
   *  arrived late, such as the counts). */
  focusKey?: unknown;
  /** The body (describes the dialog). */
  children: ReactNode;
  /** The buttons. */
  actions: ReactNode;
  /** Where the focus goes when it closes if the element it came from is gone. */
  returnFocus?: () => HTMLElement | null | undefined;
}

export default function ConfirmDialog({
  title,
  className,
  busy = false,
  loading = false,
  onEscape,
  focusKey,
  children,
  actions,
  returnFocus,
}: Props) {
  const box = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const bodyId = useId();
  const returnFocusRef = useRef(returnFocus);
  returnFocusRef.current = returnFocus;

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    return () => {
      // Run after the page shows what the action changed (a passive effect's cleanup).
      if (before && before !== document.body && before.isConnected) before.focus();
      else returnFocusRef.current?.()?.focus();
    };
  }, []);

  // While busy the buttons are disabled, and a disabled button loses the focus (to the page):
  // the dialog itself holds it, so Escape and Tab still reach it. When busy ends (a refused or
  // failed action), the safe choice has it again.
  useEffect(() => {
    const target = busy ? box.current : (box.current?.querySelector<HTMLElement>("[data-autofocus]") ?? box.current);
    target?.focus();
    if (!target || target === box.current) return;
    // Focus given by a script after a click is not :focus-visible, so the browser shows no
    // ring: the mark shows it (see updates.css) until the focus moves on.
    target.setAttribute("data-focus-ring", "");
    const clear = () => target.removeAttribute("data-focus-ring");
    target.addEventListener("blur", clear, { once: true });
    return () => {
      target.removeEventListener("blur", clear);
      clear();
    };
  }, [focusKey, busy]);

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (!busy) onEscape();
      return;
    }
    if (e.key !== "Tab") return;
    const items = Array.from(box.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []);
    e.preventDefault();
    if (items.length === 0) return;
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = e.shiftKey ? (at <= 0 ? items.length - 1 : at - 1) : at === items.length - 1 ? 0 : at + 1;
    items[next].focus();
  }

  return createPortal(
    <div className="ow-whats-new-scrim">
      <div
        ref={box}
        className={className ? `ow-whats-new ${className}` : "ow-whats-new"}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        aria-busy={loading || undefined}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <LiveRegion />
        <h2 className="ow-whats-new-title" id={titleId}>
          {title}
        </h2>
        <div className="ow-whats-new-body" id={bodyId}>
          {children}
        </div>
        <div className="ow-whats-new-actions">{actions}</div>
      </div>
    </div>,
    document.body,
  );
}
