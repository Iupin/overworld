import { describe, expect, it } from "vitest";
import type { ImportPreview, ImportSummary } from "../types";
import { cloudOnlyLine, editsLine, previewView, summaryView } from "./medalImport";

const preview = (p: Partial<ImportPreview> = {}): ImportPreview => ({
  folder: "D:\\Medal",
  indexFound: true,
  clips: 12,
  edits: 0,
  newClips: 10,
  newEdits: 0,
  games: 3,
  totalBytes: 3 * 1024 * 1024 * 1024,
  freeBytes: 100 * 1024 * 1024 * 1024,
  neededBytes: 5 * 1024 * 1024 * 1024,
  alreadyImported: 2,
  cloudOnly: 0,
  missing: 0,
  skipped: [],
  ...p,
});

const summary = (s: Partial<ImportSummary> = {}): ImportSummary => ({
  imported: 9,
  total: 12,
  edits: 0,
  importedEdits: 0,
  alreadyImported: 2,
  skipped: [],
  failed: [],
  cloudOnly: 0,
  missing: 0,
  indexFound: true,
  cancelled: false,
  notStarted: 0,
  ...s,
});

describe("cloud-only line", () => {
  it("says how many clips are only in the cloud and what to do", () => {
    expect(cloudOnlyLine(4)).toBe(
      "4 clips are only in Medal's cloud and were not imported — download them in Medal, then run the import again.",
    );
    expect(cloudOnlyLine(1)).toBe(
      "1 clip is only in Medal's cloud and was not imported — download it in Medal, then run the import again.",
    );
    expect(cloudOnlyLine(0)).toBeNull();
  });
});

describe("preview", () => {
  it("counts clips, games and sizes and lets the import start", () => {
    const v = previewView(preview());
    expect(v.headline).toBe("10 new clips from 3 games (3.0 GB)");
    expect(v.lines).toContain("2 clips were imported before and are left out.");
    expect(v.space).toBe("Needs 5.0 GB free; 100 GB free.");
    expect(v.canImport).toBe(true);
    expect(v.problem).toBeNull();
  });

  it("shows the cloud-only advice also before importing", () => {
    const v = previewView(preview({ cloudOnly: 3 }));
    expect(v.cloud).toBe(
      "3 clips are only in Medal's cloud and will not be imported — download them in Medal first, then run the import again.",
    );
  });

  it("refuses with too little space and when nothing is new", () => {
    const tight = previewView(preview({ freeBytes: 1024 }));
    expect(tight.canImport).toBe(false);
    expect(tight.problem).toMatch(/^Not enough free space/);
    const none = previewView(preview({ newClips: 0, alreadyImported: 12, neededBytes: 0, totalBytes: 0, games: 0 }));
    expect(none.canImport).toBe(false);
    expect(none.headline).toBe("No new clips to import");
  });

  it("notes a folder scan without Medal's list and skipped files", () => {
    const v = previewView(preview({ indexFound: false, skipped: [{ file: "a.mp4", reason: "empty file" }] }));
    expect(v.lines).toContain(
      "Medal's clip list could not be read, so titles, games and dates come from the folders and files.",
    );
    expect(v.lines).toContain("1 clip will be skipped:");
  });
});

