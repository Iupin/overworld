//! Shared types: the frozen contract between backend modules and the UI (`src/types.ts`).
//!
//! JSON shape: struct fields are camelCase; unit-only enums are camelCase strings
//! (e.g. `"steam"`, `"nvenc"`); enums with data are internally tagged (`DetectEvent` by
//! `kind`, `RecorderStatus` by `state`) with camelCase tags and fields.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Event names emitted to the UI.
pub mod events {
    /// Payload: `RecorderStatus`.
    pub const STATUS_CHANGED: &str = "status-changed";
    /// Payload: `Theme`.
    pub const THEME_CHANGED: &str = "theme-changed";
    /// Payload: `Clip`.
    pub const CLIP_SAVED: &str = "clip-saved";
    /// Payload: `ClipSaveFailed`.
    pub const CLIP_SAVE_FAILED: &str = "clip-save-failed";
    /// Payload: `()`.
    pub const LIBRARY_CHANGED: &str = "library-changed";
    /// Payload: `()`. A running recording was restarted because a video setting changed;
    /// its buffer starts again from now.
    pub const RECORDING_RESTARTED: &str = "recording-restarted";
    /// Payload: `bool`, whether the main window can be seen (not hidden to the tray, not
    /// minimised). WebView2 keeps `document.visibilityState` at "visible" in both cases, so
    /// the interface pauses its timers and animations on this instead.
    pub const MAIN_WINDOW_SHOWN: &str = "main-window-shown";
    /// Payload: `InGameNotice`. Sent only to the in-game notification window.
    pub const INGAME_NOTICE: &str = "ingame-notice";
    /// Payload: `MicLevel`, about 25 times a second while a microphone test runs. Sent only
    /// to the main window.
    pub const MIC_LEVEL: &str = "mic-level";
    /// Payload: `MicTestEnded`, once when a microphone test ends (also when stopped). Sent
    /// only to the main window.
    pub const MIC_TEST_ENDED: &str = "mic-test-ended";
    /// Payload: `ScreenshotSaved`, after the screenshot hotkey saved a screenshot.
    pub const SCREENSHOT_SAVED: &str = "screenshot-saved";
    /// Payload: `ScreenshotFailed`, after a screenshot could not be saved.
    pub const SCREENSHOT_FAILED: &str = "screenshot-failed";
    /// No payload: the screenshot hotkey was pressed while nothing is being recorded.
    pub const SCREENSHOT_NOTHING: &str = "screenshot-nothing";
    /// Payload: `ImportProgress`, while a Medal import copies. Sent only to the main window.
    pub const MEDAL_IMPORT_PROGRESS: &str = "medal-import-progress";
    /// Payload: `ClipLoudnessEvent`, as a clip's loudness normalisation is queued, starts,
    /// finishes or fails. Sent only to the main window.
    pub const CLIP_LOUDNESS: &str = "clip-loudness";
    /// Payload: `()`. The user changed the order of the games in the sidebar
    /// (`set_game_order`); `list_games` has the new order.
    pub const GAME_ORDER_CHANGED: &str = "game-order-changed";
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum GameSource {
    Steam,
    Epic,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    /// `"steam:1145360"` | `"epic:<AppName>"` | `"manual:<lowercased exe path>"`.
    pub id: String,
    pub name: String,
    pub install_dir: PathBuf,
    pub source: GameSource,
    pub steam_app_id: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTarget {
    pub pid: u32,
    pub hwnd: isize,
    pub monitor_index: u32,
    pub exe: PathBuf,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DetectEvent {
    GameStarted { game: Game, target: CaptureTarget },
    TargetChanged { target: CaptureTarget },
    GameStopped,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    pub game_id: Option<String>,
    /// Colours are `"#rrggbb"`.
    pub dominant: String,
    pub accent: String,
    pub surface: String,
    pub text: String,
    pub hero_path: Option<PathBuf>,
    pub cover_path: Option<PathBuf>,
    pub logo_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum BitratePreset {
    Low,
    Medium,
    High,
}

/// Missing fields take their `Default` (in `settings.rs`), so files from older versions load.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub setup_complete: bool,
    pub clips_dir: Option<PathBuf>,
    pub hotkey: String,
    pub clip_seconds: u32,
    pub max_height: u32,
    pub fps: u32,
    pub bitrate: BitratePreset,
    pub autostart: bool,
    pub manual_games: Vec<PathBuf>,
    pub ignored_exes: Vec<String>,
    pub force_legacy_capture: bool,
    pub audio: AudioSettings,
    /// Play a short sound when a clip is saved or a save fails (default true; absent in
    /// files from older versions).
    pub save_sound: bool,
    /// Show the in-game "Clip saved" card (a separate topmost window over the game) instead
    /// of a Windows notification while a game is running (default true; absent in files
    /// from older versions).
    pub ingame_notification: bool,
    /// The user's own `ffmpeg.exe`, used in place; `None` = the standard download in the
    /// data folder. Changed only through the FFmpeg commands.
    pub ffmpeg_custom_path: Option<PathBuf>,
    /// Record a whole screen whenever Overworld can record, game or no game, instead of a
    /// game's window only while it runs (default off; absent in files from older versions).
    pub desktop_capture: bool,
    /// The screen desktop capture records: a [`Monitor::id`]; `None` = the primary screen.
    /// Kept while that screen is unplugged (the primary is recorded meanwhile).
    pub desktop_monitor: Option<String>,
    /// The hotkey that saves a screenshot of what is being recorded, in the same format as
    /// `hotkey`; `None` = no screenshot hotkey (the default; absent in files from older
    /// versions). Never the same combination as `hotkey`.
    pub screenshot_hotkey: Option<String>,
    /// Bring each saved clip's mixed track to the same loudness in the background (and the
    /// mix written by the audio-track switches and the Editor). Default true; absent in files
    /// from older versions.
    pub normalise_loudness: bool,
}

/// A screenshot the screenshot hotkey saved.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotSaved {
    pub path: PathBuf,
    pub game_name: String,
}

/// Why a screenshot was not saved, for the user ("Screenshot not saved: ...").
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotFailed {
    pub message: String,
}

/// A screen desktop capture can record (returned by `list_monitors`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    /// Stable identifier: the display's device name, e.g. `\\.\DISPLAY1`.
    pub id: String,
    /// For the user: "Display N", N counting from 1 in the order the screens are listed.
    pub name: String,
    /// Native size in pixels, rotation applied.
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// What a desktop-capture recording adds to its `Buffering` status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DesktopStatus {
    /// The chosen screen is not connected: the primary screen is recorded instead.
    pub monitor_missing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioSettings {
    /// WASAPI device id; `None` = no microphone.
    pub microphone: Option<String>,
    /// 0..=200 (percent of the captured level), default 100.
    pub mic_volume: u8,
    /// Exe file names, lowercase, e.g. `"discord.exe"`.
    pub allowed_apps: Vec<String>,
    /// RNNoise noise suppression on the microphone (default off).
    pub mic_noise_suppression: MicNoiseSuppression,
    /// Noise gate on the microphone (default off, -45 dB).
    pub mic_noise_gate: MicNoiseGate,
    /// "Record surround devices channel by channel (experimental)": a 5.1/7.1 output
    /// device is captured in its own layout and mixed down by Overworld. Default off
    /// (absent in files from older versions); applies when a recording starts.
    pub surround_capture: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum MicNoiseSuppression {
    #[default]
    Off,
    On,
}

/// Missing fields take their defaults; an out-of-range threshold is clamped on reading.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MicNoiseGate {
    pub enabled: bool,
    /// dBFS RMS at which the gate opens, [`MicNoiseGate::MIN_DB`]..=[`MicNoiseGate::MAX_DB`]
    /// (default -45). It closes 6 dB lower.
    #[serde(deserialize_with = "clamped_threshold")]
    pub threshold_db: f32,
}

impl MicNoiseGate {
    pub const MIN_DB: f32 = -70.0;
    pub const MAX_DB: f32 = -10.0;
    pub const DEFAULT_DB: f32 = -45.0;

    /// This gate with its threshold inside the allowed range.
    pub fn clamped(self) -> MicNoiseGate {
        let threshold_db = if self.threshold_db.is_nan() {
            Self::DEFAULT_DB
        } else {
            self.threshold_db.clamp(Self::MIN_DB, Self::MAX_DB)
        };
        MicNoiseGate { threshold_db, ..self }
    }
}

impl Default for MicNoiseGate {
    fn default() -> Self {
        MicNoiseGate { enabled: false, threshold_db: Self::DEFAULT_DB }
    }
}

fn clamped_threshold<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let value = f32::deserialize(d)?;
    Ok(MicNoiseGate { enabled: false, threshold_db: value }.clamped().threshold_db)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// An application currently playing sound.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioApp {
    pub exe: String,
    pub name: String,
    /// Producing sound now (its session's peak meter is above zero).
    pub playing: bool,
}

/// One source audio track stored in a clip.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClipTrack {
    /// 1-based position among the clip's source tracks.
    pub index: u32,
    /// e.g. `"Game"`, `"Microphone"`, `"discord.exe"`, `"System sound"`.
    pub label: String,
    /// Whether this track is included in the clip's mix.
    pub in_mix: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: i64,
    pub path: PathBuf,
    pub game_id: String,
    pub game_name: String,
    pub name: String,
    /// Unix seconds.
    pub created_at: i64,
    pub duration_ms: i64,
    pub size_bytes: i64,
    pub thumbnail_path: Option<PathBuf>,
    pub tags: Vec<String>,
    pub tracks: Vec<ClipTrack>,
    /// Where the clip came from when Overworld did not record it (`None`: recorded here, or a
    /// file found by a rescan). Imported clips have no Overworld audio-track layout, so the
    /// track switches and the Editor are not offered for them.
    #[serde(default)]
    pub origin: Option<ClipOrigin>,
    /// `Some` once the clip's mixed track (an imported clip's one track) is normalised (see
    /// `loudness`); `None` for clips recorded before, clips whose normalisation has not
    /// finished, and clips saved with the setting off.
    #[serde(default)]
    pub loudness: Option<ClipLoudness>,
    /// The user starred the clip (kept through renames, moves, trims, remixes and
    /// normalisation; see `Library::set_favourite`).
    #[serde(default)]
    pub favourite: bool,
}

