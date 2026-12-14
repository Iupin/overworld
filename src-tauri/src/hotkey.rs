//! The global save-clip hotkey: parsing the UI's hotkey strings and keeping one hotkey
//! active, either a keyboard shortcut or a mouse button.
//!
//! Strings are what the UI's `formatHotkey` (src/components/HotkeyInput.tsx) produces:
//! modifiers `Ctrl`, `Alt`, `Shift`, `Super` (the Windows key) in any order, then one key
//! named as `KeyboardEvent.key` names it (`F10`, `S`, `7`, `ArrowUp`, `PageDown`, `Space`,
//! `-`, ...), or for numpad keys as `KeyboardEvent.code` names them (`Numpad0`-`Numpad9`,
//! `NumpadAdd`, `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide`, `NumpadDecimal`), so
//! they register the numpad key, not the top-row one. A key without a modifier is
//! accepted only for F1-F24, so a bare letter can
//! never hijack typing in every program. Matching is case-insensitive and tolerates spaces.
//!
//! Instead of a key, the last part can be a mouse button: `Mouse4` (back thumb button),
//! `Mouse5` (forward thumb button) or `MouseMiddle`, alone or with modifiers
//! (`Ctrl+Mouse5`). No key has these names. The left and right buttons are refused. Keyboard
//! hotkeys are registered with Windows through the global-shortcut plugin; mouse hotkeys are
//! watched through Raw Input (see [`crate::mouse_hotkey`]).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_global_shortcut::{Code, GlobalShortcut, GlobalShortcutExt, Modifiers, Shortcut};

use crate::app;
use crate::applog;
use crate::error::{AppError, Result};
use crate::mouse_hotkey::{Mods, MouseButton, MouseCombo, MouseWatcher, SystemMouseWatcher};

/// Emitted when [`HotkeyStatus`] changes. Payload: `HotkeyStatus`.
pub const STATUS_EVENT: &str = "hotkey-status";

/// A parsed save hotkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotkey {
    /// A key combination, registered with Windows.
    Key(Shortcut),
    /// A mouse button with modifiers, watched through Raw Input.
    Mouse(MouseCombo),
}

/// Whether the save hotkey works. For the UI: Settings shows `problem` under the hotkey.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatus {
    /// Why the saved hotkey does not work (a mouse hotkey Windows would not let Overworld
    /// watch); None when it works or is only paused while a new one is recorded.
    pub problem: Option<String>,
}

/// The app's save hotkey and whether it is suspended (while the UI records a new one), and
/// the epoch of suspensions: bumped by every safety-net resume (page load, hide, focus
/// loss), so a suspend asked for before one of those is ignored when it lands after it.
/// Managed by [`crate::app`].
pub struct CurrentHotkey {
    held: Mutex<Held>,
    epoch: AtomicU64,
    mouse: SystemMouseWatcher,
}

impl CurrentHotkey {
    /// A mouse hotkey's presses go to [`fired`] for `app`.
    pub fn new(app: &AppHandle) -> Self {
        let app = app.clone();
        CurrentHotkey {
            held: Mutex::default(),
            epoch: AtomicU64::new(0),
            mouse: SystemMouseWatcher::new(move || fired(&app, "mouse button")),
        }
    }
}

/// What registers shortcuts with the system: the global-shortcut plugin in the app, a fake
/// in tests.
pub(crate) trait Registrar {
    /// False if the system refuses (another program holds the combination).
    fn register(&self, shortcut: Shortcut) -> bool;
    /// False if the shortcut could not be released (it may still be registered).
    fn unregister(&self, shortcut: Shortcut) -> bool;
    fn is_registered(&self, shortcut: Shortcut) -> bool;
}

impl<R: Runtime> Registrar for GlobalShortcut<R> {
    fn register(&self, shortcut: Shortcut) -> bool {
        GlobalShortcut::register(self, shortcut).is_ok()
    }

    fn unregister(&self, shortcut: Shortcut) -> bool {
        GlobalShortcut::unregister(self, shortcut).is_ok()
    }

    fn is_registered(&self, shortcut: Shortcut) -> bool {
        GlobalShortcut::is_registered(self, shortcut)
    }
}

/// Both mechanisms: keyboard shortcuts and the mouse watcher.
pub(crate) trait System: Registrar + MouseWatcher {}
impl<T: Registrar + MouseWatcher> System for T {}

/// The app's two mechanisms side by side.
struct AppSystem<'a, R: Runtime> {
    keys: &'a GlobalShortcut<R>,
    mouse: &'a SystemMouseWatcher,
}

impl<R: Runtime> Registrar for AppSystem<'_, R> {
    fn register(&self, shortcut: Shortcut) -> bool {
        Registrar::register(self.keys, shortcut)
    }

    fn unregister(&self, shortcut: Shortcut) -> bool {
        Registrar::unregister(self.keys, shortcut)
    }

    fn is_registered(&self, shortcut: Shortcut) -> bool {
        Registrar::is_registered(self.keys, shortcut)
    }
}

impl<R: Runtime> MouseWatcher for AppSystem<'_, R> {
    fn watch(&self, combo: MouseCombo) -> std::result::Result<(), String> {
        self.mouse.watch(combo)
    }

    fn stop(&self) {
        self.mouse.stop()
    }
}

/// The hotkey the app holds (as parsed and as the user wrote it) and whether it is
/// suspended: kept but inactive (unregistered, or its mouse watcher stopped), so its keys or
/// button reach the window that records a new one.
#[derive(Default)]
pub(crate) struct Held {
    current: Option<(Hotkey, String)>,
    suspended: bool,
    /// Why the held mouse hotkey is not active (its watcher could not start).
    problem: Option<String>,
}

