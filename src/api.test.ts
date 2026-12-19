import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

const listen = vi.fn();
vi.mock("@tauri-apps/api/event", () => ({ listen: (...args: unknown[]) => listen(...args) }));

import { completeSetup, EVENTS, getSettings, moveClipsDir, onMicLevel, onMicTestEnded, onRecordingRestarted, previewMicThreshold, setClipMix, startMicTest, stopMicTest } from "./api";
import { onGameOrderChanged, setGameOrder } from "./api";

describe("api command wrappers", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  it("calls a no-argument command by its snake_case name", async () => {
    await getSettings();
    expect(invoke).toHaveBeenCalledWith("get_settings");
  });

  it("sends arguments with camelCase keys", async () => {
    await completeSetup("D:\\Clips", "Alt+F10", 30, null);
    expect(invoke).toHaveBeenCalledWith("complete_setup", {
      clipsDir: "D:\\Clips",
      hotkey: "Alt+F10",
      clipSeconds: 30,
      microphone: null,
    });

    await moveClipsDir("E:\\Clips", true);
    expect(invoke).toHaveBeenLastCalledWith("move_clips_dir", { newDir: "E:\\Clips", moveFiles: true });
  });

  it("sends the selected mix tracks", async () => {
    await setClipMix(7, [1, 3]);
    expect(invoke).toHaveBeenCalledWith("set_clip_mix", { id: 7, tracks: [1, 3] });
  });

  it("starts and stops the microphone test", async () => {
    invoke.mockResolvedValueOnce(3);
    await expect(startMicTest()).resolves.toBe(3);
    expect(invoke).toHaveBeenCalledWith("start_mic_test");
    await stopMicTest();
    expect(invoke).toHaveBeenLastCalledWith("stop_mic_test");
    await previewMicThreshold(-33);
    expect(invoke).toHaveBeenLastCalledWith("preview_mic_threshold", { thresholdDb: -33 });
  });
});

describe("api events", () => {
  it("names the microphone test events as the backend emits them", async () => {
    listen.mockResolvedValue(() => {});
    expect(EVENTS.micLevel).toBe("mic-level");
    expect(EVENTS.micTestEnded).toBe("mic-test-ended");
    const levels: unknown[] = [];
    await onMicLevel((l) => levels.push(l));
    expect(listen).toHaveBeenCalledWith("mic-level", expect.any(Function));
    const handler = listen.mock.calls[0][1] as (e: { payload: unknown }) => void;
    handler({ payload: { id: 1, db: -20, peakDb: -10, gateOpen: true, playback: true } });
    expect(levels).toEqual([{ id: 1, db: -20, peakDb: -10, gateOpen: true, playback: true }]);
    await onMicTestEnded(() => {});
    expect(listen).toHaveBeenLastCalledWith("mic-test-ended", expect.any(Function));
  });

  it("names the recording-restarted event as the backend emits it (types.rs RECORDING_RESTARTED)", async () => {
    listen.mockResolvedValue(() => {});
    expect(EVENTS.recordingRestarted).toBe("recording-restarted");
    let restarts = 0;
    await onRecordingRestarted(() => restarts++);
    expect(listen).toHaveBeenLastCalledWith("recording-restarted", expect.any(Function));
    const handler = listen.mock.calls[listen.mock.calls.length - 1][1] as (e: { payload: unknown }) => void;
    handler({ payload: null });
    expect(restarts).toBe(1);
  });
});

describe("game order", () => {
  it("stores the whole order and names its event as the backend emits it (types.rs GAME_ORDER_CHANGED)", async () => {
    invoke.mockReset().mockResolvedValue(undefined);
    listen.mockResolvedValue(() => {});
    await setGameOrder(["steam:2", "desktop"]);
    expect(invoke).toHaveBeenCalledWith("set_game_order", { ids: ["steam:2", "desktop"] });
    expect(EVENTS.gameOrderChanged).toBe("game-order-changed");
    let changes = 0;
    await onGameOrderChanged(() => changes++);
    expect(listen).toHaveBeenLastCalledWith("game-order-changed", expect.any(Function));
    const handler = listen.mock.calls[listen.mock.calls.length - 1][1] as (e: { payload: unknown }) => void;
    handler({ payload: null });
    expect(changes).toBe(1);
  });
});

import {
  copyScreenshot,
  deleteClips,
  deleteGameClips,
  deleteScreenshots,
  listScreenshots,
  renameScreenshot,
  setClipFavourite,
  setScreenshotFavourite,
} from "./api";

describe("batch delete and favourites", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("sends the clip ids and returns the outcomes", async () => {
    const outcomes = [{ clipId: 1, deleted: true, reason: null, detail: null }];
    invoke.mockResolvedValueOnce(outcomes);
    await expect(deleteClips([1, 2])).resolves.toBe(outcomes);
    expect(invoke).toHaveBeenCalledWith("delete_clips", { ids: [1, 2] });
  });

  it("deletes a game's counted clips and screenshots, the backend keeping its favourites", async () => {
    invoke.mockResolvedValueOnce({ clips: [], screenshots: [] });
    await deleteGameClips("steam:1", [3, 4], [3]);
    expect(invoke).toHaveBeenCalledWith("delete_game_clips", { gameId: "steam:1", ids: [3, 4], screenshotIds: [3] });
  });

  it("sets a clip's favourite", async () => {
    await setClipFavourite(7, true);
    expect(invoke).toHaveBeenCalledWith("set_clip_favourite", { id: 7, favourite: true });
  });
});

describe("screenshots in the library", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("calls each command by its name with camelCase arguments", async () => {
    await listScreenshots();
    await renameScreenshot(5, "Dusk");
    await setScreenshotFavourite(5, true);
    await deleteScreenshots([5, 6]);
    await copyScreenshot(5);
    expect(invoke.mock.calls).toEqual([
      ["list_screenshots"],
      ["rename_screenshot", { id: 5, name: "Dusk" }],
      ["set_screenshot_favourite", { id: 5, favourite: true }],
      ["delete_screenshots", { ids: [5, 6] }],
      ["copy_screenshot", { id: 5 }],
    ]);
  });
});
