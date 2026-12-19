import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../api", () => ({ deleteScreenshots: vi.fn() }));

import { deleteScreenshots } from "../api";
import { clipDeleteOutcomes, deleteOneScreenshot, gameDeleteOutcomes, refusedOutcomes, screenshotDeleteOutcomes } from "./deleteOutcomes";

describe("delete outcomes", () => {
  it("reads each command's result into outcomes that carry their kind", () => {
    expect(clipDeleteOutcomes([{ clipId: 3, deleted: true, reason: null, detail: null }])).toEqual([
      { kind: "clip", id: 3, deleted: true, reason: null, detail: null },
    ]);
    expect(screenshotDeleteOutcomes([{ screenshotId: 3, deleted: false, reason: "favourite", detail: null }])).toEqual([
      { kind: "screenshot", id: 3, deleted: false, reason: "favourite", detail: null },
    ]);
  });

  it("reads a game's delete-all result: clips first, then screenshots", () => {
    expect(
      gameDeleteOutcomes({
        clips: [{ clipId: 1, deleted: true, reason: null, detail: null }],
        screenshots: [{ screenshotId: 1, deleted: false, reason: "notRemoved", detail: "in use" }],
      }),
    ).toEqual([
      { kind: "clip", id: 1, deleted: true, reason: null, detail: null },
      { kind: "screenshot", id: 1, deleted: false, reason: "notRemoved", detail: "in use" },
    ]);
    // The result from before screenshots were in the library: clips only.
    expect(gameDeleteOutcomes([{ clipId: 2, deleted: true, reason: null, detail: null }])).toEqual([
      { kind: "clip", id: 2, deleted: true, reason: null, detail: null },
    ]);
  });

  it("marks every item of a refused batch as not removed, with the error", () => {
    expect(refusedOutcomes("screenshot", [4, 5], "busy")).toEqual([
      { kind: "screenshot", id: 4, deleted: false, reason: "notRemoved", detail: "busy" },
      { kind: "screenshot", id: 5, deleted: false, reason: "notRemoved", detail: "busy" },
    ]);
  });

  describe("deleteOneScreenshot", () => {
    beforeEach(() => vi.mocked(deleteScreenshots).mockReset());

    it("resolves when the screenshot went", async () => {
      vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 9, deleted: true, reason: null, detail: null }]);
      await expect(deleteOneScreenshot(9)).resolves.toBeUndefined();
      expect(deleteScreenshots).toHaveBeenCalledWith([9]);
    });

    it("rejects with a plain message when it was skipped", async () => {
      vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 9, deleted: false, reason: "notRemoved", detail: "in use" }]);
      await expect(deleteOneScreenshot(9)).rejects.toEqual({
        message: "The screenshot was not deleted: it could not go to the Recycle Bin (in use).",
      });
    });
  });
});