/// Why a clip of a batch delete (`delete_clips`, `delete_game_clips`) was not deleted.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeleteSkipReason {
    /// It is no longer in the library (deleted meanwhile), or (a game's "Delete all clips")
    /// no longer of that game.
    NotFound,
    /// A favourite, and the batch keeps favourites (a game's "Delete all clips"): decided on
    /// the clip as it is when the batch reaches it.
    Favourite,
    /// It is open in the player or the Editor.
    Open,
    /// The Editor is exporting it.
    Exporting,
    /// Its loudness is being normalised right now.
    Normalising,
    /// Its file could not be moved to the Recycle Bin (in use by another program, no
    /// permission, ...); `detail` says what happened.
    NotRemoved,
}

/// What a batch delete did with one clip.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClipDeleteOutcome {
    pub clip_id: i64,
    pub deleted: bool,
    /// Set when not deleted.
    pub reason: Option<DeleteSkipReason>,
    /// The error, for `NotRemoved`.
    pub detail: Option<String>,
}

/// What a batch delete of screenshots did with one screenshot (as [`ClipDeleteOutcome`] for a
/// clip; the two kinds' ids overlap, so the id says which).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotDeleteOutcome {
    pub screenshot_id: i64,
    pub deleted: bool,
    /// Set when not deleted.
    pub reason: Option<DeleteSkipReason>,
    /// The error, for `NotRemoved`.
    pub detail: Option<String>,
}

