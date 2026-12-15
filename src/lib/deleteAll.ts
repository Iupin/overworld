// "Delete all clips" of a game (the sidebar's menu): which clips go (favourites are kept) and
// what the confirmation says (the result: `deleteResult`). The backend keeps favourites
// whatever this counted.

import type { Clip } from "../types";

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
