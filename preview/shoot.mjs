// Captures the preview harness to PNG screenshots with the Edge already on this machine,
// driven over the DevTools protocol (real mouse and keyboard input, so :hover and
// :focus-visible are the browser's own). Starts the harness's Vite server and the browser
// itself and stops both when done.
//
//   node preview/shoot.mjs <output folder> [name filter]

import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const root = fileURLToPath(new URL("..", import.meta.url));
const out = process.argv[2] ?? join(root, "preview", "shots");
const filter = process.argv[3] ? new RegExp(process.argv[3]) : null;
const EDGE = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";
const PORT = 9333;

// ---- the sample clip (generated, not committed) ----
const sample = join(root, "preview", "public", "sample.webm");
if (!existsSync(sample)) {
  mkdirSync(join(root, "preview", "public"), { recursive: true });
  const ffmpeg = join(root, "src-tauri", "binaries", "ffmpeg-x86_64-pc-windows-msvc.exe");
  spawnSync(
    ffmpeg,
    [
      "-hide_banner", "-loglevel", "error", "-y",
      "-f", "lavfi", "-i", "gradients=s=1280x720:c0=0x1d2b64:c1=0xf8cdda:c2=0xff8c42:c3=0x3a1c71:n=4:speed=0.03:d=12:r=30,drawgrid=w=160:h=90:t=1:c=white@0.12",
      "-f", "lavfi", "-i", "sine=f=330:d=12",
      "-c:v", "libsvtav1", "-preset", "10", "-crf", "40", "-pix_fmt", "yuv420p", "-c:a", "libopus", "-b:a", "48k", sample,
    ],
    { stdio: "inherit" },
  );
}

