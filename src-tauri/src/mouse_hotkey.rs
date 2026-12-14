//! Mouse-button save hotkeys (`Mouse4`, `Ctrl+Mouse5`, `Shift+MouseMiddle`, ...).
//!
//! Windows' hotkey registration (`RegisterHotKey`, used by the global-shortcut plugin for
//! keyboard hotkeys) cannot express mouse buttons, so a mouse hotkey is watched with a
//! low-level mouse hook (`WH_MOUSE_LL`). Such a hook runs in this process only: Windows
//! calls it on the thread that installed it, through that thread's message loop, before it
//! delivers each mouse event. Nothing is injected into, attached to or read from another
//! process.
//!
//! The hook:
//! - lives on a thread of its own ([`HookThread`]) with its own message loop, installed only
//!   while the save hotkey is a mouse button and not suspended;
//! - does the minimum per event: for a middle or thumb button event it compares the button
//!   and the modifier keys held now (`GetAsyncKeyState`) with the hotkey ([`fires`]), posts to
//!   a channel when it fires, and returns. Windows silently removes a low-level hook that is
//!   too slow;
//! - always passes the event on (`CallNextHookEx`) and never changes it, so the button still
//!   does whatever it does in the game or browser;
//! - fires on the button's press only, once per press (a press without its release is not
//!   counted again);
//! - accepts injected events (`LLMHF_INJECTED`): mouse vendors' remapping tools inject the
//!   button events they produce, and a stray injected press only saves a clip;
//! - needs the modifiers to match exactly: `Mouse4` does not fire while Ctrl is held.
//!
//! Windows does not tell a program that it removed its hook, so the hook thread installs the
//! hook again every [`REFRESH_MS`] (the new one first, then the old one is removed: no gap,
//! and no event is seen twice because both calls run between two messages of the thread).

use std::cell::RefCell;
use std::fmt;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, KillTimer, PeekMessageW, PostThreadMessageW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE,
    WH_MOUSE_LL, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_QUIT, WM_TIMER, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::applog;

/// How often the hook thread installs the hook again, in case Windows removed it.
pub const REFRESH_MS: u32 = 15_000;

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

/// A mouse save hotkey: a button and exactly these modifiers.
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

/// The button event of a low-level mouse message (`message` is the hook's `wParam`,
/// `mouse_data` the `mouseData` of its `MSLLHOOKSTRUCT`). None for moves, the wheel, the
/// left and right buttons and unknown thumb buttons.
pub fn button_event(message: u32, mouse_data: u32) -> Option<ButtonEvent> {
    let thumb = || match mouse_data >> 16 {
        1 => Some(MouseButton::Back),
        2 => Some(MouseButton::Forward),
        _ => None,
    };
    let (button, down) = match message {
        WM_MBUTTONDOWN => (MouseButton::Middle, true),
        WM_MBUTTONUP => (MouseButton::Middle, false),
        WM_XBUTTONDOWN => (thumb()?, true),
        WM_XBUTTONUP => (thumb()?, false),
        _ => return None,
    };
    Some(ButtonEvent { button, down })
}

/// Whether `event` fires the hotkey `target` (None: no hotkey, nothing fires) while the
/// modifiers `held` are down. Fires on the press of the hotkey's button when the held
/// modifiers are exactly the hotkey's, once per press: `pressed` remembers the press that
/// fired until its release arrives.
pub fn fires(
    target: Option<MouseCombo>,
    event: ButtonEvent,
    held: Mods,
    pressed: &mut Option<MouseButton>,
) -> bool {
    if !event.down {
        if *pressed == Some(event.button) {
            *pressed = None;
        }
        return false;
    }
    let Some(target) = target else { return false };
    if event.button != target.button || *pressed == Some(event.button) || held != target.mods {
        return false;
    }
    *pressed = Some(event.button);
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

/// What the hook callback works with, on the hook thread only.
struct HookContext {
    target: Arc<AtomicU16>,
    presses: Sender<MouseCombo>,
    pressed: Option<MouseButton>,
}

thread_local! {
    static CONTEXT: RefCell<Option<HookContext>> = const { RefCell::new(None) };
}

/// The low-level mouse hook. Runs on the hook thread for every mouse event in the session.
unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: for HC_ACTION, lParam points to the event's MSLLHOOKSTRUCT.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if let Some(event) = button_event(wparam.0 as u32, info.mouseData) {
            on_button(event);
        }
    }
    // SAFETY: passes the event on unchanged, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn on_button(event: ButtonEvent) {
    CONTEXT.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let Some(ctx) = slot.as_mut() else { return };
        let target = MouseCombo::decode(ctx.target.load(Ordering::SeqCst));
        let relevant = event.down && target.is_some_and(|t| t.button == event.button);
        let held = if relevant { held_modifiers() } else { Mods::NONE };
        if fires(target, event, held, &mut ctx.pressed) {
            if let Some(target) = target {
                let _ = ctx.presses.send(target);
            }
        }
    });
}

