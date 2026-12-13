// Preview harness: the real App with the Tauri API mocked (see vite.preview.config.ts and
// fixtures.ts). Development only; never part of the production bundle.

import React from "react";
import ReactDOM from "react-dom/client";
import App from "../src/App";
import "../src/styles.css";
import { clips } from "./fixtures";
import { emit } from "./mocks/event";

declare global {
  interface Window {
    __harness: { emit: typeof emit; savedClip: () => void; saveFailed: (message: string) => void };
  }
}

window.__harness = {
  emit,
  savedClip: () => emit("clip-saved", clips()[0]),
  saveFailed: (message) => emit("clip-save-failed", { message }),
};

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
