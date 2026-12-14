import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateInfo, UpdateState } from "../lib/updates";

vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));
vi.mock("../lib/updates", () => ({
  getUpdateState: vi.fn(),
  onUpdateState: vi.fn(),
  checkForUpdate: vi.fn(),
  installUpdate: vi.fn(),
  postponeUpdate: vi.fn(),
}));

import { checkForUpdate, getUpdateState, installUpdate, onUpdateState, postponeUpdate } from "../lib/updates";
import UpdateButton, { UP_TO_DATE_MS } from "./UpdateButton";

const info: UpdateInfo = {
  version: "1.0.1",
  currentVersion: "1.0.0",
  notes: "## Fixed\n- The **big** crash\n\n<script>bad()</script>",
  date: "2026-12-20T10:00:00Z",
  size: 52_428_800,
};

let push: (s: UpdateState) => void = () => {};

function setup(initial: UpdateState = { state: "idle" }) {
  vi.mocked(getUpdateState).mockReset().mockResolvedValue(initial);
  vi.mocked(onUpdateState)
    .mockReset()
    .mockImplementation(async (h) => {
      push = (s) => act(() => h(s));
      return () => {};
    });
  vi.mocked(checkForUpdate).mockReset();
  vi.mocked(installUpdate).mockReset().mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<UpdateButton />);
  return user;
}

