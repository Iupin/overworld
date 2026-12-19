import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import Toasts, { SAVED_TOAST_MS, type ScreenshotToast } from "./Toasts";

function renderShot(screenshot: ScreenshotToast | null) {
  const onScreenshotExpired = vi.fn();
  const onShowScreenshot = vi.fn();
  const onOpenScreenshot = vi.fn();
  const utils = render(
    <Toasts
      saved={null}
      onSavedExpired={() => {}}
      saveError={null}
      onDismissSaveError={() => {}}
      screenshot={screenshot}
      onScreenshotExpired={onScreenshotExpired}
      onShowScreenshot={onShowScreenshot}
      onOpenScreenshot={onOpenScreenshot}
    />,
  );
  return { ...utils, onScreenshotExpired, onShowScreenshot, onOpenScreenshot };
}

describe("Toasts: screenshots", () => {
  afterEach(() => vi.useRealTimers());

  it("a saved screenshot offers Show in folder and goes away by itself", () => {
    vi.useFakeTimers();
    const path = "D:\\Clips\\Lantern Deep\\Screenshots\\Lantern Deep 2026-12-14 20-01-02.png";
    const { onScreenshotExpired, onShowScreenshot } = renderShot({ id: 3, kind: "saved", path, gameName: "Lantern Deep" });
    const toast = screen.getByText("Screenshot saved").closest(".ow-toast") as HTMLElement;
    expect(toast).toHaveAttribute("role", "status");
    expect(toast).toHaveTextContent("Lantern Deep");
    fireEvent.click(screen.getByRole("button", { name: "Show in folder" }));
    expect(onShowScreenshot).toHaveBeenCalledWith(path);
    act(() => {
      vi.advanceTimersByTime(SAVED_TOAST_MS);
    });
    expect(onScreenshotExpired).toHaveBeenCalledWith(3);
  });

  it("a saved screenshot offers Open, which opens it in the library", () => {
    const path = "D:\\Clips\\Lantern Deep\\Screenshots\\Lantern Deep 2026-12-14 20-01-02.png";
    const { onOpenScreenshot } = renderShot({ id: 6, kind: "saved", path, gameName: "Lantern Deep" });
    const buttons = screen.getAllByRole("button").map((b) => b.textContent || b.getAttribute("aria-label"));
    expect(buttons).toEqual(["Open", "Show in folder", "Dismiss"]);
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(onOpenScreenshot).toHaveBeenCalledWith(path, 6);
  });

  it("a saved screenshot can carry a note in place of its game (an Open that could not happen)", () => {
    renderShot({ id: 7, kind: "saved", path: "D:\\x.png", gameName: "Lantern Deep", note: "Close the clip or screenshot that is open, then try again." });
    const toast = screen.getByText("Screenshot saved").closest(".ow-toast") as HTMLElement;
    expect(toast).toHaveTextContent("Close the clip or screenshot that is open, then try again.");
    expect(toast).not.toHaveTextContent("Lantern Deep");
  });

  it("nothing being recorded is a quiet note that goes away by itself", () => {
    vi.useFakeTimers();
    const { onScreenshotExpired } = renderShot({ id: 4, kind: "nothing" });
    const toast = screen.getByText("Nothing is being recorded").closest(".ow-toast") as HTMLElement;
    expect(toast).toHaveAttribute("role", "status");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("button", { name: "Show in folder" })).toBeNull();
    act(() => {
      vi.advanceTimersByTime(SAVED_TOAST_MS);
    });
    expect(onScreenshotExpired).toHaveBeenCalledWith(4);
  });

  it("a failed screenshot stays until dismissed, worded like a failed clip save", () => {
    vi.useFakeTimers();
    const { onScreenshotExpired } = renderShot({
      id: 5,
      kind: "failed",
      message: "Screenshot not saved: the game's window is minimised",
    });
    const toast = screen.getByRole("alert");
    expect(toast).toHaveTextContent("Screenshot not saved");
    expect(toast).toHaveTextContent("the game's window is minimised");
    expect(toast.textContent).not.toContain("Screenshot not saved: ");
    act(() => {
      vi.advanceTimersByTime(SAVED_TOAST_MS * 4);
    });
    expect(onScreenshotExpired).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(onScreenshotExpired).toHaveBeenCalledWith(5);
  });
});
