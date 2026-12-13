// The in-game notification window's page: waits for `ingame-notice` and shows the card.
// A separate, small entry (no React, no app shell); see src-tauri/src/notice.rs.

import { convertFileSrc } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import type { InGameNotice } from "../types";
import { startNoticePage } from "./notice";
import "../styles/tokens.css";
import "./notice.css";

const root = document.getElementById("notice-root") as HTMLElement;
void startNoticePage(
  root,
  convertFileSrc,
  (handler) => listen<InGameNotice>("ingame-notice", (e) => handler(e.payload)),
  emit,
);
