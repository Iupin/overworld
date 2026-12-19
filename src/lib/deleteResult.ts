// What a batch delete did, for the toast: the one wording for the library's selection and a
// game's "Delete all…". "Deleted 3 clips" when every item went ("Deleted 2 clips and 1
// screenshot" with both kinds); "Deleted 2 of 3 clips" when some were skipped ("2 of 5 items"
// with both kinds), with the skipped items grouped by reason (always in the order below, clips
// before screenshots, the first error of a group in brackets). Pure.

import type { DeleteSkipReason } from "../types";
import { countText, type ItemKind } from "./items";

export interface DeleteSummary {
  title: string;
  body?: string;
  tone?: "info" | "error";
}

/** One item's outcome; without a kind it is a clip's (`ClipDeleteOutcome`). */
export interface SummaryOutcome {
  kind?: ItemKind;
  id?: number;
  deleted: boolean;
  reason: DeleteSkipReason | null;
  detail: string | null;
}

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** Why items were skipped, in the order the summary lists them: one, several (per kind). */
const REASONS: [DeleteSkipReason, Record<ItemKind, [string, string]>][] = [
  [
    "favourite",
    {
      clip: ["clip is a favourite (kept)", "clips are favourites (kept)"],
      screenshot: ["screenshot is a favourite (kept)", "screenshots are favourites (kept)"],
    },
  ],
  [
    "open",
    {
      clip: ["clip open in the player or the Editor", "clips open in the player or the Editor"],
      screenshot: ["screenshot in use", "screenshots in use"],
    },
  ],
  ["normalising", { clip: ["clip being normalised", "clips being normalised"], screenshot: ["screenshot busy", "screenshots busy"] }],
  ["exporting", { clip: ["clip being exported", "clips being exported"], screenshot: ["screenshot busy", "screenshots busy"] }],
  [
    "notRemoved",
    {
      clip: ["clip could not go to the Recycle Bin", "clips could not go to the Recycle Bin"],
      screenshot: ["screenshot could not go to the Recycle Bin", "screenshots could not go to the Recycle Bin"],
    },
  ],
  ["notFound", { clip: ["clip already gone", "clips already gone"], screenshot: ["screenshot already gone", "screenshots already gone"] }],
];

const kindOf = (o: SummaryOutcome): ItemKind => o.kind ?? "clip";

export function deleteSummary(outcomes: readonly SummaryOutcome[]): DeleteSummary {
  const deleted = outcomes.filter((o) => o.deleted);
  const skipped = outcomes.filter((o) => !o.deleted);
  const shots = (list: readonly SummaryOutcome[]) => list.filter((o) => kindOf(o) === "screenshot").length;
  if (skipped.length === 0) {
    const s = shots(deleted);
    return { title: `Deleted ${countText(deleted.length - s, s, s > 0 ? "screenshots" : "videos", " and ")}` };
  }
  const allShots = shots(outcomes);
  const noun: [string, string] =
    allShots === 0 ? ["clip", "clips"] : allShots === outcomes.length ? ["screenshot", "screenshots"] : ["item", "items"];
  const title = `Deleted ${deleted.length} of ${count(outcomes.length, ...noun)}`;
  const groups = REASONS.flatMap(([reason, kinds]) =>
    (["clip", "screenshot"] as const).flatMap((kind) => {
      const these = skipped.filter((o) => kindOf(o) === kind && (o.reason ?? "notRemoved") === reason);
      if (these.length === 0) return [];
      const [one, many] = kinds[kind];
      const detail = these.find((o) => o.detail)?.detail;
      return [`${these.length} ${these.length === 1 ? one : many}${detail ? ` (${detail})` : ""}`];
    }),
  );
  // Favourites kept are what was asked for; only an item that should have gone and did not is a failure.
  const failed = skipped.some((o) => o.reason !== "favourite");
  return { title, body: `Not deleted: ${groups.join("; ")}.`, tone: deleted.length === 0 && failed ? "error" : "info" };
}