fn install() -> Result<HHOOK, String> {
    // SAFETY: the module handle of this executable; the hook procedure lives in it.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.map_err(|e| e.to_string())?;
    // SAFETY: `mouse_proc` has the HOOKPROC signature and stays valid for the process.
    unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(HINSTANCE(module.0)), 0) }
        .map_err(|e| e.to_string())
}

/// The hook thread: installs the hook, reports its thread id (or the failure) on `ready`,
/// then runs the message loop that the hook's calls arrive through, until `WM_QUIT`.
fn run(target: Arc<AtomicU16>, presses: Sender<MouseCombo>, ready: SyncSender<Result<u32, String>>) {
    let mut msg = MSG::default();
    // SAFETY: creates this thread's message queue, so a WM_QUIT posted early is not lost.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
    CONTEXT.with(|c| {
        *c.borrow_mut() = Some(HookContext {
            target,
            presses,
            pressed: None,
        })
    });
    let mut hook = match install() {
        Ok(hook) => hook,
        Err(e) => {
            CONTEXT.with(|c| c.borrow_mut().take());
            let _ = ready.send(Err(e));
            return;
        }
    };
    // SAFETY: a thread timer (no window): WM_TIMER arrives in this thread's queue.
    let timer = unsafe { SetTimer(None, 0, REFRESH_MS, None) };
    // SAFETY: plain query.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    loop {
        // SAFETY: `msg` is a valid MSG; the hook's calls are made inside this wait.
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if got.0 == 0 || got.0 == -1 {
            break;
        }
        if msg.message == WM_TIMER {
            // Installed again in case Windows removed it: the new one first, then the old.
            match install() {
                Ok(fresh) => {
                    // SAFETY: `hook` is ours; failing means Windows had already removed it.
                    let _ = unsafe { UnhookWindowsHookEx(hook) };
                    hook = fresh;
                }
                Err(e) => applog::warn(&format!("the mouse hotkey's hook was not renewed: {e}")),
            }
        }
    }
    // SAFETY: the timer and the hook are this thread's own.
    unsafe {
        if timer != 0 {
            let _ = KillTimer(None, timer);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
    // Drops the sender: the receiving side sees the hook has ended.
    CONTEXT.with(|c| c.borrow_mut().take());
}

/// A running low-level mouse hook on its own thread. Presses of the watched combination are
/// sent on the channel given to [`HookThread::start`]. Stopped by [`HookThread::stop`] or
/// when dropped.
pub struct HookThread {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
    target: Arc<AtomicU16>,
}

impl HookThread {
    /// Starts the thread and installs the hook watching `combo`. Returns once the hook is
    /// installed, or with the reason it could not be.
    pub fn start(combo: MouseCombo, presses: Sender<MouseCombo>) -> Result<HookThread, String> {
        let target = Arc::new(AtomicU16::new(combo.encode()));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let shared = target.clone();
        let thread = std::thread::Builder::new()
            .name("overworld-mouse-hook".into())
            .spawn(move || run(shared, presses, ready_tx))
            .map_err(|e| format!("cannot start the mouse hook's thread: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(HookThread {
                thread_id,
                thread: Some(thread),
                target,
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(format!("Windows refused the mouse hook: {e}"))
            }
            Err(_) => {
                let _ = thread.join();
                Err("the mouse hook's thread ended unexpectedly".into())
            }
        }
    }

    /// Watches `combo` from now on (no reinstall).
    pub fn set_target(&self, combo: MouseCombo) {
        self.target.store(combo.encode(), Ordering::SeqCst);
    }

    /// Whether the hook thread is still running.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Stops watching at once, then removes the hook and ends the thread.
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        self.target.store(0, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            // SAFETY: posting to a thread id; failing means the thread has already ended.
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            let _ = thread.join();
        }
    }
}

