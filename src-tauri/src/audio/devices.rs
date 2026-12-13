//! Listing microphones and applications that are playing sound, for the settings UI.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{AppError, Result};
use crate::types::{AudioApp, AudioDevice};

/// Active capture endpoints, with the default (console role) marked.
pub fn list_microphones() -> Result<Vec<AudioDevice>> {
    with_com(|| -> std::result::Result<Vec<AudioDevice>, wasapi::WasapiError> {
        use wasapi::{DeviceEnumerator, Direction};

        let enumerator = DeviceEnumerator::new()?;
        let default_id = enumerator
            .get_default_device(Direction::Capture)
            .and_then(|device| device.get_id())
            .ok();
        let mut devices = Vec::new();
        for device in &enumerator.get_device_collection(Direction::Capture)? {
            let device = device?;
            let id = device.get_id()?;
            let name = device.get_friendlyname().unwrap_or_else(|_| id.clone());
            let is_default = default_id.as_deref() == Some(id.as_str());
            devices.push(AudioDevice { id, name, is_default });
        }
        Ok(devices)
    })?
    .map_err(|e| audio_error(&e))
}

/// Processes with an active render session on any output device, de-duplicated by exe
/// (lowercase file name), excluding this app's whole process tree (its WebView2 children
/// play clip audio in the library), sorted by name. Empty if audio sessions cannot be
/// read.
pub fn list_audio_apps() -> Vec<AudioApp> {
    let sessions = with_com(active_render_session_pids)
        .ok()
        .and_then(|sessions| sessions.ok())
        .unwrap_or_default();
    if sessions.is_empty() {
        return Vec::new();
    }
    let own_tree = crate::platform::process_tree(std::process::id());
    let exes: BTreeMap<u32, std::path::PathBuf> = crate::platform::list_processes_with_windows()
        .into_iter()
        .map(|proc| (proc.pid, proc.exe))
        .collect();
    audio_apps(&sessions, &exes, &own_tree)
}

/// The apps behind `sessions` (`(pid, display name)`): pid 0, pids in `excluded` and
/// pids without a known exe are skipped; one entry per lowercase exe (the first
/// session's name wins), sorted by name ignoring case.
fn audio_apps(
    sessions: &[(u32, String)],
    exes: &BTreeMap<u32, std::path::PathBuf>,
    excluded: &[u32],
) -> Vec<AudioApp> {
    let mut apps: BTreeMap<String, AudioApp> = BTreeMap::new();
    for (pid, display_name) in sessions {
        if *pid == 0 || excluded.contains(pid) {
            continue;
        }
        let Some(path) = exes.get(pid) else { continue };
        let Some(exe) = exe_file_name(path) else { continue };
        apps.entry(exe.clone())
            .or_insert_with(|| AudioApp { name: app_name(display_name, path), exe });
    }
    let mut apps: Vec<AudioApp> = apps.into_values().collect();
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

/// Lowercase exe file name of a path, e.g. `"discord.exe"`.
pub(crate) fn exe_file_name(path: &Path) -> Option<String> {
    path.file_name().map(|name| name.to_string_lossy().to_lowercase())
}

/// The session's display name when it is a plain name (not empty, not an `@resource`
/// reference), else the exe's file stem.
fn app_name(display_name: &str, exe: &Path) -> String {
    let display_name = display_name.trim();
    if !display_name.is_empty() && !display_name.starts_with('@') {
        return display_name.to_string();
    }
    exe.file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
}

/// `(pid, display name)` of every active session on every active render endpoint.
fn active_render_session_pids() -> std::result::Result<Vec<(u32, String)>, wasapi::WasapiError> {
    use wasapi::{DeviceEnumerator, Direction, SessionState};

    let enumerator = DeviceEnumerator::new()?;
    let mut found = Vec::new();
    for device in &enumerator.get_device_collection(Direction::Render)? {
        let Ok(device) = device else { continue };
        let Ok(manager) = device.get_iaudiosessionmanager() else { continue };
        let Ok(sessions) = manager.get_audiosessionenumerator() else { continue };
        for session in &sessions {
            let Ok(session) = session else { continue };
            if session.get_state().ok() != Some(SessionState::Active) {
                continue;
            }
            let Ok(pid) = session.get_process_id() else { continue };
            found.push((pid, session.get_display_name().unwrap_or_default()));
        }
    }
    Ok(found)
}

/// Runs `f` on a short-lived thread with COM initialised (multithreaded apartment), so
/// the caller's thread and its COM apartment are never touched. Every COM object `f`
/// creates must be dropped before it returns.
fn with_com<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let thread =
        std::thread::Builder::new().name("overworld-audio-list".into()).spawn(move || {
            let init = wasapi::initialize_mta();
            if init.is_err() {
                return Err(format!("COM initialisation failed: {init:?}"));
            }
            let value = f();
            // SAFETY: balances the successful initialisation above; `f` has returned and
            // dropped its COM objects.
            unsafe { wasapi::deinitialize() };
            Ok(value)
        })?;
    thread
        .join()
        .map_err(|_| AppError::Io(std::io::Error::other("audio device listing panicked")))?
        .map_err(|message| AppError::Io(std::io::Error::other(message)))
}

pub(crate) fn audio_error(err: &wasapi::WasapiError) -> AppError {
    AppError::Io(std::io::Error::other(format!("audio: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_prefers_a_plain_display_name() {
        let exe = Path::new(r"C:\Apps\Discord\Discord.exe");
        assert_eq!(app_name("Discord", exe), "Discord");
        assert_eq!(app_name("", exe), "Discord");
        assert_eq!(app_name("@%SystemRoot%\\System32\\AudioSrv.Dll,-202", exe), "Discord");
    }

    #[test]
    fn audio_apps_skip_this_apps_process_tree_and_deduplicate_by_exe() {
        let exes: BTreeMap<u32, std::path::PathBuf> = [
            (5, r"C:\Apps\Discord\Discord.exe"),
            (6, r"C:\Apps\Discord\Discord.exe"),
            (7, r"C:\Program Files\Overworld\overworld.exe"),
            (8, r"C:\EdgeWebView\msedgewebview2.exe"),
            (9, r"C:\Firefox\firefox.exe"),
        ]
        .into_iter()
        .map(|(pid, path)| (pid, std::path::PathBuf::from(path)))
        .collect();
        let sessions: Vec<(u32, String)> =
            [5, 6, 7, 8, 9, 0, 42].into_iter().map(|pid| (pid, String::new())).collect();
        let apps = audio_apps(&sessions, &exes, &[7, 8]);
        let exes: Vec<&str> = apps.iter().map(|a| a.exe.as_str()).collect();
        assert_eq!(exes, ["discord.exe", "firefox.exe"]);
        assert_eq!(apps[0].name, "Discord");
    }

    #[test]
    fn exe_file_name_is_lowercase() {
        assert_eq!(exe_file_name(Path::new(r"C:\X\Discord.EXE")).as_deref(), Some("discord.exe"));
    }

    #[test]
    #[ignore = "needs the Windows audio service; run with --ignored"]
    fn list_microphones_returns_without_error() {
        let mics = list_microphones().expect("list_microphones");
        println!("{} microphone(s): {mics:?}", mics.len());
        assert!(mics.iter().filter(|m| m.is_default).count() <= 1);
    }

    #[test]
    #[ignore = "needs the Windows audio service; run with --ignored --nocapture"]
    fn print_audio_apps() {
        println!("{:?}", list_audio_apps());
    }
}
