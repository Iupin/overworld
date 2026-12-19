// Deterministic fixtures for the preview harness, chosen by URL parameters:
//   theme=default|bright|dark      the applied theme (bright/dark carry generated artwork)
//   status=idle|buffering|paused|failed
//   setup=1                        first run (Setup view)
//   clips=normal|empty|unavailable the library (unavailable: the clips folder is gone)
//   mix=pending                    a mix change never finishes (the "Updating mix…" state)
//   gate=on                        the microphone's noise suppression and gate are on
//   mic=error                      the microphone test cannot start (device in use)
//   shots=normal|none              the library's screenshots
// Fictional games only; all artwork is generated (art.ts).

import type { About, AudioApp, AudioDevice, Clip, GameCount, RecorderStatus, Screenshot, Settings, Theme } from "../src/types";
import { brightCover, brightHero, brightLogo, darkCover, darkHero, screenshotArt, thumbnail } from "./art";

export const params = new URLSearchParams(location.search);
const param = (name: string, fallback: string) => params.get(name) ?? fallback;

/** Paths the mocked convertFileSrc turns into generated images. */
export const assets: Record<string, string> = {
  "fixture:hero-bright": brightHero,
  "fixture:hero-dark": darkHero,
  "fixture:logo-bright": brightLogo,
  "fixture:cover-bright": brightCover,
  "fixture:cover-dark": darkCover,
};
for (let i = 0; i < 16; i++) assets[`fixture:thumb-${i}`] = thumbnail(i);

const GAMES = {
  ember: { id: "steam:910001", name: "Ember Run" },
  harbor: { id: "steam:910002", name: "Night Harbor" },
  saga: { id: "manual:c:\\games\\tidebreaker\\tidebreaker.exe", name: "Tidebreaker Saga: Definitive Edition" },
  outpost: { id: "steam:910004", name: "Starfall Outpost" },
};

const THEMES: Record<string, Theme> = {
  default: {
    gameId: null,
    dominant: "#1b1d23",
    accent: "#7aa2f7",
    surface: "#111318",
    text: "#f2f2f2",
    heroPath: null,
    coverPath: null,
    logoPath: null,
  },
  bright: {
    gameId: GAMES.ember.id,
    dominant: "#f6c453",
    accent: "#ffb547",
    surface: "#2a1f0b",
    text: "#f2f2f2",
    heroPath: "fixture:hero-bright",
    coverPath: "fixture:cover-bright",
    logoPath: "fixture:logo-bright",
  },
  dark: {
    gameId: GAMES.harbor.id,
    dominant: "#140f33",
    accent: "#9d8cff",
    surface: "#0c0a1d",
    text: "#f2f2f2",
    heroPath: "fixture:hero-dark",
    coverPath: "fixture:cover-dark",
    logoPath: null,
  },
};

export const themeNamed = (name: string): Theme => THEMES[name] ?? THEMES.default;

export const theme = (gameId: string | null): Theme => {
  if (gameId === GAMES.ember.id) return THEMES.bright;
  if (gameId === GAMES.harbor.id) return THEMES.dark;
  if (gameId === null) return THEMES[param("theme", "default")] ?? THEMES.default;
  return THEMES.default;
};

const themedGame = () => {
  const t = param("theme", "default");
  return t === "dark" ? GAMES.harbor : GAMES.ember;
};

export function status(): RecorderStatus {
  const game = { ...themedGame(), installDir: "C:\\Games\\Sample", source: "steam" as const, steamAppId: 910001 };
  switch (param("status", param("theme", "default") === "default" ? "idle" : "buffering")) {
    case "buffering":
      return { state: "buffering", game, encoder: "nvenc", audio: true, micLive: true, missingAudio: [] };
    case "paused":
      return { state: "paused", game };
    case "failed":
      return { state: "failed", message: "Recording is off: no working video encoder was found" };
    default:
      return { state: "idle" };
  }
}

