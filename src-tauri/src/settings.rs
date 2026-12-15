//! Loading, validating and saving the user settings.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::{AppError, Result};
use crate::types::{AudioSettings, BitratePreset, Settings};

const CLIP_SECONDS: std::ops::RangeInclusive<u32> = 15..=300;
const ALLOWED_FPS: [u32; 2] = [30, 60];
const ALLOWED_MAX_HEIGHTS: [u32; 4] = [720, 1080, 1440, 2160];
/// 100 is the microphone as captured; 200 twice its amplitude (see `audio::mixer::gain`).
const DEFAULT_MIC_VOLUME: u8 = 100;
const MAX_MIC_VOLUME: u8 = crate::audio::mixer::MAX_VOLUME;
/// Reads of the settings file tried before a read error counts as lasting (another program,
/// such as an antivirus scanner or a backup tool, may hold the file for a moment).
const READ_ATTEMPTS: u32 = 5;
const READ_PAUSE: Duration = Duration::from_millis(200);

impl Default for Settings {
    fn default() -> Self {
        Settings {
            setup_complete: false,
            clips_dir: None,
            // Not Alt+F10: NVIDIA's overlay holds it on most NVIDIA systems.
            hotkey: "Ctrl+Shift+F8".to_string(),
            clip_seconds: 30,
            max_height: 1440,
            fps: 60,
            bitrate: BitratePreset::Medium,
            autostart: true,
            manual_games: Vec::new(),
            ignored_exes: Vec::new(),
            force_legacy_capture: false,
            audio: AudioSettings::default(),
            save_sound: true,
            ingame_notification: true,
            ffmpeg_custom_path: None,
            desktop_capture: false,
            desktop_monitor: None,
            screenshot_hotkey: None,
            normalise_loudness: true,
        }
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        AudioSettings {
            microphone: None,
            mic_volume: DEFAULT_MIC_VOLUME,
            allowed_apps: Vec::new(),
            mic_noise_suppression: Default::default(),
            mic_noise_gate: Default::default(),
            surround_capture: false,
        }
    }
}

/// [`try_load`], with the defaults if the file cannot be read.
pub fn load(file: &Path) -> Settings {
    try_load(file).unwrap_or_default()
}

/// Reads the settings file.
///
/// - Missing file: the defaults.
/// - Fields absent from the file (written by an older version) take their defaults.
/// - A read that fails (locked by another program, access denied) is tried again, up to
///   [`READ_ATTEMPTS`] times with short pauses; if it keeps failing, that is an error and
///   the file is left as it is.
/// - A file that was read but does not parse (bad JSON, not UTF-8) is kept as
///   `<name>.bad`, replacing an older one, and the defaults are returned. This way a later
///   `save` can never destroy the user's only copy. If even that copy cannot be made, the
///   defaults are still returned.
pub fn try_load(file: &Path) -> Result<Settings> {
    load_with(file, |f| fs::read(f), READ_PAUSE)
}

/// [`try_load`] with the file read by `read`, pausing `pause` between attempts.
fn load_with(
    file: &Path,
    mut read: impl FnMut(&Path) -> io::Result<Vec<u8>>,
    pause: Duration,
) -> Result<Settings> {
    let mut attempt = 1;
    let bytes = loop {
        match read(file) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) if attempt >= READ_ATTEMPTS => {
                return Err(AppError::Io(io::Error::new(
                    e.kind(),
                    format!("cannot read the settings file {}: {e}", file.display()),
                )));
            }
            Err(_) => {
                attempt += 1;
                std::thread::sleep(pause);
            }
        }
    };
    let mut settings: Settings = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        keep_as_bad(file);
        Settings::default()
    });
    // Only a full path is ever used for the user's own FFmpeg (a hand-edited bare name
    // would be checked in one folder and run from PATH; an empty one would turn FFmpeg off).
    if settings.ffmpeg_custom_path.as_deref().is_some_and(|p| !p.is_absolute()) {
        settings.ffmpeg_custom_path = None;
    }
    Ok(settings)
}

