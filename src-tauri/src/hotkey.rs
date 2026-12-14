//! Global save-clip hotkey: parsing the UI's hotkey strings and registering one shortcut.
//!
//! Strings are what the UI's `formatHotkey` (src/components/HotkeyInput.tsx) produces:
//! modifiers `Ctrl`, `Alt`, `Shift`, `Super` (the Windows key) in any order, then one key
//! named as `KeyboardEvent.key` names it (`F10`, `S`, `7`, `ArrowUp`, `PageDown`, `Space`,
//! `-`, ...), or for numpad keys as `KeyboardEvent.code` names them (`Numpad0`-`Numpad9`,
//! `NumpadAdd`, `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide`, `NumpadDecimal`), so
//! they register the numpad key, not the top-row one. A key without a modifier is
//! accepted only for F1-F24, so a bare letter can
//! never hijack typing in every program. Matching is case-insensitive and tolerates spaces.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{Code, GlobalShortcut, GlobalShortcutExt, Modifiers, Shortcut};

use crate::applog;
use crate::error::{AppError, Result};

/// The app's save hotkey and whether it is suspended (while the UI records a new one), and
/// the epoch of suspensions: bumped by every safety-net resume (page load, hide, focus
/// loss), so a suspend asked for before one of those is ignored when it lands after it.
/// Managed by [`crate::app`].
#[derive(Default)]
pub struct CurrentHotkey {
    held: Mutex<Held>,
    epoch: AtomicU64,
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

/// The hotkey the app holds (as parsed and as the user wrote it) and whether it is
/// suspended: kept but unregistered, so its keys reach the window that records a new one.
#[derive(Default)]
pub(crate) struct Held {
    current: Option<(Shortcut, String)>,
    suspended: bool,
}

impl Held {
    /// Makes `shortcut` the app's hotkey. It is registered first; only then is the previous
    /// one released (if it was registered), so a refused combination leaves everything as
    /// it was: the previous hotkey registered, or still suspended if it was. A successful
    /// registration ends a suspension.
    fn register(&mut self, sys: &dyn Registrar, shortcut: Shortcut, text: &str) -> Result<()> {
        let previous = self.current.as_ref().map(|(s, _)| *s);
        let held_now = previous == Some(shortcut) && !self.suspended;
        if !(held_now && sys.is_registered(shortcut)) && !sys.register(shortcut) {
            return Err(AppError::HotkeyTaken(text.trim().to_string()));
        }
        if let Some(previous) = previous {
            if previous != shortcut && !self.suspended && !sys.unregister(previous) {
                // Still registered: presses of it keep saving a clip, nothing worse.
                applog::warn("the previous save hotkey could not be released");
            }
        }
        self.current = Some((shortcut, text.trim().to_string()));
        self.suspended = false;
        Ok(())
    }

    /// Unregisters the hotkey and remembers it, so [`Held::resume`] can register it again.
    /// Nothing to do without a hotkey, when already suspended, or when the request is stale
    /// (`since`, the epoch it was asked in, is older than `now`: a safety-net resume came in
    /// between, and the page that asked is gone or has stopped recording). The hotkey counts
    /// as suspended only if releasing it succeeded; otherwise it stays registered and
    /// active, and the result says so.
    fn suspend(&mut self, sys: &dyn Registrar, since: u64, now: u64) -> Result<()> {
        if since != now {
            return Ok(());
        }
        if let (Some((shortcut, text)), false) = (&self.current, self.suspended) {
            if !sys.unregister(*shortcut) {
                return Err(AppError::InvalidInput(format!(
                    "the save hotkey {text} could not be paused, so pressing it saves a clip \
                     instead of being recorded"
                )));
            }
            self.suspended = true;
        }
        Ok(())
    }