export const settings: Settings = {
  setupComplete: params.get("setup") !== "1",
  clipsDir: "D:\\Clips",
  hotkey: "Ctrl+Shift+F8",
  clipSeconds: 30,
  maxHeight: 1440,
  fps: 60,
  bitrate: "medium",
  autostart: true,
  manualGames: ["C:\\Games\\Tidebreaker\\Tidebreaker.exe"],
  ignoredExes: ["launcher.exe", "overlay-helper.exe"],
  forceLegacyCapture: false,
  audio: {
    microphone: "{mic-usb}",
    micVolume: 80,
    allowedApps: ["voicechat.exe"],
    micNoiseSuppression: params.get("gate") === "on" ? "on" : "off",
    micNoiseGate: { enabled: params.get("gate") === "on", thresholdDb: -42 },
  },
  saveSound: true,
  ingameNotification: true,
  screenshotHotkey: "Ctrl+Shift+F9",
};

export const microphones: AudioDevice[] = [
  { id: "{mic-usb}", name: "USB Headset Microphone", isDefault: false },
  { id: "{mic-array}", name: "Microphone Array (Built-in)", isDefault: true },
];

export const audioApps: AudioApp[] = [
  { exe: "musicplayer.exe", name: "Music Player", playing: true },
  { exe: "voicechat.exe", name: "Voice Chat", playing: true },
  { exe: "browser.exe", name: "Web Browser", playing: false },
  { exe: "notify.exe", name: "notify.exe", playing: false },
];

export const about: About = {
  appVersion: "1.0.1",
  ffmpegVersion: "8.0.1",
  ffmpegLicense:
    "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 2.1, February 1999\n\nCopyright (C) 1991, 1999 Free Software Foundation, Inc.\n51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA\nEveryone is permitted to copy and distribute verbatim copies\nof this license document, but changing it is not allowed.\n\n[This is the first released version of the Lesser GPL. It also counts\nas the successor of the GNU Library Public License, version 2, hence\nthe version number 2.1.]\n\nPreamble\n\nThe licenses for most software are designed to take away your\nfreedom to share and change it. By contrast, the GNU General Public\nLicenses are intended to guarantee your freedom to share and change\nfree software--to make sure the software is free for all its users.",
  ffmpegSourceUrl: "https://ffmpeg.org/releases/ffmpeg-8.0.1.tar.xz",
  appLicense: "MIT License\n\nCopyright (c) 2026 Iupin",
  thirdPartyNotices: "Third-party notices for Overworld\n=================================\n\nnnnoiseless 0.5.2 (Rust crate): BSD-3-Clause",
  legacyCapture: false,
};

const BASE = Date.UTC(2026, 11, 12, 20, 15) / 1000;
const track = (index: number, label: string, inMix = true) => ({ index, label, inMix });
const TRACKS4 = [track(1, "Game"), track(2, "Microphone"), track(3, "voicechat.exe"), track(4, "musicplayer.exe", false)];

function clip(
  id: number,
  game: { id: string; name: string },
  name: string,
  opts: Partial<Clip> & { ago: number },
): Clip {
  return {
    id,
    path: `D:\\Clips\\${game.name}\\${name}.mp4`,
    gameId: game.id,
    gameName: game.name,
    name,
    createdAt: BASE - opts.ago * 3600,
    durationMs: 30_000,
    sizeBytes: 48_000_000,
    thumbnailPath: `fixture:thumb-${id}`,
    favourite: false,
    tags: [],
    tracks: [track(1, "Game"), track(2, "Microphone")],
    ...opts,
  };
}

