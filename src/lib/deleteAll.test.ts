import { describe, expect, it } from "vitest";
import type { Clip, ClipDeleteOutcome } from "../types";
import { deleteAllPlan, deleteAllPrompt, deleteAllResult } from "./deleteAll";

const clip = (id: number, gameId: string, favourite = false): Clip =>
  ({ id, gameId, gameName: gameId, favourite }) as Clip;

describe("deleteAllPlan", () => {
  it("takes the game's clips that are not favourites and counts the favourites kept", () => {
    const clips = [clip(1, "a"), clip(2, "b"), clip(3, "a", true), clip(4, "a"), clip(5, "b", true)];
    expect(deleteAllPlan(clips, "a")).toEqual({ ids: [1, 4], favourites: 1 });
    expect(deleteAllPlan(clips, "b")).toEqual({ ids: [2], favourites: 1 });
    expect(deleteAllPlan(clips, "c")).toEqual({ ids: [], favourites: 0 });
  });
});

describe("deleteAllPrompt", () => {
  it("names the game and the counts, and says the favourites are kept", () => {
    expect(deleteAllPrompt("Ember Run", { ids: [1, 2, 3], favourites: 3 })).toEqual({
      title: "Delete 3 clips of Ember Run?",
      body: "3 favourites are kept. The clips go to the Recycle Bin if the drive has one. Screenshots are not touched.",
      confirm: "Delete 3 clips",
    });
    expect(deleteAllPrompt("Ember Run", { ids: [1], favourites: 1 })).toEqual({
      title: "Delete 1 clip of Ember Run?",
      body: "1 favourite is kept. The clip goes to the Recycle Bin if the drive has one. Screenshots are not touched.",
      confirm: "Delete 1 clip",
    });
  });

  it("leaves the favourites out when there are none", () => {
    expect(deleteAllPrompt("Desktop", { ids: [1, 2], favourites: 0 }).body).toBe(
      "The clips go to the Recycle Bin if the drive has one. Screenshots are not touched.",
    );
  });

  it("says so and offers no delete when every clip is a favourite", () => {
    expect(deleteAllPrompt("Ember Run", { ids: [], favourites: 4 })).toEqual({
      title: "Nothing to delete",
      body: "Every clip of Ember Run is a favourite, and favourites are kept.",
      confirm: null,
    });
  });

  it("says so when the game has no clips left", () => {
    expect(deleteAllPrompt("Ember Run", { ids: [], favourites: 0 })).toEqual({
      title: "Nothing to delete",
      body: "Ember Run has no clips.",
      confirm: null,
    });
  });
});

describe("deleteAllResult", () => {
  const done = (clipId: number) => ({ clipId, deleted: true, reason: null, detail: null });
  const skipped = (clipId: number, reason: ClipDeleteOutcome["reason"], detail: string | null = null) => ({
    clipId,
    deleted: false,
    reason,
    detail,
  });

  it("says how many of how many were deleted", () => {
    expect(deleteAllResult([done(1), done(2)])).toEqual({ title: "Deleted 2 of 2 clips" });
    expect(deleteAllResult([done(1)])).toEqual({ title: "Deleted 1 of 1 clip" });
  });

  it("groups the reasons of the clips skipped", () => {
    expect(
      deleteAllResult([
        done(1),
        skipped(2, "open"),
        skipped(3, "notRemoved", "in use"),
        skipped(4, "open"),
        skipped(5, "notRemoved", "access denied"),
        skipped(6, "normalising"),
        skipped(7, "exporting"),
        skipped(8, "notFound"),
      ]),
    ).toEqual({
      title: "Deleted 1 of 8 clips",
      body:
        "Not deleted: 2 open in the player or the Editor; 2 could not go to the Recycle Bin (in use); " +
        "1 being normalised; 1 being exported; 1 already gone.",
      tone: "info",
    });
  });

  it("is an error when nothing was deleted", () => {
    expect(deleteAllResult([skipped(1, "open")])).toEqual({
      title: "Deleted 0 of 1 clip",
      body: "Not deleted: 1 open in the player or the Editor.",
      tone: "error",
    });
  });
});