/// The message for a held mouse hotkey whose watcher could not start.
fn mouse_problem(text: &str, why: &str) -> String {
    format!(
        "The save hotkey {text} does not work: Windows did not let Overworld watch the mouse \
         ({why}). Restart Overworld or choose another hotkey."
    )
}

impl Held {
    /// Makes `hotkey` the app's hotkey. The new one is made active first; only then is the
    /// previous one released (if it was active), so the two overlap for a moment instead of
    /// leaving a gap. A key the system refuses, or a mouse button Windows will not let
    /// Overworld watch, leaves everything as it was: the previous hotkey active, or still
    /// suspended if it was. Only without a previous hotkey (start-up) is such a mouse hotkey
    /// taken anyway, with [`Held::problem`] saying why it does not work. Success ends a
    /// suspension.
    fn register(&mut self, sys: &dyn System, hotkey: Hotkey, text: &str) -> Result<()> {
        let text = text.trim();
        let previous = self.current.as_ref().map(|(h, _)| *h);
        let previous_active = !self.suspended;
        match hotkey {
            Hotkey::Key(shortcut) => {
                let held_now = previous == Some(hotkey) && previous_active;
                if !(held_now && sys.is_registered(shortcut)) && !sys.register(shortcut) {
                    return Err(AppError::HotkeyTaken(text.to_string()));
                }
                self.problem = None;
            }
            Hotkey::Mouse(combo) => match sys.watch(combo) {
                Ok(()) => self.problem = None,
                Err(why) if previous.is_some() => {
                    let refused = format!(
                        "The save hotkey {text} cannot be used: Windows did not let Overworld \
                         watch the mouse ({why}). The previous hotkey stays."
                    );
                    applog::warn(&refused);
                    return Err(AppError::HotkeyUnavailable(refused));
                }
                Err(why) => {
                    let problem = mouse_problem(text, &why);
                    applog::warn(&problem);
                    self.problem = Some(problem);
                }
            },
        }
        if previous_active {
            match previous {
                Some(Hotkey::Key(old)) if previous != Some(hotkey) => {
                    if !sys.unregister(old) {
                        // Still registered: presses of it keep saving a clip, nothing worse.
                        applog::warn("the previous save hotkey could not be released");
                    }
                }
                Some(Hotkey::Mouse(_)) if matches!(hotkey, Hotkey::Key(_)) => sys.stop(),
                _ => {}
            }
        }
        self.current = Some((hotkey, text.to_string()));
        self.suspended = false;
        Ok(())
    }

    /// Makes the hotkey inactive (unregisters it, or stops the mouse watcher) and remembers
    /// it, so [`Held::resume`] can make it active again. Nothing to do without a hotkey,
    /// when already suspended, or when the request is stale (`since`, the epoch it was
    /// asked in, is older than `now`: a safety-net resume came in between, and the page that
    /// asked is gone or has stopped recording). A key counts as suspended only if releasing
    /// it succeeded; otherwise it stays registered and active, and the result says so.
    fn suspend(&mut self, sys: &dyn System, since: u64, now: u64) -> Result<()> {
        if since != now || self.suspended {
            return Ok(());
        }
        match &self.current {
            Some((Hotkey::Key(shortcut), text)) => {
                if !sys.unregister(*shortcut) {
                    return Err(AppError::InvalidInput(format!(
                        "the save hotkey {text} could not be paused, so pressing it saves a \
                         clip instead of being recorded"
                    )));
                }
            }
            Some((Hotkey::Mouse(_), _)) => sys.stop(),
            None => return Ok(()),
        }
        self.suspended = true;
        Ok(())
    }

    /// Makes the suspended hotkey active again. Nothing to do when not suspended. If another
    /// program took the key combination meanwhile the result is `HotkeyTaken`, and if the
    /// mouse watcher cannot start `HotkeyUnavailable`; the hotkey then stays suspended, so a
    /// later resume retries.
    fn resume(&mut self, sys: &dyn System) -> Result<()> {
        let (hotkey, text) = match (&self.current, self.suspended) {
            (Some((hotkey, text)), true) => (*hotkey, text.clone()),
            _ => return Ok(()),
        };
        match hotkey {
            Hotkey::Key(shortcut) => {
                if !sys.register(shortcut) {
                    return Err(AppError::HotkeyTaken(text));
                }
            }
            Hotkey::Mouse(combo) => {
                if let Err(why) = sys.watch(combo) {
                    let problem = mouse_problem(&text, &why);
                    self.problem = Some(problem.clone());
                    return Err(AppError::HotkeyUnavailable(problem));
                }
            }
        }
        self.problem = None;
        self.suspended = false;
        Ok(())
    }

    fn status(&self) -> HotkeyStatus {
        HotkeyStatus {
            problem: self.problem.clone(),
        }
    }
}

