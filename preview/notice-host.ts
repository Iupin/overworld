// Preview of the in-game card over a stand-in game picture:
//   notice.html?theme=bright|dark|default&kind=saved|failed
// The picture is generated artwork (art.ts), not a game.

import { assets, themeNamed } from "./fixtures";
import type { InGameNotice } from "../src/types";

const params = new URLSearchParams(location.search);
const themeName = params.get("theme") ?? "bright";
const failed = params.get("kind") === "failed";
const theme = themeNamed(themeName);
const picture = themeName === "dark" ? assets["fixture:hero-dark"] : assets["fixture:hero-bright"];
(document.getElementById("game") as HTMLElement).style.backgroundImage = `url("${picture}")`;

const notice: InGameNotice = {
  id: 1,
  kind: failed ? "failed" : "saved",
  title: failed ? "Clip not saved" : "Clip saved",
  gameName: themeName === "dark" ? "Night Harbor" : themeName === "default" ? "Tidebreaker Saga: Definitive Edition" : "Ember Run",
  durationMs: failed ? null : 30_000,
  message: failed ? "Recording is off: the clips folder D:\\Clips is not available" : null,
  theme,
  showMs: 600_000, // held for the screenshot
};

const frame = document.getElementById("window") as HTMLIFrameElement;
frame.addEventListener("load", () => {
  (frame.contentWindow as unknown as { __show: (n: InGameNotice) => void }).__show(notice);
  document.body.classList.add("harness-ready");
});