// ---- the editor's sample media (generated, not committed): a test pattern with a running
// counter (short keyframe interval, so seeks land quickly) and two tone tracks ----
const editorMedia = [
  ["editor-sample.webm", ["-f", "lavfi", "-i", "testsrc=s=1280x720:r=30:d=12", "-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "0", "-crf", "42", "-g", "15", "-pix_fmt", "yuv420p", "-an"]],
  ["editor-track-1.webm", ["-f", "lavfi", "-i", "sine=f=220:d=12", "-c:a", "libopus", "-b:a", "32k", "-vn"]],
  ["editor-track-2.webm", ["-f", "lavfi", "-i", "sine=f=660:beep_factor=4:d=12", "-c:a", "libopus", "-b:a", "32k", "-vn"]],
];
for (const [name, args] of editorMedia) {
  const file = join(root, "preview", "public", name);
  if (existsSync(file)) continue;
  mkdirSync(join(root, "preview", "public"), { recursive: true });
  const ffmpeg = join(root, "src-tauri", "binaries", "ffmpeg-x86_64-pc-windows-msvc.exe");
  spawnSync(ffmpeg, ["-hide_banner", "-loglevel", "error", "-y", ...args, file], { stdio: "inherit" });
}

// The editor's filmstrip: one tile every 0.5 s of the sample, 8 x 3 tiles of 160 x 90.
const filmstrip = join(root, "preview", "public", "editor-filmstrip.jpg");
if (!existsSync(filmstrip)) {
  const ffmpeg = join(root, "src-tauri", "binaries", "ffmpeg-x86_64-pc-windows-msvc.exe");
  spawnSync(
    ffmpeg,
    ["-hide_banner", "-loglevel", "error", "-y", "-i", join(root, "preview", "public", "editor-sample.webm"),
      "-vf", "fps=2,scale=160:90,tile=8x3", "-frames:v", "1", "-q:v", "4", filmstrip],
    { stdio: "inherit" },
  );
}

// ---- scenes ----
const S = { default: 1280, wide: 1920, narrow: 960 };
const size = (w) => (w === 1920 ? [1920, 1080] : w === 960 ? [960, 600] : w === 900 ? [900, 600] : [1280, 800]);
const click = (selector) => ({ do: "click", selector });
const hover = (selector, fx = 0.5) => ({ do: "hover", selector, fx });
const wait = (ms) => ({ do: "wait", ms });
const evaluate = (js) => ({ do: "eval", js });
const key = (k, times = 1, shift = false) => ({ do: "key", key: k, times, shift });

const scenes = [];
const scene = (name, query, opts = {}) => scenes.push({ name, query, width: S.default, actions: [], ...opts });
const sectionTab = (label) => ({ do: "clickText", selector: "[role=tab]", text: label });

for (const w of [1280, 1920, 960]) {
  scene(`library-default-${w}`, "theme=default", { width: w });
  scene(`library-bright-${w}`, "theme=bright", { width: w });
  scene(`library-dark-${w}`, "theme=dark", { width: w });
}
scene("library-hover-preview-1280", "theme=bright", { actions: [hover(".ow-card:nth-child(3) .ow-thumb", 0.62), wait(1800), hover(".ow-card:nth-child(3) .ow-thumb", 0.64), wait(600)] });
scene("library-hover-preview-dark-1280", "theme=dark", { actions: [hover(".ow-card:nth-child(1) .ow-thumb", 0.3), wait(1800), hover(".ow-card:nth-child(1) .ow-thumb", 0.32), wait(600)] });
scene("library-context-menu-1280", "theme=dark", { actions: [{ do: "rightclick", selector: ".ow-card:nth-child(2) .ow-thumb", fx: 0.6, fy: 0.5 }, wait(300)] });
scene("library-context-menu-960", "theme=bright", { width: 960, actions: [{ do: "rightclick", selector: ".ow-card:nth-child(3) .ow-thumb", fx: 0.8, fy: 0.6 }, wait(300)] });
// Library QoL (2026-12-15): month sections, favourites, multi-select, the player's arrows.
scene("qol-sections-star-hover-1280", "theme=bright", { actions: [hover(".ow-month:nth-of-type(1) .ow-card:nth-child(2) .ow-thumb", 0.5), wait(300)] });
scene("qol-sections-scrolled-dark-1280", "theme=dark", { actions: [evaluate("document.querySelectorAll('.ow-month')[1].scrollIntoView()"), wait(400)] });
scene("qol-selection-bar-1280", "theme=dark", {
  actions: [click(".ow-card:nth-child(2) .ow-select-box"), click(".ow-card:nth-child(3) .ow-select-box"), click(".ow-card:nth-child(1) .ow-select-box"), hover(".ow-library-title", 0.5), wait(300)],
});
scene("qol-delete-dialog-1280", "theme=bright", {
  actions: [click(".ow-card:nth-child(1) .ow-select-box"), click(".ow-card:nth-child(2) .ow-select-box"), { do: "clickText", selector: ".ow-selection-bar button", text: "Delete" }, wait(400)],
});
scene("qol-delete-result-1280", "theme=dark&delete=partial", {
  actions: [click(".ow-card:nth-child(1) .ow-select-box"), click(".ow-card:nth-child(2) .ow-select-box"), { do: "clickText", selector: ".ow-selection-bar button", text: "Delete" }, wait(300), { do: "clickText", selector: ".ow-delete-clips button", text: "Delete 2 clips" }, wait(600)],
});
scene("qol-favourites-filter-960", "theme=default", { width: 960, actions: [{ do: "clickText", selector: ".ow-toolbar button", text: "Favourites" }, wait(400)] });
for (const w of [1280, 960]) {
  scene(`qol-player-arrows-star-${w}`, "theme=bright", {
    width: w,
    actions: [click(".ow-card:nth-child(2) .ow-thumb"), wait(1500), evaluate("const v=document.querySelector('.ow-player-video'); v.pause(); v.currentTime=4.2;"), hover(".ow-video-frame", 0.5), wait(400)],
  });
}
scene("qol-player-busy-arrows-1280", "theme=dark&mix=pending", {
  actions: [click(".ow-card:nth-child(2) .ow-thumb"), wait(1500), evaluate("const v=document.querySelector('.ow-player-video'); v.pause(); v.currentTime=4.2;"), { do: "clickText", selector: ".ow-track", text: "Microphone" }, hover(".ow-video-frame", 0.4), wait(500)],
});
scene("library-game-selected-1280", "theme=default", { actions: [click(".ow-game"), wait(1200)] });
scene("library-empty-1280", "theme=default&clips=empty");
scene("focus-card-1280", "theme=bright", { actions: [evaluate("document.querySelector('.ow-sort').focus()"), key("Tab"), wait(400)] });
scene("focus-titlebar-button-1280", "theme=dark", { actions: [evaluate("document.activeElement.blur()"), key("Tab"), wait(300)] });
scene("focus-sidebar-tile-1280", "theme=dark", { actions: [evaluate("document.querySelector('.ow-caption-close').focus()"), key("Tab"), key("Tab"), wait(300)] });
for (const w of [1280, 1920, 960]) {
  scene(`player-${w}`, "theme=bright", { width: w, actions: [click(".ow-card:nth-child(1) .ow-thumb"), wait(1500), evaluate("const v=document.querySelector('.ow-player-video'); v.pause(); v.currentTime=4.2;"), wait(700)] });
}
scene("player-dark-1280", "theme=dark", { actions: [click(".ow-card:nth-child(3) .ow-thumb"), wait(1500), evaluate("const v=document.querySelector('.ow-player-video'); v.pause(); v.currentTime=7;"), wait(700)] });
scene("player-mix-updating-1280", "theme=bright&mix=pending", {
  actions: [click(".ow-card:nth-child(1) .ow-thumb"), wait(1500), evaluate("const v=document.querySelector('.ow-player-video'); v.pause(); v.currentTime=4.2;"), wait(700), { do: "clickText", selector: ".ow-track", text: "Microphone" }, wait(500)],
});
scene("player-delete-confirm-1280", "theme=dark", { actions: [click(".ow-card:nth-child(3) .ow-thumb"), wait(1200), { do: "clickText", selector: ".ow-player-actions button", text: "Delete" }, wait(300)] });
for (const [label, id] of [["Recording", "recording"], ["Audio", "audio"], ["Games", "games"], ["Hotkey", "hotkey"], ["Storage", "storage"], ["About", "about"]]) {
  scene(`settings-${id}-1280`, "theme=bright", { actions: [click(".ow-rail-settings"), wait(400), sectionTab(label), wait(800)] });
}
scene("settings-audio-dark-1920", "theme=dark", { width: 1920, actions: [click(".ow-rail-settings"), wait(400), sectionTab("Audio"), wait(800)] });
scene("settings-recording-960", "theme=default", { width: 960, actions: [click(".ow-rail-settings"), wait(600)] });
scene("settings-audio-960", "theme=default", { width: 960, actions: [click(".ow-rail-settings"), wait(400), sectionTab("Audio"), wait(800)] });
// Microphone test (Settings → Audio): idle, running with the gate marker, and an error.
const audioSection = [click(".ow-rail-settings"), wait(400), sectionTab("Audio"), wait(800)];
const showMicTest = evaluate("document.querySelector('.ow-mic-test').scrollIntoView({ block: 'center' })");
const micLevel = (db, peakDb, gateOpen) =>
  evaluate(`window.__harness.emit("mic-level", { id: 1, db: ${db}, peakDb: ${peakDb}, gateOpen: ${gateOpen}, playback: true })`);
scene("mic-test-idle-1280", "theme=bright", { actions: [...audioSection, showMicTest, wait(300)] });
scene("mic-test-running-gate-open-1280", "theme=bright&gate=on", {
  actions: [...audioSection, showMicTest, { do: "clickText", selector: ".ow-mic-test button", text: "Test microphone" }, wait(300), micLevel(-24.6, -14.2, true), wait(300)],
});
scene("mic-test-running-gate-closed-dark-1280", "theme=dark&gate=on", {
  actions: [...audioSection, showMicTest, { do: "clickText", selector: ".ow-mic-test button", text: "Test microphone" }, wait(300), micLevel(-55.3, -31, false), wait(300)],
});
scene("mic-test-error-1280", "theme=default&mic=error", {
  actions: [...audioSection, showMicTest, { do: "clickText", selector: ".ow-mic-test button", text: "Test microphone" }, wait(400)],
});
scene("about-1280", "theme=dark", { actions: [click(".ow-rail-about"), wait(800)] });
scene("about-960", "theme=default", { width: 960, actions: [click(".ow-rail-about"), wait(800)] });
scene("setup-1280", "setup=1", { ready: ".ow-setup-card" });
scene("setup-960", "setup=1", { width: 960, ready: ".ow-setup-card" });
scene("error-toast-saved-1280", "theme=bright", { actions: [evaluate("window.__harness.savedClip()"), wait(600)] });
scene("error-toast-save-failed-1280", "theme=dark", { actions: [evaluate("window.__harness.saveFailed('No game is being recorded. Start a game, then press the hotkey again.')"), wait(600)] });
scene("error-recorder-failed-1280", "theme=default&status=failed");
scene("error-recorder-failed-960", "theme=default&status=failed", { width: 960 });
scene("error-clips-folder-unavailable-1280", "theme=default&clips=unavailable");
scene("hero-paused-1280", "theme=dark&status=paused");
scene("hero-dont-record-confirm-1280", "theme=bright", { actions: [{ do: "clickText", selector: ".ow-hero-actions button", text: "Don't record this" }, wait(400)] });
scene("hero-save-disabled-tooltip-1280", "theme=default", { actions: [hover(".ow-hero-actions [data-tip]"), wait(900)] });
// Legibility check: each of these also writes <name>-notext.png (all text hidden) and <name>.json
// (boxes of text runs), so preview/contrast.py can measure text against the real background.
for (const t of ["bright", "dark", "default"]) {
  scene(`contrast-${t}-library`, `theme=${t}`, { contrast: true });
  scene(`contrast-${t}-settings`, `theme=${t}`, { contrast: true, actions: [click(".ow-rail-settings"), wait(400), sectionTab("Audio"), wait(800)] });
}
scene("sidebar-tooltip-1280", "theme=dark", { actions: [hover(".ow-game"), wait(900)] });
// Owner test 2: in-game card, theme lock, artwork icons, tag filter, player background click.
const notice = (name, query) => scene(name, query, { path: "notice.html", ready: ".harness-ready", actions: [wait(900)] });
notice("01-ingame-card-saved-bright", "theme=bright&kind=saved");
scene("02-theme-lock-running-game-keeps-theme", "theme=bright", { actions: [{ do: "clickText", selector: ".ow-game", text: "Night Harbor" }, wait(1400)] });
scene("03-sidebar-artwork-icons-dark", "theme=dark");
notice("ingame-card-saved-dark", "theme=dark&kind=saved");
notice("ingame-card-failed-bright", "theme=bright&kind=failed");
notice("ingame-card-failed-dark", "theme=dark&kind=failed");
notice("ingame-card-saved-default-theme", "theme=default&kind=saved");
scene("theme-unlocked-no-game-follows-rail", "theme=default", { actions: [{ do: "clickText", selector: ".ow-game", text: "Night Harbor" }, wait(1400)] });
scene("sidebar-artwork-icons-bright", "theme=bright");
scene("tag-filter-live-typing", "theme=dark", { actions: [click(".ow-toolbar .ow-tag-input"), { do: "type", text: "fun" }, wait(500)] });
// Editor (editor.html: the Editor over the stage with fixture media; see preview/editor-fixtures.ts).
const editorScene = (name, query, opts = {}) =>
  scene(name, query, { path: "editor.html", ready: ".ow-editor-transport, .ow-editor [role=alert], .ow-editor-loading", ...opts });
const press = (key, extra = {}) => evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", ${JSON.stringify({ key, ...extra })})); true`);
const videoReady = evaluate(`new Promise((r) => { const v = document.querySelector(".ow-editor-video"); if (!v) return r(false);
  if (v.readyState >= 2) return r(true); v.addEventListener("loadeddata", () => r(true), { once: true }); setTimeout(() => r(false), 5000); })`);
const seconds = (n) => Array.from({ length: n }, () => press("ArrowRight", { shiftKey: true }));
for (const w of [1280, 1920, 960]) {
  editorScene(`editor-${w}`, "theme=bright", { width: w, actions: [videoReady, ...seconds(4), press("ArrowRight"), press("ArrowRight"), wait(800)] });
}
editorScene("editor-dark-1280", "theme=dark", { actions: [videoReady, ...seconds(7), wait(800)] });
editorScene("editor-draft-segment-selected-1280", "theme=dark&draft=1", { actions: [videoReady, click('[data-segment="s-b"]'), wait(900)] });
editorScene("editor-draft-default-1280", "theme=default&draft=1", { actions: [videoReady, ...seconds(8), wait(900)] });
editorScene("editor-split-keyframe-1280", "theme=bright", {
  actions: [videoReady, ...seconds(5), press("s"), ...seconds(2), press("s"), press("k"), wait(300), evaluate("document.querySelectorAll('[data-segment]')[1].setAttribute('data-shot', 'second')"), click("[data-shot=second]"), wait(800)],
});
editorScene("editor-playing-1280", "theme=bright&draft=1", { actions: [videoReady, press(" "), wait(2300)] });
editorScene("editor-export-tooltip-1280", "theme=default", { actions: [videoReady, hover(".ow-editor-export-wrap"), wait(900)] });
editorScene("editor-focus-undo-1280", "theme=dark&draft=1", { actions: [videoReady, press("s"), evaluate("document.querySelector('.ow-editor-actions button').focus()"), key("Tab"), wait(400)] });
editorScene("editor-loading-1280", "theme=bright&editor=loading", { actions: [wait(400)] });
editorScene("editor-error-1280", "theme=dark&editor=error", { actions: [wait(400)] });
editorScene("editor-error-960", "theme=default&editor=error", { width: 960, actions: [wait(400)] });

// Editor, part 2: timeline, inspector, zoom editing, export (prefix p2-). These run without
// React's StrictMode (strict=0): its development double mount leaves the preview's <video>
// without its source (EditorPreview's unmount release; reported to its owner).
const p2 = (name, query, opts) => editorScene(name, `${query}&strict=0`, opts);
const times = (n, a) => Array.from({ length: n }, () => a);
const zoomIn = click('[aria-label="Zoom in"]');
const exportOpen = click(".ow-editor-actions .ow-button-primary");
const exportGo = click(".ow-export .ow-button-primary");
for (const [w, theme] of [[1280, "bright"], [1920, "dark"]]) {
  p2(`p2-timeline-fit-${theme}-${w}`, `theme=${theme}&draft=1`, { width: w, actions: [videoReady, ...seconds(3), wait(900)] });
  p2(`p2-segment-selected-inspector-${theme}-${w}`, `theme=${theme}&draft=1`, { width: w, actions: [videoReady, click('[data-segment="s-b"]'), wait(900)] });
  p2(`p2-keyframe-selected-preview-zoomed-${theme}-${w}`, `theme=${theme}&draft=1`, { width: w, actions: [videoReady, click('[data-tl-kf="k-2"]'), wait(1200)] });
  p2(`p2-export-dialog-${theme}-${w}`, `theme=${theme}&draft=1`, { width: w, actions: [videoReady, exportOpen, wait(600)] });
  p2(`p2-export-progress-${theme}-${w}`, `theme=${theme}&draft=1&export=progress`, { width: w, actions: [videoReady, exportOpen, wait(300), exportGo, wait(800)] });
  p2(`p2-export-error-${theme}-${w}`, `theme=${theme}&draft=1&export=error`, { width: w, actions: [videoReady, exportOpen, wait(300), exportGo, wait(600)] });
}
p2("p2-timeline-zoom-mid-1280", "theme=bright&draft=1", { actions: [videoReady, ...seconds(4), ...times(2, zoomIn), wait(900)] });
p2("p2-timeline-zoom-max-1280", "theme=bright&draft=1", { actions: [videoReady, ...seconds(4), ...times(9, zoomIn), wait(900)] });
p2("p2-timeline-zoom-mid-dark-1920", "theme=dark&draft=1", { width: 1920, actions: [videoReady, ...seconds(2), ...times(2, zoomIn), wait(900)] });
p2("p2-segments-speeds-default-1280", "theme=default&draft=1", { actions: [videoReady, ...seconds(6), wait(900)] });
p2("p2-tracks-omitted-quiet-dark-1280", "theme=dark&draft=1&audio=quiet", { actions: [videoReady, wait(900)] });
p2("p2-tracks-five-bright-1280", "theme=bright&tracks=5", { actions: [videoReady, wait(900)] });
p2("p2-tracks-five-dark-1920", "theme=dark&tracks=5&draft=1", { width: 1920, actions: [videoReady, wait(900)] });
p2("p2-export-replace-dark-1280", "theme=dark&draft=1", { actions: [videoReady, exportOpen, wait(300), click(".ow-export .ow-switch"), wait(500)] });
p2("p2-export-busy-bright-1280", "theme=bright&draft=1&export=busy", { actions: [videoReady, exportOpen, wait(300), exportGo, wait(600)] });
p2("p2-export-kept-dark-1280", "theme=dark&draft=1&export=kept", {
  actions: [videoReady, exportOpen, wait(300), click(".ow-export .ow-switch"), wait(200), exportGo, wait(600)],
});
p2("p2-export-name-hint-bright-1280", "theme=bright&draft=1", {
  actions: [videoReady, exportOpen, wait(300), evaluate("(() => { const i = document.querySelector('.ow-export input.ow-input'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(i, 'Boss: round 2?'); i.dispatchEvent(new Event('input', { bubbles: true })); })()"), wait(400)],
});
p2("p2-split-blocked-bright-1280", "theme=bright&draft=1", {
  actions: [videoReady, evaluate("document.querySelectorAll('[data-segment]')[0].setAttribute('data-shot', 'first')"), click("[data-shot=first]"), press("End"), wait(500)],
});
p2("p2-discard-confirm-dark-1280", "theme=dark&draft=1", { actions: [videoReady, { do: "clickText", selector: ".ow-editor-actions button", text: "Discard changes" }, wait(500)] });
p2("p2-segment-menu-bright-1280", "theme=bright&draft=1", { actions: [videoReady, { do: "rightclick", selector: '[data-segment="s-c"]', fx: 0.4, fy: 0.5 }, wait(400)] });
p2("p2-unchanged-default-960", "theme=default", { width: 960, actions: [videoReady, ...seconds(5), wait(900)] });
p2("p2-draft-segment-960", "theme=dark&draft=1", { width: 960, actions: [videoReady, click('[data-segment="s-a"]'), wait(900)] });

// Screenshots in the library (2026-12-19): the videos / all / screenshots switch, screenshot
// cards, the viewer, counts, the sidebar and "Delete all…" (prefix shots-).
const shotThumb = (n) => `.ow-shot-card:nth-of-type(${n}) .ow-thumb`;
const firstShot = ".ow-shot-card .ow-thumb";
for (const [w, theme] of [[900, "bright"], [900, "dark"], [1920, "bright"], [1280, "default"]]) {
  scene(`shots-library-all-${theme}-${w}`, `theme=${theme}`, { width: w });
}
scene("shots-switch-videos-900-dark", "theme=dark", { width: 900, actions: [click(".ow-media-switch-icon.is-videos"), wait(500)] });
scene("shots-switch-screenshots-900-bright", "theme=bright", { width: 900, actions: [click(".ow-media-switch-icon.is-screenshots"), wait(500)] });
scene("shots-switch-screenshots-1920-dark", "theme=dark", { width: 1920, actions: [click(".ow-media-switch-icon.is-screenshots"), wait(500)] });
scene("shots-switch-focus-ring-900-bright", "theme=bright", { width: 900, actions: [evaluate("document.querySelector('.ow-search').focus()"), key("Tab", 1, true), wait(300)] });
scene("shots-switch-focus-after-left-900-dark", "theme=dark", { width: 900, actions: [evaluate("document.querySelector('.ow-search').focus()"), key("Tab", 1, true), key("ArrowLeft"), wait(400)] });
scene("shots-switch-tooltip-right-stop-1280", "theme=dark", { actions: [hover(".ow-media-switch-track", 0.92), wait(900)] });
scene("shots-switch-mid-drag-1280", "theme=bright", { actions: [{ do: "down", selector: ".ow-media-switch-track", fx: 0.5 }, { do: "move", selector: ".ow-media-switch-track", fx: 0.72 }, wait(200)] });
scene("shots-switch-after-drag-release-1280", "theme=bright", { actions: [{ do: "down", selector: ".ow-media-switch-track", fx: 0.5 }, { do: "move", selector: ".ow-media-switch-track", fx: 0.72 }, { do: "up", selector: ".ow-media-switch-track", fx: 0.72 }, wait(500)] });
scene("shots-card-hover-star-1280", "theme=bright", { actions: [hover(firstShot, 0.5), wait(400)] });
scene("shots-card-menu-1280", "theme=dark", { actions: [{ do: "rightclick", selector: firstShot, fx: 0.5, fy: 0.5 }, wait(300)] });
scene("shots-tag-filter-hides-screenshots-1280", "theme=dark", { actions: [click(".ow-toolbar .ow-tag-input"), { do: "type", text: "fun" }, wait(500)] });
scene("shots-tag-filter-screenshots-empty-900", "theme=bright", { width: 900, actions: [click(".ow-toolbar .ow-tag-input"), { do: "type", text: "fun" }, click(".ow-media-switch-icon.is-screenshots"), wait(500)] });
scene("shots-empty-screenshots-900", "theme=default&shots=none", { width: 900, actions: [click(".ow-media-switch-icon.is-screenshots"), wait(500)] });
scene("shots-sort-longest-1280", "theme=default", { actions: [evaluate("(() => { const s = document.querySelector('.ow-sort'); s.value = '4'; s.dispatchEvent(new Event('change', { bubbles: true })); return true; })()"), wait(500)] });
for (const [w, theme] of [[1280, "bright"], [1920, "dark"], [900, "dark"], [900, "bright"]]) {
  scene(`shots-viewer-${theme}-${w}`, `theme=${theme}`, { width: w, actions: [click(firstShot), wait(900), hover(".ow-viewer-frame", 0.5), wait(300)] });
}
scene("shots-viewer-small-image-no-upscale-1920", "theme=dark", { width: 1920, actions: [click(".ow-game[data-game-id='steam:910004']"), wait(900), click(firstShot), wait(900)] });
scene("shots-viewer-ultrawide-1280", "theme=default", { actions: [click(".ow-game[data-game-id='manual:c:\\\\games\\\\tidebreaker\\\\tidebreaker.exe']"), wait(900), click(".ow-media-switch-icon.is-screenshots"), wait(300), click(firstShot), wait(900)] });
scene("shots-viewer-missing-file-1280", "theme=dark", { actions: [click(".ow-media-switch-icon.is-screenshots"), wait(300), click("[aria-label='Old pier'] .ow-thumb"), wait(900)] });
scene("shots-viewer-delete-confirm-1280", "theme=bright", { actions: [click(firstShot), wait(700), { do: "clickText", selector: ".ow-player-actions button", text: "Delete" }, wait(300)] });
scene("shots-viewer-copied-1280", "theme=dark", { actions: [click(firstShot), wait(700), { do: "clickText", selector: ".ow-player-actions button", text: "Copy image" }, wait(300)] });
scene("shots-player-next-is-screenshot-1280", "theme=bright", { actions: [click(".ow-card:not(.ow-shot-card) .ow-thumb"), wait(1500), evaluate("const v=document.querySelector('.ow-player-video'); v.pause(); v.currentTime=4.2;"), hover(".ow-video-frame", 0.9), wait(400)] });
scene("shots-selection-mixed-delete-dialog-1280", "theme=dark", {
  actions: [click(".ow-card:not(.ow-shot-card) .ow-select-box"), click(".ow-shot-card .ow-select-box"), { do: "clickText", selector: ".ow-selection-bar button", text: "Delete" }, wait(400)],
});
scene("shots-sidebar-tooltip-both-counts-1280", "theme=dark", { actions: [hover(".ow-game[data-game-id='steam:910002']"), wait(900)] });
scene("shots-sidebar-only-screenshots-game-1280", "theme=bright", { actions: [hover(".ow-game[data-game-id='steam:910004']"), wait(900)] });
scene("shots-delete-all-dialog-1280", "theme=bright", { actions: [{ do: "rightclick", selector: ".ow-game[data-game-id='steam:910001']", fx: 0.5, fy: 0.5 }, wait(300), { do: "clickText", selector: "[role=menuitem]", text: "Delete all" }, wait(600)] });
scene("shots-delete-all-result-1280", "theme=dark", { actions: [{ do: "rightclick", selector: ".ow-game[data-game-id='steam:910002']", fx: 0.5, fy: 0.5 }, wait(300), { do: "clickText", selector: "[role=menuitem]", text: "Delete all" }, wait(600), { do: "clickText", selector: ".ow-delete-game button", text: "Delete 4" }, wait(600)] });

// ---- DevTools protocol ----
class Cdp {
  constructor(url) {
    this.ws = new WebSocket(url);
    this.id = 0;
    this.pending = new Map();
    this.listeners = new Map();
    this.ws.onmessage = (m) => {
      const msg = JSON.parse(typeof m.data === "string" ? m.data : m.data.toString());
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        msg.error ? reject(new Error(msg.error.message)) : resolve(msg.result);
      } else if (msg.method) this.listeners.get(msg.method)?.forEach((f) => f(msg.params));
    };
    this.open = new Promise((r) => (this.ws.onopen = r));
  }
  send(method, params = {}) {
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  once(method) {
    return new Promise((resolve) => {
      const set = this.listeners.get(method) ?? new Set();
      const f = (p) => {
        set.delete(f);
        resolve(p);
      };
      set.add(f);
      this.listeners.set(method, set);
    });
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function evalJs(cdp, expression) {
  const r = await cdp.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(`${expression}: ${r.exceptionDetails.exception?.description ?? r.exceptionDetails.text}`);
  return r.result.value;
}

async function rectOf(cdp, selector, text) {
  const js = `(() => { const all = [...document.querySelectorAll(${JSON.stringify(selector)})];
    const el = ${text ? `all.find(e => e.textContent.includes(${JSON.stringify(text)}))` : "all[0]"};
    if (!el) return null; el.scrollIntoView({ block: "nearest" }); const r = el.getBoundingClientRect();
    return { x: r.left, y: r.top, w: r.width, h: r.height }; })()`;
  const r = await evalJs(cdp, js);
  if (!r) throw new Error(`no element for ${selector} ${text ?? ""}`);
  return r;
}

async function mouse(cdp, type, x, y, button = "none", clickCount = 0) {
  await cdp.send("Input.dispatchMouseEvent", { type, x, y, button, clickCount });
}

async function run(cdp, a) {
  switch (a.do) {
    case "wait":
      return sleep(a.ms);
    case "eval":
      return evalJs(cdp, a.js);
    case "log":
      return console.log(`  ${a.js} ->`, JSON.stringify(await evalJs(cdp, a.js)));
    case "hover": {
      const r = await rectOf(cdp, a.selector);
      return mouse(cdp, "mouseMoved", r.x + r.w * a.fx, r.y + r.h * 0.5);
    }
    case "click":
    case "clickText": {
      const r = await rectOf(cdp, a.selector, a.text);
      const x = r.x + r.w / 2;
      const y = r.y + r.h / 2;
      await mouse(cdp, "mouseMoved", x, y);
      await mouse(cdp, "mousePressed", x, y, "left", 1);
      return mouse(cdp, "mouseReleased", x, y, "left", 1);
    }
    case "rightclick": {
      const r = await rectOf(cdp, a.selector);
      const x = r.x + r.w * a.fx;
      const y = r.y + r.h * a.fy;
      await mouse(cdp, "mouseMoved", x, y);
      await mouse(cdp, "mousePressed", x, y, "right", 1);
      return mouse(cdp, "mouseReleased", x, y, "right", 1);
    }
    case "down":
    case "move":
    case "up": {
      const r = await rectOf(cdp, a.selector);
      const x = r.x + r.w * a.fx;
      const y = r.y + r.h / 2;
      if (a.do === "down") {
        await mouse(cdp, "mouseMoved", x, y);
        return mouse(cdp, "mousePressed", x, y, "left", 1);
      }
      if (a.do === "move") return cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y, button: "left", buttons: 1 });
      return mouse(cdp, "mouseReleased", x, y, "left", 1);
    }
    case "type":
      return cdp.send("Input.insertText", { text: a.text });
    case "key":
      for (let i = 0; i < a.times; i++) {
        const base = { key: a.key, code: a.key, windowsVirtualKeyCode: a.key === "Tab" ? 9 : 0, modifiers: a.shift ? 8 : 0 };
        await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", ...base });
        await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
      }
      return undefined;
    default:
      throw new Error(`unknown action ${a.do}`);
  }
}

// Text runs in the hero and the view: element boxes with their own text and computed colour.
const TEXT_BOXES = `(() => {
  const out = [];
  for (const el of document.querySelectorAll(".ow-hero *, .ow-main *, .ow-sidebar *, .ow-titlebar *")) {
    const own = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
    if (!own) continue;
    const r = el.getBoundingClientRect();
    const cs = getComputedStyle(el);
    if (!r.width || !r.height || cs.visibility === "hidden" || r.bottom < 0 || r.top > innerHeight) continue;
    const range = document.createRange();
    range.selectNodeContents(el);
    const t = range.getBoundingClientRect();
    out.push({ text: el.textContent.trim().slice(0, 40), disabled: !!el.closest("button:disabled, input:disabled"), cls: el.className && String(el.className), color: cs.color, size: parseFloat(cs.fontSize), weight: Number(cs.fontWeight) || 400,
      x: Math.max(0, Math.round(t.left)), y: Math.max(0, Math.round(t.top)), w: Math.round(Math.min(t.width, innerWidth - t.left)), h: Math.round(Math.min(t.height, innerHeight - t.top)) });
  }
  return out;
})()`;
const HIDE_TEXT = `(() => {
  const s = document.createElement("style");
  s.textContent = "*, *::placeholder { color: transparent !important; text-shadow: none !important; caret-color: transparent !important; } .ow-hero-logo { visibility: hidden !important; }";
  document.head.append(s);
  return true;
})()`;

// ---- main ----
mkdirSync(out, { recursive: true });
const server = await createServer({ configFile: join(root, "vite.preview.config.ts"), logLevel: "warn" });
await server.listen();
const profile = mkdtempSync(join(tmpdir(), "ow-shoot-"));
const edge = spawn(
  EDGE,
  [
    "--headless=new",
    `--remote-debugging-port=${PORT}`,
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--hide-scrollbars",
    "--mute-audio",
    "--force-device-scale-factor=1",
    "--autoplay-policy=no-user-gesture-required",
    "about:blank",
  ],
  { stdio: "ignore" },
);
const failures = [];
try {
  let pages = null;
  for (let i = 0; i < 50 && !pages; i++) {
    await sleep(200);
    pages = await fetch(`http://127.0.0.1:${PORT}/json/list`).then((r) => r.json()).catch(() => null);
  }
  const page = pages?.find((p) => p.type === "page");
  if (!page) throw new Error("Edge did not start");
  const cdp = new Cdp(page.webSocketDebuggerUrl);
  await cdp.open;
  await cdp.send("Page.enable");
  await cdp.send("Runtime.enable");
  const consoleErrors = [];
  cdp.listeners.set("Runtime.exceptionThrown", new Set([(p) => consoleErrors.push(p.exceptionDetails?.exception?.description ?? "exception")]));

  for (const s of scenes) {
    if (filter && !filter.test(s.name)) continue;
    const [w, h] = size(s.width);
    try {
      await cdp.send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false });
      const loaded = cdp.once("Page.loadEventFired");
      await cdp.send("Page.navigate", { url: `http://localhost:1431/${s.path ?? ""}?${s.query}` });
      await loaded;
      const ready = s.ready ?? ".ow-shell .ow-card, .ow-shell .ow-empty, .ow-shell [role=alert], .ow-setup-card";
      for (let i = 0; i < 100; i++) {
        if (await evalJs(cdp, `!!document.querySelector(${JSON.stringify(ready)})`)) break;
        await sleep(100);
      }
      await evalJs(cdp, "document.fonts.ready.then(() => true)");
      await mouse(cdp, "mouseMoved", w - 5, h - 5);
      await sleep(900); // theme cross-fade and view animation
      for (const a of s.actions) await run(cdp, a);
      const shot = await cdp.send("Page.captureScreenshot", { format: "png" });
      writeFileSync(join(out, `${s.name}.png`), Buffer.from(shot.data, "base64"));
      console.log(`shot ${s.name}`);
      if (s.contrast) {
        const boxes = await evalJs(cdp, TEXT_BOXES);
        writeFileSync(join(out, `${s.name}.json`), JSON.stringify(boxes, null, 1));
        await evalJs(cdp, HIDE_TEXT);
        await sleep(300);
        const bare = await cdp.send("Page.captureScreenshot", { format: "png" });
        writeFileSync(join(out, `${s.name}-notext.png`), Buffer.from(bare.data, "base64"));
      }
    } catch (e) {
      failures.push(`${s.name}: ${e.message}`);
      console.error(`FAILED ${s.name}: ${e.message}`);
    }
  }
  if (consoleErrors.length) console.error(`page exceptions:\n${consoleErrors.join("\n")}`);
  cdp.ws.close();
} finally {
  edge.kill();
  await server.close();
  await sleep(500);
  try {
    rmSync(profile, { recursive: true, force: true });
  } catch {
    // Edge may still hold the profile for a moment; it is a temp folder.
  }
}
if (failures.length) process.exitCode = 1;
