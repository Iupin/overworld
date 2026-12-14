import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { resetWindowShown, setWindowShown } from "../lib/visibility";
import EditorToast, { EDITOR_TOAST_MS } from "./EditorToast";

describe("EditorToast", () => {
  afterEach(() => {
    cleanup();
    resetWindowShown();
    vi.useRealTimers();
  });

  it("goes away by itself, but its time only runs while the window is shown", () => {
    vi.useFakeTimers();
    const onDone = vi.fn();
    render(<EditorToast toast={{ id: 1, title: "Edited clip saved" }} onDone={onDone} />);
    act(() => vi.advanceTimersByTime(EDITOR_TOAST_MS - 1000));
    act(() => setWindowShown(false)); // hidden to the tray
    act(() => vi.advanceTimersByTime(60_000));
    expect(onDone).not.toHaveBeenCalled();
    act(() => setWindowShown(true));
    act(() => vi.advanceTimersByTime(999));
    expect(onDone).not.toHaveBeenCalled();
    act(() => vi.advanceTimersByTime(1));
    expect(onDone).toHaveBeenCalledWith(1);
  });
});
