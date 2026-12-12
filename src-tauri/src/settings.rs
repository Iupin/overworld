//! Loading, validating and saving the user settings.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{AppError, Result};
use crate::types::{AudioSettings, BitratePreset, Settings};

const CLIP_SECONDS: std::ops::RangeInclusive<u32> = 15..=300;
const ALLOWED_FPS: [u32; 2] = [30, 60];
const ALLOWED_MAX_HEIGHTS: [u32; 4] = [720, 1080, 1440, 2160];
const MAX_MIC_VOLUME: u8 = 100;
const HOTKEY_MODIFIERS: [&str; 5] = ["ctrl", "alt", "shift", "super", "win"];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            setup_complete: false,
            clips_dir: None,
            hotkey: "Alt+F10".to_string(),
            clip_seconds: 30,
            max_height: 1440,
            fps: 60,
            bitrate: BitratePreset::Medium,
            autostart: true,
            manual_games: Vec::new(),
            ignored_exes: Vec::new(),
            force_legacy_capture: false,
            audio: AudioSettings::default(),
        }
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        AudioSettings {
            microphone: None,
            mic_volume: MAX_MIC_VOLUME,
            allowed_apps: Vec::new(),
        }
    }
}

/// Reads the settings file.
///
/// - Missing file: the defaults.
/// - Fields absent from the file (written by an older version) take their defaults.
/// - A file that cannot be read or does not parse (bad JSON, not UTF-8, locked, access
///   denied) is kept as `<name>.bad`, replacing an older one, and the defaults are
///   returned. This way a later `save` can never destroy the user's only copy. If even
///   that copy cannot be made, the defaults are still returned.
pub fn load(file: &Path) -> Settings {
    let parsed = match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).ok(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Settings::default(),
        Err(_) => None,
    };
    parsed.unwrap_or_else(|| {
        keep_as_bad(file);
        Settings::default()
    })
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
    if !hotkey_is_well_formed(&s.hotkey) {
        return Err(invalid(format!(
            "hotkey {:?} is not a valid shortcut",
            s.hotkey
        )));
    }
    if s.audio.mic_volume > MAX_MIC_VOLUME {
        return Err(invalid(format!(
            "microphone volume must be 0-{MAX_MIC_VOLUME}, got {}",
            s.audio.mic_volume
        )));
    }
    Ok(())
}

/// Turns a user-entered program into the form stored in `allowed_apps`: trimmed, file name
/// only, lowercase, ending in `.exe`. Anything else is `None`.
pub fn normalize_app(exe: &str) -> Option<String> {
    let name = exe.trim().rsplit(['\\', '/']).next()?.trim().to_lowercase();
    match name.strip_suffix(".exe") {
        Some(stem) if !stem.is_empty() => Some(name),
        _ => None,
    }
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

/// Stand-in for `hotkey::parse` until that lands: one or more `+`-separated non-empty
/// parts, the last of which is a key rather than a modifier.
fn hotkey_is_well_formed(hotkey: &str) -> bool {
    let parts: Vec<&str> = hotkey.split('+').map(str::trim).collect();
    let all_present = parts.iter().all(|p| !p.is_empty());
    let ends_in_key = parts
        .last()
        .is_some_and(|key| !HOTKEY_MODIFIERS.iter().any(|m| m.eq_ignore_ascii_case(key)));
    all_present && ends_in_key
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn settings_file(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("settings.json")
    }

    #[test]
    fn defaults_match_global_constraints() {
        let s = Settings::default();
        assert!(!s.setup_complete);
        assert_eq!(s.clips_dir, None);
        assert_eq!(s.hotkey, "Alt+F10");
        assert_eq!(s.clip_seconds, 30);
        assert_eq!(s.fps, 60);
        assert_eq!(s.max_height, 1440);
        assert_eq!(s.bitrate, BitratePreset::Medium);
        assert!(s.autostart);
        assert!(s.manual_games.is_empty());
        assert!(s.ignored_exes.is_empty());
        assert!(!s.force_legacy_capture);
        assert_eq!(
            s.audio,
            AudioSettings {
                microphone: None,
                mic_volume: 100,
                allowed_apps: Vec::new()
            }
        );
        assert!(validate(&s).is_ok());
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
    fn unreadable_file_gives_default_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let file = settings_file(&dir);
        fs::write(&file, r#"{"setupComplete": true}"#).unwrap();
        // No sharing at all: reading, renaming and copying all fail.
        let held = hold_with_share_mode(&file, 0);
        assert_eq!(load(&file), Settings::default());
        drop(held);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            r#"{"setupComplete": true}"#
        );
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
    }

    #[test]
    fn validate_mic_volume() {
        let mut s = Settings::default();
        s.audio.mic_volume = 100;
        assert!(validate(&s).is_ok());
        s.audio.mic_volume = 101;
        assert!(matches!(validate(&s), Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn normalize_app_cases() {
        assert_eq!(
            normalize_app(" C:\\Apps\\Discord.EXE "),
            Some("discord.exe".into())
        );
        assert_eq!(normalize_app("C:/Apps/obs64.exe"), Some("obs64.exe".into()));
        assert_eq!(normalize_app("Spotify.exe"), Some("spotify.exe".into()));
        assert_eq!(normalize_app("notes.txt"), None);
        assert_eq!(normalize_app(".exe"), None);
        assert_eq!(normalize_app("   "), None);
        assert_eq!(normalize_app("C:\\Apps\\"), None);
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
