//! Polling for game start, stop and capture-target changes.
//!
//! The decisions live in pure code ([`WatchState::poll`], [`catalogue_due`] and the
//! matcher); the thread started by [`spawn`] only gathers inputs and calls them.

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::detect::matcher::{find_game_keeping_current, next_event, ProcInfo};
use crate::detect::{catalogue, steam};
use crate::platform;
use crate::types::{CaptureTarget, DetectEvent, Game, Settings};

/// How often running processes are checked.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// How often the installed-games catalogue is rebuilt.
pub const CATALOGUE_REFRESH: Duration = Duration::from_secs(600);

/// What the watcher believes is running, and what it last reported.
#[derive(Debug, Default)]
pub struct WatchState {
    current: Option<(Game, CaptureTarget)>,
    /// Last value given to `on_foreground` for the current game; `None` with no game.
    foreground: Option<bool>,
}

impl WatchState {
    /// The current game and its capture target, if one is running.
    pub fn current(&self) -> Option<&(Game, CaptureTarget)> {
        self.current.as_ref()
    }

    /// One poll: report every event that moves the state to what is running now, then
    /// whether the current game's capture target owns the foreground window, when that
    /// changed or a game just started.
    pub fn poll(
        &mut self,
        catalogue: &[Game],
        procs: &[ProcInfo],
        ignored_exes: &[String],
        foreground_pid: Option<u32>,
        on_event: &dyn Fn(DetectEvent),
        on_foreground: &dyn Fn(bool),
    ) {
        let found = find_game_keeping_current(
            self.current.as_ref(),
            catalogue,
            procs,
            ignored_exes,
            foreground_pid,
        );
        // At most two rounds: a switch between games is `GameStopped` then `GameStarted`.
        while let Some(event) = next_event(self.current.as_ref(), found.clone()) {
            match event {
                DetectEvent::GameStopped => {
                    self.current = None;
                    self.foreground = None;
                }
                DetectEvent::GameStarted { .. } | DetectEvent::TargetChanged { .. } => {
                    self.current = found.clone();
                }
            }
            on_event(event);
        }

        let now = self.current.as_ref().map(|(_, target)| foreground_pid == Some(target.pid));
        if now.is_some() && now != self.foreground {
            self.foreground = now;
            if let Some(is_foreground) = now {
                on_foreground(is_foreground);
            }
        }
    }
}

/// Whether the catalogue must be (re)built: never built, older than [`CATALOGUE_REFRESH`],
/// or built for a different list of manual games.
pub fn catalogue_due(
    built: Option<&(Instant, Vec<PathBuf>)>,
    now: Instant,
    manual_games: &[PathBuf],
) -> bool {
    match built {
        None => true,
        Some((at, manual)) => {
            now.duration_since(*at) >= CATALOGUE_REFRESH || manual.as_slice() != manual_games
        }
    }
}

/// `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`, if it exists.
fn epic_manifests_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("ProgramData")?)
        .join(r"Epic\EpicGamesLauncher\Data\Manifests");
    dir.is_dir().then_some(dir)
}

