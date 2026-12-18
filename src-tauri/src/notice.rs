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
//!   clips, also with monitor capture. Where Windows cannot exclude it (Windows 10 before
//!   version 2004) the card is never shown;
//! - is also used when `SHQueryUserNotificationState` reports a Direct3D full-screen app:
//!   Windows reports that for composited ("optimised") full screen too, where a topmost
//!   window is visible, and suppresses its own notifications then, so a Windows notification
//!   would show nothing. In true exclusive full screen the card is not seen (the sound is the
//!   feedback). Showing it never activates, focuses, moves or resizes the game: nothing but
//!   our own window is touched.
//!
//! The Windows notification is only left out when the card really shows: the page reports
//! once that it listens (`notice-ready`, reset whenever the page loads again), and each card
//! is acknowledged by the page (`notice-shown`) before the window appears. Without the
//! acknowledgement in time (page not loaded, crashed, busy) the save gets the Windows
//! notification.
//!
//! A second notice while one shows replaces the card and restarts its timer. A clip save
//! shows a "Saving clip…" card at the key press; its outcome names that card (`replaces`)
//! and the page completes it in place, so no second card pops in. The outcome is a new
//! notice (a new id), so the saving card's long safety hide never cuts the outcome short.
//!
//! After `create`, no tao/Tauri setter that changes window styles may be called on this
//! window (tao would recompute the extended styles and drop the tool-window style); the
//! styles are re-applied before each show in any case.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, Listener, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::applog;
use crate::types::{events, InGameNotice, NoticeKind, Theme};

/// Label of the notification window (capabilities/notice.json grants it event listening only).
pub const WINDOW_LABEL: &str = "notice";
/// The page it loads (a separate, small entry; see `notice.html`).
const PAGE: &str = "notice.html";
/// Size of the window in logical pixels: the card plus room for its shadow.
pub const LOGICAL_WIDTH: i32 = 400;
pub const LOGICAL_HEIGHT: i32 = 140;
/// Distance from the monitor's top-left corner (work area), in logical pixels.
pub const LOGICAL_MARGIN: i32 = 20;
/// How long the card stays before it animates out.
pub const SHOW_MS: u64 = 3600;
/// How long a "Saving clip…" card may stay without its outcome (a save normally ends within
/// a few seconds and its outcome replaces the card); only a safety limit.
pub const SAVING_SHOW_MS: u64 = 60_000;
const _: () = assert!(SAVING_SHOW_MS >= 30_000, "longer than any normal save");
/// Past a card's own time, how long its exit animation (about 300 ms) may take before the
/// window is hidden.
const EXIT_GRACE_MS: u64 = 700;

/// How long a card of `kind` stays: until its outcome for a save in progress, else
/// [`SHOW_MS`].
pub fn show_ms_for(kind: &NoticeKind) -> u64 {
    match kind {
        NoticeKind::Saving => SAVING_SHOW_MS,
        NoticeKind::Saved | NoticeKind::Failed => SHOW_MS,
    }
}

/// When the window is hidden after a card that stays `show_ms`: its exit animation has
/// ended by then.
fn hide_after(show_ms: u64) -> Duration {
    Duration::from_millis(show_ms + EXIT_GRACE_MS)
}
/// How long a save waits for the page to confirm a card before it uses a Windows
/// notification instead.
const ACK_TIMEOUT: Duration = Duration::from_millis(700);
/// Sent by the page once it listens for notices (no payload).
pub const READY_EVENT: &str = "notice-ready";
/// Sent by the page when a card is in place (payload: the notice id).
pub const SHOWN_EVENT: &str = "notice-shown";

/// Where feedback for one save goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The in-game card (no Windows notification for this save).
    InGame,
    /// A Windows notification, as before the card existed.
    Toast,
}

