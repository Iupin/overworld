// The window controls of the custom title bar. Closing goes through the normal close request,
// which the Rust side answers by hiding the window to the tray (see app.rs on_window_event).
// Outside Tauri (tests, the preview harness) there is no window and these do nothing.

import { getCurrentWindow, type Window } from "@tauri-apps/api/window";

function current(): Window | null {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

const quietly = (p: Promise<unknown> | undefined) => {
  p?.catch(() => {});
};

export const minimizeWindow = () => quietly(current()?.minimize());

export const toggleMaximizeWindow = () => quietly(current()?.toggleMaximize());

export const closeWindow = () => quietly(current()?.close());

/**
 * Whether the window can be seen right now (shown and not minimised), or null outside Tauri or
 * when it cannot be read. The app starts hidden in the tray (autostart) without any event saying
 * so, so the page asks once at start-up.
 */
export async function readWindowShown(): Promise<boolean | null> {
  const win = current();
  if (!win) return null;
  try {
    const [visible, minimized] = await Promise.all([win.isVisible(), win.isMinimized()]);
    return visible && !minimized;
  } catch {
    return null;
  }
}

/** Calls `onChange` with the maximised state now and whenever the window is resized. */
export function watchMaximized(onChange: (maximized: boolean) => void): () => void {
  const win = current();
  if (!win) return () => {};
  let stopped = false;
  const check = () =>
    win.isMaximized().then(
      (m) => !stopped && onChange(m),
      () => {},
    );
  check();
  const unlisten = win.onResized(check).catch(() => null);
  return () => {
    stopped = true;
    void unlisten.then((stop) => stop?.());
  };
}
