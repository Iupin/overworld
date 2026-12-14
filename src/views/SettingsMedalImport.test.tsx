// The Storage section's "Import from Medal…" entry (the dialog itself: MedalImport.test.tsx).
import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import type { Settings as AppSettings } from "../types";

vi.mock("../api", () => ({
  updateSettings: vi.fn(),
  suspendHotkey: vi.fn(async () => {}),
  resumeHotkey: vi.fn(async () => {}),
  moveClipsDir: vi.fn(),
  pickFolder: vi.fn(),
  listMicrophones: vi.fn(async () => []),
  listAudioApps: vi.fn(async () => []),
  getAbout: vi.fn(async () => ({ appVersion: "1.0.0", appLicense: "MIT", thirdPartyNotices: "", legacyCapture: false })),
  startMicTest: vi.fn(),
  stopMicTest: vi.fn(),
  previewMicThreshold: vi.fn(async () => {}),
  onMicLevel: vi.fn(async () => () => {}),
  onMicTestEnded: vi.fn(async () => () => {}),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));
vi.mock("../lib/hotkeyStatus", () => ({ useHotkeyStatus: vi.fn(() => ({ problem: null, screenshotProblem: null })) }));
vi.mock("../components/MedalImport", () => ({
  default: ({ onClose }: { onClose: () => void }) => (
    <div role="dialog" aria-label="Import from Medal">
      <button type="button" onClick={onClose}>
        Close
      </button>
    </div>
  ),
}));

import Settings from "./Settings";

const base: AppSettings = {
  setupComplete: true,
  clipsDir: "D:\\Clips",
  hotkey: "Alt+F10",
  clipSeconds: 30,
  maxHeight: 1440,
  fps: 60,
  bitrate: "medium",
  autostart: true,
  manualGames: [],
  ignoredExes: [],
  forceLegacyCapture: false,
  audio: { microphone: null, micVolume: 100, allowedApps: [] },
};

describe("Settings: Import from Medal", () => {
  it("opens the import dialog from the Storage section and closes it", () => {
    render(<Settings settings={base} onChange={() => {}} initialSection="storage" />);
    fireEvent.click(screen.getByRole("button", { name: "Import from Medal…" }));
    expect(screen.getByRole("dialog", { name: "Import from Medal" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("dialog", { name: "Import from Medal" })).not.toBeInTheDocument();
  });

  it("is unavailable until there is a clips folder", () => {
    render(<Settings settings={{ ...base, clipsDir: null }} onChange={() => {}} initialSection="storage" />);
    expect(screen.getByRole("button", { name: "Import from Medal…" })).toBeDisabled();
  });
});