/// The card is used when the setting is on, a game is running and the card can be shown (see
/// [`NoticeState::usable`]); otherwise a Windows notification. What Windows reports about
/// full screen does not change this: Windows suppresses notifications over a full-screen
/// game, so the card is the only visible feedback there (see `docs/decisions.md`).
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

/// The notification window's state.
#[derive(Default)]
pub struct NoticeState {
    /// Counts notices, so a hide scheduled for an earlier one does not hide a newer card.
    generation: AtomicU64,
    /// The window exists and Windows excludes it from capture.
    window_ok: AtomicBool,
    /// The page has loaded and listens for notices.
    page_ready: AtomicBool,
    /// The notice waiting for the page's acknowledgement.
    pending: Mutex<Option<(u64, mpsc::Sender<()>)>>,
}

impl NoticeState {
    /// Whether a card can be shown: the window exists, is excluded from capture, and its page
    /// listens.
    pub fn usable(&self) -> bool {
        self.window_ok.load(Ordering::SeqCst) && self.page_ready.load(Ordering::SeqCst)
    }

    fn set_window_ok(&self, ok: bool) {
        self.window_ok.store(ok, Ordering::SeqCst);
    }

    /// The page reports it listens (`true`), or has started loading again (`false`).
    fn set_page_ready(&self, ready: bool) {
        self.page_ready.store(ready, Ordering::SeqCst);
    }

    /// Starts a new notice: its id, and the receiver its acknowledgement arrives on.
    fn begin(&self) -> (u64, mpsc::Receiver<()>) {
        let id = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = mpsc::channel();
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, tx));
        (id, rx)
    }

    /// The page confirms the card for notice `id`; an older id is ignored.
    fn acknowledge(&self, id: u64) {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((waiting, tx)) = pending.as_ref() {
            if *waiting == id {
                let _ = tx.send(());
            }
        }
    }

    /// Waits up to `timeout` for notice `id`'s confirmation. Without it the notice is
    /// abandoned: it no longer waits, so a late confirmation finds nothing (the window is
    /// only ever shown by [`show`] after a confirmation it waited for).
    fn settle(&self, id: u64, rx: &mpsc::Receiver<()>, timeout: Duration) -> bool {
        if acknowledged(rx, timeout) {
            return true;
        }
        self.abandon(id);
        false
    }

    /// Stops waiting for notice `id` (if it is the one waited for).
    fn abandon(&self, id: u64) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.as_ref().is_some_and(|(waiting, _)| *waiting == id) {
            *pending = None;
        }
    }

    /// Whether notice `id` is still the latest one (it owns the window).
    fn is_latest(&self, id: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == id
    }
}

/// Waits up to `timeout` for a card's acknowledgement.
fn acknowledged(rx: &mpsc::Receiver<()>, timeout: Duration) -> bool {
    rx.recv_timeout(timeout).is_ok()
}

/// Whether a window display affinity means "excluded from capture" (`WDA_EXCLUDEFROMCAPTURE`).
fn excluded_from_capture(affinity: u32) -> bool {
    affinity == 0x11
}

/// A short log name for a `SHQueryUserNotificationState` result (`None`: the query failed).
fn notification_state_name(raw: Option<i32>) -> &'static str {
    match raw {
        Some(1) => "not-present",
        Some(2) => "busy",
        Some(3) => "d3d-fullscreen",
        Some(4) => "presentation",
        Some(5) => "accepts",
        Some(6) => "quiet-time",
        Some(7) => "app",
        _ => "unknown",
    }
}

/// What Windows reports now about showing notifications (`SHQueryUserNotificationState`),
/// as a short name for the log, e.g. `d3d-fullscreen` while a full-screen game runs (then
/// Windows suppresses its notifications). Only logged; it does not decide the route.
pub fn notification_state() -> &'static str {
    notification_state_name(win32::notification_state())
}

