import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { keepListening } from "./listeners";

// Node reports unhandled rejections a little after the microtask queue drains.
const tick = () => new Promise((resolve) => setTimeout(resolve, 50));

describe("keepListening", () => {
  const unhandled = vi.fn();
  beforeEach(() => {
    unhandled.mockReset();
    process.on("unhandledRejection", unhandled);
  });
  afterEach(() => {
    process.off("unhandledRejection", unhandled);
  });

  it("stops every listener when stopped", async () => {
    const a = vi.fn();
    const b = vi.fn();
    const stop = keepListening([Promise.resolve(a), Promise.resolve(b)]);
    await tick();
    stop();
    expect(a).toHaveBeenCalledTimes(1);
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("stops a listener that arrives after it was stopped", async () => {
    const unlisten = vi.fn();
    let resolve!: (u: () => void) => void;
    const stop = keepListening([new Promise<() => void>((r) => (resolve = r))]);
    stop();
    expect(unlisten).not.toHaveBeenCalled();
    resolve(unlisten);
    await tick();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("reports a failed subscription without an unhandled rejection", async () => {
    const onError = vi.fn();
    const ok = vi.fn();
    const stop = keepListening([Promise.reject(new Error("no event bridge")), Promise.resolve(ok)], onError);
    await tick();
    await tick();
    expect(onError).toHaveBeenCalledWith(new Error("no event bridge"));
    expect(unhandled).not.toHaveBeenCalled();
    stop();
    expect(ok).toHaveBeenCalledTimes(1);
  });

  it("swallows a failed subscription when no handler is given", async () => {
    keepListening([Promise.reject(new Error("no event bridge"))]);
    await tick();
    await tick();
    expect(unhandled).not.toHaveBeenCalled();
  });

  it("keeps stopping the others when one unlisten throws", async () => {
    const b = vi.fn();
    const stop = keepListening([
      Promise.resolve(() => {
        throw new Error("already gone");
      }),
      Promise.resolve(b),
    ]);
    await tick();
    expect(() => stop()).not.toThrow();
    expect(b).toHaveBeenCalledTimes(1);
  });
});
