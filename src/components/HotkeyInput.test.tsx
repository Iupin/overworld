import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../api", () => ({
  suspendHotkey: vi.fn(async () => {}),
  resumeHotkey: vi.fn(async () => {}),
}));

import { resumeHotkey, suspendHotkey } from "../api";
import { formatHotkey, formatMouseHotkey, HotkeyInput } from "./HotkeyInput";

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

describe("formatMouseHotkey", () => {
  const mouse = (init: Partial<MouseEvent>) => ({ ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...init }) as MouseEvent;

  it("names the thumb and middle buttons, alone or with modifiers", () => {
    expect(formatMouseHotkey(mouse({ button: 3 }))).toBe("Mouse4");
    expect(formatMouseHotkey(mouse({ button: 4, ctrlKey: true }))).toBe("Ctrl+Mouse5");
    expect(formatMouseHotkey(mouse({ button: 1, shiftKey: true }))).toBe("Shift+MouseMiddle");
    expect(formatMouseHotkey(mouse({ button: 3, ctrlKey: true, altKey: true, shiftKey: true, metaKey: true }))).toBe(
      "Ctrl+Alt+Shift+Super+Mouse4",
    );
  });

  it("never accepts the left or right button, even with modifiers", () => {
    expect(formatMouseHotkey(mouse({ button: 0 }))).toBeNull();
    expect(formatMouseHotkey(mouse({ button: 2 }))).toBeNull();
    expect(formatMouseHotkey(mouse({ button: 0, ctrlKey: true }))).toBeNull();
    expect(formatMouseHotkey(mouse({ button: 2, altKey: true }))).toBeNull();
  });
});

/** The visible note under the field (hint or error), "" when none. */
const noteText = () => document.querySelector(".ow-hotkey-note")?.textContent ?? "";
/** The always-present polite live region. */
const live = () => document.querySelector('[aria-live="polite"]');

/** Lets queued promise callbacks run. */
const settle = () => act(async () => {});