/// Creates the hidden notification window. Logged and skipped on failure (saves then fall
/// back to Windows notifications).
pub fn create(app: &AppHandle) {
    app.manage(NoticeState::default());
    let listener = app.clone();
    app.listen_any(READY_EVENT, move |_| {
        if let Some(state) = listener.try_state::<NoticeState>() {
            state.set_page_ready(true);
        }
    });
    let listener = app.clone();
    app.listen_any(SHOWN_EVENT, move |event| {
        let (Some(state), Ok(id)) = (listener.try_state::<NoticeState>(), event.payload().trim().parse::<u64>()) else {
            return;
        };
        state.acknowledge(id);
    });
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
        .on_page_load(|window, payload| {
            // A (re)load, e.g. after the page crashed: not ready until it listens again.
            if payload.event() == PageLoadEvent::Started {
                if let Some(state) = window.app_handle().try_state::<NoticeState>() {
                    state.set_page_ready(false);
                }
            }
        })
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
    let Ok(hwnd) = window.hwnd() else { return };
    let raw = hwnd.0 as isize;
    win32::make_tool_window(raw);
    win32::make_layered_opaque(raw);
    let affinity = win32::display_affinity(raw);
    if !excluded_from_capture(affinity) {
        // Windows 10 before 2004: the card would be recorded into clips, so it is not used.
        applog::warn(&format!(
            "in-game notification not used: Windows cannot exclude it from capture (affinity {affinity:#x})"
        ));
        return;
    }
    if let Some(state) = app.try_state::<NoticeState>() {
        state.set_window_ok(true);
    }
}

/// Whether a card can be shown now (see [`NoticeState::usable`]).
pub fn ready(app: &AppHandle) -> bool {
    app.get_webview_window(WINDOW_LABEL).is_some() && app.try_state::<NoticeState>().is_some_and(|s| s.usable())
}

/// Shows `notice` on the monitor of `game_hwnd` (the primary monitor if there is none),
/// without activating anything, and hides it after its time ([`show_ms_for`] its kind) plus
/// the exit animation. Returns the notice's id, which a later notice's `replaces` names to
/// complete this card in place; `None` (the caller then uses a Windows notification) if the
/// card cannot be shown or the page did not confirm it in time. Waits up to
/// [`ACK_TIMEOUT`]: never call it on the main thread (the confirmation arrives through it).
pub fn show(app: &AppHandle, mut notice: InGameNotice, game_hwnd: Option<isize>) -> Option<u64> {
    let (Some(window), Some(state)) = (app.get_webview_window(WINDOW_LABEL), app.try_state::<NoticeState>()) else {
        return None;
    };
    if !state.usable() {
        return None;
    }
    let (generation, confirmed) = state.begin();
    notice.id = generation;
    notice.show_ms = show_ms_for(&notice.kind);
    let hide_after = hide_after(notice.show_ms);
    // The card is rendered (and confirmed) before the window appears. On any failure from
    // here on, this notice is the latest one, so an earlier card's hide timer will skip: the
    // window is hidden here instead (a card shown before may be up, now with this card's
    // content), and the save gets the Windows notification.
    if app.emit_to(WINDOW_LABEL, events::INGAME_NOTICE, &notice).is_err() {
        state.abandon(generation);
        hide_if_latest(app, generation);
        return None;
    }
    if !state.settle(generation, &confirmed, ACK_TIMEOUT) {
        applog::warn("in-game notification page did not confirm the card; using a Windows notification");
        hide_if_latest(app, generation);
        return None;
    }
    let target = window.clone();
    let shown = window.run_on_main_thread(move || {
        if let Ok(hwnd) = target.hwnd() {
            win32::show_without_activating(hwnd.0 as isize, game_hwnd);
        }
    });
    if shown.is_err() {
        hide_if_latest(app, generation);
        return None;
    }
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("overworld-notice".into())
        .spawn(move || {
            std::thread::sleep(hide_after);
            hide_if_latest(&app, generation);
        })
        .map_err(|e| applog::warn(&format!("in-game notification hide timer not started: {e}")));
    Some(generation)
}

