//! The in-game "Clip saved" card: a small window of our own at the top left of the monitor
//! the game is on.
//!
//! It is a plain topmost window. Nothing is injected into, hooked into or attached to the
//! game: the game's window handle (from detection) is only used to ask Windows which monitor
//! it is on. The window:
//! - is created hidden at startup and reused; while hidden its page runs nothing (the card
//!   leaves the page after its exit animation, and no timer runs);
//! - never takes focus or activates (`WS_EX_NOACTIVATE`, shown with `SWP_NOACTIVATE`), lets
//!   every click through (`WS_EX_TRANSPARENT`), and is a tool window (not in Alt-Tab or the
//!   taskbar);
//! - is excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`), so it never appears in
//!   clips, also with monitor capture;
//! - shows over windowed and borderless games, not over exclusive full screen (a limit of
//!   Windows for any window that is not part of the game).
//!
//! A second notice while one shows replaces the card and restarts its timer.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::applog;
use crate::types::{events, InGameNotice, Theme};

/// Label of the notification window (capabilities/notice.json grants it event listening only).
pub const WINDOW_LABEL: &str = "notice";
/// The page it loads (a separate, small entry; see `notice.html`).
const PAGE: &str = "notice.html";
/// Size of the window in logical pixels: the card plus room for its shadow.
pub const LOGICAL_WIDTH: i32 = 400;
pub const LOGICAL_HEIGHT: i32 = 120;
/// Distance from the monitor's top-left corner (work area), in logical pixels.
pub const LOGICAL_MARGIN: i32 = 20;
/// How long the card stays before it animates out.
pub const SHOW_MS: u64 = 3600;
/// The window is hidden this long after the last notice: the card's exit animation (about
/// 300 ms) has ended by then.
const HIDE_AFTER: Duration = Duration::from_millis(SHOW_MS + 700);

/// Where feedback for one save goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The in-game card (no Windows notification for this save).
    InGame,
    /// A Windows notification, as before the card existed.
    Toast,
}

/// The card is used when the setting is on, a game is running and the window exists;
/// otherwise a Windows notification.
pub fn route(setting_on: bool, game_running: bool, window_ready: bool) -> Route {
    if setting_on && game_running && window_ready {
        Route::InGame
    } else {
        Route::Toast
    }
}

/// A rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// The window's place on a monitor whose work area is `work` (physical pixels) at `dpi`:
/// `(x, y, width, height)` in physical pixels, at the top left with the margin, scaled
/// for the monitor's DPI and kept inside the work area.
pub fn popup_rect(work: Rect, dpi: u32) -> (i32, i32, i32, i32) {
    let scale = |v: i32| (f64::from(v) * f64::from(dpi.max(96)) / 96.0).round() as i32;
    let width = scale(LOGICAL_WIDTH).min(work.right - work.left).max(1);
    let height = scale(LOGICAL_HEIGHT).min(work.bottom - work.top).max(1);
    let margin = scale(LOGICAL_MARGIN);
    let x = (work.left + margin).min(work.right - width).max(work.left);
    let y = (work.top + margin).min(work.bottom - height).max(work.top);
    (x, y, width, height)
}

/// The last theme the engine reported for the running game (or the default theme), kept so
/// the card uses the same colours as the main window without fetching anything.
#[derive(Default)]
pub struct LiveTheme(pub Mutex<Option<Theme>>);

/// Counts notices, so a hide scheduled for an earlier one does not hide a newer card.
#[derive(Default)]
pub struct NoticeState {
    generation: AtomicU64,
}

/// Creates the hidden notification window. Logged and skipped on failure (saves then fall
/// back to Windows notifications).
pub fn create(app: &AppHandle) {
    app.manage(NoticeState::default());
    let built = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App(PAGE.into()))
        .title("Overworld notification")
        .inner_size(f64::from(LOGICAL_WIDTH), f64::from(LOGICAL_HEIGHT))
        .visible(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .content_protected(true)
        .build();
    let window = match built {
        Ok(window) => window,
        Err(e) => {
            applog::warn(&format!("in-game notification window not created: {e}"));
            return;
        }
    };
    if let Err(e) = window.set_ignore_cursor_events(true) {
        applog::warn(&format!("in-game notification window is not click-through: {e}"));
    }
    if let Ok(hwnd) = window.hwnd() {
        win32::make_tool_window(hwnd.0 as isize);
    }
}