describe("summary", () => {
  it("leads with imported of total, then separate lines", () => {
    const v = summaryView(
      summary({
        skipped: [{ file: "b.mp4", reason: "could not be read as a video" }],
        failed: [{ file: "c.mp4", reason: "not enough free space" }],
        cloudOnly: 2,
      }),
    );
    expect(v.headline).toBe("Imported 9 of 12 clips");
    expect(v.lines).toEqual([
      "2 already imported.",
      "1 skipped:",
      "1 failed:",
      "2 clips are only in Medal's cloud and were not imported — download them in Medal, then run the import again.",
    ]);
  });

  it("says when the import was cancelled", () => {
    const v = summaryView(summary({ cancelled: true, imported: 3, notStarted: 7, alreadyImported: 0 }));
    expect(v.headline).toBe("Imported 3 of 12 clips");
    expect(v.lines[0]).toBe("Cancelled: 7 clips were not imported. Run the import again to bring them in.");
  });

  it("says how many clips were never tried after an internal stop, so the lines add up", () => {
    const v = summaryView(
      summary({
        total: 3,
        imported: 1,
        alreadyImported: 0,
        failed: [{ file: "c.mp4", reason: "something went wrong inside Overworld" }],
        notStarted: 1,
      }),
    );
    expect(v.headline).toBe("Imported 1 of 3 clips");
    expect(v.lines).toEqual(["1 failed:", "1 clip was not tried. Run the import again to bring it in."]);
    expect(summaryView(summary({ notStarted: 2 })).lines).toContain(
      "2 clips were not tried. Run the import again to bring them in.",
    );
    expect(summaryView(summary({ cancelled: true, notStarted: 2 })).lines.some((l) => l.includes("not tried"))).toBe(false);
  });

  it("uses the singular for one", () => {
    expect(summaryView(summary({ imported: 1, total: 1, alreadyImported: 0 })).headline).toBe("Imported 1 of 1 clip");
  });
});

describe("clips whose file is gone", () => {
  const line = "4 clips Medal lists as saved on this PC have no file any more and are not in Medal's cloud, so they cannot be imported.";
  it("are one line in the preview and in the summary, not a list", () => {
    expect(previewView(preview({ missing: 4 })).lines).toContain(line);
    expect(summaryView(summary({ missing: 4 })).lines).toContain(line);
    expect(summaryView(summary({ missing: 1 })).lines).toContain(
      "1 clip Medal lists as saved on this PC has no file any more and is not in Medal's cloud, so it cannot be imported.",
    );
    expect(summaryView(summary()).lines.some((l) => l.includes("no file any more"))).toBe(false);
  });
});

describe("summary without Medal's list", () => {
  it("says titles and dates came from the files", () => {
    expect(summaryView(summary({ indexFound: false })).lines).toContain(
      "Medal's clip list could not be read, so titles, games and dates came from the folders and files.",
    );
    expect(summaryView(summary()).lines.some((l) => l.includes("clip list"))).toBe(false);
  });
});

describe("edits", () => {
  it("counts the edits on their own line, as part of the clips", () => {
    expect(editsLine(12, 3, "2 new")).toBe("12 clips, of which 3 edits from Medal's Edits folder (2 new).");
    expect(editsLine(1, 1, "1 imported")).toBe("1 clip, of which 1 edit from Medal's Edits folder (1 imported).");
    expect(editsLine(5, 0, "0 new")).toBeNull();
  });

  it("shows the line in the preview first, and only when there are edits", () => {
    expect(previewView(preview()).lines.some((l) => l.includes("edit"))).toBe(false);
    const v = previewView(preview({ edits: 3, newEdits: 2 }));
    expect(v.lines[0]).toBe("12 clips, of which 3 edits from Medal's Edits folder (2 new).");
    expect(v.headline).toBe("10 new clips from 3 games (3.0 GB)");
    const none = previewView(preview({ newClips: 0, edits: 1, newEdits: 0 }));
    expect(none.lines[0]).toBe("12 clips, of which 1 edit from Medal's Edits folder (0 new).");
  });

  it("shows the line in the summary after the headline and a cancel", () => {
    expect(summaryView(summary()).lines.some((l) => l.includes("edit"))).toBe(false);
    const v = summaryView(summary({ edits: 3, importedEdits: 1 }));
    expect(v.headline).toBe("Imported 9 of 12 clips");
    expect(v.lines[0]).toBe("12 clips, of which 3 edits from Medal's Edits folder (1 imported).");
    const cancelled = summaryView(summary({ edits: 2, importedEdits: 0, cancelled: true, notStarted: 3 }));
    expect(cancelled.lines[0]).toMatch(/^Cancelled/);
    expect(cancelled.lines[1]).toBe("12 clips, of which 2 edits from Medal's Edits folder (0 imported).");
  });
});