    /// Registers the suspended hotkey again. Nothing to do when not suspended. If another
    /// program took the combination meanwhile the result is `HotkeyTaken` and the hotkey
    /// stays suspended, so a later resume retries.
    fn resume(&mut self, sys: &dyn Registrar) -> Result<()> {
        match (&self.current, self.suspended) {
            (Some((shortcut, text)), true) => {
                if !sys.register(*shortcut) {
                    return Err(AppError::HotkeyTaken(text.clone()));
                }
                self.suspended = false;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Parses a hotkey string such as `"Alt+F10"` or `"Ctrl+Shift+S"`. `InvalidInput` for an
/// empty or malformed string, an unknown key, a repeated modifier, a string with only
/// modifiers, and a key other than F1-F24 without a modifier.
pub fn parse(s: &str) -> Result<Shortcut> {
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
    let code = key_code(key_name).ok_or_else(|| invalid("uses a key that is not supported"))?;
    if mods.is_empty() && !is_function_key(code) {
        return Err(invalid(
            "needs Ctrl, Alt, Shift or Super unless the key is F1-F24",
        ));
    }
    Ok(Shortcut::new(Some(mods), code))
}

/// [`parse`] without the result: whether `s` is an acceptable hotkey.
pub fn validate(s: &str) -> Result<()> {
    parse(s).map(|_| ())
}

/// Runs `f` on the app's hotkey state with the plugin as registrar.
fn with_held<T>(app: &AppHandle, f: impl FnOnce(&mut Held, &dyn Registrar) -> T) -> Result<T> {
    let state = app
        .try_state::<CurrentHotkey>()
        .ok_or_else(|| AppError::InvalidInput("hotkeys are not available yet".into()))?;
    let mut held = state.held.lock().unwrap_or_else(|p| p.into_inner());
    Ok(f(&mut held, app.global_shortcut()))
}

/// The current suspension epoch. A command that suspends should read it when the request
/// arrives and pass it to [`suspend_since`], so a safety-net resume that happens before the
/// suspension runs makes it stale.
pub fn epoch(app: &AppHandle) -> u64 {
    app.try_state::<CurrentHotkey>()
        .map_or(0, |s| s.epoch.load(Ordering::SeqCst))
}

/// Registers `s` as the app's hotkey and then unregisters the previous one. If `s` cannot
/// be registered (another program holds it) the previous hotkey stays registered (or
/// suspended, if it was) and the result is `HotkeyTaken`. Registering the hotkey already
/// held is a no-op. Ends a suspension when it succeeds.
///
/// Blocks until the main thread has run the registration, so it must be called either on
/// the main thread when no other thread can hold the state (startup), or from a thread the
/// main thread never waits for. The same holds for [`suspend`] and [`resume`].
pub fn register(app: &AppHandle, s: &str) -> Result<()> {
    let shortcut = parse(s)?;
    with_held(app, |held, sys| held.register(sys, shortcut, s))?
}

/// Unregisters the save hotkey while the UI records a new one, so pressing it neither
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

/// Registers the suspended save hotkey again; nothing to do when it is not suspended.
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
    use std::cell::RefCell;

    use super::*;

    fn ok(s: &str) -> Shortcut {
        parse(s).unwrap_or_else(|e| panic!("{s:?} should parse: {e}"))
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
            ok("Alt+F10"),
            Shortcut::new(Some(Modifiers::ALT), Code::F10)
        );
        assert_eq!(
            ok("Ctrl+Shift+S"),
            Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyS)
        );
        rejected("Alt");
        rejected("");
        rejected("Alt+NotAKey");
    }

    #[test]
    fn super_is_the_windows_key() {
        assert_eq!(
            ok("Super+F9"),
            Shortcut::new(Some(Modifiers::SUPER), Code::F9)
        );
    }

    #[test]
    fn function_keys_need_no_modifier() {
        assert_eq!(ok("F10"), Shortcut::new(None, Code::F10));
        assert_eq!(ok("F1"), Shortcut::new(None, Code::F1));
        assert_eq!(ok("F24"), Shortcut::new(None, Code::F24));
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
        assert_eq!(ok("Ctrl+ArrowUp"), ctrl(Code::ArrowUp));
        assert_eq!(ok("Ctrl+ArrowLeft"), ctrl(Code::ArrowLeft));
        assert_eq!(ok("Ctrl+PageDown"), ctrl(Code::PageDown));
        assert_eq!(ok("Ctrl+Home"), ctrl(Code::Home));
        assert_eq!(ok("Ctrl+Insert"), ctrl(Code::Insert));
        assert_eq!(ok("Ctrl+Delete"), ctrl(Code::Delete));
        assert_eq!(ok("Ctrl+Space"), ctrl(Code::Space));
        assert_eq!(ok("Ctrl+7"), ctrl(Code::Digit7));
        let all = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT | Modifiers::SUPER;
        assert_eq!(
            ok("Ctrl+Alt+Shift+Super+Z"),
            Shortcut::new(Some(all), Code::KeyZ)
        );
    }

    #[test]
    fn punctuation_including_plus() {
        let ctrl = |code| Shortcut::new(Some(Modifiers::CONTROL), code);
        assert_eq!(ok("Ctrl+-"), ctrl(Code::Minus));
        assert_eq!(ok("Ctrl+/"), ctrl(Code::Slash));
        // Shift+= is reported by the browser as "+".
        assert_eq!(
            ok("Ctrl+Shift++"),
            Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Equal)
        );
    }

    #[test]
    fn numpad_keys_are_their_own_keys() {
        let ctrl = |code| Shortcut::new(Some(Modifiers::CONTROL), code);
        assert_eq!(ok("Ctrl+Numpad0"), ctrl(Code::Numpad0));
        assert_eq!(ok("Ctrl+Numpad9"), ctrl(Code::Numpad9));
        assert_eq!(
            ok("Alt+NumpadAdd"),
            Shortcut::new(Some(Modifiers::ALT), Code::NumpadAdd)
        );
        assert_eq!(ok("Ctrl+NumpadSubtract"), ctrl(Code::NumpadSubtract));
        assert_eq!(ok("Ctrl+NumpadMultiply"), ctrl(Code::NumpadMultiply));
        assert_eq!(ok("Ctrl+NumpadDivide"), ctrl(Code::NumpadDivide));
        assert_eq!(ok("Ctrl+NumpadDecimal"), ctrl(Code::NumpadDecimal));
        assert_ne!(ok("Ctrl+Numpad1"), ok("Ctrl+1"));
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
            ok(" alt + f10 "),
            Shortcut::new(Some(Modifiers::ALT), Code::F10)
        );
        assert_eq!(
            ok("ctrl+s"),
            Shortcut::new(Some(Modifiers::CONTROL), Code::KeyS)
        );
    }

