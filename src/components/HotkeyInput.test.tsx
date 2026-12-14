import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../api", () => ({
  suspendHotkey: vi.fn(async () => {}),
  resumeHotkey: vi.fn(async () => {}),
}));

import { resumeHotkey, suspendHotkey } from "../api";
import { formatHotkey, HotkeyInput } from "./HotkeyInput";

const key = (init: Partial<KeyboardEvent>) => init as KeyboardEvent;

describe("formatHotkey", () => {
  it("formats Alt+F10", () => {
    expect(formatHotkey(key({ altKey: true, key: "F10" }))).toBe("Alt+F10");
  });

  it("orders modifiers and upper-cases letters", () => {
    expect(formatHotkey(key({ ctrlKey: true, shiftKey: true, key: "s" }))).toBe("Ctrl+Shift+S");
  });

  it("returns null for a modifier on its own", () => {
    expect(formatHotkey(key({ key: "Alt" }))).toBeNull();
    expect(formatHotkey(key({ ctrlKey: true, key: "Control" }))).toBeNull();
    expect(formatHotkey(key({ shiftKey: true, key: "Shift" }))).toBeNull();
    expect(formatHotkey(key({ metaKey: true, key: "Meta" }))).toBeNull();
  });

  it("uses the physical key for letters and digits so Shift does not change them", () => {
    expect(formatHotkey(key({ ctrlKey: true, shiftKey: true, key: "!", code: "Digit1" }))).toBe(
      "Ctrl+Shift+1",
    );
  });

  it("names numpad keys by their physical key, not the top-row digit", () => {
    expect(formatHotkey(key({ ctrlKey: true, key: "1", code: "Numpad1" }))).toBe("Ctrl+Numpad1");
    expect(formatHotkey(key({ altKey: true, key: "+", code: "NumpadAdd" }))).toBe("Alt+NumpadAdd");
    expect(formatHotkey(key({ ctrlKey: true, key: ".", code: "NumpadDecimal" }))).toBe(
      "Ctrl+NumpadDecimal",
    );
    expect(formatHotkey(key({ key: "5", code: "Numpad5" }))).toBeNull();
  });

  it("names the space bar", () => {
    expect(formatHotkey(key({ altKey: true, key: " ", code: "Space" }))).toBe("Alt+Space");
  });

  it("ignores a key without a modifier unless it is a function key", () => {
    expect(formatHotkey(key({ key: "s" }))).toBeNull();
    expect(formatHotkey(key({ key: " ", code: "Space" }))).toBeNull();
    expect(formatHotkey(key({ key: "1", code: "Digit1" }))).toBeNull();
    expect(formatHotkey(key({ key: "Enter" }))).toBeNull();
    expect(formatHotkey(key({ key: "F25" }))).toBeNull();
  });

  it("accepts a function key F1 to F24 on its own", () => {
    expect(formatHotkey(key({ key: "F9" }))).toBe("F9");
    expect(formatHotkey(key({ key: "F1" }))).toBe("F1");
    expect(formatHotkey(key({ key: "F24" }))).toBe("F24");
  });
});

/** The visible note under the field (hint or error), "" when none. */
const noteText = () => document.querySelector(".ow-hotkey-note")?.textContent ?? "";
/** The always-present polite live region. */
const live = () => document.querySelector('[aria-live="polite"]');

/** Lets queued promise callbacks run. */
const settle = () => act(async () => {});

function setup(
  props: Partial<{ value: string; onChange: (h: string) => void | Promise<boolean>; suspendAppHotkey: boolean }> = {},
) {
  const onChange = props.onChange ?? vi.fn(async () => true);
  const utils = render(
    <HotkeyInput id="hk" value={props.value ?? "Alt+F10"} onChange={onChange} suspendAppHotkey={props.suspendAppHotkey ?? true} />,
  );
  const input = screen.getByRole("textbox");
  return { ...utils, input, onChange };
}

async function startRecording(input: HTMLElement) {
  input.focus();
  fireEvent.click(input);
  await settle();
}

