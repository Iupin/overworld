import { describe, expect, it } from "vitest";
import { formatDb, formatSpeed, formatTime } from "./format";

describe("editor formatting", () => {
  it("shows times with hundredths", () => {
    expect(formatTime(0)).toBe("0:00.00");
    expect(formatTime(4.2)).toBe("0:04.20");
    expect(formatTime(75.006)).toBe("1:15.01");
    expect(formatTime(3725.5)).toBe("1:02:05.50");
    expect(formatTime(Number.NaN)).toBe("0:00.00");
  });

  it("shows speeds and gains", () => {
    expect(formatSpeed(0.25)).toBe("0.25×");
    expect(formatSpeed(2)).toBe("2×");
    expect(formatDb(0)).toBe("0 dB");
    expect(formatDb(3)).toBe("+3.0 dB");
    expect(formatDb(-6)).toBe("−6.0 dB");
  });
});
