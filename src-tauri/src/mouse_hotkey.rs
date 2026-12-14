//! Mouse-button save hotkeys (`Mouse4`, `Ctrl+Mouse5`, `Shift+MouseMiddle`, ...).
//!
//! Windows' hotkey registration (`RegisterHotKey`, used by the global-shortcut plugin for
//! keyboard hotkeys) cannot express mouse buttons, so a mouse hotkey is watched with Raw
//! Input: a message-only window of Overworld's own, on a thread of its own, registered for
//! the mouse (usage page 0x01, usage 0x02) with `RIDEV_INPUTSINK`, so Windows sends it a copy
//! of every mouse report (`WM_INPUT`) also while another program is in front.
//!
//! Raw input is a copy delivered to our queue, not a step in the input path: unlike a
//! low-level mouse hook, nothing in any program waits for this thread, so it cannot delay,
//! drop or change anyone's mouse input. The registration has no `RIDEV_NOLEGACY` and no
//! other flag that changes delivery: other programs, and Overworld's own windows, get their
//! mouse messages as before. Nothing is injected into, attached to or read from another
//! process.
//!
//! - For each report, the button transitions in `usButtonFlags` are checked against the
//!   hotkey ([`fires`]) with the modifier keys held now (`GetAsyncKeyState`); a hit is posted
//!   to a channel. Every `WM_INPUT` goes on to `DefWindowProc`, as Windows requires.
//! - It fires on the button's press, once per press: the press is remembered until its
//!   release, or for [`MISSED_RELEASE`] if the release never arrives.
//! - The hotkey's modifiers must be held; more may be (`Mouse4` still fires while Shift is
//!   held to sprint).
//! - Injected presses (`SendInput`, as mouse vendors' remapping tools produce) are not told
//!   apart and fire like real ones.
//! - Only one window per process can receive a device class's raw input: the last one
//!   registered. The registration that was there before (tao's foreground-only one, which
//!   Overworld does not use) is restored when watching stops, and every [`CHECK_MS`] the
//!   thread checks that the mouse class still points at its window and registers again if
//!   something in the process took it over.
//! - Nothing on the message path logs or blocks: notes for the log go through the channel.

use std::cell::RefCell;
use std::fmt;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, GetRegisteredRawInputDevices, RegisterRawInputDevices, HRAWINPUT, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostMessageW, RegisterClassW, SetTimer, HWND_MESSAGE, MSG, RI_MOUSE_BUTTON_4_DOWN,
    RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP, RI_MOUSE_MIDDLE_BUTTON_DOWN,
    RI_MOUSE_MIDDLE_BUTTON_UP, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_INPUT, WM_TIMER, WNDCLASSW,
};

use crate::applog;

/// How often the watcher checks that the mouse's raw input still comes to its window.
pub const CHECK_MS: u32 = 10_000;
/// A press whose release has not arrived after this long is forgotten, so the next press
/// fires (a release can be missed, e.g. while the secure desktop is shown).
pub const MISSED_RELEASE: Duration = Duration::from_secs(1);
/// How long stopping waits for the watcher thread before leaving it to end on its own.
const STOP_WAIT: Duration = Duration::from_secs(2);
/// Posted to the watcher's window to end its thread.
const WM_STOP_WATCHING: u32 = WM_APP + 1;
const MOUSE_USAGE_PAGE: u16 = 0x01;
const MOUSE_USAGE: u16 = 0x02;

/// The mouse buttons a save hotkey can use. Left and right never can: they are needed for
/// everything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The wheel button.
    Middle,
    /// The back thumb button (`XBUTTON1`), "Mouse 4".
    Back,
    /// The forward thumb button (`XBUTTON2`), "Mouse 5".
    Forward,
}

