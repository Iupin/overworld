import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { screenshotImageUrl, screenshotThumbnailUrl } from "./screenshotUrls";

describe("screenshot URLs", () => {
  it("gives the thumbnail as an asset URL versioned by the file's size", () => {
    expect(screenshotThumbnailUrl({ thumbnailPath: "C:\\thumbs\\screenshot-4.jpg", sizeBytes: 812345 })).toBe(
      `http://asset.localhost/${encodeURIComponent("C:\\thumbs\\screenshot-4.jpg")}?v=812345`,
    );
  });

  it("gives no thumbnail URL while there is none (the card shows a placeholder, never the PNG)", () => {
    expect(screenshotThumbnailUrl({ thumbnailPath: null, sizeBytes: 1 })).toBeNull();
    expect(screenshotThumbnailUrl({ thumbnailPath: "", sizeBytes: 1 })).toBeNull();
  });

  it("gives the full image as an asset URL of the PNG, versioned the same way", () => {
    const path = "D:\\Clips\\Ember Run\\Screenshots\\Ember Run 2026-12-14 09-05-03.png";
    expect(screenshotImageUrl({ path, sizeBytes: 2000 })).toBe(`http://asset.localhost/${encodeURIComponent(path)}?v=2000`);
  });
});
