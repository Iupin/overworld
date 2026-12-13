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

/// Applications with an audio session on any active output device, for the Settings
/// picker: sessions in the Active or Inactive state (not Expired) on every active render
/// endpoint, each mapped to the application it belongs to ([`app_for_session`]),
/// de-duplicated by lowercase exe, leaving out Overworld itself and `game_pid`'s process
/// tree, playing apps first, then by name. Empty if audio sessions cannot be read.
pub fn list_audio_apps(game_pid: Option<u32>) -> Vec<AudioApp> {
    let sessions = with_com(render_sessions)
        .ok()
        .and_then(|sessions| sessions.ok())
        .unwrap_or_default();
    if sessions.is_empty() {
        return Vec::new();
    }
    let entries = crate::platform::process_entries();
    let windows: BTreeMap<u32, (std::path::PathBuf, bool)> =
        crate::platform::list_processes_with_windows()
            .into_iter()
            .map(|proc| (proc.pid, (proc.exe, proc.window.is_some_and(|w| !w.cloaked))))
            .collect();
    let procs: Vec<AppProc> = entries
        .into_iter()
        .filter_map(|entry| {
            let (path, windowed) = windows.get(&entry.pid)?.clone();
            Some(AppProc { entry, path, windowed })
        })
        .collect();
    let mut excluded = vec![std::process::id()];
    excluded.extend(game_pid);
    audio_apps(&sessions, &procs, &excluded)
}

/// One audio session: its process, display name, whether its state is Active, and its
/// current peak level (`None` if the meter cannot be read).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Session {
    pub pid: u32,
    pub display_name: String,
    pub active: bool,
    pub peak: Option<f32>,
}

impl Session {
    /// Producing sound now: a peak above zero, or the Active state where the meter
    /// cannot be read.
    fn playing(&self) -> bool {
        self.peak.map_or(self.active, |peak| peak > 0.0)
    }
}

/// A running process with its full exe path and whether it has a visible window.
#[derive(Debug, Clone)]
pub(crate) struct AppProc {
    pub entry: super::ProcEntry,
    pub path: std::path::PathBuf,
    pub windowed: bool,
}

/// The process a session's sound belongs to, for the user: the session's process if it
/// has a visible window, else its nearest ancestor with one (an app playing from a
/// windowless child, such as a browser-style audio process or an embedded web view),
/// stopping at processes inside the Windows folder (the shell and services), in which
/// case it is the session's process itself. Ticking that app captures the session: the
/// session's process is in the tree of the app's root (see `sources::app_roots`).
fn app_for_session<'a>(
    pid: u32,
    procs: &'a [AppProc],
    tree: &super::sources::ProcTree<'_>,
) -> Option<&'a AppProc> {
    let find = |pid: u32| procs.iter().find(|p| p.entry.pid == pid);
    let own = find(pid)?;
    if own.windowed {
        return Some(own);
    }
    for ancestor in tree.ancestors(pid) {
        let Some(proc) = find(ancestor) else { break };
        if is_windows_component(&proc.path) {
            break;
        }
        if proc.windowed {
            return Some(proc);
        }
    }
    Some(own)
}

/// Whether `path` is inside the Windows folder (`%SystemRoot%`, normally `C:\Windows`).
fn is_windows_component(path: &Path) -> bool {
    let root = std::env::var_os("SystemRoot").map_or_else(
        || std::path::PathBuf::from(r"C:\Windows"),
        std::path::PathBuf::from,
    );
    let root = root.to_string_lossy().to_lowercase();
    let path = path.to_string_lossy().to_lowercase();
    path.strip_prefix(root.trim_end_matches('\\')).is_some_and(|rest| rest.starts_with('\\'))
}