/// Moves `file` to `<name>.bad`; if it cannot be moved (e.g. another program holds it
/// open), copies it instead. Best effort: failures are ignored.
fn keep_as_bad(file: &Path) {
    let bad = with_suffix(file, ".bad");
    if fs::rename(file, &bad).is_err() {
        let _ = fs::copy(file, &bad);
    }
}

/// Writes the settings atomically: the JSON goes to `<name>.tmp` in the same folder,
/// is flushed to disk, then renamed over `file`. Creates the parent folder if needed.
pub fn save(file: &Path, s: &Settings) -> Result<()> {
    let json = serde_json::to_vec_pretty(s)
        .map_err(|e| AppError::InvalidInput(format!("settings cannot be serialised: {e}")))?;
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let tmp = with_suffix(file, ".tmp");
    let written = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&json)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, file)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written.map_err(AppError::from)
}

/// Checks the values the UI can change against the allowed ranges.
pub fn validate(s: &Settings) -> Result<()> {
    if !CLIP_SECONDS.contains(&s.clip_seconds) {
        return Err(invalid(format!(
            "clip length must be {}-{} seconds, got {}",
            CLIP_SECONDS.start(),
            CLIP_SECONDS.end(),
            s.clip_seconds
        )));
    }
    if !ALLOWED_FPS.contains(&s.fps) {
        return Err(invalid(format!(
            "frame rate must be 30 or 60, got {}",
            s.fps
        )));
    }
    if !ALLOWED_MAX_HEIGHTS.contains(&s.max_height) {
        return Err(invalid(format!(
            "maximum height must be 720, 1080, 1440 or 2160, got {}",
            s.max_height
        )));
    }
    crate::hotkey::validate(&s.hotkey)?;
    if let Some(shot) = &s.screenshot_hotkey {
        crate::hotkey::validate(shot)?;
    }
    crate::hotkey::check_distinct(&s.hotkey, s.screenshot_hotkey.as_deref(), crate::hotkey::HotkeyId::Screenshot)?;
    if s.audio.mic_volume > MAX_MIC_VOLUME {
        return Err(invalid(format!(
            "microphone volume must be 0-{MAX_MIC_VOLUME}, got {}",
            s.audio.mic_volume
        )));
    }
    Ok(())
}

/// Turns a user-entered program into the form stored in `allowed_apps` and `ignored_exes`:
/// trimmed, file name only (a full path is reduced to it), lowercase, with `.exe` appended
/// when it does not end in it. `None` if nothing usable is left (blank, a path ending in a
/// separator, just `.exe`, or characters a file name cannot hold).
pub fn normalize_app(exe: &str) -> Option<String> {
    let name = exe.trim().rsplit(['\\', '/']).next()?.trim().to_lowercase();
    if name.is_empty() || name.contains(['<', '>', ':', '"', '|', '?', '*']) {
        return None;
    }
    let name = if name.ends_with(".exe") { name } else { format!("{name}.exe") };
    (name != ".exe").then_some(name)
}

