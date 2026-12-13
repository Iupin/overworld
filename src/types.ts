// TS mirrors of src-tauri/src/types.rs and error.rs. Frozen contract: keep in step with Rust.
// Paths are strings; Option<T> is `T | null`; i64 is `number`.

export type GameSource = "steam" | "epic" | "manual";

export interface Game {
  /** "steam:1145360" | "epic:<AppName>" | "manual:<lowercased exe path>" */
  id: string;
  name: string;
  installDir: string;
  source: GameSource;
  steamAppId: number | null;
}

export interface CaptureTarget {
  pid: number;
  hwnd: number;
  monitorIndex: number;
  exe: string;
  width: number;
  height: number;
}

export type DetectEvent =
  | { kind: "gameStarted"; game: Game; target: CaptureTarget }
  | { kind: "targetChanged"; target: CaptureTarget }
  | { kind: "gameStopped" };

export interface Theme {
  gameId: string | null;
  /** Colours are "#rrggbb". */
  dominant: string;
  accent: string;
  surface: string;
  text: string;
  heroPath: string | null;
  coverPath: string | null;
  logoPath: string | null;
}

export type BitratePreset = "low" | "medium" | "high";

export interface Settings {
  setupComplete: boolean;
  clipsDir: string | null;
  hotkey: string;
  clipSeconds: number;
  maxHeight: number;
  fps: number;
  bitrate: BitratePreset;
  autostart: boolean;
  manualGames: string[];
  ignoredExes: string[];
  forceLegacyCapture: boolean;
  audio: AudioSettings;
  /** Play a short sound when a clip is saved or a save fails. Absent = true. */
  saveSound?: boolean;
  /** Show the "Clip saved" card over the running game instead of a Windows notification.
   *  Absent = true. */
  ingameNotification?: boolean;
}

export interface AudioSettings {
  /** WASAPI device id; null = no microphone. */
  microphone: string | null;
  /** 0..=100, default 100. */
  micVolume: number;
  /** Exe file names, lowercase, e.g. "discord.exe". */
  allowedApps: string[];
}

export interface AudioDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

/** An application currently playing sound. */
export interface AudioApp {
  exe: string;
  name: string;
  /** Producing sound now. */
  playing: boolean;
}

/** One source audio track stored in a clip. */
export interface ClipTrack {
  /** 1-based position among the clip's source tracks. */
  index: number;
  /** e.g. "Game", "Microphone", "discord.exe", "System sound". */
  label: string;
  inMix: boolean;
}

export interface Clip {
  id: number;
  path: string;
  gameId: string;
  gameName: string;
  name: string;
  /** Unix seconds. */
  createdAt: number;
  durationMs: number;
  sizeBytes: number;
  thumbnailPath: string | null;
  tags: string[];
  tracks: ClipTrack[];
}

export interface GameCount {
  gameId: string;
  gameName: string;
  clips: number;
}

export type VideoEncoder = "nvenc" | "amf" | "qsv" | "cpu";

export type CaptureMode = "window" | "monitor";

export type AudioMode = "process" | "system";

export type RecorderStatus =
  | { state: "idle" }
  | {
      state: "buffering";
      game: Game;
      encoder: VideoEncoder;
      audio: boolean;
      micLive: boolean;
      /** Display names of sources that failed. */
      missingAudio: string[];
    }
  | { state: "paused"; game: Game }
  | { state: "failed"; message: string };

export interface About {
  appVersion: string;
  ffmpegVersion: string;
  ffmpegLicense: string;
  ffmpegSourceUrl: string;
  /** True when the modes are Monitor / System. */
  legacyCapture: boolean;
}

/** Payload of the `ingame-notice` event (sent only to the in-game notification window). */
export interface InGameNotice {
  /** Increases with every notice; a new id restarts the card's animation. */
  id: number;
  kind: "saved" | "failed";
  title: string;
  gameName: string | null;
  durationMs: number | null;
  message: string | null;
  /** The game's theme (the default theme when it has none). */
  theme: Theme;
  /** How long the card stays before it animates out. */
  showMs: number;
}

/** Payload of the `clip-save-failed` event. */
export interface ClipSaveFailed {
  message: string;
}

export type AppErrorKind =
  | "io"
  | "db"
  | "ffmpeg"
  | "network"
  | "invalidInput"
  | "notRecording"
  | "clipsDirUnavailable"
  | "hotkeyTaken"
  | "notImplemented"
  /** Recording is off; the message says why (e.g. "Finish setup first"). */
  | "recordingOff"
  /** Another save (hotkey, tray or the header button) is still running. */
  | "saveInProgress";

/** What a rejected command promise carries (Rust `AppError`). */
export interface AppError {
  kind: AppErrorKind;
  message: string;
}