/// Whether the notification window exists.
pub fn ready(app: &AppHandle) -> bool {
    app.get_webview_window(WINDOW_LABEL).is_some()
}

/// Shows `notice` on the monitor of `game_hwnd` (the primary monitor if there is none),
/// without activating anything, and hides it after [`SHOW_MS`] plus the exit animation.
/// False if the window does not exist or the notice could not be sent to it.
pub fn show(app: &AppHandle, mut notice: InGameNotice, game_hwnd: Option<isize>) -> bool {
    let (Some(window), Some(state)) = (app.get_webview_window(WINDOW_LABEL), app.try_state::<NoticeState>()) else {
        return false;
    };
    let generation = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
    notice.id = generation;
    notice.show_ms = SHOW_MS;
    // The card is rendered before the window appears.
    if app.emit_to(WINDOW_LABEL, events::INGAME_NOTICE, &notice).is_err() {
        return false;
    }
    let target = window.clone();
    let shown = window.run_on_main_thread(move || {
        if let Ok(hwnd) = target.hwnd() {
            win32::show_without_activating(hwnd.0 as isize, game_hwnd);
        }
    });
    if shown.is_err() {
        return false;
    }
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("overworld-notice".into())
        .spawn(move || {
            std::thread::sleep(HIDE_AFTER);
            let Some(state) = app.try_state::<NoticeState>() else { return };
            if state.generation.load(Ordering::SeqCst) != generation {
                return; // a newer notice owns the window now
            }
            if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
                let target = window.clone();
                let _ = window.run_on_main_thread(move || {
                    if let Ok(hwnd) = target.hwnd() {
                        win32::hide(hwnd.0 as isize);
                    }
                });
            }
        });
    true
}

/// Debug builds only: with this variable set (and detection switched off, see
/// `app::NO_DETECTION_ENV`), the app shows a sample saved card and then a sample failure on
/// the primary monitor shortly after it starts, to check the window by eye. The value
/// `visible` also lifts the capture exclusion, so a screenshot can show the card.
#[cfg(debug_assertions)]
pub const DEBUG_ENV: &str = "OVERWORLD_DEBUG_NOTICE";

#[cfg(debug_assertions)]
pub fn debug_demo(app: &AppHandle) {
    use crate::types::NoticeKind;
    let Some(value) = std::env::var_os(DEBUG_ENV).filter(|v| !v.is_empty()) else { return };
    if value == "visible" {
        if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
            let _ = window.set_content_protected(false);
        }
    }
    applog::info(&format!("{DEBUG_ENV} is set: showing sample in-game cards"));
    let app = app.clone();
    let _ = std::thread::Builder::new().name("overworld-notice-demo".into()).spawn(move || {
        let sample = |kind: NoticeKind, title: &str, message: Option<&str>| InGameNotice {
            id: 0,
            kind,
            title: title.into(),
            game_name: Some("Sample Game".into()),
            duration_ms: Some(30_000),
            message: message.map(Into::into),
            theme: crate::theme::default_theme(),
            show_ms: SHOW_MS,
        };
        std::thread::sleep(Duration::from_secs(6));
        let shown = show(&app, sample(NoticeKind::Saved, "Clip saved", None), None);
        applog::info(&format!("sample saved card shown: {shown}"));
        std::thread::sleep(Duration::from_secs(6));
        let shown = show(&app, sample(NoticeKind::Failed, "Clip not saved", Some("Recording is off: sample")), None);
        applog::info(&format!("sample failure card shown: {shown}"));
    });
}

