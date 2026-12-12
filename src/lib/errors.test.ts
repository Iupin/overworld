import { describe, expect, it } from "vitest";
import { errorMessage } from "./errors";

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
