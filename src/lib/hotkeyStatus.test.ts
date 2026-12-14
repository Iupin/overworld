import { describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";

const handlers: ((e: { payload: unknown }) => void)[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => ({ problem: "The save hotkey Mouse4 does not work" })),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_event: string, handler: (e: { payload: unknown }) => void) => {
    handlers.push(handler);
    return () => {};
  }),
}));

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { HOTKEY_STATUS_EVENT, useHotkeyProblem, useHotkeyStatus } from "./hotkeyStatus";

describe("useHotkeyProblem", () => {
  it("reads the status, then follows its events", async () => {
    const { result } = renderHook(() => useHotkeyProblem());
    await act(async () => {});
    expect(invoke).toHaveBeenCalledWith("hotkey_status");
    expect(listen).toHaveBeenCalledWith(HOTKEY_STATUS_EVENT, expect.any(Function));
    expect(result.current).toBe("The save hotkey Mouse4 does not work");
    act(() => handlers.forEach((h) => h({ payload: { problem: null } })));
    expect(result.current).toBeNull();
  });

  it("follows the screenshot hotkey's problem too", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ problem: null, screenshotProblem: "The screenshot hotkey Mouse5 does not work" });
    const { result } = renderHook(() => useHotkeyStatus());
    await act(async () => {});
    expect(result.current).toEqual({ problem: null, screenshotProblem: "The screenshot hotkey Mouse5 does not work" });
    act(() => handlers.forEach((h) => h({ payload: { problem: "x", screenshotProblem: null } })));
    expect(result.current).toEqual({ problem: "x", screenshotProblem: null });
  });

  it("stays unknown (null) when the status cannot be read", async () => {
    vi.mocked(invoke).mockImplementationOnce(() => {
      throw new Error("not in Tauri");
    });
    const { result } = renderHook(() => useHotkeyProblem());
    await act(async () => {});
    expect(result.current).toBeNull();
  });
});
