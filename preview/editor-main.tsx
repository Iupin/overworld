// Preview harness page for the Editor (until it has entry points in the app): the window's
// frame (backdrop, title bar, sidebar) with the Editor over the stage, the Tauri API mocked.
//   editor.html?theme=default|bright|dark&editor=ready|loading|error&draft=1 (more in editor-fixtures.ts)

import React from "react";
import ReactDOM from "react-dom/client";
import Backdrop from "../src/components/Backdrop";
import TitleBar from "../src/components/TitleBar";
import TooltipLayer from "../src/components/TooltipLayer";
import Editor from "../src/editor/Editor";
import "../src/styles.css";
import { applyTheme } from "../src/theme";
import { editorClip } from "./editor-fixtures";
import { theme } from "./fixtures";

applyTheme(theme(null));

function Page() {
  const [closed, setClosed] = React.useState<string | null>(null);
  return (
    <>
      <Backdrop />
      <div className="ow-window">
        <TitleBar />
        <div className="ow-shell">
          <nav className="ow-sidebar" aria-label="Main" />
          <div className="ow-stage">
            {closed === null ? (
              <Editor
                clip={editorClip}
                onClose={(r) => setClosed(r.draftKept ? "Back (draft kept)" : "Back")}
                onExported={(c, r) => setClosed(`${r.replaced ? "Replaced" : "Exported"}: ${c.name}`)}
              />
            ) : (
              <p className="ow-centered harness-closed">{closed}</p>
            )}
          </div>
        </div>
      </div>
      <TooltipLayer />
    </>
  );
}

// strict=0: without React's StrictMode (its development double mount; see preview/shoot.mjs).
const strict = new URLSearchParams(location.search).get("strict") !== "0";
ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  strict ? (
    <React.StrictMode>
      <Page />
    </React.StrictMode>
  ) : (
    <Page />
  ),
);