impl MouseButton {
    /// The name in a hotkey string: `Mouse4`, `Mouse5` or `MouseMiddle`. No key has such a
    /// name, so mouse and keyboard hotkeys cannot be confused.
    pub fn name(self) -> &'static str {
        match self {
            MouseButton::Middle => "MouseMiddle",
            MouseButton::Back => "Mouse4",
            MouseButton::Forward => "Mouse5",
        }
    }

    /// The button named `name` (case-insensitive), as [`MouseButton::name`] writes it.
    pub fn from_name(name: &str) -> Option<MouseButton> {
        [MouseButton::Middle, MouseButton::Back, MouseButton::Forward]
            .into_iter()
            .find(|b| b.name().eq_ignore_ascii_case(name))
    }

    fn code(self) -> u16 {
        match self {
            MouseButton::Middle => 1,
            MouseButton::Back => 2,
            MouseButton::Forward => 3,
        }
    }

    fn from_code(code: u16) -> Option<MouseButton> {
        match code {
            1 => Some(MouseButton::Middle),
            2 => Some(MouseButton::Back),
            3 => Some(MouseButton::Forward),
            _ => None,
        }
    }
}

/// Modifier keys: Ctrl, Alt, Shift and Win (either Windows key).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods(u8);

impl Mods {
    pub const NONE: Mods = Mods(0);
    pub const CTRL: Mods = Mods(1);
    pub const ALT: Mods = Mods(2);
    pub const SHIFT: Mods = Mods(4);
    pub const WIN: Mods = Mods(8);

    pub fn contains(self, other: Mods) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Mods {
    type Output = Mods;
    fn bitor(self, rhs: Mods) -> Mods {
        Mods(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for Mods {
    fn bitor_assign(&mut self, rhs: Mods) {
        self.0 |= rhs.0;
    }
}

/// A mouse save hotkey: a button and the modifiers that must be held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MouseCombo {
    pub button: MouseButton,
    pub mods: Mods,
}

impl MouseCombo {
    /// Packed for an atomic: never 0, which means "no hotkey".
    fn encode(self) -> u16 {
        (self.button.code() << 8) | u16::from(self.mods.0)
    }

    fn decode(packed: u16) -> Option<MouseCombo> {
        Some(MouseCombo {
            button: MouseButton::from_code(packed >> 8)?,
            mods: Mods((packed & 0x0f) as u8),
        })
    }
}

/// The hotkey string, modifiers in the UI's order: `Ctrl+Alt+Shift+Super+Mouse4`.
impl fmt::Display for MouseCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (m, name) in [
            (Mods::CTRL, "Ctrl"),
            (Mods::ALT, "Alt"),
            (Mods::SHIFT, "Shift"),
            (Mods::WIN, "Super"),
        ] {
            if self.mods.contains(m) {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(self.button.name())
    }
}

/// A press or release of one of the buttons a hotkey can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonEvent {
    pub button: MouseButton,
    pub down: bool,
}

/// The `usButtonFlags` bits for the buttons a hotkey can use.
const BUTTON_FLAGS: [(u32, MouseButton, bool); 6] = [
    (RI_MOUSE_MIDDLE_BUTTON_DOWN, MouseButton::Middle, true),
    (RI_MOUSE_MIDDLE_BUTTON_UP, MouseButton::Middle, false),
    (RI_MOUSE_BUTTON_4_DOWN, MouseButton::Back, true),
    (RI_MOUSE_BUTTON_4_UP, MouseButton::Back, false),
    (RI_MOUSE_BUTTON_5_DOWN, MouseButton::Forward, true),
    (RI_MOUSE_BUTTON_5_UP, MouseButton::Forward, false),
];

/// The middle and thumb button transitions in a raw mouse report's `usButtonFlags` (one
/// report can carry several; moves, the wheel, the left and right buttons give none).
pub fn button_events(flags: u16) -> impl Iterator<Item = ButtonEvent> {
    BUTTON_FLAGS
        .into_iter()
        .filter(move |(bit, _, _)| u32::from(flags) & bit != 0)
        .map(|(_, button, down)| ButtonEvent { button, down })
}

/// A press that fired the hotkey, remembered until its release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    button: MouseButton,
    at: Instant,
}

/// Whether `event`, at `now`, fires the hotkey `target` (None: no hotkey, nothing fires)
/// while the modifiers `held` are down. Fires on the press of the hotkey's button when at
/// least the hotkey's modifiers are held, once per press: `pressed` remembers the press that
/// fired until its release, or for [`MISSED_RELEASE`] if the release never comes.
pub fn fires(
    target: Option<MouseCombo>,
    event: ButtonEvent,
    held: Mods,
    pressed: &mut Option<Press>,
    now: Instant,
) -> bool {
    if !event.down {
        if pressed.is_some_and(|p| p.button == event.button) {
            *pressed = None;
        }
        return false;
    }
    let Some(target) = target else { return false };
    if event.button != target.button || !held.contains(target.mods) {
        return false;
    }
    let repeat = pressed.is_some_and(|p| {
        p.button == event.button && now.saturating_duration_since(p.at) < MISSED_RELEASE
    });
    if repeat {
        return false;
    }
    *pressed = Some(Press {
        button: event.button,
        at: now,
    });
    true
}

/// The modifier keys held now.
fn held_modifiers() -> Mods {
    // SAFETY: GetAsyncKeyState only reads the key state; any virtual-key code is valid.
    let down = |vk: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0;
    let mut mods = Mods::NONE;
    if down(VK_CONTROL) {
        mods |= Mods::CTRL;
    }
    if down(VK_MENU) {
        mods |= Mods::ALT;
    }
    if down(VK_SHIFT) {
        mods |= Mods::SHIFT;
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        mods |= Mods::WIN;
    }
    mods
}

/// What the watcher thread reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// The hotkey was pressed.
    Pressed(MouseCombo),
    /// Something for the log, written by the receiving thread (never on the message path).
    Note(String),
}

