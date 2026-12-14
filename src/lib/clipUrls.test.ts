import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { clipVideoUrl, thumbnailUrl } from "./clipUrls";

describe("thumbnailUrl", () => {
  const clip = { thumbnailPath: "C:\\Data\\thumbs\\Run.jpg", sizeBytes: 1000, durationMs: 30_000 };

  it("is null without a thumbnail", () => {
    expect(thumbnailUrl({ ...clip, thumbnailPath: null })).toBeNull();
  });

  it("changes when the clip's file changes, even if the thumbnail's path is the same", () => {
    // The webview reuses an image it has shown for the same URL, so a thumbnail made again
    // under an earlier name (a clip replaced twice) would show the old picture.
    const before = thumbnailUrl(clip);
    expect(before).toBe(`http://asset.localhost/${encodeURIComponent(clip.thumbnailPath)}?v=1000-30000`);
    expect(thumbnailUrl({ ...clip, sizeBytes: 2000 })).not.toBe(before);
    expect(thumbnailUrl({ ...clip, durationMs: 10_000 })).not.toBe(before);
    expect(thumbnailUrl({ ...clip })).toBe(before);
  });
});

describe("clipVideoUrl", () => {
  const clip = { path: "D:\\Clips\\Run\\Run.mp4", sizeBytes: 1000, durationMs: 30_000 };
  const base = `http://asset.localhost/${encodeURIComponent(clip.path)}`;

  it("versions the video with the file's size and length", () => {
    expect(clipVideoUrl(clip)).toBe(`${base}?v=1000-30000`);
  });

  it("is a new URL once the file at the same path was replaced (new size or length)", () => {
    // A replacing export puts the new file at the original's path; the webview's media cache
    // must not serve the old bytes for it.
    const before = clipVideoUrl(clip);
    expect(clipVideoUrl({ ...clip, sizeBytes: 900 })).not.toBe(before);
    expect(clipVideoUrl({ ...clip, durationMs: 20_000 })).not.toBe(before);
    expect(clipVideoUrl({ ...clip })).toBe(before);
  });

  it("can carry a counter of its own after the version (the Player's remixes)", () => {
    expect(clipVideoUrl(clip, 0)).toBe(`${base}?v=1000-30000-0`);
    expect(clipVideoUrl(clip, 3)).toBe(`${base}?v=1000-30000-3`);
  });
});
