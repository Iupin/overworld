// The window's own title bar (the system one is off: `decorations: false`). The whole bar is
// a drag region (Tauri's injected script starts the move on mousedown, which keeps Windows
// snap, and toggles maximise on a double-click); the caption buttons opt out of it.

import { useEffect, useState } from "react";
import { closeWindow, minimizeWindow, toggleMaximizeWindow, watchMaximized } from "../lib/window";
import { AppMark, CloseGlyph, MaximiseGlyph, MinimiseGlyph, RestoreGlyph } from "./Icons";

export default function TitleBar() {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => watchMaximized(setMaximized), []);

  return (
    <header className="ow-titlebar" data-tauri-drag-region="deep">
      <div className="ow-titlebar-brand">
        <AppMark size={16} />
        <span>Overworld</span>
      </div>
      <div className="ow-titlebar-controls">
        <button
          type="button"
          className="ow-caption"
          aria-label="Minimise window"
          data-tip="Minimise"
          onClick={minimizeWindow}
        >
          <MinimiseGlyph />
        </button>
        <button
          type="button"
          className="ow-caption"
          aria-label={maximized ? "Restore window" : "Maximise window"}
          data-tip={maximized ? "Restore" : "Maximise"}
          onClick={toggleMaximizeWindow}
        >
          {maximized ? <RestoreGlyph /> : <MaximiseGlyph />}
        </button>
        <button
          type="button"
          className="ow-caption ow-caption-close"
          aria-label="Close window"
          data-tip="Close"
          onClick={closeWindow}
        >
          <CloseGlyph />
        </button>
      </div>
    </header>
  );
}
