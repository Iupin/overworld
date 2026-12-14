import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { thumbnailUrl } from "./thumbnail";

describe("thumbnailUrl", () => {
  const clip = { thumbnailPath: "C:\\Data\\thumbs\\Run.jpg", sizeBytes: 1000, durationMs: 30_000 };

  it("is null without a thumbnail", () => {
    expect(thumbnailUrl({ ...clip, thumbnailPath: null })).toBeNull();
  });

  it("changes when the clip's file changes, even if the thumbnail's path is the same", () => {
    // The webview reuses an image it has shown for the same URL, so a thumbnail made again
    // under an earlier name (a clip replaced twice) would show the old picture.
    const before = thumbnailUrl(clip);
    expect(before).toMatch(/^http:\/\/asset\.localhost\/.+\?v=/);
    expect(thumbnailUrl({ ...clip, sizeBytes: 2000 })).not.toBe(before);
    expect(thumbnailUrl({ ...clip, durationMs: 10_000 })).not.toBe(before);
    expect(thumbnailUrl({ ...clip })).toBe(before);
  });
});
