import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { MicLevel, MicTestEnded } from "../types";

const handlers: { level?: (l: MicLevel) => void; ended?: (e: MicTestEnded) => void } = {};

vi.mock("../api", () => ({
  startMicTest: vi.fn(),
  stopMicTest: vi.fn(),
  previewMicThreshold: vi.fn(),
  onMicLevel: vi.fn(async (h: (l: MicLevel) => void) => {
    handlers.level = h;
    return () => {
      if (handlers.level === h) handlers.level = undefined;
    };
  }),
  onMicTestEnded: vi.fn(async (h: (e: MicTestEnded) => void) => {
    handlers.ended = h;
    return () => {
      if (handlers.ended === h) handlers.ended = undefined;
    };
  }),
}));

import { previewMicThreshold, startMicTest, stopMicTest } from "../api";
import { resetWindowShown, setWindowShown } from "../lib/visibility";
import MicTest, { METER_MIN_DB } from "./MicTest";

const level = (over: Partial<MicLevel> = {}): MicLevel => ({
  id: 4,
  db: -23.4,
  peakDb: -12,
  gateOpen: true,
  playback: true,
  ...over,
});

async function emitLevel(l: MicLevel) {
  await act(async () => handlers.level?.(l));
}

async function startTest(user = userEvent.setup()) {
  await user.click(screen.getByRole("button", { name: "Test microphone" }));
  await screen.findByRole("button", { name: "Stop test" });
  return user;
}

