// "Delete all clips" of a game, from the sidebar's menu: counts the game's clips afresh when
// it opens (favourites are kept), asks once, then deletes the counted clips in one batch (each
// by the single-delete rules) and hands back what happened for a toast. The backend keeps
// every favourite whatever this dialog counted (a clip starred since it opened is skipped as a
// favourite), and deletes only clips it counted (one saved meanwhile stays). A modal
// ConfirmDialog: the safe choice has the focus, Escape closes (not while deleting).

import { useEffect, useState } from "react";
import { deleteGameClips, listClips } from "../api";
import { deleteAllPlan, deleteAllPrompt, type DeleteAllPlan } from "../lib/deleteAll";
import { errorMessage } from "../lib/errors";
import type { ClipDeleteOutcome, GameCount } from "../types";
import ConfirmDialog from "./ConfirmDialog";

interface Props {
  game: GameCount;
  onClose: () => void;
  /** The batch ran. */
  onDone: (outcomes: ClipDeleteOutcome[]) => void;
}

export default function DeleteGameClips({ game, onClose, onDone }: Props) {
  const [plan, setPlan] = useState<DeleteAllPlan | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    listClips().then(
      (clips) => !cancelled && setPlan(deleteAllPlan(clips, game.gameId)),
      (e) => !cancelled && setError(`Could not count the clips: ${errorMessage(e)}`),
    );
    return () => {
      cancelled = true;
    };
  }, [game.gameId]);

  async function confirm() {
    if (!plan || plan.ids.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      onDone(await deleteGameClips(game.gameId, plan.ids));
    } catch (e) {
      setBusy(false);
      setError(`Could not delete the clips: ${errorMessage(e)}`);
    }
  }

  const prompt = plan ? deleteAllPrompt(game.gameName, plan) : null;
  return (
    <ConfirmDialog
      title={prompt?.title ?? `Delete all clips of ${game.gameName}`}
      className="ow-delete-game"
      busy={busy}
      loading={!plan && !error}
      onEscape={onClose}
      // Once counted, the safe choice (Cancel, or OK when there is nothing to delete) has the focus.
      focusKey={plan}
      actions={
        prompt?.confirm ? (
          <>
            <button type="button" className="ow-button" data-autofocus disabled={busy} onClick={onClose}>
              Cancel
            </button>
            <button type="button" className="ow-button ow-button-danger-fill" disabled={busy} onClick={() => void confirm()}>
              {busy ? "Deleting…" : prompt.confirm}
            </button>
          </>
        ) : (
          <button type="button" className="ow-button" data-autofocus onClick={onClose}>
            {prompt ? "OK" : "Cancel"}
          </button>
        )
      }
    >
      {prompt ? <p>{prompt.body}</p> : !error && <p>Counting the clips…</p>}
      {error && (
        <p className="ow-error" role="alert">
          {error}
        </p>
      )}
    </ConfirmDialog>
  );
}