/// What the watcher's window procedure works with, on the watcher thread only.
struct WatchContext {
    target: Arc<AtomicU16>,
    events: Sender<WatchEvent>,
    pressed: Option<Press>,
    /// The mouse registration this process had before ours, restored when watching ends.
    previous: Option<RAWINPUTDEVICE>,
}

thread_local! {
    static CONTEXT: RefCell<Option<WatchContext>> = const { RefCell::new(None) };
}

fn mouse_registration(hwnd: HWND) -> RAWINPUTDEVICE {
    RAWINPUTDEVICE {
        usUsagePage: MOUSE_USAGE_PAGE,
        usUsage: MOUSE_USAGE,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    }
}

fn register(devices: &[RAWINPUTDEVICE]) -> Result<(), String> {
    // SAFETY: a slice of well-formed RAWINPUTDEVICE structures.
    unsafe { RegisterRawInputDevices(devices, std::mem::size_of::<RAWINPUTDEVICE>() as u32) }
        .map_err(|e| e.to_string())
}

/// This process's current raw input registration for the mouse, if any.
fn registered_mouse() -> Option<RAWINPUTDEVICE> {
    let size = std::mem::size_of::<RAWINPUTDEVICE>() as u32;
    let mut count = 0u32;
    // SAFETY: a count query (no buffer), then a read into a buffer of that many entries.
    unsafe {
        GetRegisteredRawInputDevices(None, &mut count, size);
        let mut list = vec![RAWINPUTDEVICE::default(); count as usize];
        let read = GetRegisteredRawInputDevices(Some(list.as_mut_ptr()), &mut count, size);
        if read == u32::MAX {
            return None;
        }
        list.truncate(read as usize);
        list.into_iter()
            .find(|d| d.usUsagePage == MOUSE_USAGE_PAGE && d.usUsage == MOUSE_USAGE)
    }
}