describe("MicTest", () => {
  beforeEach(() => {
    vi.mocked(startMicTest).mockReset().mockResolvedValue(4);
    vi.mocked(stopMicTest).mockReset().mockResolvedValue(undefined);
    vi.mocked(previewMicThreshold).mockReset().mockResolvedValue(undefined);
  });
  afterEach(() => resetWindowShown());

  it("is idle at first and disabled without a microphone", () => {
    const { rerender } = render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    expect(screen.getByRole("button", { name: "Test microphone" })).toBeEnabled();
    expect(screen.queryByRole("meter")).toBeNull();
    expect(screen.queryByText(/headphones/i)).toBeNull();
    rerender(<MicTest disabled gateEnabled={false} thresholdDb={-45} />);
    expect(screen.getByRole("button", { name: "Test microphone" })).toBeDisabled();
  });

  it("starts, shows the headphones note and a live meter in dB, and stops", async () => {
    render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    const user = await startTest();
    expect(startMicTest).toHaveBeenCalledTimes(1);
    expect(screen.getByText("Use headphones to avoid feedback.")).toBeInTheDocument();
    const meter = screen.getByRole("meter", { name: "Microphone level" });
    expect(meter).toHaveAttribute("aria-valuemin", String(METER_MIN_DB));
    expect(meter).toHaveAttribute("aria-valuemax", "0");

    await emitLevel(level());
    expect(meter).toHaveAttribute("aria-valuenow", "-23");
    expect(meter).toHaveAttribute("aria-valuetext", "-23 dB");
    expect(screen.getByText("-23 dB")).toBeInTheDocument();
    expect(screen.queryByText(/Gate (open|closed)/)).toBeNull();

    await user.click(screen.getByRole("button", { name: "Stop test" }));
    expect(stopMicTest).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("meter")).toBeNull();
    expect(screen.getByRole("button", { name: "Test microphone" })).toBeInTheDocument();
  });

  it("ignores levels of another test and clamps silence to the bottom of the scale", async () => {
    render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    await startTest();
    await emitLevel(level({ id: 3, db: -5 }));
    const meter = screen.getByRole("meter");
    expect(meter).not.toHaveAttribute("aria-valuenow", "-5");
    await emitLevel(level({ db: -100, peakDb: -100 }));
    expect(meter).toHaveAttribute("aria-valuenow", String(METER_MIN_DB));
    expect(screen.getByText("Silent")).toBeInTheDocument();
  });

  it("shows the gate threshold on the meter and whether the gate is open", async () => {
    const { container, rerender } = render(<MicTest disabled={false} gateEnabled thresholdDb={-35} />);
    await startTest();
    await emitLevel(level({ gateOpen: false, db: -50 }));
    expect(screen.getByText("Gate closed")).toBeInTheDocument();
    expect(screen.getByRole("meter")).toHaveAttribute("aria-valuetext", "-50 dB, gate closed");
    const marker = container.querySelector(".ow-meter-threshold") as HTMLElement;
    expect(marker).not.toBeNull();
    // -35 dB on a -70..0 scale is halfway.
    expect(marker.style.left).toBe("50%");
    await emitLevel(level({ gateOpen: true, db: -20 }));
    expect(screen.getByText("Gate open")).toBeInTheDocument();
    rerender(<MicTest disabled={false} gateEnabled thresholdDb={-14} />);
    expect(marker.style.left).toBe("80%");
  });

  it("shows a start error inline and returns to idle", async () => {
    vi.mocked(startMicTest).mockRejectedValue({ kind: "micTest", message: "The microphone is not connected." });
    const user = userEvent.setup();
    render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    await user.click(screen.getByRole("button", { name: "Test microphone" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The microphone is not connected.");
    expect(screen.getByRole("button", { name: "Test microphone" })).toBeInTheDocument();
    expect(screen.queryByRole("meter")).toBeNull();
  });

  it("shows why the test ended: a device error or the two-minute limit", async () => {
    render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    const user = await startTest();
    await act(async () =>
      handlers.ended?.({ id: 4, reason: "error", message: "The microphone was disconnected or stopped working." }),
    );
    expect(screen.getByRole("alert")).toHaveTextContent("The microphone was disconnected or stopped working.");
    expect(screen.queryByRole("meter")).toBeNull();

    await startTest(user);
    expect(screen.queryByRole("alert")).toBeNull();
    await act(async () => handlers.ended?.({ id: 4, reason: "timeout", message: null }));
    expect(screen.getByText("The test stopped after 2 minutes.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Test microphone" })).toBeInTheDocument();
  });

  it("an end event of an earlier test does not stop the current one", async () => {
    render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    await startTest();
    await act(async () => handlers.ended?.({ id: 2, reason: "stopped", message: null }));
    expect(screen.getByRole("meter")).toBeInTheDocument();
  });

  it("stops when it unmounts (leaving the Audio section or Settings)", async () => {
    const { unmount } = render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    await startTest();
    unmount();
    expect(stopMicTest).toHaveBeenCalledTimes(1);
  });

  it("stops when the window is hidden or minimised", async () => {
    render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    await startTest();
    await act(async () => setWindowShown(false));
    expect(stopMicTest).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Test microphone" })).toBeInTheDocument();
  });

  it("stops a test that finishes starting after it was cancelled", async () => {
    let resolve: (id: number) => void = () => {};
    vi.mocked(startMicTest).mockReturnValue(new Promise((r) => (resolve = r)));
    const user = userEvent.setup();
    const { unmount } = render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    await user.click(screen.getByRole("button", { name: "Test microphone" }));
    unmount();
    await act(async () => resolve(9));
    expect(stopMicTest).toHaveBeenCalled();
  });

  it("says so when playback is muted because a recording could capture it", async () => {
    render(<MicTest disabled={false} gateEnabled={false} thresholdDb={-45} />);
    await startTest();
    await emitLevel(level({ playback: false }));
    expect(screen.getByText(/Playback is muted while a recording could capture it/)).toBeInTheDocument();
    expect(screen.getByText(/an application that started Overworld/)).toBeInTheDocument();
  });

  it("tries a dragged threshold in the running test, and nothing while idle or with the gate off", async () => {
    const { rerender } = render(<MicTest disabled={false} gateEnabled thresholdDb={-45} />);
    rerender(<MicTest disabled={false} gateEnabled thresholdDb={-40} />);
    expect(previewMicThreshold).not.toHaveBeenCalled();
    await startTest();
    rerender(<MicTest disabled={false} gateEnabled thresholdDb={-30} />);
    expect(previewMicThreshold).toHaveBeenLastCalledWith(-30);
    rerender(<MicTest disabled={false} gateEnabled={false} thresholdDb={-20} />);
    expect(previewMicThreshold).not.toHaveBeenCalledWith(-20);
  });
});
