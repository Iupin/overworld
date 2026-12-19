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
  /** The user's own ffmpeg.exe, used in place; null/absent = the standard download. Changed
   *  only through the FFmpeg commands (src/lib/ffmpeg.ts). */
  ffmpegCustomPath?: string | null;
  /** Record a whole screen whenever Overworld can record, game or no game. Absent = false. */
  desktopCapture?: boolean;
  /** The screen desktop capture records (a `Monitor.id`); null/absent = the primary screen.
   *  Kept while that screen is unplugged. */
  desktopMonitor?: string | null;
  /** The screenshot hotkey (same form as `hotkey`); null/absent = none. Cannot equal `hotkey`. */
  screenshotHotkey?: string | null;
  /** Bring each saved clip's mixed track to the same loudness in the background (and the
   *  mixes the audio-track switches and the Editor write). Absent = true. */
  normaliseLoudness?: boolean;
}

/** A screen desktop capture can record (`listMonitors`). */
export interface Monitor {
  /** Stable identifier: the display's device name. */
  id: string;
  /** "Display N". */
  name: string;
  /** Native size in pixels. */
  width: number;
  height: number;
  primary: boolean;
}

/** What a desktop-capture recording adds to its "buffering" status. */
export interface DesktopStatus {
  /** The chosen screen is not connected: the primary screen is recorded instead. */
  monitorMissing: boolean;
}

export interface AudioSettings {
  /** WASAPI device id; null = no microphone. */
  microphone: string | null;
  /** 0–200 percent of the captured level (100 = as captured), default 100. */
  micVolume: number;
  /** Exe file names, lowercase, e.g. "discord.exe". */
  allowedApps: string[];
  /** RNNoise noise suppression on the microphone. Absent = "off". */
  micNoiseSuppression?: MicNoiseSuppression;
  /** Noise gate on the microphone. Absent = off at -45 dB. */
  micNoiseGate?: MicNoiseGate;
  /** Record 5.1/7.1 output devices in their own channels and mix down in Overworld
   * (experimental). Absent = off. Applies when a recording starts. */
  surroundCapture?: boolean;
}

export type MicNoiseSuppression = "off" | "on";

export interface MicNoiseGate {
  enabled: boolean;
  /** dBFS RMS at which the gate opens, -70..-10 (the backend clamps); it closes 6 dB lower. */
  thresholdDb: number;
}

/** Payload of the `mic-level` event, about 25 times a second during a microphone test. */
export interface MicLevel {
  /** The test it belongs to (as `startMicTest` resolved). */
  id: number;
  /** After volume and suppression, before the gate: dBFS RMS of the last 40 ms; -100 = silence. */
  db: number;
  /** Sample peak, held for a second then falling, dBFS. */
  peakDb: number;
  /** Whether the noise gate is open (always true with the gate off). */
  gateOpen: boolean;
  /** Whether the sound is played back (false while a recording would capture it). */
  playback: boolean;
}

export type MicTestEndReason = "stopped" | "timeout" | "error";

/** Payload of the `mic-test-ended` event. */
export interface MicTestEnded {
  id: number;
  reason: MicTestEndReason;
  /** For "error": what happened, for the user. */
  message: string | null;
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
  /** Where a clip Overworld did not record came from; absent for Overworld's own clips. An
   *  imported clip keeps quick trim but has no audio-track switches and no Editor. */
  origin?: ClipOrigin | null;
  /** Set once the clip's mix (an imported clip's one track) is normalised; absent/null for
   *  clips not normalised (recorded before, the setting off, not finished yet). */
  loudness?: ClipLoudness | null;
  /** The user starred the clip (see `setClipFavourite`). */
  favourite: boolean;
}

/** Why a clip of a batch delete was not deleted. */
export type DeleteSkipReason = "notFound" | "favourite" | "open" | "exporting" | "normalising" | "notRemoved";

/** What a batch delete (`deleteClips`) did with one clip. */
export interface ClipDeleteOutcome {
  clipId: number;
  deleted: boolean;
  /** Set when not deleted. */
  reason: DeleteSkipReason | null;
  /** The error, for `notRemoved`. */
  detail: string | null;
}

/** What a batch delete of screenshots (`deleteScreenshots`) did with one screenshot. */
export interface ScreenshotDeleteOutcome {
  screenshotId: number;
  deleted: boolean;
  /** Set when not deleted. */
  reason: DeleteSkipReason | null;
  /** The error, for `notRemoved`. */
  detail: string | null;
}

/** What a game's "Delete all…" (`deleteGameClips`) did: the clips' and the screenshots' outcomes. */
export interface GameDeleteResult {
  clips: ClipDeleteOutcome[];
  screenshots: ScreenshotDeleteOutcome[];
}

export type ClipOrigin = "medal";

/** A normalised clip's mix: integrated loudness before and after, LUFS. Both null: the clip
 *  has no sound. Equal: it needed no change (on target, or near silence). */
export interface ClipLoudness {
  beforeLufs: number | null;
  afterLufs: number | null;
}

export type LoudnessPhase = "queued" | "running" | "done" | "failed" | "dropped";

/** Event `clip-loudness`: where a clip's normalisation is. */
export interface ClipLoudnessEvent {
  clipId: number;
  phase: LoudnessPhase;
  /** For the user: why it failed (`failed`), or why it has to wait (`queued` after a try) or
   *  was given up (`dropped`); null otherwise. */
  message: string | null;
  /** The user asked for it (the "Normalise" action), not a save. */
  asked: boolean;
}