/// Parses a hotkey string such as `"Alt+F10"`, `"Ctrl+Shift+S"` or `"Ctrl+Mouse4"`.
/// `InvalidInput` for an empty or malformed string, an unknown key, a repeated modifier, a
/// string with only modifiers, a key other than F1-F24 without a modifier, and the left or
/// right mouse button.
pub fn parse(s: &str) -> Result<Hotkey> {
    let invalid = |why: &str| AppError::InvalidInput(format!("hotkey {s:?} {why}"));
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(invalid("is empty"));
    }
    // The browser reports Shift+= as "+", giving "Ctrl+Shift++".
    let (modifier_part, key_name) = match trimmed.strip_suffix("++") {
        Some(rest) => (Some(rest), "+"),
        None => match trimmed.rsplit_once('+') {
            Some((rest, key)) => (Some(rest), key.trim()),
            None => (None, trimmed),
        },
    };
    let mut mods = Modifiers::empty();
    for part in modifier_part.into_iter().flat_map(|p| p.split('+')) {
        let modifier =
            modifier(part.trim()).ok_or_else(|| invalid("has an empty or unknown modifier"))?;
        if mods.contains(modifier) {
            return Err(invalid("repeats a modifier"));
        }
        mods |= modifier;
    }
    if key_name.is_empty() {
        return Err(invalid("has no key"));
    }
    if modifier(key_name).is_some() {
        return Err(invalid("needs a key besides the modifiers"));
    }
    if let Some(button) = MouseButton::from_name(key_name) {
        return Ok(Hotkey::Mouse(MouseCombo {
            button,
            mods: mouse_mods(mods),
        }));
    }
    if is_left_or_right_button(key_name) {
        return Err(invalid(
            "uses the left or right mouse button, which cannot be the save hotkey",
        ));
    }
    let code = key_code(key_name).ok_or_else(|| invalid("uses a key that is not supported"))?;
    if mods.is_empty() && !is_function_key(code) {
        return Err(invalid(
            "needs Ctrl, Alt, Shift or Super unless the key is F1-F24",
        ));
    }
    Ok(Hotkey::Key(Shortcut::new(Some(mods), code)))
}

/// [`parse`] without the result: whether `s` is an acceptable hotkey.
pub fn validate(s: &str) -> Result<()> {
    parse(s).map(|_| ())
}

fn is_left_or_right_button(name: &str) -> bool {
    ["mouseleft", "mouseright", "mouse1", "mouse2"].contains(&name.to_ascii_lowercase().as_str())
}

fn mouse_mods(mods: Modifiers) -> Mods {
    let mut out = Mods::NONE;
    for (from, to) in [
        (Modifiers::CONTROL, Mods::CTRL),
        (Modifiers::ALT, Mods::ALT),
        (Modifiers::SHIFT, Mods::SHIFT),
        (Modifiers::SUPER, Mods::WIN),
    ] {
        if mods.contains(from) {
            out |= to;
        }
    }
    out
}

/// Runs `f` on the app's hotkey state with the plugin and the mouse watcher as the system,
/// and tells the UI when the hotkey's status changed.
fn with_held<T>(app: &AppHandle, f: impl FnOnce(&mut Held, &dyn System) -> T) -> Result<T> {
    let state = app
        .try_state::<CurrentHotkey>()
        .ok_or_else(|| AppError::InvalidInput("hotkeys are not available yet".into()))?;
    let mut held = state.held.lock().unwrap_or_else(|p| p.into_inner());
    let before = held.status();
    let system = AppSystem {
        keys: app.global_shortcut(),
        mouse: &state.mouse,
    };
    let result = f(&mut held, &system);
    let after = held.status();
    if after != before {
        let _ = app.emit(STATUS_EVENT, &after);
    }
    Ok(result)
}

/// The current suspension epoch. A command that suspends should read it when the request
/// arrives and pass it to [`suspend_since`], so a safety-net resume that happens before the
/// suspension runs makes it stale.
pub fn epoch(app: &AppHandle) -> u64 {
    app.try_state::<CurrentHotkey>()
        .map_or(0, |s| s.epoch.load(Ordering::SeqCst))
}

/// Makes `s` the app's hotkey: the new one becomes active first, then the previous one is
/// released. If the key `s` cannot be registered (another program holds it) the previous
/// hotkey stays active (or suspended, if it was) and the result is `HotkeyTaken`; likewise
/// `HotkeyUnavailable` for a mouse button Windows will not let Overworld watch. Without a
/// previous hotkey (start-up) such a mouse hotkey is taken anyway; [`status`] says why it
/// does not work.
/// Registering the hotkey already held is a no-op. Ends a suspension when it succeeds.
///
/// Blocks until the main thread has run the registration, so it must be called either on
/// the main thread when no other thread can hold the state (startup), or from a thread the
/// main thread never waits for. The same holds for [`suspend`] and [`resume`].
pub fn register(app: &AppHandle, s: &str) -> Result<()> {
    let hotkey = parse(s)?;
    with_held(app, |held, sys| held.register(sys, hotkey, s))?
}

/// Whether the save hotkey works (see [`HotkeyStatus`]).
pub fn status(app: &AppHandle) -> HotkeyStatus {
    app.try_state::<CurrentHotkey>()
        .map(|s| s.held.lock().unwrap_or_else(|p| p.into_inner()).status())
        .unwrap_or_default()
}

/// Makes the save hotkey inactive while the UI records a new one, so pressing it neither
/// saves a clip nor is swallowed before the window sees it. [`resume`] (or a successful
/// [`register`]) ends the suspension. Reads the epoch on entry: see [`suspend_since`] for
/// a request whose epoch was read when it arrived.
pub fn suspend(app: &AppHandle) -> Result<()> {
    suspend_since(app, epoch(app))
}

/// [`suspend`], ignored if a safety-net resume ([`resume_detached`]) has happened since
/// epoch `since` was read.
pub fn suspend_since(app: &AppHandle, since: u64) -> Result<()> {
    with_held(app, |held, sys| held.suspend(sys, since, epoch(app)))?
}

/// Makes the suspended save hotkey active again; nothing to do when it is not suspended.
pub fn resume(app: &AppHandle) -> Result<()> {
    with_held(app, |held, sys| held.resume(sys))?
}

