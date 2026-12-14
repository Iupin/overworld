import { describe, expect, it } from "vitest";
import { errorMarkers, errorMessage, hasErrorMarker, keptAsNewClipId } from "./errors";

describe("errorMessage", () => {
  it("reads the message of an AppError object", () => {
    expect(errorMessage({ kind: "io", message: "Folder is not writable" })).toBe(
      "Folder is not writable",
    );
  });

  it("returns a plain string rejection as is", () => {
    expect(errorMessage("command complete_setup not found")).toBe(
      "command complete_setup not found",
    );
  });

  it("reads the message of an Error", () => {
    expect(errorMessage(new Error("boom"))).toBe("boom");
  });

  it("falls back to a generic text for anything else", () => {
    expect(errorMessage(undefined)).toBe("Something went wrong");
    expect(errorMessage({ kind: "io" })).toBe("Something went wrong");
    expect(errorMessage("")).toBe("Something went wrong");
  });
});

describe("error markers", () => {
  const kept = {
    kind: "io",
    message: '[export-kept-as-new] [clip 42] The original could not be moved to the Recycle Bin. The edit was saved as a new clip, "Run (2)".',
  };

  it("strips the leading [markers] from the text shown", () => {
    expect(errorMessage({ kind: "invalidInput", message: "[export-cancelled] The export was cancelled." })).toBe("The export was cancelled.");
    expect(errorMessage(kept)).toBe('The original could not be moved to the Recycle Bin. The edit was saved as a new clip, "Run (2)".');
    expect(errorMessage("[export-in-progress] This clip is being exported. Try again when the export has finished.")).toBe(
      "This clip is being exported. Try again when the export has finished.",
    );
    // brackets later in the text stay
    expect(errorMessage({ kind: "io", message: "Could not read [the file]" })).toBe("Could not read [the file]");
    expect(errorMessage({ kind: "io", message: "[export-busy]" })).toBe("Something went wrong");
  });

  it("reads the markers", () => {
    expect(errorMarkers(kept)).toEqual(["export-kept-as-new", "clip 42"]);
    expect(hasErrorMarker(kept, "export-kept-as-new")).toBe(true);
    expect(hasErrorMarker({ kind: "io", message: "export-busy" }, "export-busy")).toBe(false);
    expect(keptAsNewClipId(kept)).toBe(42);
    expect(keptAsNewClipId({ kind: "io", message: "[export-busy] Wait." })).toBeNull();
  });
});
