// "Delete 12 clips?": the library selection's delete confirmation. Asks once, warns (highlighted)
// when favourites are among them, then deletes them in one batch (each by the single-delete
// rules) and hands back what happened. A modal ConfirmDialog: Cancel has the focus, Escape
// closes (not while deleting). A refused batch (the clips folder is being moved, the app is
// still starting) keeps it open with the error.

import { useState } from "react";
import { deleteClips } from "../api";
import { errorMessage } from "../lib/errors";
import { deletePrompt } from "../lib/selection";
import type { ClipDeleteOutcome } from "../types";
import ConfirmDialog from "./ConfirmDialog";

interface Props {
  /** The clips to delete, in the shown order. */
  ids: readonly number[];
  /** How many of them are favourites. */
  favourites: number;
  onCancel: () => void;
  /** The batch ran. */
  onDone: (outcomes: ClipDeleteOutcome[]) => void;
  /** Where the focus goes when the dialog closes if what opened it is gone (see ConfirmDialog). */
  returnFocus?: () => HTMLElement | null | undefined;
}

export default function DeleteClipsDialog({ ids, favourites, onCancel, onDone, returnFocus }: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const prompt = deletePrompt(ids.length, favourites);
  const count = ids.length === 1 ? "1 clip" : `${ids.length} clips`;

  async function confirm() {
    setBusy(true);
    setError(null);
    try {
      onDone(await deleteClips([...ids]));
    } catch (e) {
      setBusy(false);
      setError(`Could not delete the clips: ${errorMessage(e)}`);
    }
  }

  return (
    <ConfirmDialog
      title={prompt.title}
      className="ow-delete-clips"
      busy={busy}
      onEscape={onCancel}
      returnFocus={returnFocus}
      actions={
        <>
          <button type="button" className="ow-button" data-autofocus disabled={busy} onClick={onCancel}>
            Cancel
          </button>
          <button type="button" className="ow-button ow-button-danger-fill" disabled={busy} onClick={() => void confirm()}>
            {busy ? "Deleting…" : `Delete ${count}`}
          </button>
        </>
      }
    >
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
    </ConfirmDialog>
  );
}