/// [`resume`] on a thread of its own, for event handlers on the main thread (which must
/// not wait for the hotkey state: a command may hold it while waiting for the main thread).
/// First bumps the epoch, at once and without the lock, so any suspension asked for before
/// this event is either undone by this resume (if it got the lock first) or ignored.
pub fn resume_detached(app: &AppHandle) {
    if let Some(state) = app.try_state::<CurrentHotkey>() {
        state.epoch.fetch_add(1, Ordering::SeqCst);
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("overworld-hotkey-resume".into())
        .spawn(move || {
            if let Err(e) = resume(&app) {
                applog::warn(&format!("save hotkey not restored: {e}"));
            }
        });
    if let Err(e) = spawned {
        applog::warn(&format!("cannot restore the save hotkey: {e}"));
    }
}

/// The save hotkey was pressed (a key combination or a mouse button): saves a clip unless
/// a save is already running. The one path from "hotkey fired" onward for both mechanisms.
pub fn fired(app: &AppHandle, source: &str) {
    applog::info(&format!("save hotkey pressed ({source})"));
    app::trigger_save(app);
}

/// Stops the mouse watcher (app exit, update install). Does not take the hotkey state's
/// lock, so it is safe on the main thread; a keyboard shortcut is released by the system
/// when the process ends.
pub fn shutdown(app: &AppHandle) {
    if let Some(state) = app.try_state::<CurrentHotkey>() {
        state.mouse.stop();
    }
}

fn modifier(name: &str) -> Option<Modifiers> {
    let m = match name.to_ascii_lowercase().as_str() {
        "ctrl" => Modifiers::CONTROL,
        "alt" => Modifiers::ALT,
        "shift" => Modifiers::SHIFT,
        "super" => Modifiers::SUPER,
        _ => return None,
    };
    Some(m)
}

const FUNCTION_KEYS: [Code; 24] = [
    Code::F1,
    Code::F2,
    Code::F3,
    Code::F4,
    Code::F5,
    Code::F6,
    Code::F7,
    Code::F8,
    Code::F9,
    Code::F10,
    Code::F11,
    Code::F12,
    Code::F13,
    Code::F14,
    Code::F15,
    Code::F16,
    Code::F17,
    Code::F18,
    Code::F19,
    Code::F20,
    Code::F21,
    Code::F22,
    Code::F23,
    Code::F24,
];

const LETTERS: [Code; 26] = [
    Code::KeyA,
    Code::KeyB,
    Code::KeyC,
    Code::KeyD,
    Code::KeyE,
    Code::KeyF,
    Code::KeyG,
    Code::KeyH,
    Code::KeyI,
    Code::KeyJ,
    Code::KeyK,
    Code::KeyL,
    Code::KeyM,
    Code::KeyN,
    Code::KeyO,
    Code::KeyP,
    Code::KeyQ,
    Code::KeyR,
    Code::KeyS,
    Code::KeyT,
    Code::KeyU,
    Code::KeyV,
    Code::KeyW,
    Code::KeyX,
    Code::KeyY,
    Code::KeyZ,
];

const DIGITS: [Code; 10] = [
    Code::Digit0,
    Code::Digit1,
    Code::Digit2,
    Code::Digit3,
    Code::Digit4,
    Code::Digit5,
    Code::Digit6,
    Code::Digit7,
    Code::Digit8,
    Code::Digit9,
];

fn is_function_key(code: Code) -> bool {
    FUNCTION_KEYS.contains(&code)
}

/// The key for a `KeyboardEvent.key`-style name, as the UI formats it.
fn key_code(name: &str) -> Option<Code> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return char_code(c);
    }
    let lower = name.to_ascii_lowercase();
    if let Some(n) = lower
        .strip_prefix('f')
        .and_then(|n| n.parse::<usize>().ok())
    {
        return (1..=24).contains(&n).then(|| FUNCTION_KEYS[n - 1]);
    }
    if let Some(rest) = lower.strip_prefix("numpad") {
        return numpad_code(rest);
    }
    let code = match lower.as_str() {
        "arrowup" => Code::ArrowUp,
        "arrowdown" => Code::ArrowDown,
        "arrowleft" => Code::ArrowLeft,
        "arrowright" => Code::ArrowRight,
        "pageup" => Code::PageUp,
        "pagedown" => Code::PageDown,
        "home" => Code::Home,
        "end" => Code::End,
        "insert" => Code::Insert,
        "delete" => Code::Delete,
        "space" => Code::Space,
        "enter" => Code::Enter,
        "tab" => Code::Tab,
        "backspace" => Code::Backspace,
        "escape" => Code::Escape,
        "printscreen" => Code::PrintScreen,
        "pause" => Code::Pause,
        "scrolllock" => Code::ScrollLock,
        _ => return None,
    };
    Some(code)
}

const NUMPAD_DIGITS: [Code; 10] = [
    Code::Numpad0,
    Code::Numpad1,
    Code::Numpad2,
    Code::Numpad3,
    Code::Numpad4,
    Code::Numpad5,
    Code::Numpad6,
    Code::Numpad7,
    Code::Numpad8,
    Code::Numpad9,
];