export function clips(): Clip[] {
  if (param("clips", "normal") === "empty") return [];
  return [
    clip(1, GAMES.ember, "Final boss, no damage", { ago: 1, tags: ["boss", "clutch"], tracks: TRACKS4, durationMs: 45_000, favourite: true }),
    clip(2, GAMES.ember, "Ember Run 2026-12-12 19-02-11", { ago: 2 }),
    clip(3, GAMES.harbor, "Harbor chase across the rooftops at midnight, the long version", {
      ago: 3,
      tags: ["chase", "funny", "rooftops", "best"],
      durationMs: 120_000,
    }),
    clip(4, GAMES.saga, "Ship battle", { ago: 5, tags: ["epic"], thumbnailPath: null, durationMs: 60_000 }),
    clip(5, GAMES.ember, "Speedrun split 3", { ago: 8, tags: ["speedrun"] }),
    clip(6, GAMES.harbor, "Lighthouse", { ago: 20, durationMs: 15_000 }),
    clip(7, GAMES.saga, "Kraken!!", { ago: 26, tags: ["funny"], favourite: true }),
    clip(8, GAMES.ember, "Perfect parry", { ago: 30, tags: ["clutch"], durationMs: 20_000 }),
    clip(9, GAMES.harbor, "Night Harbor 2026-12-10 22-41-09", { ago: 50 }),
    clip(10, GAMES.saga, "Storm", { ago: 24 * 30, durationMs: 300_000 }),
    clip(11, GAMES.ember, "With friends", { ago: 24 * 45, tags: ["friends"] }),
    clip(12, GAMES.harbor, "Fireworks", { ago: 24 * 75, tags: ["pretty"] }),
  ];
}

function screenshot(
  id: number,
  game: { id: string; name: string },
  name: string,
  opts: Partial<Screenshot> & { ago: number; art?: [number, number]; missing?: boolean },
): Screenshot {
  const { art, missing, ...over } = opts;
  const [width, height] = art ?? [2560, 1440];
  const path = `D:\\Clips\\${game.name}\\Screenshots\\${name}.png`;
  const thumbnailPath = `fixture:shot-thumb-${id}`;
  // A missing file: the viewer cannot show it (its thumbnail is still there).
  if (!missing) assets[path] = screenshotArt(id, width, height);
  assets[thumbnailPath] = screenshotArt(id, 480, Math.round((480 * height) / width));
  return {
    id,
    path,
    gameId: game.id,
    gameName: game.name,
    name,
    createdAt: BASE - opts.ago * 3600,
    sizeBytes: 3_400_000,
    width,
    height,
    thumbnailPath,
    favourite: false,
    ...over,
  };
}

/** Screenshots (ids overlap the clips' on purpose); one game has only screenshots. */
export function screenshots(): Screenshot[] {
  if (param("clips", "normal") === "empty" || param("shots", "normal") === "none") return [];
  return [
    screenshot(1, GAMES.ember, "Ember Run 2026-12-12 20-41-03", { ago: 0.5 }),
    screenshot(2, GAMES.harbor, "Lighthouse at dawn", { ago: 4, favourite: true }),
    screenshot(3, GAMES.ember, "Boss arena", { ago: 9, thumbnailPath: null }),
    screenshot(4, GAMES.saga, "Ultrawide vista", { ago: 27, art: [3440, 1440] }),
    screenshot(5, GAMES.outpost, "Starfall Outpost 2026-11-02 18-00-12", { ago: 24 * 40, art: [800, 450] }),
    screenshot(6, GAMES.harbor, "Old pier", { ago: 24 * 31, missing: true }),
  ];
}

export function games(list: Clip[], shots: Screenshot[] = []): GameCount[] {
  const counts = new Map<string, GameCount>();
  for (const c of list) {
    const g = counts.get(c.gameId) ?? { gameId: c.gameId, gameName: c.gameName, clips: 0, screenshots: 0 };
    g.clips++;
    counts.set(c.gameId, g);
  }
  for (const s of shots) {
    const g = counts.get(s.gameId) ?? { gameId: s.gameId, gameName: s.gameName, clips: 0, screenshots: 0 };
    g.screenshots = (g.screenshots ?? 0) + 1;
    counts.set(s.gameId, g);
  }
  return [...counts.values()];
}