    /// The system's shortcut table: what this app registered, and what other programs hold.
    #[derive(Default)]
    struct FakeSystem {
        ours: RefCell<Vec<Shortcut>>,
        others: RefCell<Vec<Shortcut>>,
        /// Ours, but the system refuses to release them.
        stuck: RefCell<Vec<Shortcut>>,
    }

    impl Registrar for FakeSystem {
        fn register(&self, shortcut: Shortcut) -> bool {
            let taken = self.others.borrow().contains(&shortcut)
                || self.ours.borrow().contains(&shortcut);
            if !taken {
                self.ours.borrow_mut().push(shortcut);
            }
            !taken
        }

        fn unregister(&self, shortcut: Shortcut) -> bool {
            if self.stuck.borrow().contains(&shortcut) {
                return false;
            }
            self.ours.borrow_mut().retain(|s| *s != shortcut);
            true
        }

        fn is_registered(&self, shortcut: Shortcut) -> bool {
            self.ours.borrow().contains(&shortcut)
        }
    }

    impl FakeSystem {
        fn ours(&self) -> Vec<Shortcut> {
            self.ours.borrow().clone()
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
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")]);
        held.resume(&sys).unwrap(); // nothing to do: no double registration
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")]);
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
        assert_eq!(sys.ours(), vec![ok("Alt+F9")]);
        // The capture's closing resume is then a no-op: the old key does not come back.
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![ok("Alt+F9")]);
    }

    #[test]
    fn registering_the_same_key_while_suspended_registers_it_again() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        held
            .register(&sys, ok("Ctrl+Shift+F8"), "Ctrl+Shift+F8")
            .unwrap();
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")]);
    }

    #[test]
    fn refused_key_while_suspended_keeps_the_old_one_for_resume() {
        let sys = FakeSystem::default();
        sys.others.borrow_mut().push(ok("Alt+F10"));
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        let refused = held.register(&sys, ok("Alt+F10"), "Alt+F10");
        assert!(matches!(refused, Err(AppError::HotkeyTaken(ref k)) if k == "Alt+F10"));
        assert!(sys.ours().is_empty(), "the refused key is not ours");
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")], "old hotkey active again");
    }

    #[test]
    fn refused_key_without_suspension_keeps_the_old_one_registered() {
        let sys = FakeSystem::default();
        sys.others.borrow_mut().push(ok("Alt+F10"));
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        assert!(matches!(
            held.register(&sys, ok("Alt+F10"), "Alt+F10"),
            Err(AppError::HotkeyTaken(_))
        ));
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")]);
    }

    #[test]
    fn changing_the_key_releases_the_previous_one() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(sys.ours(), vec![ok("Alt+F9")]);
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap(); // already held: no-op
        assert_eq!(sys.ours(), vec![ok("Alt+F9")]);
    }

    #[test]
    fn resume_reports_a_key_taken_meanwhile_and_retries_later() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        held.suspend(&sys, 0, 0).unwrap();
        sys.others.borrow_mut().push(ok("Ctrl+Shift+F8"));
        assert!(matches!(
            held.resume(&sys),
            Err(AppError::HotkeyTaken(ref k)) if k == "Ctrl+Shift+F8"
        ));
        sys.others.borrow_mut().clear();
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")]);
    }

    #[test]
    fn a_failed_release_is_not_a_suspension() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        sys.stuck.borrow_mut().push(ok("Ctrl+Shift+F8"));
        assert!(matches!(
            held.suspend(&sys, 0, 0),
            Err(AppError::InvalidInput(ref m)) if m.contains("could not be paused")
        ));
        // Still active and not suspended: resume has nothing to do and reports no error.
        held.resume(&sys).unwrap();
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")]);
    }

    #[test]
    fn after_a_failed_release_a_new_key_still_releases_the_old_one() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        sys.stuck.borrow_mut().push(ok("Ctrl+Shift+F8"));
        let _ = held.suspend(&sys, 0, 0);
        sys.stuck.borrow_mut().clear();
        held.register(&sys, ok("Alt+F9"), "Alt+F9").unwrap();
        assert_eq!(sys.ours(), vec![ok("Alt+F9")], "never both keys registered");
    }

    #[test]
    fn a_stale_suspend_is_ignored() {
        let sys = FakeSystem::default();
        let mut held = held_with(&sys, "Ctrl+Shift+F8");
        // Asked in epoch 3; a page load (epoch 4) came before it ran.
        held.suspend(&sys, 3, 4).unwrap();
        assert_eq!(sys.ours(), vec![ok("Ctrl+Shift+F8")], "hotkey stays on");
        held.suspend(&sys, 4, 4).unwrap();
        assert!(sys.ours().is_empty());
    }

    #[test]
    fn validate_matches_parse() {
        assert!(validate("Alt+F10").is_ok());
        assert!(matches!(validate("S"), Err(AppError::InvalidInput(_))));
    }
}