describe("HotkeyInput", () => {
  beforeEach(() => {
    vi.mocked(suspendHotkey).mockReset().mockResolvedValue(undefined);
    vi.mocked(resumeHotkey).mockReset().mockResolvedValue(undefined);
  });

  it("shows the current hotkey and does not record before it is clicked", () => {
    const { input, onChange } = setup();
    expect(input).toHaveValue("Alt+F10");
    fireEvent.keyDown(input, { key: "s", code: "KeyS", ctrlKey: true });
    expect(onChange).not.toHaveBeenCalled();
    expect(suspendHotkey).not.toHaveBeenCalled();
  });

  it("clicking enters a visible recording state and suspends the app's hotkey", async () => {
    const { input } = setup();
    await startRecording(input);
    expect(input).toHaveValue("");
    expect(input).toHaveAttribute("placeholder", "Press a key combination…");
    expect(input).toHaveClass("is-recording");
    expect(input.className).toContain("is-recording");
    expect(suspendHotkey).toHaveBeenCalledTimes(1);
  });

  it.each(["Enter", " "])("the %j key enters the recording state", async (k) => {
    const { input } = setup();
    input.focus();
    const notPrevented = fireEvent.keyDown(input, { key: k });
    await settle();
    expect(notPrevented).toBe(false);
    expect(input).toHaveAttribute("placeholder", "Press a key combination…");
    expect(suspendHotkey).toHaveBeenCalledTimes(1);
  });

  it("records the next valid combination, saves it, then restores the hotkey", async () => {
    const order: string[] = [];
    vi.mocked(resumeHotkey).mockImplementation(async () => void order.push("resume"));
    const onChange = vi.fn(async (h: string) => {
      order.push(`save ${h}`);
      return true;
    });
    const { input } = setup({ onChange });
    await startRecording(input);

    fireEvent.keyDown(input, { key: "s", code: "KeyS", ctrlKey: true, shiftKey: true });
    await settle();

    expect(onChange).toHaveBeenCalledWith("Ctrl+Shift+S");
    expect(order).toEqual(["save Ctrl+Shift+S", "resume"]);
    expect(input).not.toHaveClass("is-recording");
  });

  it("saves only after the suspension has gone through", async () => {
    let finishSuspend = () => {};
    vi.mocked(suspendHotkey).mockImplementation(() => new Promise<void>((r) => (finishSuspend = r)));
    const { input, onChange } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "F9" });
    await settle();
    expect(onChange).not.toHaveBeenCalled();
    expect(input).toHaveValue("F9");
    await act(async () => finishSuspend());
    expect(onChange).toHaveBeenCalledWith("F9");
  });

  it("shows held modifiers while waiting for the key", async () => {
    const { input, onChange } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "Control", ctrlKey: true });
    fireEvent.keyDown(input, { key: "Shift", ctrlKey: true, shiftKey: true });
    expect(input).toHaveValue("Ctrl+Shift+…");
    fireEvent.keyUp(input, { key: "Shift", ctrlKey: true });
    expect(input).toHaveValue("Ctrl+…");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("a bare letter shows a short hint and keeps recording", async () => {
    const { input, onChange } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "k", code: "KeyK" });
    expect(onChange).not.toHaveBeenCalled();
    expect(noteText()).toMatch(/add ctrl, alt, shift or win/i);
    expect(input).toHaveClass("is-recording");
    fireEvent.keyDown(input, { key: "k", code: "KeyK", altKey: true });
    await settle();
    expect(onChange).toHaveBeenCalledWith("Alt+K");
    expect(noteText()).toBe("");
  });

  it("says so when a key is released whose press never arrived (another program holds the combination)", async () => {
    const { input, onChange } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "Alt", altKey: true });
    // The system delivered only the release of F10: its press went to another program's hotkey.
    fireEvent.keyUp(input, { key: "F10", code: "F10", altKey: true });
    expect(noteText()).toMatch(/another program/i);
    expect(onChange).not.toHaveBeenCalled();
    expect(input).toHaveClass("is-recording");
  });

  it("a normal press and release shows no such note", async () => {
    const onChange = vi.fn(() => new Promise<boolean>(() => {}));
    const { input } = setup({ onChange });
    await startRecording(input);
    fireEvent.keyDown(input, { key: "k", code: "KeyK" });
    fireEvent.keyUp(input, { key: "k", code: "KeyK" });
    expect(noteText()).not.toMatch(/another program/i);
  });

  it("Escape cancels, restores the old value and resumes the hotkey", async () => {
    const { input, onChange } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "Control", ctrlKey: true });
    fireEvent.keyDown(input, { key: "Escape" });
    await settle();
    expect(input).toHaveValue("Alt+F10");
    expect(input).not.toHaveClass("is-recording");
    expect(onChange).not.toHaveBeenCalled();
    expect(resumeHotkey).toHaveBeenCalledTimes(1);
  });

  it("blur cancels and resumes the hotkey", async () => {
    const { input, onChange } = setup();
    await startRecording(input);
    fireEvent.blur(input);
    await settle();
    expect(input).toHaveValue("Alt+F10");
    expect(onChange).not.toHaveBeenCalled();
    expect(resumeHotkey).toHaveBeenCalledTimes(1);
  });

  it("resumes only after the suspension, even when cancelled at once", async () => {
    const order: string[] = [];
    let finishSuspend = () => {};
    vi.mocked(suspendHotkey).mockImplementation(
      () => new Promise<void>((r) => (finishSuspend = () => (order.push("suspend"), r()))),
    );
    vi.mocked(resumeHotkey).mockImplementation(async () => void order.push("resume"));
    const { input } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "Escape" });
    await settle();
    expect(resumeHotkey).not.toHaveBeenCalled();
    await act(async () => finishSuspend());
    expect(order).toEqual(["suspend", "resume"]);
  });

  it("leaving the section (unmount) while recording resumes the hotkey", async () => {
    const { input, unmount } = setup();
    await startRecording(input);
    unmount();
    await settle();
    expect(resumeHotkey).toHaveBeenCalledTimes(1);
  });

  it("the page being hidden cancels the recording", async () => {
    const { input } = setup();
    await startRecording(input);
    const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    fireEvent(document, new Event("visibilitychange"));
    hidden.mockRestore();
    await settle();
    expect(input).toHaveValue("Alt+F10");
    expect(resumeHotkey).toHaveBeenCalledTimes(1);
  });

  it("Tab moves focus when not recording", () => {
    const { input } = setup();
    input.focus();
    expect(fireEvent.keyDown(input, { key: "Tab" })).toBe(true);
    expect(fireEvent.keyDown(input, { key: "Tab", shiftKey: true })).toBe(true);
    expect(suspendHotkey).not.toHaveBeenCalled();
  });

  it("a refused combination shows the old value again after the hotkey is restored", async () => {
    const onChange = vi.fn(async () => false);
    const { input } = setup({ onChange });
    await startRecording(input);
    fireEvent.keyDown(input, { key: "F10", altKey: true });
    await settle();
    expect(onChange).toHaveBeenCalledWith("Alt+F10");
    expect(resumeHotkey).toHaveBeenCalledTimes(1);
    expect(input).toHaveValue("Alt+F10");
    expect(input).not.toHaveClass("is-recording");
  });

  it("says so when the old hotkey cannot be restored", async () => {
    vi.mocked(resumeHotkey).mockRejectedValue({
      kind: "hotkeyTaken",
      message: "hotkey Alt+F10 is already in use",
    });
    const { input } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "Escape" });
    await settle();
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("The save hotkey is off");
    expect(alert).toHaveTextContent("hotkey Alt+F10 is already in use");
    expect(alert).toHaveTextContent(/pick another combination/i);
  });

  it("never marks the field aria-busy (that would hold announcements)", async () => {
    const { input } = setup();
    await startRecording(input);
    expect(input).not.toHaveAttribute("aria-busy");
  });

  it("announces recording, hints and the result in an always-present polite live region", async () => {
    const { input } = setup();
    expect(live()).toBeInTheDocument();
    expect(live()).toHaveTextContent("");
    await startRecording(input);
    expect(live()).toHaveTextContent("Recording: press a key combination");
    fireEvent.keyDown(input, { key: "k", code: "KeyK" });
    expect(live()).toHaveTextContent(/add ctrl, alt, shift or win/i);
    fireEvent.keyDown(input, { key: "F9" });
    await settle();
    expect(live()).toHaveTextContent("Save hotkey set to F9");
  });

  it("announces a cancel with the hotkey that stays", async () => {
    const { input } = setup();
    await startRecording(input);
    fireEvent.keyDown(input, { key: "Escape" });
    await settle();
    expect(live()).toHaveTextContent("Cancelled. The save hotkey stays Alt+F10");
  });

  it("uses onChange's false result: announces that nothing was saved", async () => {
    const { input } = setup({ onChange: vi.fn(async () => false) });
    await startRecording(input);
    fireEvent.keyDown(input, { key: "F9" });
    await settle();
    expect(live()).toHaveTextContent("Not saved. The save hotkey stays Alt+F10");
  });

  it("does not touch the app's hotkey when told not to (first-run setup)", async () => {
    const onChange = vi.fn();
    const { input } = setup({ onChange, suspendAppHotkey: false });
    await startRecording(input);
    expect(input).toHaveAttribute("placeholder", "Press a key combination…");
    fireEvent.keyDown(input, { key: "F9" });
    await settle();
    expect(onChange).toHaveBeenCalledWith("F9");
    expect(suspendHotkey).not.toHaveBeenCalled();
    expect(resumeHotkey).not.toHaveBeenCalled();
  });
});