/// What a game's "Delete all" (`delete_game_clips`) did. Asked with `screenshotIds`: the
/// clips' and the screenshots' outcomes apart (`{ clips, screenshots }`); asked without (the
/// UI before screenshots were library items): the clips' outcomes as a plain list, as before.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum GameDeleteResult {
    Clips(Vec<ClipDeleteOutcome>),
    #[serde(rename_all = "camelCase")]
    Both {
        clips: Vec<ClipDeleteOutcome>,
        screenshots: Vec<ScreenshotDeleteOutcome>,
    },
}

/// A normalised clip's mix: its measured integrated loudness before and after, in LUFS.
/// Both `None` for a clip without sound (nothing to normalise).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClipLoudness {
    pub before_lufs: Option<f64>,
    pub after_lufs: Option<f64>,
}

/// Where a clip's loudness normalisation is (event `clip-loudness`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LoudnessPhase {
    /// Waiting for its turn (or for the clip to be free).
    Queued,
    Running,
    /// Normalised (or found to need nothing): the library has it.
    Done,
    Failed,
    /// No longer wanted: the clip left the library, or the app is closing.
    Dropped,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClipLoudnessEvent {
    pub clip_id: i64,
    pub phase: LoudnessPhase,
    /// For the user: why it failed (`Failed`), or why it has to wait (`Queued` after a try)
    /// or was given up (`Dropped`); `None` otherwise.
    pub message: Option<String>,
    /// Whether the user asked for it (the "Normalise" action) rather than a save.
    pub asked: bool,
}

