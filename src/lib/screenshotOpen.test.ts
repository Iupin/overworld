import { describe, expect, it } from "vitest";
import { openFailedNote } from "./screenshotOpen";

describe("openFailedNote", () => {
  it("does not say 'yet' for a screenshot that may have been deleted", () => {
    const note = openFailedNote("missing");
    expect(note).not.toMatch(/yet/);
    expect(note).toBe("It was not found in the library. It may have been renamed, moved or deleted.");
  });

  it("asks to close what is open when another item is open", () => {
    expect(openFailedNote("busy")).toBe("Close the clip or screenshot that is open, then try again.");
  });
});
