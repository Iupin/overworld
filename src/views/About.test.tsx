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
import { FfmpegProvider } from "../components/Ffmpeg";
import { CUSTOM, MANAGED, ffmpegStatus } from "../components/Ffmpeg.fixtures";
import type { FfmpegStatus } from "../lib/ffmpeg";

function renderWith(status: FfmpegStatus | null) {
  return render(
    <FfmpegProvider status={status} openDialog={() => {}}>
      <About />
    </FfmpegProvider>,
  );
}

const info: AboutInfo = {
  appVersion: "1.0.0",
  appLicense: "MIT License\n\nCopyright (c) 2026 Iupin",
  thirdPartyNotices: "Third-party notices for Overworld\n\nnnnoiseless 0.5.2 (Rust crate): BSD-3-Clause",
  legacyCapture: false,
};

describe("About", () => {
  beforeEach(() => {
    vi.mocked(getAbout).mockReset().mockResolvedValue(info);
  });

  it("shows the app version", async () => {
    render(<About />);
    expect(screen.getByRole("heading", { name: "About" })).toBeInTheDocument();
    expect(await screen.findByText("1.0.0")).toBeInTheDocument();
  });

  it("shows the downloaded FFmpeg: version, source, path, where from, and that it is not part of Overworld", async () => {
    renderWith(ffmpegStatus(MANAGED));
    const section = await screen.findByRole("region", { name: "FFmpeg" });
    expect(section).toHaveTextContent(MANAGED.version);
    expect(section).toHaveTextContent("Standard download");
    expect(section).toHaveTextContent(MANAGED.path);
    expect(section).toHaveTextContent(
      "FFmpeg is licensed under the GNU Lesser General Public License (LGPL) version 3 by its authors and is not part of Overworld.",
    );
    expect(screen.getByRole("link", { name: MANAGED.sourceUrl! })).toHaveAttribute("href", MANAGED.sourceUrl);
    expect(screen.getByRole("link", { name: "https://ffmpeg.org/" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "https://github.com/FFmpeg-Builds/FFmpeg-Builds" })).toBeInTheDocument();
    expect(section).not.toHaveTextContent(/bundled/i);
  });

  it("marks an untested newer build, the user's own file, and a missing FFmpeg", async () => {
    const { unmount } = renderWith(ffmpegStatus({ ...MANAGED, tested: false }));
    expect(await screen.findByRole("region", { name: "FFmpeg" })).toHaveTextContent("Standard download (untested newer build)");
    unmount();
    const own = renderWith(ffmpegStatus(CUSTOM));
    const section = await screen.findByRole("region", { name: "FFmpeg" });
    expect(section).toHaveTextContent("Your own file");
    expect(section).toHaveTextContent(CUSTOM.path);
    expect(section).not.toHaveTextContent("Downloaded from");
    own.unmount();
    renderWith(ffmpegStatus(null));
    expect(await screen.findByRole("region", { name: "FFmpeg" })).toHaveTextContent("Not installed");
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

  it("opens FFmpeg's links in the browser, not the app window", async () => {
    renderWith(ffmpegStatus(MANAGED));
    const link = await screen.findByRole("link", { name: "https://ffmpeg.org/" });
    vi.mocked(open).mockReset().mockResolvedValue(undefined);
    const notCancelled = fireEvent.click(link);
    expect(notCancelled).toBe(false);
    expect(open).toHaveBeenCalledWith("https://ffmpeg.org/");
  });

  it("carries the privacy note", async () => {
    render(<About />);
    await screen.findByText("1.0.0");
    const note = screen.getByText(/contacts the internet only for/);
    expect(note).toHaveTextContent(/update checks and release notes from GitHub \(shortly after start, every 6 hours/);
    expect(note).toHaveTextContent(/when the window is shown after a long time/);
    expect(note).toHaveTextContent(/one-time FFmpeg download from GitHub/);
    // It also starts by itself: in first-run setup, and in the one-time dialog of an
    // existing install.
    expect(note).toHaveTextContent(/FFmpeg download from GitHub \(it starts by itself in first-run setup/);
    expect(note).not.toHaveTextContent(/again only when you press Download or Retry/);
    expect(note).toHaveTextContent(/No accounts, no telemetry\./);
  });

  it("shows an error when the information cannot be loaded", async () => {
    vi.mocked(getAbout).mockRejectedValue({ kind: "io", message: "notices unreadable" });
    render(<About />);
    expect(await screen.findByRole("alert")).toHaveTextContent("notices unreadable");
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
