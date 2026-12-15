import { describe, expect, it } from "vitest";
import type { ClipDeleteOutcome } from "../types";
import { deleteSummary } from "./deleteResult";

const done = (clipId: number): ClipDeleteOutcome => ({ clipId, deleted: true, reason: null, detail: null });
const skipped = (clipId: number, reason: ClipDeleteOutcome["reason"], detail: string | null = null): ClipDeleteOutcome => ({
  clipId,
  deleted: false,
  reason,
  detail,
});

describe("deleteSummary", () => {
  it("says how many were deleted when every clip was", () => {
    expect(deleteSummary([done(1), done(2)])).toEqual({ title: "Deleted 2 clips" });
    expect(deleteSummary([done(1)])).toEqual({ title: "Deleted 1 clip" });
  });

  it("says N of M when something was skipped, with the reasons grouped in one order and the first error", () => {
    expect(
      deleteSummary([
        done(1),
        skipped(2, "notFound"),
        skipped(3, "notRemoved", "in use"),
        skipped(4, "open"),
        skipped(5, "notRemoved", "access denied"),
        skipped(6, "exporting"),
        skipped(7, "normalising"),
        skipped(8, "open"),
        skipped(9, "favourite"),
      ]),
    ).toEqual({
      title: "Deleted 1 of 9 clips",
      body:
        "Not deleted: 1 clip is a favourite (kept); 2 clips open in the player or the Editor; " +
        "1 clip being normalised; 1 clip being exported; 2 clips could not go to the Recycle Bin (in use); " +
        "1 clip already gone.",
      tone: "info",
    });
  });

  it("is an error when nothing was deleted", () => {
    expect(deleteSummary([skipped(1, "open")])).toEqual({
      title: "Deleted 0 of 1 clip",
      body: "Not deleted: 1 clip open in the player or the Editor.",
      tone: "error",
    });
  });

  it("is not an error when only favourites were kept", () => {
    expect(deleteSummary([skipped(1, "favourite"), skipped(2, "favourite")])).toEqual({
      title: "Deleted 0 of 2 clips",
      body: "Not deleted: 2 clips are favourites (kept).",
      tone: "info",
    });
  });

  it("counts a skip with no reason as not removed", () => {
    expect(deleteSummary([done(1), skipped(2, null)]).body).toBe("Not deleted: 1 clip could not go to the Recycle Bin.");
  });
});
