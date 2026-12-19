// Stand-in for @tauri-apps/api/core in the preview harness: commands answer from fixtures.

import { EDITOR_COMMANDS } from "../editor-fixtures";
import { about, assets, audioApps, clips, games, microphones, params, screenshots, settings, status, theme } from "../fixtures";

const library = clips();
const shots = screenshots();

const never = () => new Promise<never>(() => {});

const COMMANDS: Record<string, (args: Record<string, unknown>) => unknown> = {
  get_settings: () => settings,
  update_settings: (a) => a.settings,
  complete_setup: () => ({ ...settings, setupComplete: true }),
  list_microphones: () => microphones,
  list_audio_apps: () => audioApps,
  ignore_current_game: () => settings,
  move_clips_dir: () => settings,
  pick_folder: () => "D:\\Clips",
  get_status: () => status(),
  get_theme: (a) => theme((a.gameId as string | null) ?? null),
  save_clip_now: () => library[0],
  list_clips: () => {
    if (params.get("clips") === "unavailable")
      throw { kind: "clipsDirUnavailable", message: "The clips folder D:\\Clips is not available. Is the drive connected?" };
    return library;
  },
  rescan_library: () => COMMANDS.list_clips({}),
  list_games: () => games(library, shots),
  list_tags: () => [...new Set(library.flatMap((c) => c.tags))],
  rename_clip: (a) => ({ ...library.find((c) => c.id === a.id), name: a.name }),
  set_clip_tags: (a) => ({ ...library.find((c) => c.id === a.id), tags: a.tags }),
  set_clip_mix: (a) => {
    if (params.get("mix") === "pending") return never();
    const c = library.find((x) => x.id === a.id);
    return c && { ...c, tracks: c.tracks.map((t) => ({ ...t, inMix: (a.tracks as number[]).includes(t.index) })) };
  },
  delete_clip: () => undefined,
  delete_clips: (a) => (a.ids as number[]).map((clipId, i) =>
    i === 0 && params.get("delete") === "partial"
      ? { clipId, deleted: false, reason: "notRemoved", detail: "the file is used by another program" }
      : { clipId, deleted: true, reason: null, detail: null },
  ),
  delete_game_clips: (a) => ({
    clips: (a.ids as number[]).map((clipId) =>
      library.find((c) => c.id === clipId)?.favourite
        ? { clipId, deleted: false, reason: "favourite", detail: null }
        : { clipId, deleted: true, reason: null, detail: null },
    ),
    screenshots: ((a.screenshotIds as number[]) ?? []).map((screenshotId) => ({ screenshotId, deleted: true, reason: null, detail: null })),
  }),
  list_screenshots: () => shots,
  rename_screenshot: (a) => ({ ...shots.find((s) => s.id === a.id), name: a.name }),
  set_screenshot_favourite: (a) => ({ ...shots.find((s) => s.id === a.id), favourite: a.favourite }),
  delete_screenshots: (a) => (a.ids as number[]).map((screenshotId) => ({ screenshotId, deleted: true, reason: null, detail: null })),
  copy_screenshot: () => undefined,
  reveal_screenshot: () => undefined,
  set_clip_favourite: (a) => ({ ...library.find((c) => c.id === a.id), favourite: a.favourite }),
  reveal_clip: () => undefined,
  get_about: () => about,
  start_mic_test: () => {
    if (params.get("mic") === "error")
      throw { kind: "micTest", message: "The microphone is in use by another program in exclusive mode." };
    return 1;
  },
  stop_mic_test: () => undefined,
  preview_mic_threshold: () => undefined,
  ...EDITOR_COMMANDS,
};

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  const handler = COMMANDS[cmd];
  if (!handler) throw { kind: "notImplemented", message: `${cmd} is not mocked` };
  return (await handler(args)) as T;
}

export function convertFileSrc(path: string): string {
  // The app appends "?v=<version>" to media URLs; after a "#" it is the data URL's fragment,
  // not part of the image.
  if (assets[path]) return `${assets[path]}#`;
  if (path.toLowerCase().endsWith(".mp4")) return "/sample.webm";
  return `/missing/${encodeURIComponent(path)}`;
}