/// One `WM_INPUT`: reads the report and checks its button transitions.
fn on_raw_input(handle: HRAWINPUT) {
    let mut raw = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    // SAFETY: `raw` is large enough for a mouse report; `size` says how large it is.
    let read = unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            Some(&mut raw as *mut RAWINPUT as *mut _),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
        return;
    }
    // SAFETY: the report is a mouse report (checked above), so `mouse` is the active field.
    let flags = unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags };
    let mut events = button_events(flags).peekable();
    if events.peek().is_none() {
        return; // a move, the wheel, or the left or right button
    }
    CONTEXT.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let Some(ctx) = slot.as_mut() else { return };
        let target = MouseCombo::decode(ctx.target.load(Ordering::SeqCst));
        let now = Instant::now();
        for event in events {
            let relevant = event.down && target.is_some_and(|t| t.button == event.button);
            let held = if relevant { held_modifiers() } else { Mods::NONE };
            if fires(target, event, held, &mut ctx.pressed, now) {
                if let Some(target) = target {
                    let _ = ctx.events.send(WatchEvent::Pressed(target));
                }
            }
        }
    });
}

/// The timer's check: registers the mouse again if something in this process took its raw
/// input over (and restores that registration when watching ends).
fn check_registration(hwnd: HWND) {
    let current = registered_mouse();
    if current.is_some_and(|d| d.hwndTarget == hwnd && d.dwFlags.contains(RIDEV_INPUTSINK)) {
        return;
    }
    let result = register(&[mouse_registration(hwnd)]);
    CONTEXT.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(ctx) = slot.as_mut() {
                ctx.previous = current;
                let note = match &result {
                    Ok(()) => "the mouse hotkey's raw input had been taken over; registered again".into(),
                    Err(e) => format!("the mouse hotkey's raw input could not be registered again: {e}"),
                };
                let _ = ctx.events.send(WatchEvent::Note(note));
            }
        }
    });
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => on_raw_input(HRAWINPUT(lparam.0 as *mut _)),
        WM_TIMER => {
            check_registration(hwnd);
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: default handling; for WM_INPUT this is the cleanup Windows asks for.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Sends `()` when dropped: the watcher thread has finished (also if it panicked).
struct Finished(Option<SyncSender<()>>);

impl Drop for Finished {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            let _ = done.send(());
        }
    }
}

/// The watcher thread: creates the message-only window, registers it for the mouse, reports
/// the window (or the failure) on `ready`, then runs the message loop until it is told to
/// stop. Restores the previous registration and destroys the window on the way out.
fn run(
    target: Arc<AtomicU16>,
    events: Sender<WatchEvent>,
    ready: SyncSender<Result<isize, String>>,
    done: SyncSender<()>,
) {
    let _finished = Finished(Some(done));
    let class = w!("OverworldMouseHotkey");
    // SAFETY: plain Win32 window creation on this thread. A class that is already registered
    // (an earlier watcher in this process) makes RegisterClassW fail harmlessly.
    let hwnd = unsafe {
        let module = match GetModuleHandleW(PCWSTR::null()) {
            Ok(module) => module,
            Err(e) => {
                let _ = ready.send(Err(e.to_string()));
                return;
            }
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: HINSTANCE(module.0),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(HINSTANCE(module.0)),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(e) => {
                let _ = ready.send(Err(format!("no window for raw input: {e}")));
                return;
            }
        }
    };
    let previous = registered_mouse().filter(|d| d.hwndTarget != hwnd);
    if let Err(e) = register(&[mouse_registration(hwnd)]) {
        // SAFETY: our own window.
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = ready.send(Err(e));
        return;
    }
    CONTEXT.with(|c| {
        *c.borrow_mut() = Some(WatchContext {
            target,
            events,
            pressed: None,
            previous,
        })
    });
    // SAFETY: a timer on our own window.
    let timer = unsafe { SetTimer(Some(hwnd), 1, CHECK_MS, None) };
    let _ = ready.send(Ok(hwnd.0 as isize));
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a valid MSG.
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if got.0 == 0 || got.0 == -1 || (msg.message == WM_STOP_WATCHING && msg.hwnd == hwnd) {
            break;
        }
        // SAFETY: dispatches to our window procedure.
        unsafe {
            DispatchMessageW(&msg);
        }
    }
    let previous = CONTEXT.with(|c| c.borrow_mut().take()).and_then(|ctx| ctx.previous);
    // Stop receiving: hand the mouse class back to the registration that had it, or remove
    // ours. Neither changes what any other program receives.
    let restore = match previous {
        Some(previous) => previous,
        None => RAWINPUTDEVICE {
            usUsagePage: MOUSE_USAGE_PAGE,
            usUsage: MOUSE_USAGE,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        },
    };
    let _ = register(&[restore]);
    // SAFETY: our own timer and window.
    unsafe {
        if timer != 0 {
            let _ = KillTimer(Some(hwnd), timer);
        }
        let _ = DestroyWindow(hwnd);
    }
}