/// Hides the window if notice `generation` is still the latest (a newer notice owns the
/// window otherwise). The check is made again on the main thread, where a newer notice's
/// show runs, so a show posted meanwhile is never undone.
fn hide_if_latest(app: &AppHandle, generation: u64) {
    let Some(state) = app.try_state::<NoticeState>() else { return };
    if !state.is_latest(generation) {
        return;
    }
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else { return };
    let target = window.clone();
    let app = app.clone();
    let _ = window.run_on_main_thread(move || {
        if !app.try_state::<NoticeState>().is_some_and(|s| s.is_latest(generation)) {
            return;
        }
        if let Ok(hwnd) = target.hwnd() {
            win32::hide(hwnd.0 as isize);
        }
    });
}

/// Debug builds only: with this variable set (and detection switched off, see
/// `app::NO_DETECTION_ENV`), the app shows a sample saved card and then a sample failure on
/// the primary monitor shortly after it starts, to check the window by eye. The value
/// `visible` also lifts the capture exclusion, so a screenshot can show the card. With
/// `OVERWORLD_DEBUG_NOTICE_HWND` set to a window handle (decimal), a third card is placed on
/// that window's monitor, as for a game there.
#[cfg(debug_assertions)]
pub const DEBUG_ENV: &str = "OVERWORLD_DEBUG_NOTICE";

#[cfg(debug_assertions)]
pub fn debug_demo(app: &AppHandle) {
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
            replaces: None,
        };
        std::thread::sleep(Duration::from_secs(6));
        // A save as the hotkey shows it: "Saving clip…" at once, completed in place.
        let saving = InGameNotice { duration_ms: None, ..sample(NoticeKind::Saving, "Saving clip…", None) };
        let played = crate::platform::play_wav(crate::chime::SAVED_WAV);
        let saving = show(&app, saving, None);
        applog::info(&format!("sample saving card shown: {}; chime started: {played}", saving.is_some()));
        std::thread::sleep(Duration::from_millis(1500));
        let saved = InGameNotice { replaces: saving, ..sample(NoticeKind::Saved, "Clip saved", None) };
        let shown = show(&app, saved, None).is_some();
        applog::info(&format!("sample saved card shown: {shown}"));
        // A second notice while the first shows: replaces the card and restarts the timer.
        std::thread::sleep(Duration::from_secs(2));
        let shown = show(&app, sample(NoticeKind::Failed, "Clip not saved", Some("Recording is off: sample")), None).is_some();
        let played = crate::platform::play_wav(crate::chime::FAILED_WAV);
        applog::info(&format!("sample failure card shown: {shown}; failure sound started: {played}"));
        let other = std::env::var("OVERWORLD_DEBUG_NOTICE_HWND").ok().and_then(|v| v.trim().parse::<isize>().ok());
        if let Some(hwnd) = other {
            std::thread::sleep(Duration::from_secs(8));
            let shown = show(&app, sample(NoticeKind::Saved, "Clip saved", None), Some(hwnd)).is_some();
            applog::info(&format!("sample card on the monitor of window {hwnd} shown: {shown}"));
        }
    });
}

mod win32 {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::Shell::SHQueryUserNotificationState;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, GetWindowLongPtrW, IsWindow, SetLayeredWindowAttributes,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, HWND_TOPMOST, LWA_ALPHA,
        SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WS_EX_APPWINDOW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    use super::{popup_rect, Rect};

    fn hwnd(raw: isize) -> HWND {
        HWND(raw as *mut _)
    }

    /// Adds the tool-window and no-activate styles (no Alt-Tab, no taskbar button, never
    /// activated). Re-applied on every show, in case a style update dropped them. (Topmost
    /// is set by `SetWindowPos(HWND_TOPMOST)` at each show, not here.)
    pub fn make_tool_window(raw: isize) {
        let window = hwnd(raw);
        // SAFETY: style queries and updates on our own window handle.
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            let wanted = (style | (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize)
                & !(WS_EX_APPWINDOW.0 as isize);
            if wanted != style {
                SetWindowLongPtrW(window, GWL_EXSTYLE, wanted);
            }
        }
    }

