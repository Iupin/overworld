import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { AudioDevice, Settings } from "../types";

vi.mock("../api", () => ({
  pickFolder: vi.fn(),
  listMicrophones: vi.fn(),
  completeSetup: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));
vi.mock("../lib/ffmpeg", async (real) => ({
  ...(await real<typeof import("../lib/ffmpeg")>()),
  downloadFfmpeg: vi.fn(),
  cancelFfmpeg: vi.fn(),
  pickCustomFfmpeg: vi.fn(),
  useManagedFfmpeg: vi.fn(),
}));

import { completeSetup, listMicrophones, pickFolder } from "../api";
import { MANAGED, ffmpegStatus } from "../components/Ffmpeg.fixtures";
import { cancelFfmpeg, downloadFfmpeg, pickCustomFfmpeg, type FfmpegStatus } from "../lib/ffmpeg";
import Setup from "./Setup";

const mics: AudioDevice[] = [
  { id: "{mic-usb}", name: "USB Headset", isDefault: false },
  { id: "{mic-array}", name: "Microphone Array", isDefault: true },
];

const finished = { setupComplete: true } as Settings;

/** Setup past its FFmpeg step (FFmpeg is there). */
function renderDetails(onComplete: (s: Settings) => void) {
  render(<Setup onComplete={onComplete} ffmpeg={ffmpegStatus(MANAGED)} />);
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
}

async function chooseFolder(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "Browse" }));
  await screen.findByText("D:\\Clips");
}