/// A running mouse watcher on its own thread. Presses of the watched combination are sent on
/// the channel given to [`WatcherThread::start`]. Stopped by [`WatcherThread::stop`] or when
/// dropped.
pub struct WatcherThread {
    /// The message-only window (an HWND is not `Send`).
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
    finished: Receiver<()>,
    target: Arc<AtomicU16>,
}

impl WatcherThread {
    /// Starts the thread and registers for the mouse's raw input, watching `combo`. Returns
    /// once registered, or with the reason it could not be.
    pub fn start(combo: MouseCombo, events: Sender<WatchEvent>) -> Result<WatcherThread, String> {
        let target = Arc::new(AtomicU16::new(combo.encode()));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (done_tx, finished) = mpsc::sync_channel(1);
        let shared = target.clone();
        let thread = std::thread::Builder::new()
            .name("overworld-mouse-hotkey".into())
            .spawn(move || run(shared, events, ready_tx, done_tx))
            .map_err(|e| format!("cannot start the mouse hotkey's thread: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(hwnd)) => Ok(WatcherThread {
                hwnd,
                thread: Some(thread),
                finished,
                target,
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(format!("Windows refused the mouse's raw input: {e}"))
            }
            Err(_) => {
                let _ = thread.join();
                Err("the mouse hotkey's thread ended unexpectedly".into())
            }
        }
    }

    /// Watches `combo` from now on.
    pub fn set_target(&self, combo: MouseCombo) {
        self.target.store(combo.encode(), Ordering::SeqCst);
    }

    /// Whether the watcher thread is still running.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Stops firing at once, then ends the thread (unregistering and destroying its window).
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        self.target.store(0, Ordering::SeqCst);
        let Some(thread) = self.thread.take() else { return };
        // SAFETY: posting to our own window; failing means the thread has already ended.
        let _ = unsafe {
            PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_STOP_WATCHING, WPARAM(0), LPARAM(0))
        };
        // Bounded: a thread that does not end in time is left to end on its own (it holds
        // nothing the app waits for, and fires nothing: the target is already cleared).
        match self.finished.recv_timeout(STOP_WAIT) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                applog::warn("the mouse hotkey's thread did not end in time; left to end on its own");
            }
        }
    }
}

impl Drop for WatcherThread {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// What watches a mouse save hotkey: the real watcher in the app, a fake in tests.
pub(crate) trait MouseWatcher {
    /// Watches `combo`, starting the watcher if it is not running. The reason if it cannot
    /// start.
    fn watch(&self, combo: MouseCombo) -> Result<(), String>;
    /// Stops watching (nothing to do if it is not running).
    fn stop(&self);
}

/// The app's mouse watcher: a [`WatcherThread`] while watching, and a thread that calls
/// `on_press` for each press it reports and writes its notes to the log.
pub struct SystemMouseWatcher {
    running: Mutex<Option<WatcherThread>>,
    on_press: Arc<dyn Fn() + Send + Sync>,
}

impl SystemMouseWatcher {
    pub fn new(on_press: impl Fn() + Send + Sync + 'static) -> Self {
        SystemMouseWatcher {
            running: Mutex::new(None),
            on_press: Arc::new(on_press),
        }
    }
}

impl MouseWatcher for SystemMouseWatcher {
    fn watch(&self, combo: MouseCombo) -> Result<(), String> {
        let mut running = self.running.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(watcher) = running.as_ref().filter(|w| w.is_running()) {
            watcher.set_target(combo);
            return Ok(());
        }
        if let Some(ended) = running.take() {
            ended.stop();
        }
        let (tx, rx) = mpsc::channel::<WatchEvent>();
        let watcher = WatcherThread::start(combo, tx)?;
        let on_press = self.on_press.clone();
        // Ends when the watcher thread drops its sender.
        std::thread::Builder::new()
            .name("overworld-mouse-hotkey-events".into())
            .spawn(move || {
                for event in rx {
                    match event {
                        WatchEvent::Pressed(_) => on_press(),
                        WatchEvent::Note(note) => applog::warn(&note),
                    }
                }
            })
            .map_err(|e| format!("cannot start the mouse hotkey's thread: {e}"))?;
        *running = Some(watcher);
        Ok(())
    }

