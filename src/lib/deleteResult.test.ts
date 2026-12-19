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

describe("deleteSummary with screenshots", () => {
  const shotDone = (id: number) => ({ kind: "screenshot" as const, id, deleted: true, reason: null, detail: null });
  const clipDone = (id: number) => ({ kind: "clip" as const, id, deleted: true, reason: null, detail: null });

  it("names both kinds when every item went", () => {
    expect(deleteSummary([clipDone(1), clipDone(2), shotDone(1)])).toEqual({ title: "Deleted 2 clips and 1 screenshot" });
    expect(deleteSummary([shotDone(1), shotDone(2)])).toEqual({ title: "Deleted 2 screenshots" });
    expect(deleteSummary([shotDone(1)])).toEqual({ title: "Deleted 1 screenshot" });
  });

  it("says N of M, and the reasons per kind, when some were skipped", () => {
    expect(
      deleteSummary([
        clipDone(1),
        { kind: "clip", id: 2, deleted: false, reason: "favourite", detail: null },
        shotDone(1),
        { kind: "screenshot", id: 2, deleted: false, reason: "notRemoved", detail: "in use" },
        { kind: "screenshot", id: 3, deleted: false, reason: "favourite", detail: null },
      ]),
    ).toEqual({
      title: "Deleted 2 of 5 items",
      body: "Not deleted: 1 clip is a favourite (kept); 1 screenshot is a favourite (kept); 1 screenshot could not go to the Recycle Bin (in use).",
      tone: "info",
    });
    expect(
      deleteSummary([
        shotDone(1),
        { kind: "screenshot", id: 2, deleted: false, reason: "notFound", detail: null },
        { kind: "screenshot", id: 3, deleted: false, reason: "notFound", detail: null },
      ]),
    ).toEqual({ title: "Deleted 1 of 3 screenshots", body: "Not deleted: 2 screenshots already gone.", tone: "info" });
  });

  it("is an error when nothing of a mixed batch went for a reason other than favourites", () => {
    expect(
      deleteSummary([
        { kind: "clip", id: 1, deleted: false, reason: "open", detail: null },
        { kind: "screenshot", id: 1, deleted: false, reason: "notRemoved", detail: null },
      ]).tone,
    ).toBe("error");
  });
});
