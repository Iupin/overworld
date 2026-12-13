// The in-game card's page in the preview harness: the real card code, with the mocked
// convertFileSrc (fixture artwork) and a direct entry point instead of the Tauri event.

import { convertFileSrc } from "@tauri-apps/api/core";
import { createNoticeController } from "../src/notice/notice";
import type { InGameNotice } from "../src/types";
import "../src/styles/tokens.css";
import "../src/notice/notice.css";

const controller = createNoticeController(document.getElementById("notice-root") as HTMLElement, convertFileSrc);
(window as unknown as { __show: (n: InGameNotice) => void }).__show = (n) => controller.show(n);
