// "Delete all clips" of a game, from the sidebar's menu: counts the game's clips afresh when
// it opens (favourites are kept), asks once, then deletes the others in one batch (each by
// the single-delete rules) and hands back what happened for a toast. A modal dialog like the
// app's others: focus moves in and stays in (Tab cycles), the safe choice has it, Escape
// closes (not while deleting), and focus returns where it was.

import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { deleteClips, listClips } from "../api";
import type { EditorToastMessage } from "../editor/EditorToast";
import { deleteAllPlan, deleteAllPrompt, deleteAllResult, type DeleteAllPlan } from "../lib/deleteAll";
import { errorMessage } from "../lib/errors";
import type { GameCount } from "../types";
import LiveRegion from "./LiveRegion";

const FOCUSABLE = 'button:not(:disabled), [tabindex]:not([tabindex="-1"])';

interface Props {
  game: GameCount;
  onClose: () => void;
  /** The batch ran: what to tell the user. */
  onDone: (result: Omit<EditorToastMessage, "id">) => void;
}

export default function DeleteGameClips({ game, onClose, onDone }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const bodyId = useId();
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

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    box.current?.focus();
    return () => {
      if (before && before.isConnected) before.focus();
    };
  }, []);

  // Once counted, the safe choice (Cancel, or OK when there is nothing to delete) has the focus.
  useEffect(() => {
    if (plan) box.current?.querySelector<HTMLElement>("[data-autofocus]")?.focus();
  }, [plan]);

  async function confirm() {
    if (!plan || plan.ids.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      onDone(deleteAllResult(await deleteClips(plan.ids)));
    } catch (e) {
      setBusy(false);
      setError(`Could not delete the clips: ${errorMessage(e)}`);
    }
  }

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (!busy) onClose();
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

  const prompt = plan ? deleteAllPrompt(game.gameName, plan) : null;
  return createPortal(
    <div className="ow-whats-new-scrim">
      <div
        ref={box}
        className="ow-whats-new ow-delete-game"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        aria-busy={!plan && !error}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <LiveRegion />
        <h2 className="ow-whats-new-title" id={titleId}>
          {prompt?.title ?? `Delete all clips of ${game.gameName}`}
        </h2>
        <div className="ow-whats-new-body" id={bodyId}>
          {prompt ? <p>{prompt.body}</p> : !error && <p>Counting the clips…</p>}
          {error && (
            <p className="ow-error" role="alert">
              {error}
            </p>
          )}
        </div>
        <div className="ow-whats-new-actions">
          {prompt?.confirm ? (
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
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
