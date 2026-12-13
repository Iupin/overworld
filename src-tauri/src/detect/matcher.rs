//! Matching a running process to a catalogued game.

use std::path::{Path, PathBuf};

use crate::types::{CaptureTarget, DetectEvent, Game};

/// A visible top-level window: `width`/`height` are the client area in pixels;
/// `monitor_index` is the DXGI output index of the monitor it is (mostly) on. A `cloaked`
/// window (e.g. on another virtual desktop) is not on screen: it cannot start a game, but
/// it still counts as the current game's window.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub width: u32,
    pub height: u32,
    pub monitor_index: u32,
    pub cloaked: bool,
}

/// A running process and its largest visible top-level window (uncloaked preferred), if any.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcInfo {
    pub pid: u32,
    pub exe: PathBuf,
    pub window: Option<WindowInfo>,
}

/// Helper processes that live in game folders but are never the game itself.
pub const BUILTIN_IGNORED_EXES: [&str; 8] = [
    "UnityCrashHandler64.exe",
    "UnityCrashHandler32.exe",
    "CrashReportClient.exe",
    "EasyAntiCheat.exe",
    "EasyAntiCheat_EOS.exe",
    "BEService.exe",
    "QtWebEngineProcess.exe",
    "vc_redist.x64.exe",
];

/// Lowercased, backslash-separated, without trailing separators.
fn normalize(path: &Path) -> String {
    path.to_string_lossy().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
}

/// Whether `exe` is inside `install_dir`, or is `install_dir` itself (manual games).
fn is_inside(exe: &Path, install_dir: &Path) -> bool {
    let exe = normalize(exe);
    let dir = normalize(install_dir);
    !dir.is_empty()
        && (exe == dir || exe.strip_prefix(&dir).is_some_and(|rest| rest.starts_with('\\')))
}

/// Built-in or user-ignored, by file name, case-insensitively. A user entry that is a full
/// path (saved by an older version) counts by its file name.
fn is_ignored(exe: &Path, ignored_exes: &[String]) -> bool {
    let Some(name) = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
        return true;
    };
    BUILTIN_IGNORED_EXES.iter().any(|i| i.to_lowercase() == name)
        || ignored_exes
            .iter()
            .any(|i| crate::settings::normalize_app(i).is_some_and(|i| i == name))
}

/// The running game and the window to capture. Only processes with a visible, uncloaked
/// window whose exe is inside a game's `install_dir` and not ignored are candidates; of
/// those the foreground process wins, else the one with the largest window area.
pub fn find_game(
    catalogue: &[Game],
    procs: &[ProcInfo],
    ignored_exes: &[String],
    foreground_pid: Option<u32>,
) -> Option<(Game, CaptureTarget)> {
    pick(catalogue, procs, ignored_exes, foreground_pid, false)
}

/// The game a process belongs to, unless its exe is ignored.
fn game_of<'a>(
    catalogue: &'a [Game],
    proc: &ProcInfo,
    ignored_exes: &[String],
) -> Option<&'a Game> {
    if is_ignored(&proc.exe, ignored_exes) {
        return None;
    }
    catalogue.iter().find(|g| is_inside(&proc.exe, &g.install_dir))
}

/// [`find_game`], optionally also accepting cloaked windows.
fn pick(
    catalogue: &[Game],
    procs: &[ProcInfo],
    ignored_exes: &[String],
    foreground_pid: Option<u32>,
    allow_cloaked: bool,
) -> Option<(Game, CaptureTarget)> {
    let candidates = procs.iter().filter_map(|proc| {
        let window = proc.window.as_ref().filter(|w| allow_cloaked || !w.cloaked)?;
        let game = game_of(catalogue, proc, ignored_exes)?;
        Some((game, proc, window))
    });

    let mut best: Option<(&Game, &ProcInfo, &WindowInfo)> = None;
    for candidate in candidates {
        let (_, proc, window) = candidate;
        if foreground_pid == Some(proc.pid) {
            best = Some(candidate);
            break;
        }
        let area = u64::from(window.width) * u64::from(window.height);
        if best.is_none_or(|(_, _, b)| area > u64::from(b.width) * u64::from(b.height)) {
            best = Some(candidate);
        }
    }

    best.map(|(game, proc, window)| {
        let target = CaptureTarget {
            pid: proc.pid,
            hwnd: window.hwnd,
            monitor_index: window.monitor_index,
            exe: proc.exe.clone(),
            width: window.width,
            height: window.height,
        };
        (game.clone(), target)
    })
}

