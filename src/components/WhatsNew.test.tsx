import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));

import WhatsNew from "./WhatsNew";

const notes = { version: "1.0.1", notes: "## Fixed\n- A crash" };

describe("WhatsNew", () => {
  it("a press on the backdrop does not close it; the button and Escape do", async () => {
    const onClose = vi.fn();
    const user = userEvent.setup();
    const { container } = render(<WhatsNew notes={notes} onClose={onClose} />);
    const scrim = container.querySelector(".ow-whats-new-scrim")!;
    fireEvent.pointerDown(scrim);
    fireEvent.click(scrim);
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "What's new in 1.0.1" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Got it" }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});
