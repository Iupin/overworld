// "Delete all clips" of a game (the sidebar's menu): which clips go (favourites are kept) and
// what the confirmation says.

import type { Clip, ClipDeleteOutcome, DeleteSkipReason } from "../types";

export interface DeleteAllPlan {
  /** The game's clips that are not favourites: the ones deleted. */
  ids: number[];
  /** The game's favourites, which are kept. */
  favourites: number;
}

export function deleteAllPlan(clips: readonly Clip[], gameId: string): DeleteAllPlan {
  const ofGame = clips.filter((c) => c.gameId === gameId);
  return {
    ids: ofGame.filter((c) => !c.favourite).map((c) => c.id),
    favourites: ofGame.filter((c) => c.favourite).length,
  };
}

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** The confirmation's title and text, and its delete button (null: nothing to delete). */
export function deleteAllPrompt(
  gameName: string,
  plan: DeleteAllPlan,
): { title: string; body: string; confirm: string | null } {
  const n = plan.ids.length;
  if (n === 0) {
    return {
      title: "Nothing to delete",
      body:
        plan.favourites > 0
          ? `Every clip of ${gameName} is a favourite, and favourites are kept.`
          : `${gameName} has no clips.`,
      confirm: null,
    };
  }
  const kept =
    plan.favourites > 0 ? `${count(plan.favourites, "favourite is", "favourites are")} kept. ` : "";
  const bin = n === 1 ? "The clip goes" : "The clips go";
  return {
    title: `Delete ${count(n, "clip", "clips")} of ${gameName}?`,
    body: `${kept}${bin} to the Recycle Bin if the drive has one. Screenshots are not touched.`,
    confirm: `Delete ${count(n, "clip", "clips")}`,
  };
}

/** Why clips were skipped, in the order the toast lists them. */
const REASONS: [DeleteSkipReason, string][] = [
  ["open", "open in the player or the Editor"],
  ["notRemoved", "could not go to the Recycle Bin"],
  ["normalising", "being normalised"],
  ["exporting", "being exported"],
  ["notFound", "already gone"],
];

/** The toast after the batch: "Deleted N of M clips", and the skipped clips by reason. */
export function deleteAllResult(outcomes: readonly Pick<ClipDeleteOutcome, "deleted" | "reason" | "detail">[]): {
  title: string;
  body?: string;
  tone?: "info" | "error";
} {
  const deleted = outcomes.filter((o) => o.deleted).length;
  const title = `Deleted ${deleted} of ${count(outcomes.length, "clip", "clips")}`;
  const skipped = outcomes.filter((o) => !o.deleted);
  if (skipped.length === 0) return { title };
  const groups = REASONS.flatMap(([reason, text]) => {
    const these = skipped.filter((o) => (o.reason ?? "notRemoved") === reason);
    if (these.length === 0) return [];
    const detail = these.find((o) => o.detail)?.detail;
    return [`${these.length} ${text}${detail ? ` (${detail})` : ""}`];
  });
  return { title, body: `Not deleted: ${groups.join("; ")}.`, tone: deleted === 0 ? "error" : "info" };
}
