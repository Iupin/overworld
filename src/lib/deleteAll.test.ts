import { describe, expect, it } from "vitest";
import type { Clip, Screenshot } from "../types";
import { deleteAllPlan, deleteAllPrompt, type DeleteAllPlan } from "./deleteAll";

const clip = (id: number, gameId: string, favourite = false): Clip =>
  ({ id, gameId, gameName: gameId, favourite }) as Clip;
const shot = (id: number, gameId: string, favourite = false): Screenshot =>
  ({ id, gameId, gameName: gameId, favourite }) as Screenshot;

const plan = (over: Partial<DeleteAllPlan>): DeleteAllPlan => ({ ids: [], screenshotIds: [], favourites: 0, favouriteScreenshots: 0, ...over });

describe("deleteAllPlan", () => {
  it("takes the game's clips that are not favourites and counts the favourites kept", () => {
    const clips = [clip(1, "a"), clip(2, "b"), clip(3, "a", true), clip(4, "a"), clip(5, "b", true)];
    expect(deleteAllPlan(clips, "a")).toEqual(plan({ ids: [1, 4], favourites: 1 }));
    expect(deleteAllPlan(clips, "b")).toEqual(plan({ ids: [2], favourites: 1 }));
    expect(deleteAllPlan(clips, "c")).toEqual(plan({}));
  });

  it("takes the game's screenshots too, keeping their favourites", () => {
    const shots = [shot(1, "a"), shot(2, "a", true), shot(3, "b"), shot(1_000, "a")];
    expect(deleteAllPlan([clip(1, "a")], "a", shots)).toEqual(plan({ ids: [1], screenshotIds: [1, 1_000], favouriteScreenshots: 1 }));
    expect(deleteAllPlan([], "b", shots)).toEqual(plan({ screenshotIds: [3] }));
  });
});

describe("deleteAllPrompt", () => {
  it("names the game and the counts, and says the favourites are kept", () => {
    expect(deleteAllPrompt("Ember Run", plan({ ids: [1, 2, 3], favourites: 3 }))).toEqual({
      title: "Delete 3 clips of Ember Run?",
      body: "The clips go to the Recycle Bin if the drive has one. 3 favourites are not deleted.",
      confirm: "Delete 3 clips",
    });
    expect(deleteAllPrompt("Ember Run", plan({ ids: [1], favourites: 1 }))).toEqual({
      title: "Delete 1 clip of Ember Run?",
      body: "The clip goes to the Recycle Bin if the drive has one. 1 favourite is not deleted.",
      confirm: "Delete 1 clip",
    });
  });

  it("names both counts when the game has screenshots, and counts the favourites of both kinds", () => {
    expect(deleteAllPrompt("Ember Run", plan({ ids: [1, 2], screenshotIds: [1, 2, 3], favourites: 1, favouriteScreenshots: 1 }))).toEqual({
      title: "Delete 2 clips and 3 screenshots of Ember Run?",
      body: "The clips and screenshots go to the Recycle Bin if the drive has one. 2 favourites are not deleted.",
      confirm: "Delete 2 clips and 3 screenshots",
    });
    expect(deleteAllPrompt("Ember Run", plan({ screenshotIds: [7], favourites: 2 }))).toEqual({
      title: "Delete 1 screenshot of Ember Run?",
      body: "The screenshot goes to the Recycle Bin if the drive has one. 2 favourites are not deleted.",
      confirm: "Delete 1 screenshot",
    });
  });

  it("leaves the favourites out when there are none", () => {
    expect(deleteAllPrompt("Desktop", plan({ ids: [1, 2] })).body).toBe("The clips go to the Recycle Bin if the drive has one.");
    expect(deleteAllPrompt("Desktop", plan({ screenshotIds: [1, 2] })).body).toBe("The screenshots go to the Recycle Bin if the drive has one.");
  });

  it("says so and offers no delete when every item is a favourite", () => {
    expect(deleteAllPrompt("Ember Run", plan({ favourites: 4 }))).toEqual({
      title: "Nothing to delete",
      body: "Every clip of Ember Run is a favourite, and favourites are kept.",
      confirm: null,
    });
    expect(deleteAllPrompt("Ember Run", plan({ favouriteScreenshots: 2 })).body).toBe(
      "Every screenshot of Ember Run is a favourite, and favourites are kept.",
    );
    expect(deleteAllPrompt("Ember Run", plan({ favourites: 1, favouriteScreenshots: 2 })).body).toBe(
      "Every clip and screenshot of Ember Run is a favourite, and favourites are kept.",
    );
  });

  it("says so when the game has nothing left", () => {
    expect(deleteAllPrompt("Ember Run", plan({}))).toEqual({
      title: "Nothing to delete",
      body: "Ember Run has no clips or screenshots.",
      confirm: null,
    });
  });
});