/// Stops the watcher thread when dropped (or by [`WatcherHandle::stop`]), waiting for the
/// poll in progress to finish.
pub struct WatcherHandle {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl WatcherHandle {
    /// Stops the watcher and waits for its thread to end. Same as dropping the handle.
    pub fn stop(self) {}
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        // Dropping the sender wakes the thread from its wait and ends its loop.
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            // A callback that drops the handle must not wait for its own thread.
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}

/// Starts the watcher thread: polls every [`POLL_INTERVAL`] (the first poll at once),
/// rebuilding the catalogue at start, every [`CATALOGUE_REFRESH`] and whenever the manual
/// games change. Settings are re-read on every poll.
pub fn spawn(
    get_settings: impl Fn() -> Settings + Send + 'static,
    on_event: impl Fn(DetectEvent) + Send + 'static,
    on_foreground: impl Fn(bool) + Send + 'static,
) -> WatcherHandle {
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name("game-watcher".into()).spawn(move || {
        let mut state = WatchState::default();
        let mut games: Vec<Game> = Vec::new();
        let mut built: Option<(Instant, Vec<PathBuf>)> = None;
        loop {
            let settings = get_settings();
            let now = Instant::now();
            if catalogue_due(built.as_ref(), now, &settings.manual_games) {
                games = catalogue::build(
                    steam::steam_root().as_deref(),
                    epic_manifests_dir().as_deref(),
                    &settings.manual_games,
                );
                built = Some((now, settings.manual_games.clone()));
            }
            let procs = platform::list_processes_with_windows();
            let foreground_pid = platform::foreground_pid();
            state.poll(
                &games,
                &procs,
                &settings.ignored_exes,
                foreground_pid,
                &on_event,
                &on_foreground,
            );

            match stop_rx.recv_timeout(POLL_INTERVAL) {
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    let thread = match spawned {
        Ok(thread) => Some(thread),
        Err(err) => {
            eprintln!("game watcher could not start: {err}");
            None
        }
    };
    WatcherHandle { stop: Some(stop_tx), thread }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::matcher::WindowInfo;
    use crate::types::GameSource;
    use std::cell::RefCell;

    fn steam_game(id: u32, dir: &str) -> Game {
        Game {
            id: format!("steam:{id}"),
            name: format!("Game {id}"),
            install_dir: PathBuf::from(dir),
            source: GameSource::Steam,
            steam_app_id: Some(id),
        }
    }

    fn proc(pid: u32, exe: &str, hwnd: isize, width: u32, height: u32) -> ProcInfo {
        ProcInfo {
            pid,
            exe: PathBuf::from(exe),
            window: Some(WindowInfo { hwnd, width, height, monitor_index: 0 }),
        }
    }

    #[derive(Debug, PartialEq)]
    enum Call {
        Event(DetectEvent),
        Foreground(bool),
    }

    /// Runs one poll and returns the callbacks it made, in order.
    fn poll(
        state: &mut WatchState,
        catalogue: &[Game],
        procs: &[ProcInfo],
        foreground_pid: Option<u32>,
    ) -> Vec<Call> {
        let calls = RefCell::new(Vec::new());
        state.poll(
            catalogue,
            procs,
            &[],
            foreground_pid,
            &|event| calls.borrow_mut().push(Call::Event(event)),
            &|fg| calls.borrow_mut().push(Call::Foreground(fg)),
        );
        calls.into_inner()
    }

    fn kinds(calls: &[Call]) -> Vec<String> {
        calls
            .iter()
            .map(|call| match call {
                Call::Event(DetectEvent::GameStarted { game, .. }) => {
                    format!("started {}", game.id)
                }
                Call::Event(DetectEvent::TargetChanged { target }) => {
                    format!("changed {}", target.pid)
                }
                Call::Event(DetectEvent::GameStopped) => "stopped".into(),
                Call::Foreground(fg) => format!("foreground {fg}"),
            })
            .collect()
    }

    #[test]
    fn game_start_reports_event_then_initial_foreground() {
        let catalogue = [steam_game(1, r"C:\Games\One")];
        let procs = [proc(7, r"C:\Games\One\one.exe", 70, 1920, 1080)];
        let mut state = WatchState::default();
        assert_eq!(
            kinds(&poll(&mut state, &catalogue, &procs, Some(99))),
            ["started steam:1", "foreground false"]
        );
        assert_eq!(state.current().map(|(_, t)| t.pid), Some(7));
    }

    #[test]
    fn foreground_reported_only_when_it_changes() {
        let catalogue = [steam_game(1, r"C:\Games\One")];
        let procs = [proc(7, r"C:\Games\One\one.exe", 70, 1920, 1080)];
        let mut state = WatchState::default();
        poll(&mut state, &catalogue, &procs, Some(7));
        assert!(poll(&mut state, &catalogue, &procs, Some(7)).is_empty());
        assert_eq!(kinds(&poll(&mut state, &catalogue, &procs, Some(99))), ["foreground false"]);
        assert_eq!(kinds(&poll(&mut state, &catalogue, &procs, Some(7))), ["foreground true"]);
    }

    #[test]
    fn game_exit_reports_stopped_and_nothing_more() {
        let catalogue = [steam_game(1, r"C:\Games\One")];
        let procs = [proc(7, r"C:\Games\One\one.exe", 70, 1920, 1080)];
        let mut state = WatchState::default();
        poll(&mut state, &catalogue, &procs, Some(7));
        assert_eq!(kinds(&poll(&mut state, &catalogue, &[], Some(7))), ["stopped"]);
        assert!(poll(&mut state, &catalogue, &[], None).is_empty());
        assert!(state.current().is_none());
    }

    #[test]
    fn switch_between_games_reports_stop_then_start_and_foreground_again() {
        let catalogue = [steam_game(1, r"C:\Games\One"), steam_game(2, r"C:\Games\Two")];
        let mut state = WatchState::default();
        poll(&mut state, &catalogue, &[proc(7, r"C:\Games\One\one.exe", 70, 800, 600)], Some(7));
        let calls = poll(
            &mut state,
            &catalogue,
            &[proc(8, r"C:\Games\Two\two.exe", 80, 800, 600)],
            Some(8),
        );
        assert_eq!(kinds(&calls), ["stopped", "started steam:2", "foreground true"]);
    }

    #[test]
    fn target_change_follows_new_process_and_its_foreground() {
        let catalogue = [steam_game(1, r"C:\Games\One")];
        let mut state = WatchState::default();
        poll(
            &mut state,
            &catalogue,
            &[proc(7, r"C:\Games\One\launcher.exe", 70, 800, 600)],
            Some(7),
        );
        let calls = poll(
            &mut state,
            &catalogue,
            &[proc(8, r"C:\Games\One\game.exe", 80, 1920, 1080)],
            Some(99),
        );
        assert_eq!(kinds(&calls), ["changed 8", "foreground false"]);
    }

    #[test]
    fn catalogue_due_at_start_after_refresh_interval_and_on_manual_change() {
        let start = Instant::now();
        let manual = vec![PathBuf::from(r"C:\Games\Foo\foo.exe")];
        let built = (start, manual.clone());
        assert!(catalogue_due(None, start, &manual));
        assert!(!catalogue_due(Some(&built), start + Duration::from_secs(599), &manual));
        assert!(catalogue_due(Some(&built), start + CATALOGUE_REFRESH, &manual));
        assert!(catalogue_due(Some(&built), start + Duration::from_secs(1), &[]));
    }

    #[test]
    fn handle_stops_thread_when_dropped() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        // A stand-in thread that, like the real loop, ends once the stop channel closes.
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        let thread = std::thread::spawn(move || {
            let _ = stop_rx.recv();
            flag.store(true, Ordering::SeqCst);
        });
        let handle = WatcherHandle { stop: Some(stop_tx), thread: Some(thread) };
        drop(handle);
        assert!(finished.load(Ordering::SeqCst));
    }

    #[test]
    #[ignore = "polls the real system for a few seconds; run manually"]
    fn spawned_watcher_stops_on_drop() {
        let settings = Settings {
            setup_complete: true,
            clips_dir: None,
            hotkey: "Alt+F10".into(),
            clip_seconds: 30,
            max_height: 1440,
            fps: 60,
            bitrate: crate::types::BitratePreset::Medium,
            autostart: false,
            manual_games: Vec::new(),
            ignored_exes: Vec::new(),
            force_legacy_capture: false,
            audio: crate::types::AudioSettings {
                microphone: None,
                mic_volume: 100,
                allowed_apps: Vec::new(),
            },
        };
        let handle = spawn(
            move || settings.clone(),
            |event| println!("{event:?}"),
            |fg| println!("foreground {fg}"),
        );
        std::thread::sleep(Duration::from_secs(3));
        let started = Instant::now();
        handle.stop();
        assert!(started.elapsed() < POLL_INTERVAL);
    }
}