/// What [`find_game_keeping_current`] sees running.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// No game.
    Nothing,
    /// This game, captured through this target.
    Game(Game, CaptureTarget),
    /// The current game is still running but has no window right now.
    CurrentWithoutWindow,
}

/// Like [`find_game`], but the `current` game stays the game for as long as any of its
/// non-ignored processes is alive, windowed or not, whatever else runs or has the
/// foreground. Its capture target may change, preferring uncloaked windows but accepting
/// cloaked ones (e.g. on another virtual desktop). Only once it has exited can another game
/// be found, and starting a game always needs a visible, uncloaked window.
///
/// When the current target's exe has become ignored, the game stays current only if
/// another non-ignored process of it has a window; a windowless helper does not keep it.
pub fn find_game_keeping_current(
    current: Option<&(Game, CaptureTarget)>,
    catalogue: &[Game],
    procs: &[ProcInfo],
    ignored_exes: &[String],
    foreground_pid: Option<u32>,
) -> Found {
    if let Some((game, target)) = current {
        let only = std::slice::from_ref(game);
        if procs.iter().any(|proc| game_of(only, proc, ignored_exes).is_some()) {
            let windowed = pick(only, procs, ignored_exes, foreground_pid, false)
                .or_else(|| pick(only, procs, ignored_exes, foreground_pid, true));
            match windowed {
                Some((game, target)) => return Found::Game(game, target),
                None if !is_ignored(&target.exe, ignored_exes) => {
                    return Found::CurrentWithoutWindow
                }
                None => {}
            }
        }
    }
    match find_game(catalogue, procs, ignored_exes, foreground_pid) {
        Some((game, target)) => Found::Game(game, target),
        None => Found::Nothing,
    }
}