/** A clip file an import leaves out or could not bring in, and why (for the user). */
export interface ImportIssue {
  file: string;
  reason: string;
}

/** What importing a Medal folder would do (`medalImportPreview`). */
export interface ImportPreview {
  folder: string;
  /** Whether Medal's clip list was read (else the folders alone were scanned). */
  indexFound: boolean;
  /** Clip files found on this PC, edits included. */
  clips: number;
  /** Of those, the edits from Medal's Edits folder. */
  edits: number;
  /** Of those, the ones an import would copy. */
  newClips: number;
  /** Of the new clips, the edits. */
  newEdits: number;
  /** Games the new clips belong to. */
  games: number;
  totalBytes: number;
  /** Free space in the clips folder's drive; null when unknown. */
  freeBytes: number | null;
  /** Free space the import needs (the new clips plus a margin); 0 when nothing is new. */
  neededBytes: number;
  alreadyImported: number;
  /** Clips Medal lists that are only in Medal's cloud (not on this PC). */
  cloudOnly: number;
  /** Clips Medal lists as on this PC (never uploaded) whose file is gone. */
  missing: number;
  skipped: ImportIssue[];
}

/** Payload of the `medal-import-progress` event. */
export interface ImportProgress {
  /** Clips finished (imported, skipped or failed). */
  done: number;
  total: number;
  bytesDone: number;
  bytesTotal: number;
}

/** How an import ended (`medalImportStart`). */
export interface ImportSummary {
  imported: number;
  /** Clip files found on this PC, edits included. */
  total: number;
  /** Of `total`, the edits from Medal's Edits folder. */
  edits: number;
  /** Of `imported`, the edits. */
  importedEdits: number;
  alreadyImported: number;
  skipped: ImportIssue[];
  failed: ImportIssue[];
  cloudOnly: number;
  /** Clips Medal lists as on this PC whose file is gone (not in `total`). */
  missing: number;
  /** Whether Medal's clip list was read (else titles and dates came from the files). */
  indexFound: boolean;
  cancelled: boolean;
  /** Clips not reached because of the cancel. */
  notStarted: number;
}

export interface GameCount {
  gameId: string;
  gameName: string;
  clips: number;
  /** The game's screenshots. Absent from older builds (= 0). */
  screenshots?: number;
}

/** A screenshot in the library (`listScreenshots`): a PNG in `<clips folder>\<game>\Screenshots`. */
export interface Screenshot {
  id: number;
  path: string;
  gameId: string;
  gameName: string;
  name: string;
  /** Unix seconds. */
  createdAt: number;
  sizeBytes: number;
  /** Pixels; 0 when not known. */
  width: number;
  height: number;
  /** A small JPEG made after the screenshot; null until it exists. */
  thumbnailPath: string | null;
  favourite: boolean;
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
      /** Slot labels ("Game", "System sound", an allowed app's exe) whose sound is muted
       *  in the Windows volume mixer: it records as silence. Absent from older builds. */
      mutedAudio?: string[];
      /** Set while a whole screen is recorded; `game` is then the detected game, or the
       *  "Desktop" entry (id "desktop") when none is. */
      desktop?: DesktopStatus | null;
      /** The capture has been ending or failing for a while (the screen could not be
       *  duplicated, the window closed) and nothing new is recorded; Overworld keeps
       *  retrying. Absent from older builds. */
      interrupted?: boolean;
    }
  | { state: "paused"; game: Game }
  | { state: "failed"; message: string };

export interface About {
  appVersion: string;
  /** Overworld's own licence text (MIT). */
  appLicense: string;
  /** Licence notices of the third-party crates and npm packages compiled into the app. */
  thirdPartyNotices: string;
  /** True when the modes are Monitor / System. */
  legacyCapture: boolean;
}

/** Payload of the `ingame-notice` event (sent only to the in-game notification window). */
export interface InGameNotice {
  /** Increases with every notice; a new id restarts the card's animation. */
  id: number;
  /** `saving`: a clip save still running (shown at the key press, then completed in place). */
  kind: "saved" | "failed" | "saving";
  title: string;
  gameName: string | null;
  durationMs: number | null;
  message: string | null;
  /** The game's theme (the default theme when it has none). */
  theme: Theme;
  /** How long the card stays before it animates out. */
  showMs: number;
  /**
   * The id of a `saving` card this notice completes: while that card shows, it is updated
   * in place (no new card) and its time starts again.
   */
  replaces: number | null;
}

/** Payload of the `clip-save-failed` event. */
export interface ClipSaveFailed {
  message: string;
}

/** Payload of the `screenshot-saved` event. */
export interface ScreenshotSaved {
  /** The PNG file, in `<clips folder>\<game>\Screenshots`. */
  path: string;
  gameName: string;
}

/** Payload of the `screenshot-failed` event: "Screenshot not saved: ...". */
export interface ScreenshotFailed {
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
  /** A mouse-button hotkey Windows would not let Overworld watch; the previous one stays. */
  | "hotkeyUnavailable"
  /** The hotkey is already the other hotkey (save or screenshot); the previous one stays. */
  | "hotkeyClash"
  | "notImplemented"
  /** Recording is off; the message says why (e.g. "Finish setup first"). */
  | "recordingOff"
  /** Another save (hotkey, tray or the header button) is still running. */
  | "saveInProgress"
  /** The microphone test could not start; the message says why. */
  | "micTest";

/** What a rejected command promise carries (Rust `AppError`). */
export interface AppError {
  kind: AppErrorKind;
  message: string;
}
