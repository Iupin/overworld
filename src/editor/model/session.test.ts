import { beforeEach, describe, expect, it, vi } from "vitest";
import { createEditorSessions } from "./session";

describe("editor sessions", () => {
  const close = vi.fn();
  beforeEach(() => close.mockReset());

  it("closes a clip's media only when its last session ends", () => {
    const sessions = createEditorSessions(close);
    const a = sessions.begin(7);
    const b = sessions.begin(7); // a quick reopen (or React's development double mount)
    a.end();
    expect(close).not.toHaveBeenCalled();
    b.end();
    expect(close).toHaveBeenCalledWith(7);
    b.end(); // ending twice does nothing more
    expect(close).toHaveBeenCalledTimes(1);
  });

  it("ends after an async step (the unmount save) has finished", async () => {
    const sessions = createEditorSessions(close);
    const a = sessions.begin(3);
    let finish!: () => void;
    a.endAfter(new Promise<void>((r) => (finish = r)));
    await Promise.resolve();
    expect(close).not.toHaveBeenCalled();
    finish();
    await vi.waitFor(() => expect(close).toHaveBeenCalledWith(3));
  });

  it("closes again when an open that was left resolves later with no session left", () => {
    const sessions = createEditorSessions(close);
    const a = sessions.begin(9);
    a.end();
    expect(close).toHaveBeenCalledTimes(1);
    sessions.closeIfUnused(9); // the open's result arrived after leaving
    expect(close).toHaveBeenCalledTimes(2);
    const b = sessions.begin(9);
    sessions.closeIfUnused(9);
    expect(close).toHaveBeenCalledTimes(2);
    b.end();
  });
});