describe("UpdateButton", () => {
  beforeEach(() => {
    push = () => {};
  });

  it("checks at once when pressed and confirms up to date briefly", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const user = setup();
      vi.mocked(checkForUpdate).mockResolvedValue({ state: "upToDate", version: "1.0.0" });
      const button = await screen.findByRole("button", { name: "Check for updates" });
      expect(button).toHaveAttribute("data-tone", "muted");
      await user.click(button);
      expect(checkForUpdate).toHaveBeenCalledTimes(1);
      expect(await screen.findByText("You're up to date — version 1.0.0", { selector: ".ow-update-bubble" })).toBeInTheDocument();
      expect(button).toHaveAccessibleName("You're up to date — version 1.0.0");
      await act(async () => {
        vi.advanceTimersByTime(UP_TO_DATE_MS + 10);
      });
      expect(screen.queryByText("You're up to date — version 1.0.0", { selector: ".ow-update-bubble" })).not.toBeInTheDocument();
      expect(button).toHaveAccessibleName("Check for updates (version 1.0.0 is the latest)");
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows a manual check's error plainly", async () => {
    const user = setup();
    vi.mocked(checkForUpdate).mockResolvedValue({ state: "error", message: "Could not reach GitHub.", info: null });
    await user.click(await screen.findByRole("button", { name: "Check for updates" }));
    const button = await screen.findByRole("button", { name: /Update check failed: Could not reach GitHub/ });
    expect(button).toHaveAttribute("data-tone", "error");
  });

  it("stands out when an update is found and opens a panel with the notes", async () => {
    const user = setup();
    const button = await screen.findByRole("button", { name: "Check for updates" });
    push({ state: "available", info });
    expect(button).toHaveAccessibleName("Update available: Overworld 1.0.1");
    expect(button).toHaveAttribute("data-tone", "accent");
    expect(button).toHaveAttribute("data-attention");
    expect(button).toHaveAttribute("aria-expanded", "false");
    await user.click(button);
    expect(checkForUpdate).not.toHaveBeenCalled();
    const panel = screen.getByRole("dialog", { name: "Overworld 1.0.1 is available" });
    expect(button).toHaveAttribute("aria-expanded", "true");
    expect(within(panel).getByText("You have 1.0.0 · Released 20 Dec 2026 · 50 MB")).toBeInTheDocument();
    expect(within(panel).getByRole("heading", { name: "Fixed" })).toBeInTheDocument();
    expect(panel.querySelector("strong")).toHaveTextContent("big");
    expect(panel.querySelector("script")).toBeNull();
    // Not on "Update now": a double Enter must not start the update.
    expect(within(panel).getByRole("button", { name: "Update now" })).not.toHaveFocus();
    expect(within(panel).getByRole("button", { name: "Later" })).toHaveFocus();
  });

  it("Update now starts the download; progress shows on the button and in the panel", async () => {
    const user = setup({ state: "available", info });
    const button = await screen.findByRole("button", { name: "Update available: Overworld 1.0.1" });
    await user.click(button);
    await user.click(screen.getByRole("button", { name: "Update now" }));
    expect(installUpdate).toHaveBeenCalledTimes(1);
    push({ state: "downloading", info, downloaded: 13_107_200, total: 52_428_800 });
    expect(button).toHaveAccessibleName("Downloading Overworld 1.0.1: 25%");
    const panel = screen.getByRole("dialog", { name: "Downloading Overworld 1.0.1" });
    expect(within(panel).getByRole("progressbar", { name: "Download" })).toHaveAttribute("aria-valuenow", "25");
    expect(within(panel).getByText("13 MB of 50 MB")).toBeInTheDocument();
  });

  it("Later closes the panel and stops the attention animation; the dot stays", async () => {
    const user = setup({ state: "available", info });
    const button = await screen.findByRole("button", { name: "Update available: Overworld 1.0.1" });
    await user.click(button);
    await user.click(screen.getByRole("button", { name: "Later" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(button).not.toHaveAttribute("data-attention");
    expect(button.querySelector(".ow-update-dot")).not.toBeNull();
    expect(button).toHaveFocus();
    expect(installUpdate).not.toHaveBeenCalled();
  });

  it("Escape closes the panel and returns focus to the button", async () => {
    const user = setup({ state: "available", info });
    const button = await screen.findByRole("button", { name: "Update available: Overworld 1.0.1" });
    button.focus();
    await user.keyboard("{Enter}");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(button).toHaveFocus();
  });

  it("says why it waits and a press tries the install again", async () => {
    const user = setup({ state: "waiting", info, reason: "recording", message: "Will install when recording stops" });
    const button = await screen.findByRole("button", {
      name: "Overworld 1.0.1 is ready. Will install when recording stops",
    });
    await user.click(button);
    expect(installUpdate).toHaveBeenCalledTimes(1);
    const panel = screen.getByRole("dialog", { name: "Overworld 1.0.1 is ready to install" });
    expect(within(panel).getByText("Will install when recording stops")).toBeInTheDocument();
  });

  it("Later while waiting really puts the install off: the button offers the update again", async () => {
    const user = setup({ state: "waiting", info, reason: "recording", message: "Will install when recording stops" });
    vi.mocked(postponeUpdate).mockReset().mockResolvedValue({ state: "available", info });
    const button = await screen.findByRole("button", {
      name: "Overworld 1.0.1 is ready. Will install when recording stops",
    });
    await user.click(button);
    vi.mocked(installUpdate).mockClear();
    await user.click(screen.getByRole("button", { name: "Later" }));
    expect(postponeUpdate).toHaveBeenCalledTimes(1);
    expect(installUpdate).not.toHaveBeenCalled();
    expect(await screen.findByRole("button", { name: "Update available: Overworld 1.0.1" })).toBeInTheDocument();
    // Put off: no attention animation.
    expect(screen.getByRole("button", { name: "Update available: Overworld 1.0.1" })).not.toHaveAttribute("data-attention");
  });

  it("does nothing while checking or installing", async () => {
    const user = setup({ state: "checking" });
    const button = await screen.findByRole("button", { name: "Checking for updates…" });
    await user.click(button);
    expect(checkForUpdate).not.toHaveBeenCalled();
    push({ state: "installing", info });
    expect(button).toHaveAccessibleName("Installing Overworld 1.0.1. Overworld will restart");
    expect(installUpdate).not.toHaveBeenCalled();
  });

  it("offers Retry after a failed download", async () => {
    const user = setup({ state: "error", message: "The downloaded update did not pass its signature check.", info });
    await user.click(await screen.findByRole("button", { name: /Update failed/ }));
    const panel = screen.getByRole("dialog", { name: "The update failed" });
    await user.click(within(panel).getByRole("button", { name: "Retry" }));
    expect(installUpdate).toHaveBeenCalledTimes(1);
  });
});