/// The event that moves the watcher from `current` to `found`, if any. The same game with
/// any change of target (pid, window, size or monitor) is `TargetChanged`. A different game
/// than the current one yields `GameStopped` first; calling again with no current game
/// then yields its `GameStarted`.
pub fn next_event(
    current: Option<&(Game, CaptureTarget)>,
    found: Option<(Game, CaptureTarget)>,
) -> Option<DetectEvent> {
    match (current, found) {
        (None, None) => None,
        (None, Some((game, target))) => Some(DetectEvent::GameStarted { game, target }),
        (Some(_), None) => Some(DetectEvent::GameStopped),
        (Some((current_game, current_target)), Some((game, target))) => {
            if current_game.id != game.id {
                Some(DetectEvent::GameStopped)
            } else if *current_target != target {
                Some(DetectEvent::TargetChanged { target })
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::GameSource;

    fn steam_game(id: u32, dir: &str) -> Game {
        Game {
            id: format!("steam:{id}"),
            name: format!("Game {id}"),
            install_dir: PathBuf::from(dir),
            source: GameSource::Steam,
            steam_app_id: Some(id),
        }
    }

    fn hades() -> Game {
        steam_game(1145360, r"C:\Games\Hades")
    }

    fn proc(pid: u32, exe: &str, window: Option<(isize, u32, u32)>) -> ProcInfo {
        ProcInfo {
            pid,
            exe: PathBuf::from(exe),
            window: window.map(|(hwnd, width, height)| WindowInfo {
                hwnd,
                width,
                height,
                monitor_index: 0,
                cloaked: false,
            }),
        }
    }

    fn cloaked(mut proc: ProcInfo) -> ProcInfo {
        if let Some(window) = proc.window.as_mut() {
            window.cloaked = true;
        }
        proc
    }

    fn target(pid: u32, hwnd: isize, width: u32, height: u32) -> CaptureTarget {
        CaptureTarget {
            pid,
            hwnd,
            monitor_index: 0,
            exe: PathBuf::from(r"C:\Games\Hades\Hades.exe"),
            width,
            height,
        }
    }

    fn found_pid(found: Option<(Game, CaptureTarget)>) -> Option<(String, u32)> {
        found.map(|(game, target)| (game.id, target.pid))
    }

    fn tracked_pid(found: Found) -> Option<(String, u32)> {
        match found {
            Found::Game(game, target) => Some((game.id, target.pid)),
            Found::Nothing | Found::CurrentWithoutWindow => None,
        }
    }

    #[test]
    fn exe_inside_install_dir_matches() {
        let procs = [proc(7, r"C:\Games\Hades\x64\Hades.exe", Some((70, 1920, 1080)))];
        let (game, target) = find_game(&[hades()], &procs, &[], None).unwrap();
        assert_eq!(game, hades());
        assert_eq!(
            target,
            CaptureTarget {
                pid: 7,
                hwnd: 70,
                monitor_index: 0,
                exe: PathBuf::from(r"C:\Games\Hades\x64\Hades.exe"),
                width: 1920,
                height: 1080,
            }
        );
    }

    #[test]
    fn exe_outside_install_dir_never_matches() {
        let procs = [
            proc(7, r"C:\Games\Hades II\Hades2.exe", Some((70, 1920, 1080))),
            proc(8, r"C:\Games\HadesTools.exe", Some((80, 800, 600))),
        ];
        assert_eq!(find_game(&[hades()], &procs, &[], None), None);
    }

    #[test]
    fn manual_game_matches_only_its_exact_exe() {
        let manual = crate::detect::catalogue::manual_game(Path::new(r"C:\Games\Foo\foo.exe"));
        let procs = [
            proc(7, r"C:\Games\Foo\launcher.exe", Some((70, 1920, 1080))),
            proc(8, r"C:\Games\Foo\foo.exe", Some((80, 800, 600))),
        ];
        assert_eq!(find_game(&[manual], &procs, &[], None).unwrap().1.pid, 8);
    }

    #[test]
    fn process_without_window_never_matches() {
        let procs = [proc(7, r"C:\Games\Hades\Hades.exe", None)];
        assert_eq!(find_game(&[hades()], &procs, &[], Some(7)), None);
    }

    #[test]
    fn paths_compare_case_insensitively() {
        let procs = [proc(7, r"c:\GAMES\hades\HADES.EXE", Some((70, 1920, 1080)))];
        assert_eq!(
            found_pid(find_game(&[hades()], &procs, &[], None)),
            Some(("steam:1145360".into(), 7))
        );
    }

    #[test]
    fn builtin_ignored_exe_skipped() {
        for exe in BUILTIN_IGNORED_EXES {
            let procs = [proc(
                7,
                &format!(r"C:\Games\Hades\{}", exe.to_uppercase()),
                Some((70, 1920, 1080)),
            )];
            assert_eq!(find_game(&[hades()], &procs, &[], Some(7)), None, "{exe}");
        }
    }

    #[test]
    fn user_ignored_exe_skipped_case_insensitively() {
        let procs = [
            proc(7, r"C:\Games\Hades\Launcher.exe", Some((70, 1920, 1080))),
            proc(8, r"C:\Games\Hades\Hades.exe", Some((80, 800, 600))),
        ];
        let ignored = ["launcher.EXE".to_string()];
        assert_eq!(find_game(&[hades()], &procs, &ignored, Some(7)).unwrap().1.pid, 8);
    }

    #[test]
    fn user_ignored_exe_given_as_a_full_path_matches_by_file_name() {
        let procs = [
            proc(7, r"C:\Games\Hades\Launcher.exe", Some((70, 1920, 1080))),
            proc(8, r"C:\Games\Hades\Hades.exe", Some((80, 800, 600))),
        ];
        let ignored = [r" D:\Elsewhere\LAUNCHER.exe ".to_string()];
        assert_eq!(find_game(&[hades()], &procs, &ignored, Some(7)).unwrap().1.pid, 8);
    }

    #[test]
    fn foreground_process_wins_within_game() {
        let procs = [
            proc(7, r"C:\Games\Hades\Big.exe", Some((70, 3840, 2160))),
            proc(8, r"C:\Games\Hades\Hades.exe", Some((80, 800, 600))),
        ];
        assert_eq!(find_game(&[hades()], &procs, &[], Some(8)).unwrap().1.pid, 8);
    }

    #[test]
    fn largest_window_wins_without_foreground() {
        let procs = [
            proc(7, r"C:\Games\Hades\Small.exe", Some((70, 800, 600))),
            proc(8, r"C:\Games\Hades\Hades.exe", Some((80, 2560, 1440))),
            proc(9, r"C:\Games\Hades\Medium.exe", Some((90, 1920, 1080))),
        ];
        assert_eq!(find_game(&[hades()], &procs, &[], Some(1234)).unwrap().1.pid, 8);
    }

    #[test]
    fn foreground_game_wins_when_no_game_is_current() {
        let other = steam_game(42, r"D:\Steam\common\Other");
        let procs = [
            proc(7, r"C:\Games\Hades\Hades.exe", Some((70, 3840, 2160))),
            proc(8, r"D:\Steam\common\Other\other.exe", Some((80, 800, 600))),
        ];
        let found = find_game_keeping_current(None, &[hades(), other], &procs, &[], Some(8));
        assert_eq!(tracked_pid(found), Some(("steam:42".into(), 8)));
    }

    #[test]
    fn current_game_sticks_when_second_game_starts() {
        let other = steam_game(42, r"D:\Steam\common\Other");
        let current = (hades(), target(7, 70, 1920, 1080));
        let procs = [
            proc(7, r"C:\Games\Hades\Hades.exe", Some((70, 1920, 1080))),
            proc(8, r"D:\Steam\common\Other\other.exe", Some((80, 3840, 2160))),
        ];
        let found =
            find_game_keeping_current(Some(&current), &[other, hades()], &procs, &[], Some(8));
        assert_eq!(tracked_pid(found), Some(("steam:1145360".into(), 7)));
    }

    #[test]
    fn other_game_found_once_current_game_exits() {
        let other = steam_game(42, r"D:\Steam\common\Other");
        let current = (hades(), target(7, 70, 1920, 1080));
        let procs = [proc(8, r"D:\Steam\common\Other\other.exe", Some((80, 3840, 2160)))];
        let found = find_game_keeping_current(Some(&current), &[hades(), other], &procs, &[], None);
        assert_eq!(tracked_pid(found), Some(("steam:42".into(), 8)));
    }

    #[test]
    fn game_start_emits_game_started() {
        let found = (hades(), target(7, 70, 1920, 1080));
        assert_eq!(
            next_event(None, Some(found.clone())),
            Some(DetectEvent::GameStarted { game: found.0, target: found.1 })
        );
    }

    #[test]
    fn game_exit_emits_game_stopped() {
        let current = (hades(), target(7, 70, 1920, 1080));
        assert_eq!(next_event(Some(&current), None), Some(DetectEvent::GameStopped));
    }

    #[test]
    fn launcher_handoff_emits_target_changed() {
        let current = (hades(), target(7, 70, 800, 600));
        let found = (hades(), target(8, 80, 800, 600));
        assert_eq!(
            next_event(Some(&current), Some(found.clone())),
            Some(DetectEvent::TargetChanged { target: found.1 })
        );
    }

    #[test]
    fn new_window_in_same_process_emits_target_changed() {
        let current = (hades(), target(7, 70, 800, 600));
        let found = (hades(), target(7, 71, 800, 600));
        assert_eq!(
            next_event(Some(&current), Some(found.clone())),
            Some(DetectEvent::TargetChanged { target: found.1 })
        );
    }

    #[test]
    fn resize_emits_target_changed() {
        let current = (hades(), target(7, 70, 1920, 1080));
        let found = (hades(), target(7, 70, 2560, 1440));
        assert_eq!(
            next_event(Some(&current), Some(found.clone())),
            Some(DetectEvent::TargetChanged { target: found.1 })
        );
    }

    #[test]
    fn no_change_emits_nothing() {
        let current = (hades(), target(7, 70, 1920, 1080));
        assert_eq!(next_event(Some(&current), Some(current.clone())), None);
        assert_eq!(next_event(None, None), None);
    }

    #[test]
    fn different_game_emits_game_stopped_first() {
        let current = (hades(), target(7, 70, 1920, 1080));
        let found = (steam_game(42, r"D:\Steam\common\Other"), target(8, 80, 1920, 1080));
        assert_eq!(next_event(Some(&current), Some(found)), Some(DetectEvent::GameStopped));
    }

    #[test]
    fn cloaked_window_does_not_start_game() {
        let procs = [cloaked(proc(7, r"C:\Games\Hades\Hades.exe", Some((70, 1920, 1080))))];
        assert_eq!(find_game(&[hades()], &procs, &[], Some(7)), None);
        assert_eq!(
            find_game_keeping_current(None, &[hades()], &procs, &[], Some(7)),
            Found::Nothing
        );
    }

    #[test]
    fn current_game_with_cloaked_window_keeps_its_target() {
        let current = (hades(), target(7, 70, 1920, 1080));
        let procs = [cloaked(proc(7, r"C:\Games\Hades\Hades.exe", Some((70, 1920, 1080))))];
        let found = find_game_keeping_current(Some(&current), &[hades()], &procs, &[], None);
        assert_eq!(found, Found::Game(current.0, current.1));
    }

    #[test]
    fn uncloaked_window_preferred_for_current_game() {
        let current = (hades(), target(7, 70, 3840, 2160));
        let procs = [
            cloaked(proc(7, r"C:\Games\Hades\Hades.exe", Some((70, 3840, 2160)))),
            proc(8, r"C:\Games\Hades\Other.exe", Some((80, 800, 600))),
        ];
        let found = find_game_keeping_current(Some(&current), &[hades()], &procs, &[], None);
        assert_eq!(tracked_pid(found), Some(("steam:1145360".into(), 8)));
    }

    #[test]
    fn current_game_without_window_is_kept_while_its_process_lives() {
        let other = steam_game(42, r"D:\Steam\common\Other");
        let current = (hades(), target(7, 70, 1920, 1080));
        let procs = [
            proc(7, r"C:\Games\Hades\Hades.exe", None),
            proc(8, r"D:\Steam\common\Other\other.exe", Some((80, 3840, 2160))),
        ];
        let found =
            find_game_keeping_current(Some(&current), &[other, hades()], &procs, &[], Some(8));
        assert_eq!(found, Found::CurrentWithoutWindow);
    }

    #[test]
    fn ignored_process_does_not_keep_current_game_alive() {
        let other = steam_game(42, r"D:\Steam\common\Other");
        let current = (hades(), target(7, 70, 1920, 1080));
        let procs = [
            proc(9, r"C:\Games\Hades\UnityCrashHandler64.exe", None),
            proc(8, r"D:\Steam\common\Other\other.exe", Some((80, 3840, 2160))),
        ];
        let found = find_game_keeping_current(Some(&current), &[hades(), other], &procs, &[], None);
        assert_eq!(tracked_pid(found), Some(("steam:42".into(), 8)));
    }

    fn overlay_target() -> CaptureTarget {
        CaptureTarget {
            pid: 7,
            hwnd: 70,
            monitor_index: 0,
            exe: PathBuf::from(r"C:\Games\Hades\Overlay.exe"),
            width: 150,
            height: 150,
        }
    }

    #[test]
    fn ignoring_the_current_target_stops_the_game_even_with_a_windowless_helper_alive() {
        let current = (hades(), overlay_target());
        let procs = [
            proc(7, r"C:\Games\Hades\Overlay.exe", Some((70, 150, 150))),
            proc(9, r"C:\Games\Hades\helper.exe", None),
        ];
        let ignored = ["overlay.exe".to_string()];
        let found = find_game_keeping_current(Some(&current), &[hades()], &procs, &ignored, Some(7));
        assert_eq!(found, Found::Nothing);
        assert_eq!(next_event(Some(&current), None), Some(DetectEvent::GameStopped));
    }

    #[test]
    fn ignoring_the_current_target_moves_to_another_window_of_the_game() {
        let current = (hades(), overlay_target());
        let procs = [
            proc(7, r"C:\Games\Hades\Overlay.exe", Some((70, 150, 150))),
            proc(8, r"C:\Games\Hades\Hades.exe", Some((80, 1920, 1080))),
        ];
        let ignored = ["overlay.exe".to_string()];
        let found = find_game_keeping_current(Some(&current), &[hades()], &procs, &ignored, Some(7));
        assert_eq!(tracked_pid(found), Some(("steam:1145360".into(), 8)));
    }

    #[test]
    fn ignoring_the_current_target_lets_another_running_game_start() {
        let other = steam_game(42, r"D:\Steam\common\Other");
        let current = (hades(), overlay_target());
        let procs = [
            proc(7, r"C:\Games\Hades\Overlay.exe", Some((70, 150, 150))),
            proc(8, r"D:\Steam\common\Other\other.exe", Some((80, 1920, 1080))),
        ];
        let ignored = ["Overlay".to_string()];
        let found =
            find_game_keeping_current(Some(&current), &[hades(), other], &procs, &ignored, None);
        assert_eq!(tracked_pid(found), Some(("steam:42".into(), 8)));
    }

    #[test]
    fn monitor_change_emits_target_changed() {
        let current = (hades(), target(7, 70, 1920, 1080));
        let mut moved = current.clone();
        moved.1.monitor_index = 1;
        assert_eq!(
            next_event(Some(&current), Some(moved.clone())),
            Some(DetectEvent::TargetChanged { target: moved.1 })
        );
    }
}