impl Drop for HookThread {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// What watches a mouse save hotkey: the real hook in the app, a fake in tests.
pub(crate) trait MouseHook {
    /// Watches `combo`, installing the hook if it is not running. The reason if it cannot
    /// be installed.
    fn watch(&self, combo: MouseCombo) -> Result<(), String>;
    /// Removes the hook (nothing to do if it is not running).
    fn stop(&self);
}

/// The app's mouse hook: a [`HookThread`] while watching, and a thread that calls
/// `on_press` for each press it reports (the hook callback itself only posts).
pub struct SystemMouseHook {
    running: Mutex<Option<HookThread>>,
    on_press: Arc<dyn Fn() + Send + Sync>,
}

impl SystemMouseHook {
    pub fn new(on_press: impl Fn() + Send + Sync + 'static) -> Self {
        SystemMouseHook {
            running: Mutex::new(None),
            on_press: Arc::new(on_press),
        }
    }
}

impl MouseHook for SystemMouseHook {
    fn watch(&self, combo: MouseCombo) -> Result<(), String> {
        let mut running = self.running.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(hook) = running.as_ref().filter(|h| h.is_running()) {
            hook.set_target(combo);
            return Ok(());
        }
        if let Some(ended) = running.take() {
            ended.stop();
        }
        let (tx, rx) = mpsc::channel::<MouseCombo>();
        let hook = HookThread::start(combo, tx)?;
        let on_press = self.on_press.clone();
        // Ends when the hook thread drops its sender.
        std::thread::Builder::new()
            .name("overworld-mouse-hotkey".into())
            .spawn(move || {
                for _ in rx {
                    on_press();
                }
            })
            .map_err(|e| format!("cannot start the mouse hotkey's thread: {e}"))?;
        *running = Some(hook);
        Ok(())
    }

