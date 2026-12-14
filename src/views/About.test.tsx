import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import type { About as AboutInfo } from "../types";

vi.mock("../api", () => ({ getAbout: vi.fn() }));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));
vi.mock("../lib/updates", () => ({ whatsNewCurrent: vi.fn() }));

import { getAbout } from "../api";
import { open } from "@tauri-apps/plugin-shell";
import About from "./About";
import { whatsNewCurrent } from "../lib/updates";
import userEvent from "@testing-library/user-event";

const info: AboutInfo = {
  appVersion: "1.0.0",
  ffmpegVersion: "9.0.1",
  ffmpegLicense: "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 2.1, February 1999",
  ffmpegSourceUrl: "https://ffmpeg.org/releases/ffmpeg-9.0.1.tar.xz",
  appLicense: "MIT License\n\nCopyright (c) 2026 Iupin",
  thirdPartyNotices: "Third-party notices for Overworld\n\nnnnoiseless 0.5.2 (Rust crate): BSD-3-Clause",
  legacyCapture: false,
};

describe("About", () => {
  beforeEach(() => {
    vi.mocked(getAbout).mockReset().mockResolvedValue(info);
  });

  it("shows the app and ffmpeg versions", async () => {
    render(<About />);
    expect(screen.getByRole("heading", { name: "About" })).toBeInTheDocument();
    expect(await screen.findByText("1.0.0")).toBeInTheDocument();
    expect(screen.getByText("9.0.1")).toBeInTheDocument();
  });

  it("shows Overworld's own MIT licence", async () => {
    render(<About />);
    const section = await screen.findByRole("region", { name: "Overworld licence" });
    expect(section).toHaveTextContent("MIT License");
    expect(section).toHaveTextContent("Copyright (c) 2026 Iupin");
  });

  it("shows the third-party notices on demand", async () => {
    const user = userEvent.setup();
    render(<About />);
    const section = await screen.findByRole("region", { name: "Third-party notices" });
    expect(section).not.toHaveTextContent("nnnoiseless 0.5.2");
    const toggle = screen.getByRole("button", { name: "Show notices" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    await user.click(toggle);
    expect(section).toHaveTextContent("nnnoiseless 0.5.2 (Rust crate): BSD-3-Clause");
    await user.click(screen.getByRole("button", { name: "Hide notices" }));
    expect(section).not.toHaveTextContent("nnnoiseless 0.5.2");
  });

  it("renders the ffmpeg licence and the source link", async () => {
    render(<About />);
    expect(await screen.findByText(/GNU LESSER GENERAL PUBLIC LICENSE/)).toHaveTextContent(
      "Version 2.1, February 1999",
    );
    const link = screen.getByRole("link", { name: info.ffmpegSourceUrl });
    expect(link).toHaveAttribute("href", info.ffmpegSourceUrl);
  });

  it("opens the source link in the browser, not the app window", async () => {
    render(<About />);
    const link = await screen.findByRole("link", { name: info.ffmpegSourceUrl });
    vi.mocked(open).mockReset().mockResolvedValue(undefined);
    const notCancelled = fireEvent.click(link);
    expect(notCancelled).toBe(false);
    expect(open).toHaveBeenCalledWith(info.ffmpegSourceUrl);
  });

  it("carries the privacy note", async () => {
    render(<About />);
    await screen.findByText("1.0.0");
    expect(screen.getByText(/only network traffic is artwork lookups/)).toHaveTextContent(
      /update checks/,
    );
    expect(screen.getByText(/No accounts, no telemetry\./)).toBeInTheDocument();
  });

  it("shows an error when the information cannot be loaded", async () => {
    vi.mocked(getAbout).mockRejectedValue({ kind: "io", message: "ffmpeg is missing" });
    render(<About />);
    expect(await screen.findByRole("alert")).toHaveTextContent("ffmpeg is missing");
  });

  it("shows What's new for this version on demand", async () => {
    vi.mocked(whatsNewCurrent).mockReset().mockResolvedValue({ version: "1.0.0", notes: "## Recording\n- One key" });
    const user = userEvent.setup();
    render(<About />);
    await user.click(await screen.findByRole("button", { name: "What's new in this version" }));
    const dialog = await screen.findByRole("dialog", { name: "What's new in 1.0.0" });
    expect(dialog).toHaveTextContent("One key");
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("says plainly when the release notes cannot be loaded", async () => {
    vi.mocked(whatsNewCurrent)
      .mockReset()
      .mockRejectedValue({ kind: "network", message: "network error: The release notes could not be loaded." });
    const user = userEvent.setup();
    render(<About />);
    await user.click(await screen.findByRole("button", { name: "What's new in this version" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The release notes could not be loaded.");
  });
});
