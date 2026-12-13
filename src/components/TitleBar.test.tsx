import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const win = {
  minimize: vi.fn(),
  toggleMaximize: vi.fn(),
  close: vi.fn(),
  isMaximized: vi.fn(),
  onResized: vi.fn(),
};
let resized: () => void;
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => win }));

import TitleBar from "./TitleBar";

describe("TitleBar", () => {
  beforeEach(() => {
    win.minimize.mockReset().mockResolvedValue(undefined);
    win.toggleMaximize.mockReset().mockResolvedValue(undefined);
    win.close.mockReset().mockResolvedValue(undefined);
    win.isMaximized.mockReset().mockResolvedValue(false);
    win.onResized.mockReset().mockImplementation(async (h: () => void) => {
      resized = h;
      return () => {};
    });
  });

  it("is a drag region with the app's name", () => {
    render(<TitleBar />);
    const bar = screen.getByRole("banner");
    expect(bar).toHaveAttribute("data-tauri-drag-region", "deep");
    expect(bar).toHaveTextContent("Overworld");
  });

  it("minimises, maximises and closes the window through the window API", async () => {
    const user = userEvent.setup();
    render(<TitleBar />);
    await user.click(screen.getByRole("button", { name: "Minimise window" }));
    expect(win.minimize).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Maximise window" }));
    expect(win.toggleMaximize).toHaveBeenCalledTimes(1);
    // Close is the normal close request: the app hides to the tray as before.
    await user.click(screen.getByRole("button", { name: "Close window" }));
    expect(win.close).toHaveBeenCalledTimes(1);
  });

  it("offers Restore while the window is maximised", async () => {
    render(<TitleBar />);
    expect(await screen.findByRole("button", { name: "Maximise window" })).toBeInTheDocument();
    win.isMaximized.mockResolvedValue(true);
    await act(async () => resized());
    expect(screen.getByRole("button", { name: "Restore window" })).toHaveAttribute("data-tip", "Restore");
  });

  it("can be operated from the keyboard", async () => {
    const user = userEvent.setup();
    render(<TitleBar />);
    await user.tab();
    expect(screen.getByRole("button", { name: "Minimise window" })).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(win.minimize).toHaveBeenCalledTimes(1);
  });
});