/// Another program a clip was imported from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClipOrigin {
    Medal,
}

impl ClipOrigin {
    /// How it is stored in the library (`clips.origin`, `imports.source_kind`).
    pub fn as_str(self) -> &'static str {
        match self {
            ClipOrigin::Medal => "medal",
        }
    }

    /// The origin stored as `text`; `None` for anything unknown.
    pub fn parse(text: &str) -> Option<ClipOrigin> {
        (text == "medal").then_some(ClipOrigin::Medal)
    }
}

/// What the Medal import found, before anything is copied (`medal_import_preview`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    /// The Medal folder that was read.
    pub folder: PathBuf,
    /// Titles, games and dates come from Medal's clip list; `false`: it could not be read, so
    /// folder names and file times are used.
    pub index_found: bool,
    /// Clips with a local file (`M` of "Imported N of M clips"), edits included.
    pub clips: u32,
    /// Of those, the edits from Medal's `Edits` folder.
    pub edits: u32,
    /// Of those, how many the import would copy now.
    pub new_clips: u32,
    /// Of the new clips, the edits.
    pub new_edits: u32,
    /// Games among the clips to copy.
    pub games: u32,
    /// Size of the clips to copy, in bytes.
    pub total_bytes: u64,
    /// Free space on the clips folder's drive; `None` if it cannot be read.
    pub free_bytes: Option<u64>,
    /// What the import needs free: the clips plus a safety margin.
    pub needed_bytes: u64,
    /// Clips an earlier import copied already (also those deleted in Overworld since).
    pub already_imported: u32,
    /// Clips in Medal's list whose file is only in Medal's cloud (not on this PC).
    pub cloud_only: u32,
    /// Clips Medal lists as on this PC (never uploaded) whose file is gone.
    pub missing: u32,
    /// Clips that will be skipped, with the reason.
    pub skipped: Vec<ImportIssue>,
}

/// A clip the import skipped or could not import, and why (for the user).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportIssue {
    /// The clip's file name in Medal's folder.
    pub file: String,
    pub reason: String,
}

/// Payload of the `medal-import-progress` event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportProgress {
    /// Clips handled so far (imported, skipped or failed) of `total`.
    pub done: u32,
    pub total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// The end of a Medal import (`medal_import_start`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    /// `N` of "Imported N of M clips".
    pub imported: u32,
    /// `M`: clips with a local file, edits included.
    pub total: u32,
    /// Of `total`, the edits from Medal's `Edits` folder.
    pub edits: u32,
    /// Of `imported`, the edits.
    pub imported_edits: u32,
    pub already_imported: u32,
    pub skipped: Vec<ImportIssue>,
    pub failed: Vec<ImportIssue>,
    /// Clips only in Medal's cloud, not imported.
    pub cloud_only: u32,
    /// Clips Medal lists as on this PC whose file is gone (not imported, not in `total`).
    pub missing: u32,
    /// Whether Medal's clip list was read (else titles and dates came from the files).
    pub index_found: bool,
    /// The user cancelled; `not_started` clips were not tried (a new import continues).
    pub cancelled: bool,
    pub not_started: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GameCount {
    pub game_id: String,
    pub game_name: String,
    pub clips: u32,
    #[serde(default)]
    pub screenshots: u32,
}

