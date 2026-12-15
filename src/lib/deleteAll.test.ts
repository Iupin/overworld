import { describe, expect, it } from "vitest";
import type { Clip } from "../types";
import { deleteAllPlan, deleteAllPrompt } from "./deleteAll";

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