mod win32 {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, IsWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WS_EX_APPWINDOW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    };

    use super::{popup_rect, Rect};

    fn hwnd(raw: isize) -> HWND {
        HWND(raw as *mut _)
    }

    /// Adds the tool-window and no-activate styles (no Alt-Tab, no taskbar button, never
    /// activated). Kept on every show, in case the window manager's own style updates
    /// dropped them.
    pub fn make_tool_window(raw: isize) {
        let window = hwnd(raw);
        // SAFETY: style queries and updates on our own window handle.
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            let wanted = (style | (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0) as isize)
                & !(WS_EX_APPWINDOW.0 as isize);
            if wanted != style {
                SetWindowLongPtrW(window, GWL_EXSTYLE, wanted);
            }
        }
    }

    /// The monitor `game` is on, else the primary monitor.
    fn monitor_of(game: Option<isize>) -> HMONITOR {
        // SAFETY: read-only queries; a stale handle fails IsWindow and the primary is used.
        unsafe {
            match game.map(hwnd).filter(|w| IsWindow(Some(*w)).as_bool()) {
                Some(window) => MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY),
                None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
            }
        }
    }

    /// Work area and DPI of `monitor`.
    fn work_area(monitor: HMONITOR) -> Option<(Rect, u32)> {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        // SAFETY: `info` is sized as the API requires; the DPI outputs are locals.
        unsafe {
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return None;
            }
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        }
        let RECT { left, top, right, bottom } = info.rcWork;
        Some((Rect { left, top, right, bottom }, dpi_x))
    }

    /// Places the window at the top left of the game's monitor and shows it on top without
    /// activating it.
    pub fn show_without_activating(raw: isize, game: Option<isize>) {
        let window = hwnd(raw);
        make_tool_window(raw);
        let Some((work, dpi)) = work_area(monitor_of(game)) else { return };
        let (x, y, w, h) = popup_rect(work, dpi);
        // SAFETY: positioning our own window. Twice: moving onto a monitor with another
        // DPI makes the window manager resize it once, after the first call.
        unsafe {
            for _ in 0..2 {
                let _ = SetWindowPos(window, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }

    pub fn hide(raw: isize) {
        // SAFETY: hiding our own window.
        unsafe {
            let _ = ShowWindow(hwnd(raw), SW_HIDE);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_primary_monitor_has_a_work_area() {
            let (work, dpi) = work_area(monitor_of(None)).expect("a primary monitor");
            assert!(work.right > work.left && work.bottom > work.top);
            assert!(dpi >= 96);
            // A handle that is no window falls back to the primary monitor.
            assert_eq!(monitor_of(Some(0x7fff_fff0)), monitor_of(None));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: Rect = Rect { left: 0, top: 0, right: 1920, bottom: 1040 };

    #[test]
    fn the_card_is_used_only_with_the_setting_a_game_and_the_window() {
        assert_eq!(route(true, true, true), Route::InGame);
        assert_eq!(route(false, true, true), Route::Toast);
        assert_eq!(route(true, false, true), Route::Toast);
        assert_eq!(route(true, true, false), Route::Toast);
    }

    #[test]
    fn top_left_with_the_margin_at_100_percent() {
        assert_eq!(popup_rect(FULL_HD, 96), (20, 20, 400, 120));
    }

    #[test]
    fn scaled_for_the_monitor_dpi() {
        // 150 %: everything 1.5 times larger, in physical pixels.
        assert_eq!(popup_rect(Rect { left: 0, top: 0, right: 3840, bottom: 2100 }, 144), (30, 30, 600, 180));
    }

    #[test]
    fn on_a_monitor_left_of_or_above_the_primary() {
        let left = Rect { left: -2560, top: -200, right: 0, bottom: 1240 };
        assert_eq!(popup_rect(left, 120), (-2535, -175, 500, 150));
    }

    #[test]
    fn kept_inside_a_tiny_work_area() {
        let tiny = Rect { left: 100, top: 100, right: 300, bottom: 160 };
        let (x, y, w, h) = popup_rect(tiny, 96);
        assert!(x >= 100 && y >= 100 && x + w <= 300 && y + h <= 160, "{x} {y} {w} {h}");
    }
}