/// `Numpad0`-`Numpad9`, `NumpadAdd`, `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide` and
/// `NumpadDecimal` (as `KeyboardEvent.code` names them), given the lowercased part after
/// `numpad`.
fn numpad_code(rest: &str) -> Option<Code> {
    let mut chars = rest.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return c.to_digit(10).map(|d| NUMPAD_DIGITS[d as usize]);
    }
    let code = match rest {
        "add" => Code::NumpadAdd,
        "subtract" => Code::NumpadSubtract,
        "multiply" => Code::NumpadMultiply,
        "divide" => Code::NumpadDivide,
        "decimal" => Code::NumpadDecimal,
        _ => return None,
    };
    Some(code)
}

/// Letters, digits and the punctuation keys of a US layout (shifted or not).
fn char_code(c: char) -> Option<Code> {
    if c.is_ascii_alphabetic() {
        return Some(LETTERS[(c.to_ascii_uppercase() as u8 - b'A') as usize]);
    }
    if let Some(d) = c.to_digit(10) {
        return Some(DIGITS[d as usize]);
    }
    let code = match c {
        '-' | '_' => Code::Minus,
        '=' | '+' => Code::Equal,
        '[' | '{' => Code::BracketLeft,
        ']' | '}' => Code::BracketRight,
        '\\' | '|' => Code::Backslash,
        ';' | ':' => Code::Semicolon,
        '\'' | '"' => Code::Quote,
        ',' | '<' => Code::Comma,
        '.' | '>' => Code::Period,
        '/' | '?' => Code::Slash,
        '`' | '~' => Code::Backquote,
        _ => return None,
    };
    Some(code)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    fn ok(s: &str) -> Hotkey {
        parse(s).unwrap_or_else(|e| panic!("{s:?} should parse: {e}"))
    }

    /// The keyboard shortcut of a keyboard hotkey string.
    fn key(s: &str) -> Shortcut {
        match ok(s) {
            Hotkey::Key(shortcut) => shortcut,
            Hotkey::Mouse(m) => panic!("{s:?} is the mouse hotkey {m}"),
        }
    }

    fn rejected(s: &str) {
        assert!(
            matches!(parse(s), Err(AppError::InvalidInput(_))),
            "{s:?} should be InvalidInput, got {:?}",
            parse(s)
        );
    }

    #[test]
    fn brief_cases() {
        assert_eq!(
            key("Alt+F10"),
            Shortcut::new(Some(Modifiers::ALT), Code::F10)
        );
        assert_eq!(
            key("Ctrl+Shift+S"),
            Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyS)
        );
        rejected("Alt");
        rejected("");
        rejected("Alt+NotAKey");
    }

    #[test]
    fn super_is_the_windows_key() {
        assert_eq!(
            key("Super+F9"),
            Shortcut::new(Some(Modifiers::SUPER), Code::F9)
        );
    }

    #[test]
    fn function_keys_need_no_modifier() {
        assert_eq!(key("F10"), Shortcut::new(None, Code::F10));
        assert_eq!(key("F1"), Shortcut::new(None, Code::F1));
        assert_eq!(key("F24"), Shortcut::new(None, Code::F24));
        rejected("F25");
        rejected("F0");
    }

    #[test]
    fn other_keys_need_a_modifier() {
        rejected("S");
        rejected("Space");
        rejected("5");
        rejected("ArrowUp");
    }

    #[test]
    fn needs_a_non_modifier_key() {
        rejected("Ctrl+Alt");
        rejected("Ctrl+Super");
    }

    #[test]
    fn named_keys_as_the_ui_formats_them() {
        let ctrl = |code| Shortcut::new(Some(Modifiers::CONTROL), code);
        assert_eq!(key("Ctrl+ArrowUp"), ctrl(Code::ArrowUp));
        assert_eq!(key("Ctrl+ArrowLeft"), ctrl(Code::ArrowLeft));
        assert_eq!(key("Ctrl+PageDown"), ctrl(Code::PageDown));
        assert_eq!(key("Ctrl+Home"), ctrl(Code::Home));
        assert_eq!(key("Ctrl+Insert"), ctrl(Code::Insert));
        assert_eq!(key("Ctrl+Delete"), ctrl(Code::Delete));
        assert_eq!(key("Ctrl+Space"), ctrl(Code::Space));
        assert_eq!(key("Ctrl+7"), ctrl(Code::Digit7));
        let all = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT | Modifiers::SUPER;
        assert_eq!(
            key("Ctrl+Alt+Shift+Super+Z"),
            Shortcut::new(Some(all), Code::KeyZ)
        );
    }

    #[test]
    fn punctuation_including_plus() {
        let ctrl = |code| Shortcut::new(Some(Modifiers::CONTROL), code);
        assert_eq!(key("Ctrl+-"), ctrl(Code::Minus));
        assert_eq!(key("Ctrl+/"), ctrl(Code::Slash));
        // Shift+= is reported by the browser as "+".
        assert_eq!(
            key("Ctrl+Shift++"),
            Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Equal)
        );
    }

    #[test]
    fn numpad_keys_are_their_own_keys() {
        let ctrl = |code| Shortcut::new(Some(Modifiers::CONTROL), code);
        assert_eq!(key("Ctrl+Numpad0"), ctrl(Code::Numpad0));
        assert_eq!(key("Ctrl+Numpad9"), ctrl(Code::Numpad9));
        assert_eq!(
            key("Alt+NumpadAdd"),
            Shortcut::new(Some(Modifiers::ALT), Code::NumpadAdd)
        );
        assert_eq!(key("Ctrl+NumpadSubtract"), ctrl(Code::NumpadSubtract));
        assert_eq!(key("Ctrl+NumpadMultiply"), ctrl(Code::NumpadMultiply));
        assert_eq!(key("Ctrl+NumpadDivide"), ctrl(Code::NumpadDivide));
        assert_eq!(key("Ctrl+NumpadDecimal"), ctrl(Code::NumpadDecimal));
        assert_ne!(key("Ctrl+Numpad1"), key("Ctrl+1"));
        rejected("Numpad5");
        rejected("Ctrl+Numpad10");
    }

    #[test]
    fn malformed_strings_are_rejected() {
        rejected("Alt+");
        rejected("+F10");
        rejected("Ctrl+Ctrl+S");
        rejected("Ctrl+S+Alt");
        rejected("Ctrl+S+T");
        rejected("ctrl+WIN");
        rejected("Ctrl++S");
        rejected("++");
    }

    #[test]
    fn case_and_spaces_are_tolerated() {
        assert_eq!(
            key(" alt + f10 "),
            Shortcut::new(Some(Modifiers::ALT), Code::F10)
        );
        assert_eq!(
            key("ctrl+s"),
            Shortcut::new(Some(Modifiers::CONTROL), Code::KeyS)
        );
    }

    fn mouse(button: MouseButton, mods: Mods) -> Hotkey {
        Hotkey::Mouse(MouseCombo { button, mods })
    }

    #[test]
    fn mouse_buttons_alone_or_with_modifiers() {
        assert_eq!(ok("Mouse4"), mouse(MouseButton::Back, Mods::NONE));
        assert_eq!(ok("Mouse5"), mouse(MouseButton::Forward, Mods::NONE));
        assert_eq!(ok("MouseMiddle"), mouse(MouseButton::Middle, Mods::NONE));
        assert_eq!(ok("Ctrl+Mouse5"), mouse(MouseButton::Forward, Mods::CTRL));
        assert_eq!(ok("Shift+MouseMiddle"), mouse(MouseButton::Middle, Mods::SHIFT));
        assert_eq!(
            ok("Ctrl+Alt+Shift+Super+Mouse4"),
            mouse(
                MouseButton::Back,
                Mods::CTRL | Mods::ALT | Mods::SHIFT | Mods::WIN
            )
        );
        assert_eq!(ok(" alt + mouse4 "), mouse(MouseButton::Back, Mods::ALT));
    }

    #[test]
    fn left_and_right_buttons_are_never_hotkeys() {
        for s in ["MouseLeft", "MouseRight", "Mouse1", "Mouse2", "Ctrl+MouseLeft", "Ctrl+Shift+Mouse2"] {
            rejected(s);
            let message = parse(s).unwrap_err().to_string();
            assert!(message.contains("left or right mouse button"), "{s}: {message}");
        }
    }

    #[test]
    fn malformed_mouse_hotkeys_are_rejected() {
        rejected("Mouse3");
        rejected("Mouse6");
        rejected("Mouse4+Ctrl");
        rejected("Mouse4+Mouse5");
        rejected("Ctrl+Ctrl+Mouse4");
        rejected("Win+Mouse4");
        rejected("Mouse 4");
    }

    #[test]
    fn mouse_hotkeys_round_trip_through_their_string() {
        for button in [MouseButton::Middle, MouseButton::Back, MouseButton::Forward] {
            for mods in [Mods::NONE, Mods::CTRL, Mods::ALT | Mods::SHIFT, Mods::WIN | Mods::CTRL] {
                let combo = MouseCombo { button, mods };
                assert_eq!(ok(&combo.to_string()), Hotkey::Mouse(combo));
            }
        }
    }

    #[test]
    fn keyboard_strings_of_old_settings_files_are_still_keys() {
        for s in ["Ctrl+Shift+F8", "Alt+F10", "F9", "Ctrl+Numpad4", "Ctrl+M", "Alt+4"] {
            assert!(matches!(ok(s), Hotkey::Key(_)), "{s}");
        }
    }

    /// The system's shortcut table: what this app registered, and what other programs hold.
    #[derive(Default)]
    struct FakeSystem {
        ours: RefCell<Vec<Shortcut>>,
        others: RefCell<Vec<Shortcut>>,
        /// Ours, but the system refuses to release them.
        stuck: RefCell<Vec<Shortcut>>,
        /// What the mouse watcher watches; None when it is not running.
        mouse: RefCell<Option<MouseCombo>>,
        /// The mouse watcher cannot start.
        mouse_broken: Cell<bool>,
        /// Every change, in order: `register Alt+F9`, `unregister ...`, `watch Mouse4`, `stop`.
        log: RefCell<Vec<String>>,
    }

    impl Registrar for FakeSystem {
        fn register(&self, shortcut: Shortcut) -> bool {
            let taken = self.others.borrow().contains(&shortcut)
                || self.ours.borrow().contains(&shortcut);
            if !taken {
                self.ours.borrow_mut().push(shortcut);
                self.log.borrow_mut().push(format!("register {shortcut}"));
            }
            !taken
        }

        fn unregister(&self, shortcut: Shortcut) -> bool {
            if self.stuck.borrow().contains(&shortcut) {
                return false;
            }
            self.ours.borrow_mut().retain(|s| *s != shortcut);
            self.log.borrow_mut().push(format!("unregister {shortcut}"));
            true
        }

        fn is_registered(&self, shortcut: Shortcut) -> bool {
            self.ours.borrow().contains(&shortcut)
        }
    }

    impl MouseWatcher for FakeSystem {
        fn watch(&self, combo: MouseCombo) -> std::result::Result<(), String> {
            if self.mouse_broken.get() {
                return Err("watch refused".into());
            }
            *self.mouse.borrow_mut() = Some(combo);
            self.log.borrow_mut().push(format!("watch {combo}"));
            Ok(())
        }

        fn stop(&self) {
            if self.mouse.borrow_mut().take().is_some() {
                self.log.borrow_mut().push("stop".into());
            }
        }
    }

    impl FakeSystem {
        fn ours(&self) -> Vec<Shortcut> {
            self.ours.borrow().clone()
        }

        fn watching(&self) -> Option<MouseCombo> {
            *self.mouse.borrow()
        }

        fn take_log(&self) -> Vec<String> {
            std::mem::take(&mut *self.log.borrow_mut())
        }
    }

    fn combo(s: &str) -> MouseCombo {
        match ok(s) {
            Hotkey::Mouse(m) => m,
            Hotkey::Key(k) => panic!("{s:?} is the key {k}"),
        }
    }

    fn held_with(sys: &FakeSystem, s: &str) -> Held {
        let mut held = Held::default();
        held.register(sys, ok(s), s).unwrap();
        held
    }

    #[test]
    fn suspend_unregisters_and_resume_registers_again() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        assert!(sys.ours().is_empty(), "suspended hotkey must not be registered");
        held.suspend(&sys, 0, 0).unwrap(); // idempotent
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")]);
        held.resume(&sys).unwrap(); // nothing to do: no double registration
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")]);
    }

    #[test]
    fn suspend_and_resume_without_a_hotkey_do_nothing() {
        let sys = FakeSystem::default();
        let mut held = Held::default();
        held.suspend(&sys, 0, 0).unwrap();
        held.resume(&sys).unwrap();
        assert!(sys.ours().is_empty());
    }

    #[test]
    fn registering_while_suspended_takes_the_new_key_and_ends_the_suspension() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(sys.ours(), vec![key("Alt+F9")]);
        // The capture's closing resume is then a no-op: the old key does not come back.
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![key("Alt+F9")]);
    }

    #[test]
    fn registering_the_same_key_while_suspended_registers_it_again() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        held
            .register(&sys, ok("Ctrl+Shift+F8"), "Ctrl+Shift+F8")
            .unwrap();
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")]);
    }

    #[test]
    fn refused_key_while_suspended_keeps_the_old_one_for_resume() {
        let sys = FakeSystem::default();
        sys.others.borrow_mut().push(key("Alt+F10"));
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        let refused = held.register(&sys, ok("Alt+F10"), "Alt+F10");
        assert!(matches!(refused, Err(AppError::HotkeyTaken(ref k)) if k == "Alt+F10"));
        assert!(sys.ours().is_empty(), "the refused key is not ours");
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")], "old hotkey active again");
    }

    #[test]
    fn refused_key_without_suspension_keeps_the_old_one_registered() {
        let sys = FakeSystem::default();
        sys.others.borrow_mut().push(key("Alt+F10"));
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        assert!(matches!(
            held.register(&sys, ok("Alt+F10"), "Alt+F10"),
            Err(AppError::HotkeyTaken(_))
        ));
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")]);
    }

    #[test]
    fn changing_the_key_releases_the_previous_one() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(sys.ours(), vec![key("Alt+F9")]);
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap(); // already held: no-op
        assert_eq!(sys.ours(), vec![key("Alt+F9")]);
    }

    #[test]
    fn resume_reports_a_key_taken_meanwhile_and_retries_later() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        sys.others.borrow_mut().push(key("Ctrl+Shift+F8"));
        assert!(matches!(
            held.resume(&sys),
            Err(AppError::HotkeyTaken(ref k)) if k == "Ctrl+Shift+F8"
        ));
        sys.others.borrow_mut().clear();
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")]);
    }

    #[test]
    fn a_failed_release_is_not_a_suspension() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        sys.stuck.borrow_mut().push(key("Ctrl+Shift+F8"));
        assert!(matches!(
            held.suspend(&sys, 0, 0),
            Err(AppError::InvalidInput(ref m)) if m.contains("could not be paused")
        ));
        // Still active and not suspended: resume has nothing to do and reports no error.
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")]);
    }

    #[test]
    fn after_a_failed_release_a_new_key_still_releases_the_old_one() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        sys.stuck.borrow_mut().push(key("Ctrl+Shift+F8"));
        let _ = held.suspend(&sys, 0, 0);
        sys.stuck.borrow_mut().clear();
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(sys.ours(), vec![key("Alt+F9")], "never both keys registered");
    }

    #[test]
    fn a_stale_suspend_is_ignored() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        // Asked in epoch 3; a page load (epoch 4) came before it ran.
        held.suspend(&sys, 3, 4).unwrap();
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")], "hotkey stays on");
        held.suspend(&sys, 4, 4).unwrap();
        assert!(sys.ours().is_empty());
    }

    #[test]
    fn key_to_mouse_watches_first_then_releases_the_key() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        sys.take_log();
        held.register(&sys, ok("Ctrl+Mouse4"), "Ctrl+Mouse4").unwrap();
        assert_eq!(sys.take_log(), ["watch Ctrl+Mouse4", "unregister shift+control+F8"]);
        assert!(sys.ours().is_empty());
        assert_eq!(sys.watching(), Some(combo("Ctrl+Mouse4")));
        assert_eq!(held.problem, None);
    }

    #[test]
    fn mouse_to_key_registers_first_then_stops_the_watcher() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Mouse5");
        sys.take_log();
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(sys.take_log(), ["register alt+F9", "stop"]);
        assert_eq!(sys.watching(), None, "watcher stopped");
        assert_eq!(sys.ours(), vec![key("Alt+F9")]);
    }

    #[test]
    fn mouse_to_mouse_only_changes_what_is_watched() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Mouse4");
        sys.take_log();
        held.register(&sys, ok("Shift+MouseMiddle"), "Shift+MouseMiddle").unwrap();
        assert_eq!(sys.take_log(), ["watch Shift+MouseMiddle"], "no stop in between");
        assert_eq!(sys.watching(), Some(combo("Shift+MouseMiddle")));
    }

    #[test]
    fn a_refused_key_keeps_the_mouse_hotkey_watching() {
        let sys = FakeSystem::default();
        sys.others.borrow_mut().push(key("Alt+F10"));
        let mut held = held_with(&sys, "Mouse4");
        assert!(matches!(
            held.register(&sys, ok("Alt+F10"), "Alt+F10"),
            Err(AppError::HotkeyTaken(_))
        ));
        assert_eq!(sys.watching(), Some(combo("Mouse4")));
        assert!(sys.ours().is_empty());
    }

    #[test]
    fn a_mouse_button_windows_will_not_watch_keeps_the_previous_hotkey() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        sys.mouse_broken.set(true);
        let refused = held.register(&sys, ok("Mouse4"), "Mouse4");
        assert!(
            matches!(refused, Err(AppError::HotkeyUnavailable(ref m)) if m.contains("Mouse4") && m.contains("watch refused")),
            "{refused:?}"
        );
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")], "the working key stays");
        assert_eq!(held.problem, None);
        // Also while the key is suspended for recording: it comes back on resume.
        held.suspend(&sys, 0, 0).unwrap();
        assert!(held.register(&sys, ok("Mouse4"), "Mouse4").is_err());
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![key("Ctrl+Shift+F8")]);
    }

    #[test]
    fn at_start_up_a_mouse_button_windows_will_not_watch_is_held_with_its_problem() {
        let sys = FakeSystem::default();
        sys.mouse_broken.set(true);
        let mut held = Held::default();
        held.register(&sys, ok("Mouse4"), "Mouse4").unwrap();
        let problem = held.problem.clone().expect("a problem to show");
        assert!(problem.contains("Mouse4") && problem.contains("watch refused"), "{problem}");
        assert!(!problem.starts_with("invalid input"), "{problem}");
        // Choosing a key clears it.
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(held.problem, None);
    }

    #[test]
    fn suspend_stops_the_watcher_and_resume_starts_it_again() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Mouse5");
        held.suspend(&sys, 0, 0).unwrap();
        assert_eq!(sys.watching(), None, "a suspended mouse hotkey is not watched");
        held.suspend(&sys, 0, 0).unwrap(); // idempotent
        held.resume(&sys).unwrap();
        assert_eq!(sys.watching(), Some(combo("Ctrl+Mouse5")));
        sys.take_log();
        held.resume(&sys).unwrap(); // nothing to do
        assert!(sys.take_log().is_empty());
    }

    #[test]
    fn a_stale_suspend_leaves_the_mouse_hotkey_on() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Mouse4");
        held.suspend(&sys, 6, 7).unwrap();
        assert_eq!(sys.watching(), Some(combo("Mouse4")), "hotkey stays on");
        held.suspend(&sys, 7, 7).unwrap();
        assert_eq!(sys.watching(), None);
    }

    #[test]
    fn a_failed_resume_of_the_mouse_hotkey_stays_suspended_and_retries() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Mouse4");
        held.suspend(&sys, 0, 0).unwrap();
        sys.mouse_broken.set(true);
        assert!(matches!(held.resume(&sys), Err(AppError::HotkeyUnavailable(ref m)) if m.contains("Mouse4")));
        assert!(held.problem.is_some());
        sys.mouse_broken.set(false);
        held.resume(&sys).unwrap();
        assert_eq!(sys.watching(), Some(combo("Mouse4")));
        assert_eq!(held.problem, None);
    }

    #[test]
    fn recording_a_mouse_button_while_a_key_is_suspended() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        sys.take_log();
        held.register(&sys, ok("Mouse4"), "Mouse4").unwrap();
        // The suspended key is already released: only the watcher is started.
        assert_eq!(sys.take_log(), ["watch Mouse4"]);
        held.resume(&sys).unwrap(); // the capture's closing resume: nothing comes back
        assert!(sys.ours().is_empty());
        assert_eq!(sys.watching(), Some(combo("Mouse4")));
    }

    #[test]
    fn recording_a_key_while_the_mouse_hotkey_is_suspended() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Mouse4");
        held.suspend(&sys, 0, 0).unwrap();
        sys.take_log();
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(sys.take_log(), ["register alt+F9"], "the watcher is already stopped");
        held.resume(&sys).unwrap();
        assert_eq!(sys.watching(), None, "the old mouse hotkey does not come back");
        assert_eq!(sys.ours(), vec![key("Alt+F9")]);
    }

    #[test]
    fn a_refused_key_while_the_mouse_hotkey_is_suspended_brings_the_mouse_back_on_resume() {
        let sys = FakeSystem::default();
        sys.others.borrow_mut().push(key("Alt+F10"));
        let mut held = held_with(&sys, "Mouse5");
        held.suspend(&sys, 0, 0).unwrap();
        assert!(held.register(&sys, ok("Alt+F10"), "Alt+F10").is_err());
        assert_eq!(sys.watching(), None);
        held.resume(&sys).unwrap();
        assert_eq!(sys.watching(), Some(combo("Mouse5")));
    }

    #[test]
    fn validate_matches_parse() {
        assert!(validate("Alt+F10").is_ok());
        assert!(matches!(validate("S"), Err(AppError::InvalidInput(_))));
    }
}