/// The apps behind `sessions`: pid 0 (system sounds) skipped; sessions whose process, or
/// whose app's process, is in the tree of a pid in `excluded` skipped, as is an app with the
/// exe of an excluded process or inside the Windows folder; one entry per lowercase exe (the first session's name wins,
/// playing if any of its sessions plays); playing first, then by name ignoring case.
pub(crate) fn audio_apps(sessions: &[Session], procs: &[AppProc], excluded: &[u32]) -> Vec<AudioApp> {
    let entries: Vec<super::ProcEntry> = procs.iter().map(|p| p.entry.clone()).collect();
    let tree = super::sources::ProcTree::new(&entries);
    let in_excluded_tree = |pid: u32| {
        excluded.contains(&pid) || tree.ancestors(pid).iter().any(|a| excluded.contains(a))
    };
    let excluded_exes: Vec<String> = procs
        .iter()
        .filter(|p| excluded.contains(&p.entry.pid))
        .filter_map(|p| exe_file_name(&p.path))
        .collect();
    let mut apps: BTreeMap<String, AudioApp> = BTreeMap::new();
    for session in sessions {
        if session.pid == 0 || in_excluded_tree(session.pid) {
            continue;
        }
        let Some(app) = app_for_session(session.pid, procs, &tree) else { continue };
        if in_excluded_tree(app.entry.pid) {
            continue;
        }
        // Windows components (the shell's notification sounds, for one) are not offered:
        // the shell's tree holds nearly every program the user started.
        if is_windows_component(&app.path) {
            continue;
        }
        let Some(exe) = exe_file_name(&app.path) else { continue };
        if excluded_exes.contains(&exe) {
            continue;
        }
        let name = if app.entry.pid == session.pid {
            app_name(&session.display_name, &app.path)
        } else {
            app_name("", &app.path)
        };
        let entry = apps.entry(exe.clone()).or_insert_with(|| AudioApp { name, exe, playing: false });
        entry.playing |= session.playing();
    }
    let mut apps: Vec<AudioApp> = apps.into_values().collect();
    apps.sort_by_key(|app| (!app.playing, app.name.to_lowercase()));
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

/// Every session in the Active or Inactive state on every active render endpoint (all
/// endpoints, not just the default one, so an app playing on another output is found).
fn render_sessions() -> std::result::Result<Vec<Session>, wasapi::WasapiError> {
    Ok(all_render_sessions()?.into_iter().filter(|(_, state)| *state != wasapi::SessionState::Expired).map(|(s, _)| s).collect())
}

/// Every session on every active render endpoint, with its state.
fn all_render_sessions(
) -> std::result::Result<Vec<(Session, wasapi::SessionState)>, wasapi::WasapiError> {
    use wasapi::{DeviceEnumerator, Direction};

    let enumerator = DeviceEnumerator::new()?;
    let mut found = Vec::new();
    for device in &enumerator.get_device_collection(Direction::Render)? {
        let Ok(device) = device else { continue };
        let Ok(manager) = device.get_iaudiosessionmanager() else { continue };
        let Ok(sessions) = manager.get_audiosessionenumerator() else { continue };
        for session in &sessions {
            let Ok(session) = session else { continue };
            let Ok(state) = session.get_state() else { continue };
            let Ok(pid) = session.get_process_id() else { continue };
            let peak = session
                .get_audiometerinformation()
                .and_then(|meter| meter.get_peak_value())
                .ok();
            found.push((
                Session {
                    pid,
                    display_name: session.get_display_name().unwrap_or_default(),
                    active: state == wasapi::SessionState::Active,
                    peak,
                },
                state,
            ));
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

    fn app_proc(pid: u32, parent: u32, path: &str, windowed: bool) -> AppProc {
        AppProc {
            entry: crate::audio::ProcEntry {
                pid,
                parent,
                exe: exe_file_name(Path::new(path)).unwrap_or_default(),
                started: 0,
            },
            path: std::path::PathBuf::from(path),
            windowed,
        }
    }

    fn session(pid: u32, active: bool, peak: Option<f32>) -> Session {
        Session { pid, display_name: String::new(), active, peak }
    }

    fn exes(apps: &[AudioApp]) -> Vec<(&str, bool)> {
        apps.iter().map(|a| (a.exe.as_str(), a.playing)).collect()
    }

    /// explorer 4; Overworld 7 with its web view 8; Discord 5 (window) with child 6;
    /// a player 9 (window) whose sound comes from its windowless helper 10; the game 20
    /// with a windowless audio child 21; a tray app 30 without a window.
    fn machine() -> Vec<AppProc> {
        vec![
            app_proc(4, 1, r"C:\Windows\explorer.exe", true),
            app_proc(7, 4, r"C:\Program Files\Overworld\overworld.exe", true),
            app_proc(8, 7, r"C:\EdgeWebView\msedgewebview2.exe", false),
            app_proc(5, 4, r"C:\Apps\Discord\Discord.exe", true),
            app_proc(6, 5, r"C:\Apps\Discord\Discord.exe", false),
            app_proc(9, 4, r"C:\Apps\Player\Player.exe", true),
            app_proc(10, 9, r"C:\Apps\Player\audio_helper.exe", false),
            app_proc(20, 4, r"D:\Games\X\game.exe", true),
            app_proc(21, 20, r"D:\Games\X\game_audio.exe", false),
            app_proc(30, 4, r"C:\Apps\Tray\tray.exe", false),
        ]
    }

    #[test]
    fn audio_apps_map_children_to_their_app_and_skip_overworld_and_the_game() {
        let sessions = [
            session(6, true, Some(0.3)),
            session(10, true, Some(0.2)),
            session(8, true, Some(0.5)),
            session(21, true, Some(0.5)),
            session(30, false, Some(0.0)),
            session(0, true, Some(0.1)),
            session(42, true, Some(0.1)),
            session(4, false, Some(0.0)),
        ];
        let apps = audio_apps(&sessions, &machine(), &[7, 20]);
        assert_eq!(exes(&apps), [("discord.exe", true), ("player.exe", true), ("tray.exe", false)]);
        assert_eq!(apps[1].name, "Player");
    }

    #[test]
    fn audio_apps_sort_playing_first_and_deduplicate_by_exe() {
        let sessions = [
            session(30, true, Some(0.0)),
            session(5, false, Some(0.0)),
            session(6, true, Some(0.4)),
        ];
        let apps = audio_apps(&sessions, &machine(), &[]);
        assert_eq!(exes(&apps), [("discord.exe", true), ("tray.exe", false)]);
    }

    #[test]
    fn an_active_session_without_a_meter_counts_as_playing() {
        let apps = audio_apps(&[session(30, true, None)], &machine(), &[]);
        assert_eq!(exes(&apps), [("tray.exe", true)]);
        let apps = audio_apps(&[session(30, false, None)], &machine(), &[]);
        assert_eq!(exes(&apps), [("tray.exe", false)]);
    }

    #[test]
    fn a_windowless_process_started_by_the_shell_stays_itself() {
        // tray.exe's parent is explorer (in the Windows folder, with a window): not mapped.
        let apps = audio_apps(&[session(30, true, Some(0.1))], &machine(), &[]);
        assert_eq!(exes(&apps), [("tray.exe", true)]);
    }

    #[test]
    fn a_second_overworld_instance_is_left_out_by_exe() {
        let mut procs = machine();
        procs.push(app_proc(50, 4, r"C:\Users\x\AppData\Local\Overworld\overworld.exe", true));
        let apps = audio_apps(&[session(50, true, Some(0.1))], &procs, &[7]);
        assert!(apps.is_empty(), "{apps:?}");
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
        let sessions = with_com(all_render_sessions).expect("com").expect("sessions");
        let procs = crate::platform::list_processes_with_windows();
        for (session, state) in &sessions {
            let exe = procs.iter().find(|p| p.pid == session.pid).map(|p| p.exe.clone());
            println!("{state:?} peak {:?} pid {} {:?}", session.peak, session.pid, exe);
        }
        println!("{:?}", list_audio_apps(None));
    }
}
