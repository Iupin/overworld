import { describe, expect, it } from "vitest";
import { cleanFileName, formatDb, formatSpeed, formatTime } from "./format";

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

describe("cleanFileName (the backend's sanitize_file_name)", () => {
  it.each([
    ["Run: Part 1", "Run Part 1"],
    ["a/b\\c?", "a b c"],
    ['a<b>c"d|e*f', "a b c d e f"],
    ["tab\there\u0007bell", "tab here bell"],
    ["Boss fight™", "Boss fight™"],
    ["東方", "東方"],
    ["  ..name.. ", "name"],
    ["CON", "CON_"],
    ["con", "con_"],
    ["LPT9", "LPT9_"],
    ["Nul.txt", "Nul_.txt"],
    ["CONTROL", "CONTROL"],
    ["COM10", "COM10"],
    ["", "Clip"],
    [" ?*. ", "Clip"],
  ])("%j -> %j", (raw, clean) => {
    expect(cleanFileName(raw)).toBe(clean);
  });

  it("cuts to 120 characters (code points), without a trailing space or dot", () => {
    expect([...cleanFileName("a".repeat(300))]).toHaveLength(120);
    expect(cleanFileName("東".repeat(300))).toBe("東".repeat(120));
    expect(cleanFileName(`${"a".repeat(119)} . tail`)).toBe("a".repeat(119));
  });
});
