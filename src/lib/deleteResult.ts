// What a batch delete did, for the toast: the one wording for the library's selection and a
// game's "Delete all clips". "Deleted 3 clips" when every clip went; "Deleted 2 of 3 clips"
// when some were skipped, with the skipped clips grouped by reason (always in the order below,
// the first error of a group in brackets). Pure.

import type { ClipDeleteOutcome, DeleteSkipReason } from "../types";

export interface DeleteSummary {
  title: string;
  body?: string;
  tone?: "info" | "error";
}

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** Why clips were skipped, in the order the summary lists them: one clip, several. */
const REASONS: [DeleteSkipReason, string, string][] = [
  ["favourite", "clip is a favourite (kept)", "clips are favourites (kept)"],
  ["open", "clip open in the player or the Editor", "clips open in the player or the Editor"],
  ["normalising", "clip being normalised", "clips being normalised"],
  ["exporting", "clip being exported", "clips being exported"],
  ["notRemoved", "clip could not go to the Recycle Bin", "clips could not go to the Recycle Bin"],
  ["notFound", "clip already gone", "clips already gone"],
];

export function deleteSummary(outcomes: readonly Pick<ClipDeleteOutcome, "deleted" | "reason" | "detail">[]): DeleteSummary {
  const deleted = outcomes.filter((o) => o.deleted).length;
  const skipped = outcomes.filter((o) => !o.deleted);
  if (skipped.length === 0) return { title: `Deleted ${count(deleted, "clip", "clips")}` };
  const title = `Deleted ${deleted} of ${count(outcomes.length, "clip", "clips")}`;
  const groups = REASONS.flatMap(([reason, one, many]) => {
    const these = skipped.filter((o) => (o.reason ?? "notRemoved") === reason);
    if (these.length === 0) return [];
    const detail = these.find((o) => o.detail)?.detail;
    return [`${these.length} ${these.length === 1 ? one : many}${detail ? ` (${detail})` : ""}`];
  });
  // Favourites kept are what was asked for; only a clip that should have gone and did not is a failure.
  const failed = skipped.some((o) => o.reason !== "favourite");
  return { title, body: `Not deleted: ${groups.join("; ")}.`, tone: deleted === 0 && failed ? "error" : "info" };
}