/// True if `p` is an existing folder in which a file can be created (checked by creating
/// and removing a uniquely named probe file).
pub fn is_writable_dir(p: &Path) -> bool {
    if !p.is_dir() {
        return false;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let probe = p.join(format!(
        ".overworld-write-test-{}-{nanos}",
        std::process::id()
    ));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn invalid(message: String) -> AppError {
    AppError::InvalidInput(message)
}

/// `settings.json` + `.bad` -> `settings.json.bad`.
fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(file.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{MicNoiseGate, MicNoiseSuppression};
    use std::fs;

    fn settings_file(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("settings.json")
    }

    #[test]
    fn defaults_match_global_constraints() {
        let s = Settings::default();
        assert!(!s.setup_complete);
        assert_eq!(s.clips_dir, None);
        assert_eq!(s.hotkey, "Ctrl+Shift+F8");
        assert!(crate::hotkey::validate(&s.hotkey).is_ok());
        assert_eq!(s.clip_seconds, 30);
        assert_eq!(s.fps, 60);
        assert_eq!(s.max_height, 1440);
        assert_eq!(s.bitrate, BitratePreset::Medium);
        assert!(s.autostart);
        assert!(s.manual_games.is_empty());
        assert!(s.ignored_exes.is_empty());
        assert!(!s.force_legacy_capture);
        assert!(s.save_sound);
        assert!(s.ingame_notification);
        assert_eq!(
            s.audio,
            AudioSettings {
                microphone: None,
                mic_volume: 100,
                allowed_apps: Vec::new(),
                mic_noise_suppression: MicNoiseSuppression::Off,
                mic_noise_gate: MicNoiseGate { enabled: false, threshold_db: -45.0 },
                surround_capture: false,
            }
        );
        assert!(validate(&s).is_ok());
    }

    /// A hand-edited own-FFmpeg path that is empty or not absolute is dropped on load: it
    /// would be checked in one place and run from another (PATH), or turn FFmpeg off.
    #[test]
    fn load_drops_an_empty_or_relative_ffmpeg_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        for value in ["", "ffmpeg.exe", r"tools\\ffmpeg.exe", r"\\ffmpeg.exe"] {
            fs::write(&file, format!(r#"{{"ffmpegCustomPath": "{value}"}}"#)).unwrap();
            assert_eq!(load(&file).ffmpeg_custom_path, None, "{value:?}");
        }
        fs::write(&file, r#"{"ffmpegCustomPath": "C:\\Tools\\ffmpeg.exe"}"#).unwrap();
        assert_eq!(load(&file).ffmpeg_custom_path, Some(PathBuf::from(r"C:\Tools\ffmpeg.exe")));
    }

    #[test]
    fn load_missing_file_gives_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&settings_file(&dir)), Settings::default());
    }

    #[test]
    fn load_corrupt_file_gives_default_and_keeps_it_as_bad() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, "{ not json").unwrap();
        assert_eq!(load(&file), Settings::default());
        assert!(!file.exists());
        let bad = dir.path().join("settings.json.bad");
        assert_eq!(fs::read_to_string(bad).unwrap(), "{ not json");
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let mut s = Settings {
            setup_complete: true,
            clips_dir: Some(PathBuf::from(r"D:\Clips")),
            clip_seconds: 120,
            bitrate: BitratePreset::High,
            ignored_exes: vec!["launcher.exe".into()],
            audio: AudioSettings {
                microphone: Some("{0.0.1.00000000}.{abc}".into()),
                mic_volume: 40,
                allowed_apps: vec!["discord.exe".into()],
                ..AudioSettings::default()
            },
            ..Settings::default()
        };
        save(&file, &s).unwrap();
        assert_eq!(load(&file), s);
        // Saving again replaces the existing file.
        s.clip_seconds = 45;
        save(&file, &s).unwrap();
        assert_eq!(load(&file), s);
        assert!(!dir.path().join("settings.json.tmp").exists());
    }

    #[test]
    fn file_without_audio_field_loads_default_audio() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let mut value = serde_json::to_value(Settings::default()).unwrap();
        value["clipSeconds"] = serde_json::json!(90);
        value.as_object_mut().unwrap().remove("audio");
        fs::write(&file, value.to_string()).unwrap();
        let s = load(&file);
        assert_eq!(s.clip_seconds, 90);
        assert_eq!(s.audio, AudioSettings::default());
        assert!(!dir.path().join("settings.json.bad").exists());
    }

    #[test]
    fn file_without_the_ingame_notification_field_turns_it_on() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let mut value = serde_json::to_value(Settings { ingame_notification: false, ..Settings::default() }).unwrap();
        assert_eq!(value["ingameNotification"], serde_json::json!(false));
        value.as_object_mut().unwrap().remove("ingameNotification");
        value["saveSound"] = serde_json::json!(false);
        fs::write(&file, value.to_string()).unwrap();
        let s = load(&file);
        assert!(s.ingame_notification);
        assert!(!s.save_sound);
    }

    #[test]
    fn file_without_the_loudness_field_normalises_and_off_stays_off() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let mut value = serde_json::to_value(Settings { normalise_loudness: false, ..Settings::default() }).unwrap();
        assert_eq!(value["normaliseLoudness"], serde_json::json!(false));
        fs::write(&file, value.to_string()).unwrap();
        assert!(!load(&file).normalise_loudness);
        value.as_object_mut().unwrap().remove("normaliseLoudness");
        fs::write(&file, value.to_string()).unwrap();
        assert!(load(&file).normalise_loudness);
        assert!(Settings::default().normalise_loudness);
    }

    #[test]
    fn file_from_older_version_with_few_fields_loads_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"setupComplete": true, "hotkey": "Ctrl+F9"}"#).unwrap();
        let expected = Settings {
            setup_complete: true,
            hotkey: "Ctrl+F9".into(),
            ..Settings::default()
        };
        assert_eq!(load(&file), expected);
        assert!(file.exists());
        assert!(!dir.path().join("settings.json.bad").exists());
    }

    #[test]
    fn there_is_no_screenshot_hotkey_by_default_nor_in_older_files() {
        assert_eq!(Settings::default().screenshot_hotkey, None);
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"setupComplete": true, "hotkey": "Ctrl+F9", "desktopCapture": true}"#).unwrap();
        let loaded = load(&file);
        assert_eq!(loaded.screenshot_hotkey, None);
        assert_eq!(loaded.hotkey, "Ctrl+F9");
        assert!(loaded.desktop_capture);
    }

    #[test]
    fn the_screenshot_hotkey_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let s = Settings {
            screenshot_hotkey: Some("Ctrl+Mouse5".into()),
            ..Settings::default()
        };
        save(&file, &s).unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains(r#""screenshotHotkey": "Ctrl+Mouse5""#));
        assert_eq!(load(&file), s);
    }

    #[test]
    fn validate_screenshot_hotkey() {
        let with = |shot: Option<&str>| Settings {
            hotkey: "Ctrl+Shift+F8".into(),
            screenshot_hotkey: shot.map(String::from),
            ..Settings::default()
        };
        assert!(validate(&with(None)).is_ok());
        assert!(validate(&with(Some("Ctrl+Shift+F9"))).is_ok());
        assert!(validate(&with(Some("Mouse5"))).is_ok());
        assert!(matches!(validate(&with(Some("S"))), Err(AppError::InvalidInput(_))));
        assert!(matches!(validate(&with(Some(""))), Err(AppError::InvalidInput(_))));
        let clash = validate(&with(Some("ctrl+shift+f8")));
        assert!(
            matches!(&clash, Err(AppError::HotkeyClash(m)) if m.contains("already the save hotkey")),
            "{clash:?}"
        );
    }

    #[test]
    fn desktop_capture_is_off_and_on_the_primary_screen_by_default() {
        let s = Settings::default();
        assert!(!s.desktop_capture);
        assert_eq!(s.desktop_monitor, None);
    }

    #[test]
    fn a_file_without_the_desktop_fields_loads_with_desktop_capture_off() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let mut value = serde_json::to_value(Settings::default()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("desktopCapture");
        object.remove("desktopMonitor");
        value["clipSeconds"] = serde_json::json!(60);
        fs::write(&file, value.to_string()).unwrap();
        let s = load(&file);
        assert_eq!(s.clip_seconds, 60);
        assert!(!s.desktop_capture);
        assert_eq!(s.desktop_monitor, None);
        assert!(!dir.path().join("settings.json.bad").exists());
    }

    #[test]
    fn desktop_settings_round_trip_with_the_names_the_ui_uses() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let s = Settings {
            desktop_capture: true,
            desktop_monitor: Some(r"\\.\DISPLAY2".into()),
            ..Settings::default()
        };
        let value = serde_json::to_value(&s).unwrap();
        assert_eq!(value["desktopCapture"], serde_json::json!(true));
        assert_eq!(value["desktopMonitor"], serde_json::json!(r"\\.\DISPLAY2"));
        save(&file, &s).unwrap();
        assert_eq!(load(&file), s);
    }

    #[test]
    fn audio_with_missing_fields_fills_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"audio": {"allowedApps": ["discord.exe"]}}"#).unwrap();
        let s = load(&file);
        assert_eq!(s.audio.allowed_apps, vec!["discord.exe".to_string()]);
        assert_eq!(s.audio.mic_volume, 100);
        assert_eq!(s.audio.microphone, None);
    }

    #[test]
    fn microphone_effects_default_off_when_missing_from_an_older_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"audio": {"microphone": "{mic}", "micVolume": 70, "allowedApps": []}}"#).unwrap();
        let s = load(&file);
        assert_eq!(s.audio.mic_volume, 70);
        assert_eq!(s.audio.mic_noise_suppression, MicNoiseSuppression::Off);
        assert_eq!(s.audio.mic_noise_gate, MicNoiseGate { enabled: false, threshold_db: -45.0 });
        assert!(!dir.path().join("settings.json.bad").exists());
        // A gate object missing a field fills it in.
        fs::write(&file, r#"{"audio": {"micNoiseGate": {"enabled": true}}}"#).unwrap();
        assert_eq!(load(&file).audio.mic_noise_gate, MicNoiseGate { enabled: true, threshold_db: -45.0 });
    }

    #[test]
    fn surround_recording_is_off_in_older_files_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"audio": {"microphone": "{mic}", "micVolume": 70, "allowedApps": []}}"#).unwrap();
        let s = load(&file);
        assert!(!s.audio.surround_capture);
        assert_eq!(s.audio.mic_volume, 70);
        assert!(!dir.path().join("settings.json.bad").exists());
        let on = Settings {
            audio: AudioSettings { surround_capture: true, ..AudioSettings::default() },
            ..Settings::default()
        };
        assert_eq!(serde_json::to_value(&on).unwrap()["audio"]["surroundCapture"], serde_json::json!(true));
        save(&file, &on).unwrap();
        assert!(load(&file).audio.surround_capture);
    }

    #[test]
    fn microphone_effects_serialize_as_the_ui_expects() {
        let audio = AudioSettings {
            mic_noise_suppression: MicNoiseSuppression::On,
            mic_noise_gate: MicNoiseGate { enabled: true, threshold_db: -38.0 },
            ..AudioSettings::default()
        };
        let value = serde_json::to_value(&audio).unwrap();
        assert_eq!(value["micNoiseSuppression"], serde_json::json!("on"));
        assert_eq!(value["micNoiseGate"], serde_json::json!({ "enabled": true, "thresholdDb": -38.0 }));
        let back: AudioSettings = serde_json::from_value(value).unwrap();
        assert_eq!(back, audio);
    }

    #[test]
    fn an_out_of_range_gate_threshold_is_clamped() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"audio": {"micNoiseGate": {"enabled": true, "thresholdDb": -200}}}"#).unwrap();
        assert_eq!(load(&file).audio.mic_noise_gate.threshold_db, -70.0);
        fs::write(&file, r#"{"audio": {"micNoiseGate": {"enabled": true, "thresholdDb": 5.5}}}"#).unwrap();
        assert_eq!(load(&file).audio.mic_noise_gate.threshold_db, -10.0);
        assert_eq!(MicNoiseGate { enabled: false, threshold_db: -3.0 }.clamped().threshold_db, -10.0);
        assert_eq!(MicNoiseGate { enabled: false, threshold_db: -45.5 }.clamped().threshold_db, -45.5);
    }

    #[test]
    fn invalid_utf8_file_is_kept_as_bad() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, [0xff, 0xfe]).unwrap();
        assert_eq!(load(&file), Settings::default());
        assert!(!file.exists());
        let bad = dir.path().join("settings.json.bad");
        assert_eq!(fs::read(bad).unwrap(), vec![0xff, 0xfe]);
    }

    /// Opens `file` and holds it with the given Windows share mode, so other opens,
    /// renames or reads that need more sharing fail as they would with a locked file.
    #[cfg(windows)]
    fn hold_with_share_mode(file: &Path, share_mode: u32) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(share_mode)
            .open(file)
            .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn corrupt_file_that_cannot_be_renamed_is_copied_to_bad() {
        const FILE_SHARE_READ: u32 = 1;
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, "{ not json").unwrap();
        // Readers allowed, renames (which need delete sharing) refused.
        let held = hold_with_share_mode(&file, FILE_SHARE_READ);
        assert_eq!(load(&file), Settings::default());
        drop(held);
        let bad = dir.path().join("settings.json.bad");
        assert_eq!(fs::read_to_string(bad).unwrap(), "{ not json");
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_stays_locked_is_an_error_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"setupComplete": true}"#).unwrap();
        // No sharing at all: reading, renaming and copying all fail.
        let held = hold_with_share_mode(&file, 0);
        assert!(matches!(try_load(&file), Err(AppError::Io(_))));
        drop(held);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            r#"{"setupComplete": true}"#
        );
        assert!(!dir.path().join("settings.json.bad").exists());
    }

    #[test]
    fn a_read_that_fails_for_a_moment_is_retried_and_nothing_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        let mut failures = 2;
        let read = |_: &Path| {
            if failures > 0 {
                failures -= 1;
                // ERROR_SHARING_VIOLATION
                return Err(io::Error::from_raw_os_error(32));
            }
            Ok(br#"{"setupComplete": true, "clipSeconds": 90}"#.to_vec())
        };
        let s = load_with(&file, read, Duration::ZERO).unwrap();
        assert!(s.setup_complete);
        assert_eq!(s.clip_seconds, 90);
        assert!(!dir.path().join("settings.json.bad").exists());
    }

    #[test]
    fn a_read_that_keeps_failing_is_reported_after_the_retries() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, "{}").unwrap();
        let mut reads = 0;
        let result = load_with(
            &file,
            |_| {
                reads += 1;
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            },
            Duration::ZERO,
        );
        assert!(matches!(result, Err(AppError::Io(_))), "{result:?}");
        assert_eq!(reads, READ_ATTEMPTS);
        assert!(file.exists());
        assert!(!dir.path().join("settings.json.bad").exists());
    }

    #[test]
    fn validate_clip_seconds_bounds() {
        let with = |secs| Settings {
            clip_seconds: secs,
            ..Settings::default()
        };
        assert!(validate(&with(14)).is_err());
        assert!(validate(&with(15)).is_ok());
        assert!(validate(&with(300)).is_ok());
        assert!(validate(&with(301)).is_err());
    }

    #[test]
    fn validate_fps_and_height() {
        let fps = |fps| Settings {
            fps,
            ..Settings::default()
        };
        assert!(validate(&fps(30)).is_ok());
        assert!(validate(&fps(60)).is_ok());
        assert!(validate(&fps(45)).is_err());
        let height = |max_height| Settings {
            max_height,
            ..Settings::default()
        };
        for ok in [720, 1080, 1440, 2160] {
            assert!(validate(&height(ok)).is_ok(), "{ok}");
        }
        assert!(validate(&height(900)).is_err());
    }

    #[test]
    fn validate_hotkey() {
        let key = |k: &str| Settings {
            hotkey: k.into(),
            ..Settings::default()
        };
        assert!(validate(&key("Alt+F10")).is_ok());
        assert!(validate(&key("Ctrl+Shift+S")).is_ok());
        assert!(validate(&key("Alt")).is_err());
        assert!(validate(&key("ctrl+WIN")).is_err());
        assert!(validate(&key("")).is_err());
        assert!(validate(&key("Alt+")).is_err());
        assert!(validate(&key("+F10")).is_err());
        assert!(validate(&key("Super+F9")).is_ok());
        assert!(validate(&key("F10")).is_ok());
        assert!(matches!(validate(&key("S")), Err(AppError::InvalidInput(_))));
        assert!(matches!(validate(&key("Space")), Err(AppError::InvalidInput(_))));
        assert!(validate(&key("Ctrl+ArrowUp")).is_ok());
        assert!(matches!(validate(&key("Ctrl+Alt")), Err(AppError::InvalidInput(_))));
        // Mouse buttons: the thumb buttons and the middle button, alone or with modifiers;
        // never the left or right button.
        assert!(validate(&key("Mouse4")).is_ok());
        assert!(validate(&key("Ctrl+Mouse5")).is_ok());
        assert!(validate(&key("Shift+MouseMiddle")).is_ok());
        assert!(matches!(validate(&key("MouseLeft")), Err(AppError::InvalidInput(_))));
        assert!(matches!(validate(&key("Ctrl+MouseRight")), Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn a_mouse_hotkey_survives_a_save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let s = Settings {
            hotkey: "Ctrl+Mouse4".into(),
            ..Settings::default()
        };
        save(&file, &s).unwrap();
        assert_eq!(try_load(&file).unwrap().hotkey, "Ctrl+Mouse4");
    }

    #[test]
    fn validate_mic_volume() {
        let mut s = Settings::default();
        assert_eq!(s.audio.mic_volume, 100, "the default stays 100 (as captured)");
        for ok in [0, 100, 150, 200] {
            s.audio.mic_volume = ok;
            assert!(validate(&s).is_ok(), "{ok}");
        }
        s.audio.mic_volume = 201;
        assert!(matches!(validate(&s), Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn a_boosted_mic_volume_loads_and_saves() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"audio": {"microphone": "{mic}", "micVolume": 180, "allowedApps": []}}"#).unwrap();
        let s = try_load(&file).unwrap();
        assert_eq!(s.audio.mic_volume, 180);
        save(&file, &s).unwrap();
        assert_eq!(try_load(&file).unwrap().audio.mic_volume, 180);
    }

    #[test]
    fn normalize_app_cases() {
        assert_eq!(
            normalize_app(" C:\\Apps\\Discord.EXE "),
            Some("discord.exe".into())
        );
        assert_eq!(normalize_app("C:/Apps/obs64.exe"), Some("obs64.exe".into()));
        assert_eq!(normalize_app("Spotify.exe"), Some("spotify.exe".into()));
        // A name typed without ".exe" gets it.
        assert_eq!(normalize_app("Crosshair Tool"), Some("crosshair tool.exe".into()));
        assert_eq!(normalize_app(" player "), Some("player.exe".into()));
        assert_eq!(normalize_app(r"C:\Tools\Overlay"), Some("overlay.exe".into()));
        assert_eq!(normalize_app("notes.txt"), Some("notes.txt.exe".into()));
        // Nothing that could be a program's file name.
        assert_eq!(normalize_app(".exe"), None);
        assert_eq!(normalize_app("   "), None);
        assert_eq!(normalize_app("C:\\Apps\\"), None);
        assert_eq!(normalize_app("a|b"), None);
    }

    #[test]
    fn writable_dir_checks() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_writable_dir(dir.path()));
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            0,
            "probe file left behind"
        );
        assert!(!is_writable_dir(&dir.path().join("missing")));
        let file = dir.path().join("a.txt");
        fs::write(&file, "x").unwrap();
        assert!(!is_writable_dir(&file));
    }
}
