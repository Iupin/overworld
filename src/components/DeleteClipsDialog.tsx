// "Delete 12 clips?" ("Delete 3 clips and 2 screenshots?"): the library selection's delete
// confirmation. Asks once, warns (highlighted) when favourites are among them, then deletes
// them in one batch per kind (each by the single-delete rules: clips, then screenshots) and
// hands back what happened, both kinds in one list. A modal ConfirmDialog: Cancel has the
// focus, Escape closes (not while deleting). A refused batch (the clips folder is being moved,
// the app is still starting) keeps it open with the error; if the screenshots' batch is refused
// after the clips' went, that is reported with the rest.

import { useState } from "react";
import { deleteClips, deleteScreenshots } from "../api";
import { clipDeleteOutcomes, refusedOutcomes, screenshotDeleteOutcomes, type ItemDeleteOutcome } from "../lib/deleteOutcomes";
import { errorMessage } from "../lib/errors";
import { countText } from "../lib/items";
import { deletePrompt } from "../lib/selection";
import ConfirmDialog from "./ConfirmDialog";

interface Props {
  /** The clips to delete, in the shown order. */
  ids: readonly number[];
  /** The screenshots to delete, in the shown order. */
  screenshotIds?: readonly number[];
  /** How many of them (both kinds) are favourites. */
  favourites: number;
  onCancel: () => void;
  /** The batch ran. */
  onDone: (outcomes: ItemDeleteOutcome[]) => void;
  /** Where the focus goes when the dialog closes if what opened it is gone (see ConfirmDialog). */
  returnFocus?: () => HTMLElement | null | undefined;
}

export default function DeleteClipsDialog({ ids, screenshotIds = [], favourites, onCancel, onDone, returnFocus }: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const total = ids.length + screenshotIds.length;
  const prompt = deletePrompt(total, favourites, screenshotIds.length);
  const what = countText(ids.length, screenshotIds.length, screenshotIds.length > 0 ? "screenshots" : "videos", " and ");
  const what1 = screenshotIds.length === 0 ? "The clip goes" : ids.length === 0 ? "The screenshot goes" : "It goes";
  const whatN = screenshotIds.length === 0 ? "The clips go" : ids.length === 0 ? "The screenshots go" : "They go";
  const noun = screenshotIds.length === 0 ? "clips" : ids.length === 0 ? "screenshots" : "items";

  async function confirm() {
    setBusy(true);
    setError(null);
    let outcomes: ItemDeleteOutcome[] = [];
    try {
      if (ids.length > 0) outcomes = clipDeleteOutcomes(await deleteClips([...ids]));
    } catch (e) {
      setBusy(false);
      setError(`Could not delete the ${noun}: ${errorMessage(e)}`);
      return;
    }
    if (screenshotIds.length > 0) {
      try {
        outcomes = [...outcomes, ...screenshotDeleteOutcomes(await deleteScreenshots([...screenshotIds]))];
      } catch (e) {
        if (outcomes.length === 0) {
          setBusy(false);
          setError(`Could not delete the ${noun}: ${errorMessage(e)}`);
          return;
        }
        outcomes = [...outcomes, ...refusedOutcomes("screenshot", screenshotIds, errorMessage(e))];
      }
    }
    onDone(outcomes);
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
            {busy ? "Deleting…" : `Delete ${what}`}
          </button>
        </>
      }
    >
      {prompt.warning && <p className="ow-delete-warning">{prompt.warning}</p>}
      <p>
        {total === 1 ? what1 : whatN} to the Recycle Bin if the drive has one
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