function setup(
  props: Partial<{
    value: string;
    onChange: (h: string) => void | Promise<boolean>;
    suspendAppHotkey: boolean;
    name: string;
  }> = {},
) {
  const onChange = props.onChange ?? vi.fn(async () => true);
  const utils = render(
    <HotkeyInput
      id="hk"
      value={props.value ?? "Alt+F10"}
      onChange={onChange}
      suspendAppHotkey={props.suspendAppHotkey ?? true}
      name={props.name}
    />,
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
    expect(input).toHaveAttribute("placeholder", "Press a key combination or mouse button…");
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
    expect(input).toHaveAttribute("placeholder", "Press a key combination or mouse button…");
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

  it("shows a mouse hotkey that cannot be watched again with its own message, without prefixes", async () => {
    const message =
      "The save hotkey Mouse4 does not work: Windows did not let Overworld watch the mouse (refused). Restart Overworld or choose another hotkey.";
    vi.mocked(resumeHotkey).mockRejectedValue({ kind: "hotkeyUnavailable", message });
    const { input } = setup({ value: "Mouse4" });
    await startRecording(input);
    fireEvent.keyDown(input, { key: "Escape" });
    await settle();
    expect(screen.getByRole("alert").textContent).toBe(message);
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
    expect(input).toHaveAttribute("placeholder", "Press a key combination or mouse button…");
    fireEvent.keyDown(input, { key: "F9" });
    await settle();
    expect(onChange).toHaveBeenCalledWith("F9");
    expect(suspendHotkey).not.toHaveBeenCalled();
    expect(resumeHotkey).not.toHaveBeenCalled();
  });
  describe("mouse buttons", () => {
    it("records a thumb button pressed on the field, suspending the app's hotkey first", async () => {
      const order: string[] = [];
      vi.mocked(suspendHotkey).mockImplementation(async () => void order.push("suspend"));
      vi.mocked(resumeHotkey).mockImplementation(async () => void order.push("resume"));
      const onChange = vi.fn(async (h: string) => {
        order.push(`save ${h}`);
        return true;
      });
      const { input } = setup({ onChange });
      await startRecording(input);
      const notPrevented = fireEvent.mouseDown(input, { button: 3 });
      await settle();
      expect(notPrevented).toBe(false);
      expect(onChange).toHaveBeenCalledWith("Mouse4");
      expect(order).toEqual(["suspend", "save Mouse4", "resume"]);
      expect(input).not.toHaveClass("is-recording");
    });

    it("records the buttons with the modifiers held", async () => {
      const { input, onChange } = setup();
      await startRecording(input);
      fireEvent.keyDown(input, { key: "Control", ctrlKey: true });
      fireEvent.mouseDown(input, { button: 4, ctrlKey: true });
      await settle();
      expect(onChange).toHaveBeenCalledWith("Ctrl+Mouse5");

      await startRecording(input);
      fireEvent.mouseDown(input, { button: 1, shiftKey: true });
      await settle();
      expect(onChange).toHaveBeenLastCalledWith("Shift+MouseMiddle");
    });

    it("the middle button never starts the browser's autoscroll", async () => {
      const { input } = setup();
      expect(fireEvent.mouseDown(input, { button: 1 })).toBe(false);
      await startRecording(input);
      expect(fireEvent.mouseDown(input, { button: 1 })).toBe(false);
    });

    it.each([
      ["left", 0],
      ["right", 2],
    ])("refuses the %s button, also with modifiers, and keeps recording", async (_, button) => {
      const { input, onChange } = setup();
      await startRecording(input);
      fireEvent.mouseDown(input, { button });
      fireEvent.mouseDown(input, { button, ctrlKey: true });
      await settle();
      expect(onChange).not.toHaveBeenCalled();
      expect(noteText()).toMatch(/left and right mouse buttons can.t be the save hotkey/i);
      expect(live()).toHaveTextContent(/left and right mouse buttons/i);
      expect(input).toHaveClass("is-recording");
      fireEvent.mouseDown(input, { button: 3 });
      await settle();
      expect(onChange).toHaveBeenCalledWith("Mouse4");
    });

    it("a right click while recording opens no menu", async () => {
      const { input } = setup();
      await startRecording(input);
      expect(fireEvent.contextMenu(input)).toBe(false);
    });

    it("records a thumb button pressed anywhere in the window while recording", async () => {
      const { input, onChange } = setup();
      const elsewhere = document.createElement("div");
      document.body.append(elsewhere);
      await startRecording(input);
      const notPrevented = fireEvent.mouseDown(elsewhere, { button: 4, altKey: true });
      await settle();
      expect(notPrevented).toBe(false);
      expect(onChange).toHaveBeenCalledTimes(1);
      expect(onChange).toHaveBeenCalledWith("Alt+Mouse5");
      // Not recording any more: another press elsewhere records nothing.
      fireEvent.mouseDown(elsewhere, { button: 3 });
      await settle();
      expect(onChange).toHaveBeenCalledTimes(1);
      elsewhere.remove();
    });

    it("links the mouse-software note to the field while recording", async () => {
      const { input } = setup();
      await startRecording(input);
      const note = screen.getByText(/mouse software/i);
      expect(input.getAttribute("aria-describedby")?.split(" ")).toContain(note.id);
    });

    it("a thumb button does nothing before the field is clicked", async () => {
      const { input, onChange } = setup();
      fireEvent.mouseDown(input, { button: 3 });
      await settle();
      expect(onChange).not.toHaveBeenCalled();
      expect(suspendHotkey).not.toHaveBeenCalled();
      expect(input).not.toHaveClass("is-recording");
    });

    it("a left click elsewhere still cancels the recording", async () => {
      const { input, onChange } = setup();
      await startRecording(input);
      fireEvent.blur(input);
      await settle();
      expect(onChange).not.toHaveBeenCalled();
      expect(resumeHotkey).toHaveBeenCalledTimes(1);
      expect(input).not.toHaveClass("is-recording");
    });

    it("shows mouse hotkeys with friendly labels", () => {
      const { input } = setup({ value: "Ctrl+Mouse4" });
      expect(input).toHaveValue("Ctrl+Mouse 4 (back thumb button)");
    });

    it("announces the recorded button and a cancel with friendly labels", async () => {
      const { input } = setup({ value: "MouseMiddle" });
      await startRecording(input);
      expect(live()).toHaveTextContent(/mouse thumb or middle button/i);
      fireEvent.keyDown(input, { key: "Escape" });
      await settle();
      expect(live()).toHaveTextContent("Cancelled. The save hotkey stays Middle mouse button");
      await startRecording(input);
      fireEvent.mouseDown(input, { button: 4 });
      await settle();
      expect(live()).toHaveTextContent("Save hotkey set to Mouse 5 (forward thumb button)");
    });

    it("names its own hotkey in what it says (the screenshot hotkey)", async () => {
      const { input } = setup({ value: "Alt+F9", name: "screenshot hotkey" });
      await startRecording(input);
      fireEvent.mouseDown(input, { button: 2 });
      expect(noteText()).toMatch(/left and right mouse buttons can.t be the screenshot hotkey/i);
      fireEvent.keyDown(input, { key: "Escape" });
      await settle();
      expect(live()).toHaveTextContent("Cancelled. The screenshot hotkey stays Alt+F9");
      await startRecording(input);
      fireEvent.keyDown(input, { key: "F8" });
      await settle();
      expect(live()).toHaveTextContent("Screenshot hotkey set to F8");
    });

    it("an empty hotkey shows that none is set", async () => {
      const { input } = setup({ value: "", name: "screenshot hotkey" });
      expect(input).toHaveValue("");
      expect(input).toHaveAttribute("placeholder", "Not set");
      await startRecording(input);
      expect(input).toHaveAttribute("placeholder", "Press a key combination or mouse button…");
      fireEvent.keyDown(input, { key: "Escape" });
      await settle();
      expect(live()).toHaveTextContent("Cancelled. The screenshot hotkey stays off");
    });

    it("shows a clash with the other hotkey as the backend words it", async () => {
      const message = "Alt+F10 is already the save hotkey. Choose a different combination for the screenshot hotkey.";
      const onChange = vi.fn(async () => {
        throw { kind: "hotkeyClash", message };
      });
      const { input } = setup({ value: "", name: "screenshot hotkey", onChange });
      await startRecording(input);
      fireEvent.keyDown(input, { key: "F10", altKey: true });
      await settle();
      expect(screen.getByRole("alert").textContent).toBe(message);
      expect(input).toHaveValue("");
    });

    it("while recording, tells that mouse software may send a key instead", async () => {
      const { input } = setup();
      expect(screen.queryByText(/mouse software/i)).toBeNull();
      await startRecording(input);
      expect(screen.getByText(/mouse software/i)).toBeInTheDocument();
    });
  });
});