    fn stop(&self) {
        let watcher = self.running.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(watcher) = watcher {
            watcher.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BACK: MouseCombo = MouseCombo {
        button: MouseButton::Back,
        mods: Mods::NONE,
    };

    fn down(button: MouseButton) -> ButtonEvent {
        ButtonEvent { button, down: true }
    }

    fn up(button: MouseButton) -> ButtonEvent {
        ButtonEvent {
            button,
            down: false,
        }
    }

    /// `fires` at a fixed moment.
    fn fire(target: Option<MouseCombo>, event: ButtonEvent, held: Mods, pressed: &mut Option<Press>) -> bool {
        fires(target, event, held, pressed, Instant::now())
    }

    #[test]
    fn names_round_trip_and_cannot_be_key_names() {
        for b in [MouseButton::Middle, MouseButton::Back, MouseButton::Forward] {
            assert_eq!(MouseButton::from_name(b.name()), Some(b));
            assert_eq!(MouseButton::from_name(&b.name().to_lowercase()), Some(b));
        }
        assert_eq!(MouseButton::from_name("Mouse1"), None);
        assert_eq!(MouseButton::from_name("MouseLeft"), None);
        assert_eq!(MouseButton::from_name("M"), None);
    }

    #[test]
    fn display_orders_modifiers_like_the_ui() {
        let combo = MouseCombo {
            button: MouseButton::Forward,
            mods: Mods::WIN | Mods::SHIFT | Mods::CTRL | Mods::ALT,
        };
        assert_eq!(combo.to_string(), "Ctrl+Alt+Shift+Super+Mouse5");
        assert_eq!(BACK.to_string(), "Mouse4");
    }

    #[test]
    fn encoding_round_trips_and_zero_is_no_hotkey() {
        for button in [MouseButton::Middle, MouseButton::Back, MouseButton::Forward] {
            for mods in 0..16u8 {
                let combo = MouseCombo {
                    button,
                    mods: Mods(mods),
                };
                assert_ne!(combo.encode(), 0);
                assert_eq!(MouseCombo::decode(combo.encode()), Some(combo));
            }
        }
        assert_eq!(MouseCombo::decode(0), None);
    }

    #[test]
    fn button_events_from_raw_button_flags() {
        let events = |flags: u32| button_events(flags as u16).collect::<Vec<_>>();
        assert_eq!(events(RI_MOUSE_BUTTON_4_DOWN), [down(MouseButton::Back)]);
        assert_eq!(events(RI_MOUSE_BUTTON_5_UP), [up(MouseButton::Forward)]);
        assert_eq!(events(RI_MOUSE_MIDDLE_BUTTON_DOWN), [down(MouseButton::Middle)]);
        // One report can carry several transitions.
        assert_eq!(
            events(RI_MOUSE_BUTTON_4_UP | RI_MOUSE_BUTTON_5_DOWN),
            [up(MouseButton::Back), down(MouseButton::Forward)]
        );
        // Moves (no flags), the left and right buttons (0x1-0x8) and the wheel (0x400, 0x800).
        for flags in [0x0000, 0x0001, 0x0002, 0x0004, 0x0008, 0x0400, 0x0800] {
            assert!(events(flags).is_empty(), "flags {flags:#x}");
        }
    }

    #[test]
    fn fires_on_the_press_of_the_button_with_its_modifiers() {
        let mut pressed = None;
        assert!(fire(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        let ctrl_fwd = MouseCombo {
            button: MouseButton::Forward,
            mods: Mods::CTRL,
        };
        let mut pressed = None;
        assert!(fire(Some(ctrl_fwd), down(MouseButton::Forward), Mods::CTRL, &mut pressed));
    }

    #[test]
    fn the_hotkeys_modifiers_must_be_held_and_more_may_be() {
        // Mouse4 alone still fires while Shift (sprint) or Ctrl (crouch) is held ...
        for held in [Mods::SHIFT, Mods::CTRL, Mods::CTRL | Mods::ALT] {
            let mut pressed = None;
            assert!(fire(Some(BACK), down(MouseButton::Back), held, &mut pressed), "{held:?}");
        }
        // ... Ctrl+Mouse4 needs Ctrl, and fires with Ctrl+Shift too.
        let ctrl_back = MouseCombo {
            button: MouseButton::Back,
            mods: Mods::CTRL,
        };
        let mut pressed = None;
        assert!(!fire(Some(ctrl_back), down(MouseButton::Back), Mods::NONE, &mut pressed));
        assert!(!fire(Some(ctrl_back), down(MouseButton::Back), Mods::SHIFT, &mut pressed));
        // A refused press is not remembered: the next one with Ctrl fires.
        assert!(fire(Some(ctrl_back), down(MouseButton::Back), Mods::CTRL | Mods::SHIFT, &mut pressed));
    }

    #[test]
    fn other_buttons_releases_and_no_hotkey_never_fire() {
        let mut pressed = None;
        assert!(!fire(Some(BACK), down(MouseButton::Forward), Mods::NONE, &mut pressed));
        assert!(!fire(Some(BACK), down(MouseButton::Middle), Mods::NONE, &mut pressed));
        assert!(!fire(Some(BACK), up(MouseButton::Back), Mods::NONE, &mut pressed));
        // Suspended or stopped: no target.
        assert!(!fire(None, down(MouseButton::Back), Mods::NONE, &mut pressed));
    }

    #[test]
    fn once_per_press() {
        let mut pressed = None;
        assert!(fire(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        // A second press event without a release is ignored ...
        assert!(!fire(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        // ... the release fires nothing, and the next press fires again.
        assert!(!fire(Some(BACK), up(MouseButton::Back), Mods::NONE, &mut pressed));
        assert!(fire(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
    }

    #[test]
    fn a_missed_release_does_not_swallow_the_next_press() {
        let start = Instant::now();
        let mut pressed = None;
        assert!(fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed, start));
        // The release never arrived; a press shortly after is taken as the same press ...
        let soon = start + Duration::from_millis(200);
        assert!(!fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed, soon));
        // ... but after MISSED_RELEASE it is a new press.
        let later = start + MISSED_RELEASE + Duration::from_millis(1);
        assert!(fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed, later));
    }

    #[test]
    fn a_release_after_the_hotkey_changed_still_ends_the_press() {
        let mut pressed = None;
        assert!(fire(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        let fwd = MouseCombo {
            button: MouseButton::Forward,
            mods: Mods::NONE,
        };
        // The hotkey changed to Mouse5 while Mouse4 was held; Mouse4's release arrives.
        assert!(!fire(Some(fwd), up(MouseButton::Back), Mods::NONE, &mut pressed));
        assert!(fire(Some(fwd), down(MouseButton::Forward), Mods::NONE, &mut pressed));
        assert!(!fire(Some(fwd), up(MouseButton::Forward), Mods::NONE, &mut pressed));
        assert!(fire(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
    }

    /// A small topmost window of this test process under the mouse pointer, never activated,
    /// that takes the synthetic thumb-button press: the press goes to the window under the
    /// pointer, and this one handles it (and any "back" command) by doing nothing, so no other
    /// program sees a "back" click.
    struct PressCatcher {
        hwnd: HWND,
    }

    impl PressCatcher {
        fn under_cursor() -> PressCatcher {
            use windows::Win32::Foundation::POINT;
            use windows::Win32::UI::WindowsAndMessaging::{
                GetCursorPos, ShowWindow, MA_NOACTIVATE, SW_SHOWNOACTIVATE, WM_APPCOMMAND,
                WM_MOUSEACTIVATE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            };

            unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
                match msg {
                    WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
                    0x020B..=0x020D | WM_APPCOMMAND => LRESULT(1), // XBUTTON down/up/dblclk
                    // SAFETY: default handling for everything else.
                    _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
                }
            }

            // SAFETY: plain Win32 window creation on this thread; the class and the window
            // live until the test ends.
            unsafe {
                let module = GetModuleHandleW(PCWSTR::null()).unwrap();
                let class = WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: HINSTANCE(module.0),
                    lpszClassName: w!("OverworldMouseHotkeyTest"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let mut at = POINT::default();
                GetCursorPos(&mut at).unwrap();
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("OverworldMouseHotkeyTest"),
                    w!(""),
                    WS_POPUP,
                    at.x - 40,
                    at.y - 40,
                    80,
                    80,
                    None,
                    None,
                    Some(HINSTANCE(module.0)),
                    None,
                )
                .unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let catcher = PressCatcher { hwnd };
                catcher.pump();
                catcher
            }
        }

        /// Handles this thread's pending window messages.
        fn pump(&self) {
            use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PM_REMOVE};
            let mut msg = MSG::default();
            // SAFETY: standard message pumping on the window's own thread.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    impl Drop for PressCatcher {
        fn drop(&mut self) {
            // SAFETY: our own window.
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }

    /// Presses and releases the back thumb button once, through Windows' input queue.
    fn press_back_thumb_button_once() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
        };
        let event = |flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: 1, // XBUTTON1
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let inputs = [event(MOUSEEVENTF_XDOWN), event(MOUSEEVENTF_XUP)];
        // SAFETY: two well-formed mouse inputs.
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        assert_eq!(sent, 2, "SendInput was blocked");
    }

    /// Starts the real watcher (message-only window, raw input with INPUTSINK) and feeds it
    /// one synthetic Mouse4 press: exactly one press is reported, injected input arrives as
    /// raw input, and stopping ends the thread and removes the registration. Presses a
    /// (virtual) thumb button once, into a window of this test, so run it only with no game
    /// running: `cargo test --lib real_watcher -- --ignored`.
    #[test]
    #[ignore = "registers for the mouse's raw input and presses a virtual thumb button once"]
    fn real_watcher_reports_one_synthetic_thumb_button_press() {
        let catcher = PressCatcher::under_cursor();
        let (tx, rx) = mpsc::channel();
        let watcher = WatcherThread::start(BACK, tx).expect("the watcher starts");
        assert!(watcher.is_running());
        let ours = HWND(watcher.hwnd as *mut _);
        assert!(
            registered_mouse().is_some_and(|d| d.hwndTarget == ours && d.dwFlags == RIDEV_INPUTSINK),
            "the mouse is registered to the watcher with RIDEV_INPUTSINK only (no NOLEGACY)"
        );
        press_back_thumb_button_once();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut seen = Vec::new();
        while Instant::now() < deadline && seen.len() < 2 {
            catcher.pump();
            if let Ok(event) = rx.recv_timeout(Duration::from_millis(50)) {
                seen.push(event);
            }
        }
        watcher.stop();
        seen.extend(rx.try_iter());
        assert_eq!(seen, vec![WatchEvent::Pressed(BACK)], "exactly one press reported");
        // The thread has ended and dropped its sender; the registration is gone.
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(registered_mouse(), None);
    }
}