    /// Click-through makes the window layered; a layered window is documented to stay
    /// unseen until its layered attributes are set. Fully opaque constant alpha: the page's
    /// own transparency (DirectComposition) is kept.
    pub fn make_layered_opaque(raw: isize) {
        let window = hwnd(raw);
        // SAFETY: style query and layered attributes on our own window handle.
        unsafe {
            if GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_LAYERED.0 as isize != 0 {
                let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
            }
        }
    }

    /// The window's display affinity (0 if it cannot be read).
    pub fn display_affinity(raw: isize) -> u32 {
        let mut affinity = 0u32;
        // SAFETY: read-only query on our own window handle into a local.
        let _ = unsafe { GetWindowDisplayAffinity(hwnd(raw), &mut affinity) };
        affinity
    }

    /// The raw `QUERY_USER_NOTIFICATION_STATE` value, `None` if the query failed.
    pub fn notification_state() -> Option<i32> {
        // SAFETY: a read-only shell query.
        unsafe { SHQueryUserNotificationState() }.ok().map(|state| state.0)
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
    use crate::types::NoticeKind;

    const FULL_HD: Rect = Rect { left: 0, top: 0, right: 1920, bottom: 1040 };

    #[test]
    fn the_card_is_used_only_with_the_setting_a_game_and_the_window() {
        assert_eq!(route(true, true, true), Route::InGame);
        assert_eq!(route(false, true, true), Route::Toast);
        assert_eq!(route(true, false, true), Route::Toast);
        assert_eq!(route(true, true, false), Route::Toast);
    }

    #[test]
    fn a_saving_card_stays_until_its_outcome_and_an_outcome_for_the_usual_time() {
        assert_eq!(show_ms_for(&NoticeKind::Saved), SHOW_MS);
        assert_eq!(show_ms_for(&NoticeKind::Failed), SHOW_MS);
        assert_eq!(show_ms_for(&NoticeKind::Saving), SAVING_SHOW_MS);
        // The window is hidden after the card's own time plus its exit animation.
        assert_eq!(hide_after(SHOW_MS), Duration::from_millis(SHOW_MS + 700));
        assert_eq!(hide_after(SAVING_SHOW_MS), Duration::from_millis(SAVING_SHOW_MS + 700));
    }

    #[test]
    fn an_outcome_owns_the_window_so_the_saving_cards_hide_skips() {
        // The saving card (notice 1) is completed by notice 2 (`replaces: 1`): notice 2 is
        // the latest, so the saving card's long safety hide never hides the outcome early.
        let state = NoticeState::default();
        let (saving, _) = state.begin();
        let (outcome, _) = state.begin();
        assert!(!state.is_latest(saving));
        assert!(state.is_latest(outcome));
    }

    #[test]
    fn windows_notification_states_have_short_log_names() {
        assert_eq!(notification_state_name(Some(3)), "d3d-fullscreen");
        assert_eq!(notification_state_name(Some(2)), "busy");
        assert_eq!(notification_state_name(Some(5)), "accepts");
        assert_eq!(notification_state_name(Some(1)), "not-present");
        assert_eq!(notification_state_name(Some(4)), "presentation");
        assert_eq!(notification_state_name(Some(6)), "quiet-time");
        assert_eq!(notification_state_name(Some(7)), "app");
        assert_eq!(notification_state_name(Some(42)), "unknown");
        assert_eq!(notification_state_name(None), "unknown", "the query failed");
    }

    #[test]
    fn the_notification_state_can_be_read_here() {
        // Whatever this machine reports, it has a name (the query is read-only).
        assert!(!notification_state().is_empty());
    }

    #[test]
    fn usable_only_with_the_window_excluded_from_capture_and_the_page_listening() {
        let state = NoticeState::default();
        assert!(!state.usable());
        state.set_window_ok(true);
        assert!(!state.usable(), "the page has not said it listens yet");
        state.set_page_ready(true);
        assert!(state.usable());
        state.set_page_ready(false); // the page loads again (e.g. after a crash)
        assert!(!state.usable());
        state.set_page_ready(true);
        state.set_window_ok(false); // not excluded from capture
        assert!(!state.usable());
    }

    #[test]
    fn only_the_current_notice_is_acknowledged() {
        let state = NoticeState::default();
        let (first, first_rx) = state.begin();
        let (second, second_rx) = state.begin();
        state.acknowledge(first); // late, for a replaced notice
        assert!(!acknowledged(&second_rx, Duration::from_millis(20)));
        assert!(!acknowledged(&first_rx, Duration::from_millis(20)));
        state.acknowledge(second);
        assert!(acknowledged(&second_rx, Duration::from_millis(20)));
        assert!(!state.is_latest(first));
        assert!(state.is_latest(second));
    }

    #[test]
    fn a_card_that_times_out_while_another_shows_is_abandoned_and_the_window_hidden() {
        let state = NoticeState::default();
        state.set_window_ok(true);
        state.set_page_ready(true);
        // Card 1 is confirmed and showing.
        let (first, first_rx) = state.begin();
        state.acknowledge(first);
        assert!(state.settle(first, &first_rx, Duration::from_millis(20)));
        // Card 2 is not confirmed in time: not shown (the save gets the toast) ...
        let (second, second_rx) = state.begin();
        assert!(!state.settle(second, &second_rx, Duration::from_millis(20)));
        // ... and, being the latest notice, its failure must hide the window (card 1's own
        // hide timer will skip, since card 1 is no longer the latest).
        assert!(state.is_latest(second));
        assert!(!state.is_latest(first));
        // A late confirmation for the abandoned card changes nothing.
        state.acknowledge(second);
        assert!(second_rx.try_recv().is_err(), "nobody waits for card 2 any more");
        assert_eq!(route(true, true, state.usable()), Route::InGame,"the next save may use the card again");
    }

    #[test]
    fn no_acknowledgement_in_time_means_not_shown() {
        let state = NoticeState::default();
        let (_, rx) = state.begin();
        assert!(!acknowledged(&rx, Duration::from_millis(30)));
    }

    #[test]
    fn only_wda_excludefromcapture_counts_as_excluded() {
        assert!(excluded_from_capture(0x11));
        assert!(!excluded_from_capture(0x00)); // none
        assert!(!excluded_from_capture(0x01)); // WDA_MONITOR: shows black, not hidden
    }

    #[test]
    fn top_left_with_the_margin_at_100_percent() {
        assert_eq!(popup_rect(FULL_HD, 96), (20, 20, 400, 140));
    }

    #[test]
    fn scaled_for_the_monitor_dpi() {
        // 150 %: everything 1.5 times larger, in physical pixels.
        assert_eq!(popup_rect(Rect { left: 0, top: 0, right: 3840, bottom: 2100 }, 144), (30, 30, 600, 210));
    }

    #[test]
    fn on_a_monitor_left_of_or_above_the_primary() {
        let left = Rect { left: -2560, top: -200, right: 0, bottom: 1240 };
        assert_eq!(popup_rect(left, 120), (-2535, -175, 500, 175));
    }

    #[test]
    fn kept_inside_a_tiny_work_area() {
        let tiny = Rect { left: 100, top: 100, right: 300, bottom: 160 };
        let (x, y, w, h) = popup_rect(tiny, 96);
        assert!(x >= 100 && y >= 100 && x + w <= 300 && y + h <= 160, "{x} {y} {w} {h}");
    }
}
