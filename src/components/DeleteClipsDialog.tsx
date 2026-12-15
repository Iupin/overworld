// "Delete 12 clips?": the library selection's delete confirmation. Asks once, warns (highlighted)
// when favourites are among them, then deletes them in one batch (each by the single-delete
// rules) and hands back what happened. A modal dialog like the app's others: focus moves in and
// stays in (Tab cycles), Cancel has it, Escape closes (not while deleting), and focus returns
// where it was. A refused batch (the clips folder is being moved) keeps it open with the error.

import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { deleteClips } from "../api";
import { errorMessage } from "../lib/errors";
import { deletePrompt } from "../lib/selection";
import type { ClipDeleteOutcome } from "../types";
import LiveRegion from "./LiveRegion";

const FOCUSABLE = 'button:not(:disabled), [tabindex]:not([tabindex="-1"])';

interface Props {
  /** The clips to delete, in the shown order. */
  ids: number[];
  /** How many of them are favourites. */
  favourites: number;
  onCancel: () => void;
  /** The batch ran. */
  onDone: (outcomes: ClipDeleteOutcome[]) => void;
}

export default function DeleteClipsDialog({ ids, favourites, onCancel, onDone }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const bodyId = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const prompt = deletePrompt(ids.length, favourites);
  const count = ids.length === 1 ? "1 clip" : `${ids.length} clips`;

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    (box.current?.querySelector<HTMLElement>("[data-autofocus]") ?? box.current)?.focus();
    return () => {
      if (before && before.isConnected) before.focus();
    };
  }, []);

  async function confirm() {
    setBusy(true);
    setError(null);
    try {
      onDone(await deleteClips(ids));
    } catch (e) {
      setBusy(false);
      setError(`Could not delete the clips: ${errorMessage(e)}`);
    }
  }

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    // Nothing typed here reaches the Library's own keys (Escape, Ctrl+A).
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (!busy) onCancel();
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
        className="ow-whats-new ow-delete-clips"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <LiveRegion />
        <h2 className="ow-whats-new-title" id={titleId}>
          {prompt.title}
        </h2>
        <div className="ow-whats-new-body" id={bodyId}>
          {prompt.warning && <p className="ow-delete-warning">{prompt.warning}</p>}
          <p>
            {ids.length === 1 ? "The clip goes" : "The clips go"} to the Recycle Bin if the drive has one
            {prompt.warning ? ", favourites too" : ""}.
          </p>
          {error && (
            <p className="ow-error" role="alert">
              {error}
            </p>
          )}
        </div>
        <div className="ow-whats-new-actions">
          <button type="button" className="ow-button" data-autofocus disabled={busy} onClick={onCancel}>
            Cancel
          </button>
          <button type="button" className="ow-button ow-button-danger-fill" disabled={busy} onClick={() => void confirm()}>
            {busy ? "Deleting…" : `Delete ${count}`}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