/// A screenshot in the library: a PNG in `<clips folder>\<game folder>\Screenshots`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub id: i64,
    pub path: PathBuf,
    pub game_id: String,
    pub game_name: String,
    /// The file's name without `.png`.
    pub name: String,
    /// Unix seconds.
    pub created_at: i64,
    pub size_bytes: i64,
    /// Pixels; 0 when the file's header could not be read.
    pub width: u32,
    pub height: u32,
    /// A small JPEG in the app's thumbnails folder; `None` until it is made.
    pub thumbnail_path: Option<PathBuf>,
    pub favourite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum VideoEncoder {
    Nvenc,
    Amf,
    Qsv,
    Cpu,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum CaptureMode {
    Window,
    Monitor,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum AudioMode {
    Process,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecorderStatus {
    Idle,
    Buffering {
        game: Game,
        encoder: VideoEncoder,
        audio: bool,
        mic_live: bool,
        /// Display names of sources that failed.
        missing_audio: Vec<String>,
        /// Slot labels whose sound is muted in the Windows volume mixer (it records as
        /// silence); see `audio::SourceReport::muted`.
        #[serde(default)]
        muted_audio: Vec<String>,
        /// Set while a whole screen is recorded (desktop capture), `None` for a game's
        /// window. `game` is then the detected game, or the "Desktop" entry when none is.
        #[serde(default)]
        desktop: Option<DesktopStatus>,
        /// The capture has been ending or failing for a while and nothing new is recorded
        /// (the desktop could not be duplicated: the lock screen, a UAC prompt; a window that
        /// closed). Overworld keeps retrying; a save then refuses the old footage.
        #[serde(default)]
        interrupted: bool,
    },
    Paused {
        game: Game,
    },
    Failed {
        message: String,
    },
}

/// Returned by `get_about`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct About {
    pub app_version: String,
    /// Overworld's own licence text (MIT, the repository's LICENSE file).
    pub app_license: String,
    /// Licence notices of the third-party crates and npm packages compiled into the app
    /// (`THIRD-PARTY-NOTICES.txt`).
    pub third_party_notices: String,
    /// True when the modes are `CaptureMode::Monitor` / `AudioMode::System`.
    pub legacy_capture: bool,
}

/// Payload of the `mic-level` event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MicLevel {
    /// The test this belongs to (as returned by `start_mic_test`).
    pub id: u64,
    /// Level after volume and noise suppression, before the gate: dBFS RMS over the last
    /// 40 ms (a full-scale sine reads -3), -100 for silence.
    pub db: f32,
    /// Sample peak, held for a second then falling at 20 dB/s, dBFS.
    pub peak_db: f32,
    /// Whether the noise gate is open (always true with the gate off).
    pub gate_open: bool,
    /// Whether the sound is being played back (false while muted so that it cannot land
    /// in a recording that captures all system sound).
    pub playback: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MicTestEndReason {
    /// Stopped by the interface, a hidden window, the app quitting or a removed microphone
    /// setting.
    Stopped,
    /// Ran for two minutes.
    Timeout,
    /// The microphone or the output failed; see `message`.
    Error,
}

/// Payload of the `mic-test-ended` event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MicTestEnded {
    pub id: u64,
    pub reason: MicTestEndReason,
    /// For `error`: what happened, for the user.
    pub message: Option<String>,
}

/// Payload of the `clip-save-failed` event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClipSaveFailed {
    pub message: String,
}

/// Whether an in-game notice reports a saved clip, a failed save, or a save still running
/// (shown at the key press and then updated in place to its outcome).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    Saved,
    Failed,
    Saving,
}

