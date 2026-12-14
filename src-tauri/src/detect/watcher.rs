//! Polling for game start, stop and capture-target changes.
//!
//! The decisions live in pure code ([`WatchState::poll`], [`catalogue_due`] and the
//! matcher); the thread started by [`spawn`] only gathers inputs and calls them.

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::detect::matcher::{find_game_keeping_current, next_event, Found, ProcInfo};
use crate::detect::{catalogue, steam};
use crate::platform;
use crate::types::{CaptureTarget, DetectEvent, Game, Settings};

/// How often running processes are checked.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// How often the installed-games catalogue is rebuilt.
pub const CATALOGUE_REFRESH: Duration = Duration::from_secs(600);

/// What the watcher believes is running, what it last reported, and its catalogue.
#[derive(Debug, Default)]
pub struct WatchState {
    current: Option<(Game, CaptureTarget)>,
    /// Last value given to `on_foreground` for the current game; `None` with no game.
    foreground: Option<bool>,
    games: Vec<Game>,
    /// When the catalogue was built, and for which manual games.
    built: Option<(Instant, Vec<PathBuf>)>,
}

/// Where one watcher iteration gets its inputs.
pub struct Sources<'a> {
    pub settings: &'a dyn Fn() -> Settings,
    pub build_catalogue: &'a dyn Fn(&[PathBuf]) -> Vec<Game>,
    pub processes: &'a dyn Fn() -> Vec<ProcInfo>,
    pub foreground_pid: &'a dyn Fn() -> Option<u32>,
}

impl WatchState {
    /// The current game and its capture target, if one is running.
    pub fn current(&self) -> Option<&(Game, CaptureTarget)> {
        self.current.as_ref()
    }

    /// One iteration of the watcher loop: read the settings, rebuild the catalogue when
    /// due, gather the processes and the foreground pid, then [`poll`](Self::poll). A panic
    /// anywhere in it (inputs or callbacks) is caught and logged, so the next iteration
    /// still runs.
    pub fn tick(
        &mut self,
        now: Instant,
        sources: &Sources<'_>,
        on_event: &dyn Fn(DetectEvent),
        on_foreground: &dyn Fn(bool),
    ) {
        let iteration = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.tick_unguarded(now, sources, on_event, on_foreground)
        }));
        if let Err(payload) = iteration {
            // The catalogue may have been mid-update; rebuild it on the next iteration.
            self.built = None;
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            log_error(&format!("game watcher iteration panicked: {message}"));
        }
    }

    fn tick_unguarded(
        &mut self,
        now: Instant,
        sources: &Sources<'_>,
        on_event: &dyn Fn(DetectEvent),
        on_foreground: &dyn Fn(bool),
    ) {
        let settings = (sources.settings)();
        if catalogue_due(self.built.as_ref(), now, &settings.manual_games) {
            self.games = (sources.build_catalogue)(&settings.manual_games);
            self.built = Some((now, settings.manual_games.clone()));
        }
        let procs = (sources.processes)();
        let foreground_pid = (sources.foreground_pid)();
        let games = std::mem::take(&mut self.games);
        self.poll(&games, &procs, &settings.ignored_exes, foreground_pid, on_event, on_foreground);
        self.games = games;
    }

    /// One poll: report every event that moves the state to what is running now, then
    /// whether the current game's capture target owns the foreground window, when that
    /// changed or a game just started. While the current game runs without a window its
    /// target is kept, nothing is emitted, and it counts as not in the foreground.
    pub fn poll(
        &mut self,
        catalogue: &[Game],
        procs: &[ProcInfo],
        ignored_exes: &[String],
        foreground_pid: Option<u32>,
        on_event: &dyn Fn(DetectEvent),
        on_foreground: &dyn Fn(bool),
    ) {
        let (found, windowed) = match find_game_keeping_current(
            self.current.as_ref(),
            catalogue,
            procs,
            ignored_exes,
            foreground_pid,
        ) {
            Found::Nothing => (None, false),
            Found::Game(game, target) => (Some((game, target)), true),
            Found::CurrentWithoutWindow => (self.current.clone(), false),
        };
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

        let now =
            self.current.as_ref().map(|(_, target)| windowed && foreground_pid == Some(target.pid));
        if now.is_some() && now != self.foreground {
            self.foreground = now;
            if let Some(is_foreground) = now {
                on_foreground(is_foreground);
            }
        }
    }
}

