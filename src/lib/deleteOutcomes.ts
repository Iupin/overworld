// What the backend's delete commands said, read into one shape for both kinds of item
// (`ItemDeleteOutcome`): the library's selection and a game's "Delete all…" hand these to
// `deleteSummary`. The only place that knows the commands' result shapes (`delete_clips`,
// `delete_screenshots`, `delete_game_clips`); clip and screenshot ids overlap, so every
// outcome carries its kind. Pure, apart from `deleteOneScreenshot`.

import { deleteScreenshots } from "../api";
import type { ClipDeleteOutcome, DeleteSkipReason, GameDeleteResult, ScreenshotDeleteOutcome } from "../types";
import type { ItemKind } from "./items";

export interface ItemDeleteOutcome {
  kind: ItemKind;
  id: number;
  deleted: boolean;
  /** Set when not deleted. */
  reason: DeleteSkipReason | null;
  /** The error, for `notRemoved`. */
  detail: string | null;
}

const outcome = (kind: ItemKind, id: number, o: { deleted: boolean; reason?: DeleteSkipReason | null; detail?: string | null }): ItemDeleteOutcome => ({
  kind,
  id,
  deleted: o.deleted,
  reason: o.reason ?? null,
  detail: o.detail ?? null,
});

/** `delete_clips`' result. */
export function clipDeleteOutcomes(raw: readonly ClipDeleteOutcome[]): ItemDeleteOutcome[] {
  return raw.map((o) => outcome("clip", o.clipId, o));
}

/** `delete_screenshots`' result. */
export function screenshotDeleteOutcomes(raw: readonly ScreenshotDeleteOutcome[]): ItemDeleteOutcome[] {
  return raw.map((o) => outcome("screenshot", o.screenshotId, o));
}

/** `delete_game_clips`' result: the clips' outcomes, then the screenshots'. (A plain list of
 *  clip outcomes, the result before screenshots were in the library, is read too.) */
export function gameDeleteOutcomes(raw: GameDeleteResult | readonly ClipDeleteOutcome[]): ItemDeleteOutcome[] {
  if (Array.isArray(raw)) return clipDeleteOutcomes(raw);
  const result = raw as GameDeleteResult;
  return [...clipDeleteOutcomes(result.clips ?? []), ...screenshotDeleteOutcomes(result.screenshots ?? [])];
}

/** Every outcome of a batch that was refused as a whole after another batch ran (the
 *  selection deletes clips, then screenshots): not removed, with the error. */
export function refusedOutcomes(kind: ItemKind, ids: readonly number[], error: string): ItemDeleteOutcome[] {
  return ids.map((id) => ({ kind, id, deleted: false, reason: "notRemoved", detail: error }));
}

/** Why one screenshot was not deleted, for the user. */
export function screenshotSkipText(reason: DeleteSkipReason | null, detail: string | null): string {
  switch (reason) {
    case "favourite":
      return "it is a favourite.";
    case "notFound":
      return "it is already gone.";
    case "open":
      return "it is in use.";
    default:
      return detail ? `it could not go to the Recycle Bin (${detail}).` : "it could not go to the Recycle Bin.";
  }
}

/** Deletes one screenshot (a card's or the viewer's Delete); rejects with a plain message
 *  when it was not deleted. */
export async function deleteOneScreenshot(id: number): Promise<void> {
  const [result] = screenshotDeleteOutcomes(await deleteScreenshots([id]));
  if (result && !result.deleted) throw { message: `The screenshot was not deleted: ${screenshotSkipText(result.reason, result.detail)}` };
}