/// Payload of the `ingame-notice` event: what the in-game card shows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InGameNotice {
    /// Increases with every notice; a new id restarts the card's animation.
    pub id: u64,
    pub kind: NoticeKind,
    /// e.g. "Clip saved", "Clip not saved".
    pub title: String,
    pub game_name: Option<String>,
    pub duration_ms: Option<i64>,
    /// A short explanation (failures, or a clip not yet in the library).
    pub message: Option<String>,
    /// The game's theme (the default theme when it has none).
    pub theme: Theme,
    /// How long the card stays before it animates out.
    pub show_ms: u64,
    /// The id of a "saving" card this notice completes: while that card still shows, it is
    /// updated in place (no new card) and its time starts again from now.
    pub replaces: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn game() -> Game {
        Game {
            id: "steam:1145360".into(),
            name: "Hades".into(),
            install_dir: PathBuf::from(r"C:\Games\Hades"),
            source: GameSource::Steam,
            steam_app_id: Some(1145360),
        }
    }

    #[test]
    fn game_serializes_camel_case() {
        let value = serde_json::to_value(game()).unwrap();
        assert_eq!(value["installDir"], json!(r"C:\Games\Hades"));
        assert_eq!(value["steamAppId"], json!(1145360));
        assert_eq!(value["source"], json!("steam"));
        assert!(value.get("install_dir").is_none());
    }

    #[test]
    fn recorder_status_is_tagged_by_state_with_camel_case_fields() {
        let status = RecorderStatus::Buffering {
            game: game(),
            encoder: VideoEncoder::Nvenc,
            audio: true,
            mic_live: false,
            missing_audio: vec!["Microphone".into()],
            muted_audio: vec!["Game".into()],
            desktop: None,
            interrupted: false,
        };
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["state"], json!("buffering"));
        assert_eq!(value["encoder"], json!("nvenc"));
        assert_eq!(value["micLive"], json!(false));
        assert_eq!(value["missingAudio"], json!(["Microphone"]));
        assert_eq!(value["mutedAudio"], json!(["Game"]));
        let back: RecorderStatus = serde_json::from_value(value).unwrap();
        assert_eq!(back, status);
        assert_eq!(serde_json::to_value(RecorderStatus::Idle).unwrap(), json!({ "state": "idle" }));
    }

    #[test]
    fn detect_event_is_tagged_by_kind() {
        let value = serde_json::to_value(DetectEvent::GameStopped).unwrap();
        assert_eq!(value, json!({ "kind": "gameStopped" }));
    }

    #[test]
    fn ingame_notice_serializes_camel_case() {
        let notice = InGameNotice {
            id: 3,
            kind: NoticeKind::Saved,
            title: "Clip saved".into(),
            game_name: Some("Ember Run".into()),
            duration_ms: Some(30_000),
            message: None,
            theme: crate::theme::default_theme(),
            show_ms: 3600,
            replaces: Some(2),
        };
        let value = serde_json::to_value(notice).unwrap();
        assert_eq!(value["kind"], json!("saved"));
        assert_eq!(value["replaces"], json!(2));
        assert_eq!(serde_json::to_value(NoticeKind::Saving).unwrap(), json!("saving"));
        assert_eq!(value["gameName"], json!("Ember Run"));
        assert_eq!(value["durationMs"], json!(30_000));
        assert_eq!(value["showMs"], json!(3600));
        assert_eq!(value["theme"]["gameId"], json!(null));
    }

    #[test]
    fn mic_test_events_serialize_camel_case() {
        let level = MicLevel { id: 2, db: -20.5, peak_db: -12.0, gate_open: true, playback: false };
        assert_eq!(
            serde_json::to_value(level).unwrap(),
            json!({ "id": 2, "db": -20.5, "peakDb": -12.0, "gateOpen": true, "playback": false })
        );
        let ended = MicTestEnded {
            id: 2,
            reason: MicTestEndReason::Error,
            message: Some("The microphone is not connected.".into()),
        };
        assert_eq!(
            serde_json::to_value(ended).unwrap(),
            json!({ "id": 2, "reason": "error", "message": "The microphone is not connected." })
        );
        assert_eq!(serde_json::to_value(MicTestEndReason::Timeout).unwrap(), json!("timeout"));
    }

    #[test]
    fn clip_tracks_serialize_camel_case() {
        let track = ClipTrack { index: 1, label: "Game".into(), in_mix: true };
        assert_eq!(
            serde_json::to_value(track).unwrap(),
            json!({ "index": 1, "label": "Game", "inMix": true })
        );
    }
}
