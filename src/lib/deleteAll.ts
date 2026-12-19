// A game's "Delete all…" (the sidebar's menu): which clips and screenshots go (favourites of
// both kinds are kept) and what the confirmation says (the result: `deleteResult`). The backend
// keeps favourites whatever this counted.

import type { Clip, Screenshot } from "../types";
import { countText } from "./items";

export interface DeleteAllPlan {
  /** The game's clips that are not favourites: the ones deleted. */
  ids: number[];
  /** The game's screenshots that are not favourites: the ones deleted. */
  screenshotIds: number[];
  /** The game's favourite clips, which are kept. */
  favourites: number;
  /** The game's favourite screenshots, which are kept. */
  favouriteScreenshots: number;
}

export function deleteAllPlan(clips: readonly Clip[], gameId: string, screenshots: readonly Screenshot[] = []): DeleteAllPlan {
  const ofGame = clips.filter((c) => c.gameId === gameId);
  const shotsOfGame = screenshots.filter((s) => s.gameId === gameId);
  return {
    ids: ofGame.filter((c) => !c.favourite).map((c) => c.id),
    screenshotIds: shotsOfGame.filter((s) => !s.favourite).map((s) => s.id),
    favourites: ofGame.filter((c) => c.favourite).length,
    favouriteScreenshots: shotsOfGame.filter((s) => s.favourite).length,
  };
}

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** The confirmation's title and text, and its delete button (null: nothing to delete). */
export function deleteAllPrompt(
  gameName: string,
  plan: DeleteAllPlan,
): { title: string; body: string; confirm: string | null } {
  const clips = plan.ids.length;
  const shots = plan.screenshotIds.length;
  const favourites = plan.favourites + plan.favouriteScreenshots;
  if (clips + shots === 0) {
    const kinds =
      plan.favourites > 0 && plan.favouriteScreenshots > 0
        ? "clip and screenshot"
        : plan.favouriteScreenshots > 0
          ? "screenshot"
          : "clip";
    return {
      title: "Nothing to delete",
      body: favourites > 0 ? `Every ${kinds} of ${gameName} is a favourite, and favourites are kept.` : `${gameName} has no clips or screenshots.`,
      confirm: null,
    };
  }
  const what = countText(clips, shots, "all", " and ");
  const kept = favourites > 0 ? `${count(favourites, "favourite is", "favourites are")} kept. ` : "";
  const one = clips + shots === 1;
  const bin =
    shots === 0 ? (one ? "The clip goes" : "The clips go") : clips === 0 ? (one ? "The screenshot goes" : "The screenshots go") : "They go";
  return {
    title: `Delete ${what} of ${gameName}?`,
    body: `${kept}${bin} to the Recycle Bin if the drive has one.`,
    confirm: `Delete ${what}`,
  };
}