describe("Setup", () => {
  beforeEach(() => {
    vi.mocked(pickFolder).mockReset().mockResolvedValue("D:\\Clips");
    vi.mocked(listMicrophones).mockReset().mockResolvedValue(mics);
    vi.mocked(completeSetup).mockReset().mockResolvedValue(finished);
    vi.mocked(downloadFfmpeg).mockReset().mockResolvedValue(ffmpegStatus(null));
  });

  it("has the four inputs with their defaults", async () => {
    renderDetails(() => {});
    expect(screen.getByRole("button", { name: "Browse" })).toBeInTheDocument();
    expect(screen.getByLabelText("Save hotkey")).toHaveValue("Ctrl+Shift+F8");
    expect(screen.getByLabelText("Clip length (seconds)")).toHaveValue(30);
    expect(await screen.findByLabelText("Microphone")).toHaveValue("{mic-array}");
  });

  it("keeps Finish disabled until a folder is chosen", async () => {
    const user = userEvent.setup();
    renderDetails(() => {});
    await screen.findByRole("option", { name: "Microphone Array" });
    expect(screen.getByRole("button", { name: "Finish" })).toBeDisabled();

    await chooseFolder(user);
    expect(screen.getByRole("button", { name: "Finish" })).toBeEnabled();
  });

  it("calls pickFolder when Browse is clicked", async () => {
    const user = userEvent.setup();
    renderDetails(() => {});
    await user.click(screen.getByRole("button", { name: "Browse" }));
    expect(pickFolder).toHaveBeenCalledTimes(1);
  });

  it("stays without a folder when the picker is cancelled", async () => {
    vi.mocked(pickFolder).mockResolvedValue(null);
    const user = userEvent.setup();
    renderDetails(() => {});
    await screen.findByRole("option", { name: "Microphone Array" });
    await user.click(screen.getByRole("button", { name: "Browse" }));
    expect(screen.getByRole("button", { name: "Finish" })).toBeDisabled();
  });

  it("lists the microphones plus No microphone, with the default pre-selected", async () => {
    renderDetails(() => {});
    await screen.findByRole("option", { name: "Microphone Array" });
    const names = screen.getAllByRole("option").map((o) => o.textContent);
    expect(names).toEqual(["USB Headset", "Microphone Array", "No microphone"]);
    expect(screen.getByLabelText("Microphone")).toHaveValue("{mic-array}");
  });

  it("finishes with the defaults and the default microphone", async () => {
    const onComplete = vi.fn();
    const user = userEvent.setup();
    renderDetails(onComplete);
    await screen.findByRole("option", { name: "Microphone Array" });
    await chooseFolder(user);
    await user.click(screen.getByRole("button", { name: "Finish" }));

    expect(completeSetup).toHaveBeenCalledWith("D:\\Clips", "Ctrl+Shift+F8", 30, "{mic-array}");
    expect(onComplete).toHaveBeenCalledWith(finished);
  });

  it("finishes with null when No microphone is chosen", async () => {
    const user = userEvent.setup();
    renderDetails(() => {});
    await screen.findByRole("option", { name: "Microphone Array" });
    await user.selectOptions(screen.getByLabelText("Microphone"), "No microphone");
    await chooseFolder(user);
    await user.click(screen.getByRole("button", { name: "Finish" }));

    expect(completeSetup).toHaveBeenCalledWith("D:\\Clips", "Ctrl+Shift+F8", 30, null);
  });

  it("shows an error from completeSetup", async () => {
    vi.mocked(completeSetup).mockRejectedValue({ kind: "io", message: "Folder is not writable" });
    const onComplete = vi.fn();
    const user = userEvent.setup();
    renderDetails(onComplete);
    await screen.findByRole("option", { name: "Microphone Array" });
    await chooseFolder(user);
    await user.click(screen.getByRole("button", { name: "Finish" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Folder is not writable");
    expect(onComplete).not.toHaveBeenCalled();
  });

  it("falls back to No microphone when the list cannot be loaded", async () => {
    vi.mocked(listMicrophones).mockRejectedValue("invoke failed");
    renderDetails(() => {});
    expect(await screen.findByRole("alert")).toHaveTextContent("invoke failed");
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["No microphone"]);
  });

  it("disables Finish when the clip length is outside 15 to 300 seconds", async () => {
    const user = userEvent.setup();
    renderDetails(() => {});
    await screen.findByRole("option", { name: "Microphone Array" });
    await chooseFolder(user);
    const length = screen.getByLabelText("Clip length (seconds)");

    await user.clear(length);
    await user.type(length, "10");
    expect(screen.getByRole("button", { name: "Finish" })).toBeDisabled();

    await user.clear(length);
    await user.type(length, "60");
    expect(screen.getByRole("button", { name: "Finish" })).toBeEnabled();
  });
});

describe("Setup's FFmpeg step", () => {
  beforeEach(() => {
    vi.mocked(listMicrophones).mockReset().mockResolvedValue(mics);
    vi.mocked(downloadFfmpeg).mockReset().mockResolvedValue(ffmpegStatus(null));
    vi.mocked(cancelFfmpeg).mockReset().mockResolvedValue(undefined);
    vi.mocked(pickCustomFfmpeg).mockReset().mockResolvedValue(null);
  });

  const downloading: FfmpegStatus = ffmpegStatus(null, {
    state: "downloading",
    downloaded: 42_000_000,
    total: 178_485_182,
    bytesPerSec: 8_300_000,
    etaSecs: 16,
    fallback: false,
  });

  it("explains FFmpeg and starts the download by itself", async () => {
    render(<Setup onComplete={() => {}} ffmpeg={ffmpegStatus(null)} />);
    expect(screen.getByText("Step 1 of 2: FFmpeg")).toBeInTheDocument();
    const explainer = screen.getByText(/separate open-source program/);
    expect(explainer).toHaveTextContent("published under the LGPL by the FFmpeg project");
    expect(explainer).toHaveTextContent("github.com/FFmpeg-Builds/FFmpeg-Builds");
    expect(explainer).toHaveTextContent("about 178 MB");
    expect(explainer).toHaveTextContent("needs for recording and editing");
    expect(screen.getByRole("link", { name: "FFmpeg project" })).toHaveAttribute("href", "https://ffmpeg.org/");
    expect(downloadFfmpeg).toHaveBeenCalledTimes(1);
  });

  it("does not start a download when one runs or FFmpeg is there", () => {
    const { rerender } = render(<Setup onComplete={() => {}} ffmpeg={downloading} />);
    rerender(<Setup onComplete={() => {}} ffmpeg={ffmpegStatus(MANAGED)} />);
    expect(downloadFfmpeg).not.toHaveBeenCalled();
  });

  it("shows the progress with bytes, percent, speed and time left, and Cancel", async () => {
    const user = userEvent.setup();
    render(<Setup onComplete={() => {}} ffmpeg={downloading} />);
    expect(screen.getByText("42 MB of 178 MB · 23% · 8.3 MB/s · about 16 s left")).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "FFmpeg download" })).toHaveAttribute("aria-valuenow", "23");
    expect(screen.getByText(/the download continues in the background/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(cancelFfmpeg).toHaveBeenCalledTimes(1);
  });

  it("after a failure offers Retry and Use my own, and lists what is missing", async () => {
    const user = userEvent.setup();
    const failed = ffmpegStatus(null, {
      state: "failed",
      message: "The downloaded FFmpeg lacks parts Overworld needs, so it was not installed.",
      missing: ["encoder aac", "filter zoompan"],
    });
    render(<Setup onComplete={() => {}} ffmpeg={failed} />);
    expect(downloadFfmpeg).not.toHaveBeenCalled();
    expect(screen.getByText(/lacks parts Overworld needs/)).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Missing from that FFmpeg" })).toHaveTextContent("encoder aacfilter zoompan");
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(downloadFfmpeg).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Use my own ffmpeg.exe…" }));
    expect(pickCustomFfmpeg).toHaveBeenCalledTimes(1);
  });

  it("shows an error from Use my own", async () => {
    vi.mocked(pickCustomFfmpeg).mockRejectedValue({ kind: "ffmpeg", message: "D:\\x.exe cannot be used: not ffmpeg." });
    const user = userEvent.setup();
    render(<Setup onComplete={() => {}} ffmpeg={ffmpegStatus(null, { state: "failed", message: "x", missing: [] })} />);
    await user.click(screen.getByRole("button", { name: "Use my own ffmpeg.exe…" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("cannot be used: not ffmpeg.");
  });

  it("can be finished later, saying recording is off", async () => {
    render(<Setup onComplete={() => {}} ffmpeg={ffmpegStatus(null, { state: "failed", message: "x", missing: [] })} />);
    expect(screen.getByText(/recording is off/)).toBeInTheDocument();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Finish later" })));
    expect(screen.getByText("Step 2 of 2: your clips")).toBeInTheDocument();
  });

  it("continues once FFmpeg is there", () => {
    render(<Setup onComplete={() => {}} ffmpeg={ffmpegStatus(MANAGED)} />);
    expect(screen.getByText(`FFmpeg ${MANAGED.version} is ready.`)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Finish later" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(screen.getByRole("button", { name: "Browse" })).toBeInTheDocument();
  });
});