/// Reports a watcher failure.
fn log_error(message: &str) {
    crate::applog::error(message);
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
    spawn_with_catalogue(installed_games, get_settings, on_event, on_foreground)
}

/// The catalogue of installed games: Steam, Epic and the manual games.
pub fn installed_games(manual: &[PathBuf]) -> Vec<Game> {
    catalogue::build(steam::steam_root().as_deref(), epic_manifests_dir().as_deref(), manual)
}

/// [`spawn`] with the catalogue built by `build_catalogue` (given the manual games) instead
/// of [`installed_games`]. Tests use it to watch only a program of their own.
pub fn spawn_with_catalogue(
    build_catalogue: impl Fn(&[PathBuf]) -> Vec<Game> + Send + 'static,
    get_settings: impl Fn() -> Settings + Send + 'static,
    on_event: impl Fn(DetectEvent) + Send + 'static,
    on_foreground: impl Fn(bool) + Send + 'static,
) -> WatcherHandle {
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name("game-watcher".into()).spawn(move || {
        let mut state = WatchState::default();
        let sources = Sources {
            settings: &get_settings,
            build_catalogue: &build_catalogue,
            processes: &platform::list_processes_with_windows,
            foreground_pid: &platform::foreground_pid,
        };
        loop {
            state.tick(Instant::now(), &sources, &on_event, &on_foreground);

            match stop_rx.recv_timeout(POLL_INTERVAL) {
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    let thread = match spawned {
        Ok(thread) => Some(thread),
        Err(err) => {
            log_error(&format!("game watcher could not start: {err}"));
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
            window: Some(WindowInfo { hwnd, width, height, monitor_index: 0, cloaked: false }),
        }
    }

    fn windowless(pid: u32, exe: &str) -> ProcInfo {
        ProcInfo { pid, exe: PathBuf::from(exe), window: None }
    }

    fn cloaked(mut proc: ProcInfo) -> ProcInfo {
        if let Some(window) = proc.window.as_mut() {
            window.cloaked = true;
        }
        proc
    }

    fn settings() -> Settings {
        Settings {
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
                ..Default::default()
            },
            save_sound: true,
            ingame_notification: true,
            ffmpeg_custom_path: None,
            desktop_capture: false,
            desktop_monitor: None,
            screenshot_hotkey: None,
            normalise_loudness: true,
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
    fn current_game_without_window_emits_nothing_until_window_returns() {
        let catalogue = [steam_game(1, r"C:\Games\One")];
        let mut state = WatchState::default();
        let game = r"C:\Games\One\one.exe";
        poll(&mut state, &catalogue, &[proc(7, game, 70, 1920, 1080)], Some(7));
        assert_eq!(
            kinds(&poll(&mut state, &catalogue, &[windowless(7, game)], Some(7))),
            ["foreground false"]
        );
        for _ in 0..3 {
            assert!(poll(&mut state, &catalogue, &[windowless(7, game)], Some(7)).is_empty());
        }
        assert_eq!(state.current().map(|(_, t)| t.hwnd), Some(70));
        let calls = poll(&mut state, &catalogue, &[proc(7, game, 71, 1920, 1080)], Some(7));
        assert_eq!(kinds(&calls), ["changed 7", "foreground true"]);
    }

    #[test]
    fn current_game_without_window_is_kept_while_second_game_has_one() {
        let catalogue = [steam_game(1, r"C:\Games\One"), steam_game(2, r"C:\Games\Two")];
        let mut state = WatchState::default();
        let one = r"C:\Games\One\one.exe";
        let two = proc(8, r"C:\Games\Two\two.exe", 80, 3840, 2160);
        poll(&mut state, &catalogue, &[proc(7, one, 70, 1920, 1080), two.clone()], Some(7));
        let procs = [windowless(7, one), two.clone()];
        assert_eq!(kinds(&poll(&mut state, &catalogue, &procs, Some(8))), ["foreground false"]);
        for _ in 0..3 {
            assert!(poll(&mut state, &catalogue, &procs, Some(8)).is_empty());
        }
        let back = [proc(7, one, 70, 1920, 1080), two];
        assert_eq!(kinds(&poll(&mut state, &catalogue, &back, Some(7))), ["foreground true"]);
        assert_eq!(state.current().map(|(g, _)| g.id.as_str()), Some("steam:1"));
    }

    #[test]
    fn current_game_exit_starts_other_running_game_in_same_poll() {
        let catalogue = [steam_game(1, r"C:\Games\One"), steam_game(2, r"C:\Games\Two")];
        let mut state = WatchState::default();
        let two = proc(8, r"C:\Games\Two\two.exe", 80, 3840, 2160);
        poll(
            &mut state,
            &catalogue,
            &[proc(7, r"C:\Games\One\one.exe", 70, 800, 600), two.clone()],
            Some(7),
        );
        let calls = poll(&mut state, &catalogue, &[two], Some(8));
        assert_eq!(kinds(&calls), ["stopped", "started steam:2", "foreground true"]);
    }

    #[test]
    fn cloaked_window_does_not_start_game() {
        let catalogue = [steam_game(1, r"C:\Games\One")];
        let mut state = WatchState::default();
        let procs = [cloaked(proc(7, r"C:\Games\One\one.exe", 70, 1920, 1080))];
        assert!(poll(&mut state, &catalogue, &procs, Some(7)).is_empty());
        assert!(state.current().is_none());
    }

    #[test]
    fn current_game_window_becoming_cloaked_emits_nothing() {
        let catalogue = [steam_game(1, r"C:\Games\One")];
        let mut state = WatchState::default();
        let visible = proc(7, r"C:\Games\One\one.exe", 70, 1920, 1080);
        poll(&mut state, &catalogue, std::slice::from_ref(&visible), None);
        assert!(poll(&mut state, &catalogue, &[cloaked(visible)], None).is_empty());
        assert_eq!(state.current().map(|(_, t)| t.hwnd), Some(70));
    }

    #[test]
    fn ignoring_the_running_program_stops_it_at_the_next_poll() {
        let catalogue = [steam_game(1, r"C:\Games\Tool")];
        let procs = [
            proc(7, r"C:\Games\Tool\overlay.exe", 70, 150, 150),
            windowless(9, r"C:\Games\Tool\updater.exe"),
        ];
        let mut state = WatchState::default();
        poll(&mut state, &catalogue, &procs, Some(7));
        let calls = RefCell::new(Vec::new());
        state.poll(
            &catalogue,
            &procs,
            &["overlay.exe".to_string()],
            Some(7),
            &|event| calls.borrow_mut().push(Call::Event(event)),
            &|fg| calls.borrow_mut().push(Call::Foreground(fg)),
        );
        assert_eq!(kinds(&calls.into_inner()), ["stopped"]);
        assert!(state.current().is_none());
    }

    #[test]
    fn panicking_callback_does_not_stop_later_polls() {
        let procs = RefCell::new(vec![proc(7, r"C:\Games\One\one.exe", 70, 1920, 1080)]);
        let builds = std::cell::Cell::new(0);
        let build_catalogue = |_: &[PathBuf]| {
            builds.set(builds.get() + 1);
            vec![steam_game(1, r"C:\Games\One")]
        };
        let sources = Sources {
            settings: &settings,
            build_catalogue: &build_catalogue,
            processes: &|| procs.borrow().clone(),
            foreground_pid: &|| None,
        };
        let events = RefCell::new(Vec::new());
        let on_event = |event: DetectEvent| {
            if events.borrow().is_empty() {
                events.borrow_mut().push("panicked".to_string());
                panic!("callback failure (expected by this test)");
            }
            events.borrow_mut().push(format!("{event:?}"));
        };
        let mut state = WatchState::default();
        let now = Instant::now();
        state.tick(now, &sources, &on_event, &|_| {});
        procs.borrow_mut().clear();
        state.tick(now, &sources, &on_event, &|_| {});
        assert_eq!(*events.borrow(), ["panicked", "GameStopped"]);
        // The panicked iteration may have left the catalogue half-updated: it is rebuilt.
        assert_eq!(builds.get(), 2);
    }

    #[test]
    #[ignore = "polls the real system for a few seconds; run manually"]
    fn spawned_watcher_stops_on_drop() {
        let handle =
            spawn(settings, |event| println!("{event:?}"), |fg| println!("foreground {fg}"));
        std::thread::sleep(Duration::from_secs(3));
        let started = Instant::now();
        handle.stop();
        assert!(started.elapsed() < POLL_INTERVAL);
    }
}
