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

use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

use crate::error::{AppError, Result};

/// The shortcut this app currently has registered. Managed by [`crate::app`].
#[derive(Default)]
pub struct CurrentHotkey(Mutex<Option<Shortcut>>);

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

/// Registers `s` as the app's hotkey and then unregisters the previous one. If `s` cannot
/// be registered (another program holds it) the previous hotkey stays registered and the
/// result is `HotkeyTaken`. Registering the hotkey already held is a no-op.
///
/// Blocks until the main thread has run the registration, so it must be called either on
/// the main thread or from a thread the main thread never waits for.
pub fn register(app: &AppHandle, s: &str) -> Result<()> {
    let shortcut = parse(s)?;
    let state = app
        .try_state::<CurrentHotkey>()
        .ok_or_else(|| AppError::InvalidInput("hotkeys are not available yet".into()))?;
    let mut current = state.0.lock().unwrap_or_else(|p| p.into_inner());
    let shortcuts = app.global_shortcut();
    if *current == Some(shortcut) && shortcuts.is_registered(shortcut) {
        return Ok(());
    }
    shortcuts
        .register(shortcut)
        .map_err(|_| AppError::HotkeyTaken(s.trim().to_string()))?;
    if let Some(previous) = current.replace(shortcut) {
        if previous != shortcut {
            // Failing to release the old key leaves it registered but harmless: presses
            // still only save a clip.
            let _ = shortcuts.unregister(previous);
        }
    }
    Ok(())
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

    #[test]
    fn validate_matches_parse() {
        assert!(validate("Alt+F10").is_ok());
        assert!(matches!(validate("S"), Err(AppError::InvalidInput(_))));
    }
}
