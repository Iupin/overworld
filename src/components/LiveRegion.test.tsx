import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { useState } from "react";
import LiveRegion, { announce } from "./LiveRegion";

const regions = () => Array.from(document.querySelectorAll<HTMLElement>("[aria-live=polite]"));

describe("LiveRegion", () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it("is always present and empty, then says what is announced", () => {
    render(<LiveRegion />);
    expect(regions()).toHaveLength(1);
    expect(regions()[0]).toHaveTextContent("");
    expect(regions()[0]).toHaveAttribute("aria-atomic", "true");
    act(() => announce("Clip replaced. Run"));
    expect(regions()[0]).toHaveTextContent("Clip replaced. Run");
  });

  it("speaks inside the modal that is open: only the innermost region gets the message", () => {
    // Content outside an aria-modal dialog is left out of the accessibility tree, so the
    // app's own region would be silent while the Player is open.
    function App() {
      const [open, setOpen] = useState(true);
      return (
        <>
          <LiveRegion />
          <button onClick={() => setOpen(false)}>close</button>
          {open && (
            <div role="dialog" aria-modal="true" aria-label="Player">
              <LiveRegion />
            </div>
          )}
        </>
      );
    }
    const view = render(<App />);
    act(() => announce("Edited clip saved"));
    const [outside, inside] = regions();
    expect(inside.closest("[role=dialog]")).not.toBeNull();
    expect(inside).toHaveTextContent("Edited clip saved");
    expect(outside).toHaveTextContent("");
    // Once the dialog has gone the old message is not said again by the app's region.
    act(() => view.getByText("close").click());
    expect(regions()).toHaveLength(1);
    expect(regions()[0]).toHaveTextContent("");
    act(() => announce("Clip replaced"));
    expect(regions()[0]).toHaveTextContent("Clip replaced");
  });

  it("says the same words again as new content", () => {
    render(<LiveRegion />);
    act(() => announce("Clip replaced"));
    const first = regions()[0].firstElementChild;
    act(() => announce("Clip replaced"));
    expect(regions()[0]).toHaveTextContent("Clip replaced");
    expect(regions()[0].firstElementChild).not.toBe(first);
  });
});
