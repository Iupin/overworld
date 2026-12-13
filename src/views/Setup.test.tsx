import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { AudioDevice, Settings } from "../types";

vi.mock("../api", () => ({
  pickFolder: vi.fn(),
  listMicrophones: vi.fn(),
  completeSetup: vi.fn(),
}));

import { completeSetup, listMicrophones, pickFolder } from "../api";
import Setup from "./Setup";

const mics: AudioDevice[] = [
  { id: "{mic-usb}", name: "USB Headset", isDefault: false },
  { id: "{mic-array}", name: "Microphone Array", isDefault: true },
];

const finished = { setupComplete: true } as Settings;

async function chooseFolder(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "Browse" }));
  await screen.findByText("D:\\Clips");
}

describe("Setup", () => {
  beforeEach(() => {
    vi.mocked(pickFolder).mockReset().mockResolvedValue("D:\\Clips");
    vi.mocked(listMicrophones).mockReset().mockResolvedValue(mics);
    vi.mocked(completeSetup).mockReset().mockResolvedValue(finished);
  });

  it("has the four inputs with their defaults", async () => {
    render(<Setup onComplete={() => {}} />);
    expect(screen.getByRole("button", { name: "Browse" })).toBeInTheDocument();
    expect(screen.getByLabelText("Save hotkey")).toHaveValue("Ctrl+Shift+F8");
    expect(screen.getByLabelText("Clip length (seconds)")).toHaveValue(30);
    expect(await screen.findByLabelText("Microphone")).toHaveValue("{mic-array}");
  });

  it("keeps Finish disabled until a folder is chosen", async () => {
    const user = userEvent.setup();
    render(<Setup onComplete={() => {}} />);
    await screen.findByRole("option", { name: "Microphone Array" });
    expect(screen.getByRole("button", { name: "Finish" })).toBeDisabled();

    await chooseFolder(user);
    expect(screen.getByRole("button", { name: "Finish" })).toBeEnabled();
  });

  it("calls pickFolder when Browse is clicked", async () => {
    const user = userEvent.setup();
    render(<Setup onComplete={() => {}} />);
    await user.click(screen.getByRole("button", { name: "Browse" }));
    expect(pickFolder).toHaveBeenCalledTimes(1);
  });

  it("stays without a folder when the picker is cancelled", async () => {
    vi.mocked(pickFolder).mockResolvedValue(null);
    const user = userEvent.setup();
    render(<Setup onComplete={() => {}} />);
    await screen.findByRole("option", { name: "Microphone Array" });
    await user.click(screen.getByRole("button", { name: "Browse" }));
    expect(screen.getByRole("button", { name: "Finish" })).toBeDisabled();
  });

  it("lists the microphones plus No microphone, with the default pre-selected", async () => {
    render(<Setup onComplete={() => {}} />);
    await screen.findByRole("option", { name: "Microphone Array" });
    const names = screen.getAllByRole("option").map((o) => o.textContent);
    expect(names).toEqual(["USB Headset", "Microphone Array", "No microphone"]);
    expect(screen.getByLabelText("Microphone")).toHaveValue("{mic-array}");
  });

  it("finishes with the defaults and the default microphone", async () => {
    const onComplete = vi.fn();
    const user = userEvent.setup();
    render(<Setup onComplete={onComplete} />);
    await screen.findByRole("option", { name: "Microphone Array" });
    await chooseFolder(user);
    await user.click(screen.getByRole("button", { name: "Finish" }));

    expect(completeSetup).toHaveBeenCalledWith("D:\\Clips", "Ctrl+Shift+F8", 30, "{mic-array}");
    expect(onComplete).toHaveBeenCalledWith(finished);
  });

  it("finishes with null when No microphone is chosen", async () => {
    const user = userEvent.setup();
    render(<Setup onComplete={() => {}} />);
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
    render(<Setup onComplete={onComplete} />);
    await screen.findByRole("option", { name: "Microphone Array" });
    await chooseFolder(user);
    await user.click(screen.getByRole("button", { name: "Finish" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Folder is not writable");
    expect(onComplete).not.toHaveBeenCalled();
  });

  it("falls back to No microphone when the list cannot be loaded", async () => {
    vi.mocked(listMicrophones).mockRejectedValue("invoke failed");
    render(<Setup onComplete={() => {}} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("invoke failed");
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["No microphone"]);
  });

  it("disables Finish when the clip length is outside 15 to 300 seconds", async () => {
    const user = userEvent.setup();
    render(<Setup onComplete={() => {}} />);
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
