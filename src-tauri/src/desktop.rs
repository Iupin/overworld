//! Desktop capture: the "Desktop" library entry clips are filed under when no game is
//! detected, and the choice of the screen to record.
//!
//! `ddagrab` takes a DXGI output index on the graphics adapter FFmpeg opens by default (the
//! first one), so only that adapter's screens are offered (see `platform::list_screens`).

use std::path::PathBuf;

use crate::types::{CaptureTarget, Game, GameSource, Monitor};

/// The library id of clips saved in desktop capture while no game was detected.
pub const DESKTOP_GAME_ID: &str = "desktop";
/// Their game name, which is also their folder in the clips folder.
pub const DESKTOP_NAME: &str = "Desktop";

/// The "game" of a desktop-capture recording while no game is detected.
pub fn desktop_game() -> Game {
    Game {
        id: DESKTOP_GAME_ID.into(),
        name: DESKTOP_NAME.into(),
        install_dir: PathBuf::new(),
        source: GameSource::Manual,
        steam_app_id: None,
    }
}

/// A screen `ddagrab` can record.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub monitor: Monitor,
    /// `ddagrab`'s `output_idx`.
    pub output_index: u32,
}

/// The screen to record for the stored choice `wanted` (a [`Monitor::id`]; `None` = the
/// primary): that screen if it is connected; else the primary (the first listed if none is
/// marked primary), with `true` when a chosen screen is missing. `None` without screens.
pub fn choose_screen(screens: &[Screen], wanted: Option<&str>) -> Option<(Screen, bool)> {
    if let Some(id) = wanted {
        if let Some(screen) = screens.iter().find(|s| s.monitor.id.eq_ignore_ascii_case(id)) {
            return Some((screen.clone(), false));
        }
    }
    let primary = screens
        .iter()
        .find(|s| s.monitor.primary)
        .or_else(|| screens.first())?;
    Some((primary.clone(), wanted.is_some()))
}

/// What the recorder captures for `screen`: no process or window, the screen's output index
/// and native size.
pub fn target_for(screen: &Screen) -> CaptureTarget {
    CaptureTarget {
        pid: 0,
        hwnd: 0,
        monitor_index: screen.output_index,
        exe: PathBuf::new(),
        width: screen.monitor.width,
        height: screen.monitor.height,
    }
}

/// The screens desktop capture can record (see [`crate::platform::list_screens`]).
pub fn list_monitors() -> Vec<Monitor> {
    crate::platform::list_screens().into_iter().map(|s| s.monitor).collect()
}

/// "Display N" for the screen listed `position`th (from 0).
pub fn display_name(position: usize) -> String {
    format!("Display {}", position + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(n: u32, primary: bool) -> Screen {
        Screen {
            monitor: Monitor {
                id: format!(r"\\.\DISPLAY{}", n + 1),
                name: display_name(n as usize),
                width: 1920 + n,
                height: 1080,
                primary,
            },
            output_index: n,
        }
    }

    #[test]
    fn the_chosen_screen_is_recorded_when_connected() {
        let screens = [screen(0, true), screen(1, false)];
        assert_eq!(choose_screen(&screens, Some(r"\\.\DISPLAY2")), Some((screen(1, false), false)));
        // Device names are compared ignoring case.
        assert_eq!(choose_screen(&screens, Some(r"\\.\display2")), Some((screen(1, false), false)));
    }

    #[test]
    fn no_choice_records_the_primary_without_a_warning() {
        let screens = [screen(0, false), screen(1, true)];
        assert_eq!(choose_screen(&screens, None), Some((screen(1, true), false)));
    }

    #[test]
    fn a_missing_screen_falls_back_to_the_primary_and_says_so() {
        let screens = [screen(0, false), screen(1, true)];
        assert_eq!(choose_screen(&screens, Some(r"\\.\DISPLAY9")), Some((screen(1, true), true)));
    }

    #[test]
    fn without_a_primary_the_first_screen_is_used() {
        assert_eq!(choose_screen(&[screen(0, false)], None), Some((screen(0, false), false)));
        assert_eq!(choose_screen(&[], None), None);
        assert_eq!(choose_screen(&[], Some(r"\\.\DISPLAY1")), None);
    }

    #[test]
    fn the_target_is_the_screen_at_native_size() {
        let target = target_for(&screen(1, false));
        assert_eq!((target.monitor_index, target.width, target.height), (1, 1921, 1080));
        assert_eq!((target.pid, target.hwnd), (0, 0));
    }

    #[test]
    fn the_desktop_entry_is_filed_in_its_own_folder() {
        let game = desktop_game();
        assert_eq!(game.id, "desktop");
        assert_eq!(crate::library::names::sanitize_file_name(&game.name), "Desktop");
    }
}