    fn stop(&self) {
        let hook = self.running.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(hook) = hook {
            hook.stop();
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
    fn button_events_from_hook_messages() {
        assert_eq!(button_event(WM_XBUTTONDOWN, 1 << 16), Some(down(MouseButton::Back)));
        assert_eq!(button_event(WM_XBUTTONUP, 2 << 16), Some(up(MouseButton::Forward)));
        assert_eq!(button_event(WM_MBUTTONDOWN, 0), Some(down(MouseButton::Middle)));
        assert_eq!(button_event(WM_MBUTTONUP, 0), Some(up(MouseButton::Middle)));
        assert_eq!(button_event(WM_XBUTTONDOWN, 3 << 16), None, "unknown thumb button");
        // Left and right buttons, moves and the wheel are never hotkey events.
        for message in [0x0201, 0x0202, 0x0204, 0x0205, 0x0200, 0x020A, 0x020E] {
            assert_eq!(button_event(message, 1 << 16), None, "message {message:#x}");
        }
    }

    #[test]
    fn fires_on_the_press_of_the_button_with_exactly_its_modifiers() {
        let mut pressed = None;
        assert!(fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        let ctrl_fwd = MouseCombo {
            button: MouseButton::Forward,
            mods: Mods::CTRL,
        };
        let mut pressed = None;
        assert!(fires(Some(ctrl_fwd), down(MouseButton::Forward), Mods::CTRL, &mut pressed));
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let mut pressed = None;
        // Mouse4 alone does not fire while Ctrl is held ...
        assert!(!fires(Some(BACK), down(MouseButton::Back), Mods::CTRL, &mut pressed));
        // ... and Ctrl+Mouse4 does not fire without Ctrl, or with Ctrl+Shift.
        let ctrl_back = MouseCombo {
            button: MouseButton::Back,
            mods: Mods::CTRL,
        };
        assert!(!fires(Some(ctrl_back), down(MouseButton::Back), Mods::NONE, &mut pressed));
        assert!(!fires(
            Some(ctrl_back),
            down(MouseButton::Back),
            Mods::CTRL | Mods::SHIFT,
            &mut pressed
        ));
        // A refused press is not remembered: the next one with the right modifiers fires.
        assert!(fires(Some(ctrl_back), down(MouseButton::Back), Mods::CTRL, &mut pressed));
    }

    #[test]
    fn other_buttons_releases_and_no_hotkey_never_fire() {
        let mut pressed = None;
        assert!(!fires(Some(BACK), down(MouseButton::Forward), Mods::NONE, &mut pressed));
        assert!(!fires(Some(BACK), down(MouseButton::Middle), Mods::NONE, &mut pressed));
        assert!(!fires(Some(BACK), up(MouseButton::Back), Mods::NONE, &mut pressed));
        // Suspended or stopped: no target.
        assert!(!fires(None, down(MouseButton::Back), Mods::NONE, &mut pressed));
    }

    #[test]
    fn once_per_press() {
        let mut pressed = None;
        assert!(fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        // A second press event without a release (a repeat) is ignored ...
        assert!(!fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        // ... the release fires nothing, and the next press fires again.
        assert!(!fires(Some(BACK), up(MouseButton::Back), Mods::NONE, &mut pressed));
        assert!(fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
    }

    /// A small topmost window of this test process under the mouse pointer, never activated,
    /// that takes the synthetic thumb-button press: the press goes to the window under the
    /// pointer, and this one handles it (and any "back" command) by doing nothing, so no other
    /// program sees a "back" click.
    struct PressCatcher {
        hwnd: windows::Win32::Foundation::HWND,
    }

    impl PressCatcher {
        fn under_cursor() -> PressCatcher {
            use windows::core::w;
            use windows::Win32::Foundation::{HWND, POINT};
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, GetCursorPos, RegisterClassW, ShowWindow,
                MA_NOACTIVATE, SW_SHOWNOACTIVATE, WM_APPCOMMAND, WM_MOUSEACTIVATE, WNDCLASSW,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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
                    lpszClassName: w!("OverworldMouseHookTest"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let mut at = POINT::default();
                GetCursorPos(&mut at).unwrap();
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("OverworldMouseHookTest"),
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
            use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PM_REMOVE};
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
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd) };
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

    /// Installs the real hook on its thread and feeds it one synthetic Mouse4 press: the
    /// callback sees it and the channel reports exactly one press. Presses a (virtual) thumb
    /// button once, into a window of this test, so run it only with no game running:
    /// `cargo test --lib real_hook -- --ignored`.
    #[test]
    #[ignore = "installs a real mouse hook and presses a virtual thumb button once"]
    fn real_hook_reports_one_synthetic_thumb_button_press() {
        let catcher = PressCatcher::under_cursor();
        let (tx, rx) = mpsc::channel();
        let hook = HookThread::start(BACK, tx).expect("the hook installs");
        assert!(hook.is_running());
        press_back_thumb_button_once();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut seen = Vec::new();
        while std::time::Instant::now() < deadline && seen.len() < 2 {
            catcher.pump();
            if let Ok(combo) = rx.recv_timeout(std::time::Duration::from_millis(50)) {
                seen.push(combo);
            }
        }
        hook.stop();
        seen.extend(rx.try_iter());
        assert_eq!(seen, vec![BACK], "exactly one press reported (held modifiers block it)");
        // The hook thread has ended and dropped its sender.
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn a_release_after_the_hotkey_changed_still_ends_the_press() {
        let mut pressed = None;
        assert!(fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
        let fwd = MouseCombo {
            button: MouseButton::Forward,
            mods: Mods::NONE,
        };
        // The hotkey changed to Mouse5 while Mouse4 was held; Mouse4's release arrives.
        assert!(!fires(Some(fwd), up(MouseButton::Back), Mods::NONE, &mut pressed));
        assert!(fires(Some(fwd), down(MouseButton::Forward), Mods::NONE, &mut pressed));
        assert!(!fires(Some(fwd), up(MouseButton::Forward), Mods::NONE, &mut pressed));
        assert!(fires(Some(BACK), down(MouseButton::Back), Mods::NONE, &mut pressed));
    }
}
