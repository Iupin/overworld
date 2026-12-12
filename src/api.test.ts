import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

import { completeSetup, getSettings, moveClipsDir, setClipMix } from "./api";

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
});
