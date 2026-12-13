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
