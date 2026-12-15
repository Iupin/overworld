//! Moving a file to the Recycle Bin (undo allowed), with a refusal said in plain words.
//!
//! The `trash` crate reports Windows' refusals as `Os { code, description }` with the shell's
//! HRESULT; shown as it is, that is a Rust debug string. The error the UI gets is a short
//! sentence ("in use by another program"); the raw error goes to the log only.

use std::io;
use std::path::Path;

use crate::applog;
use crate::error::{AppError, Result};

/// Sends `path` to the Recycle Bin; a refusal is an `AppError::Io` whose text is
/// [`plain_reason`]'s sentence.
pub fn move_to_recycle_bin(path: &Path) -> Result<()> {
    trash::delete(path).map_err(|e| {
        applog::warn(&format!("the Recycle Bin refused {}: {e:?}", path.display()));
        AppError::Io(io::Error::other(plain_reason(&e)))
    })
}

/// Why the Recycle Bin refused, as a short sentence for the user (no codes, no debug text,
/// except a code nobody has words for).
pub fn plain_reason(e: &trash::Error) -> String {
    match e {
        trash::Error::Os { code, .. } => hresult_reason(*code as u32),
        trash::Error::CouldNotAccess { .. } => "the file could not be reached".into(),
        trash::Error::TargetedRoot => "a whole drive cannot go to the Recycle Bin".into(),
        _ => "Windows could not move it to the Recycle Bin".into(),
    }
}

/// The shell's (and Win32's) refusals in words; see `sherrors.h` and `winerror.h`.
fn hresult_reason(code: u32) -> String {
    let reason = match code {
        // COPYENGINE_E_SHARING_VIOLATION_SRC / _DEST, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        0x8027_0027 | 0x8027_0028 | 0x8007_0020 | 0x8007_0021 => "in use by another program",
        // COPYENGINE_E_ACCESS_DENIED_SRC / _DEST, E_ACCESSDENIED, COPYENGINE_E_REQUIRES_ELEVATION
        0x8027_0021 | 0x8027_0022 | 0x8007_0005 | 0x8027_0002 => "Windows denied access to the file",
        // COPYENGINE_E_PATH_NOT_FOUND_SRC, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
        0x8027_0023 | 0x8007_0002 | 0x8007_0003 => "the file could not be found",
        // COPYENGINE_E_NET_DISCONNECT_SRC / _DEST
        0x8027_0025 | 0x8027_0026 => "its network drive is not connected",
        // COPYENGINE_E_RECYCLE_FORCE_NUKE, COPYENGINE_E_RECYCLE_BIN_NOT_FOUND
        0x8027_0036 | 0x8027_003A => "the drive has no Recycle Bin, or it is turned off",
        // COPYENGINE_E_RECYCLE_SIZE_TOO_BIG
        0x8027_0037 => "too large for the Recycle Bin",
        // COPYENGINE_E_RECYCLE_PATH_TOO_LONG
        0x8027_0038 => "its path is too long for the Recycle Bin",
        // COPYENGINE_E_USER_CANCELLED / _CANCELLED, ERROR_CANCELLED
        0x8027_0000 | 0x8027_0001 | 0x8007_04C7 => "it was cancelled",
        _ => return format!("Windows could not move it to the Recycle Bin (error 0x{code:08X})"),
    };
    reason.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(code: u32) -> trash::Error {
        trash::Error::Os {
            code: code as i32,
            description: "windows error: C:\\x.mp4: the source is in use by another process (0x80270027)".into(),
        }
    }

    #[test]
    fn a_sharing_violation_is_in_use_by_another_program() {
        // The code the live check saw: -2144927705.
        let seen = trash::Error::Os { code: -2_144_927_705, description: "…".into() };
        assert_eq!(plain_reason(&seen), "in use by another program");
        for code in [0x8027_0028, 0x8007_0020, 0x8007_0021] {
            assert_eq!(plain_reason(&os(code)), "in use by another program", "{code:#X}");
        }
    }

    #[test]
    fn the_recycle_bins_refusals_are_plain_sentences() {
        let cases = [
            (0x8027_0021, "Windows denied access to the file"),
            (0x8007_0005, "Windows denied access to the file"),
            (0x8027_0023, "the file could not be found"),
            (0x8027_0025, "its network drive is not connected"),
            (0x8027_0036, "the drive has no Recycle Bin, or it is turned off"),
            (0x8027_003A, "the drive has no Recycle Bin, or it is turned off"),
            (0x8027_0037, "too large for the Recycle Bin"),
            (0x8027_0038, "its path is too long for the Recycle Bin"),
            (0x8027_0000, "it was cancelled"),
        ];
        for (code, words) in cases {
            assert_eq!(plain_reason(&os(code)), words, "{code:#X}");
        }
    }

    #[test]
    fn no_debug_text_reaches_the_user() {
        let errors = [
            os(0x8027_0027),
            os(0x8000_4005),
            trash::Error::Unknown { description: "Os { code: 5 }".into() },
            trash::Error::CouldNotAccess { target: "C:\\x.mp4".into() },
            trash::Error::TargetedRoot,
        ];
        for e in &errors {
            let text = plain_reason(e);
            assert!(!text.contains("Os {") && !text.contains("description") && !text.contains("trash"), "{text}");
        }
        assert_eq!(
            plain_reason(&os(0x8000_4005)),
            "Windows could not move it to the Recycle Bin (error 0x80004005)"
        );
    }

    #[test]
    fn a_refusal_is_an_io_error_with_the_sentence() {
        let dir = tempfile::tempdir().unwrap();
        // A file that is not there: the Recycle Bin refuses without touching anything.
        let err = move_to_recycle_bin(&dir.path().join("missing.mp4")).unwrap_err();
        let AppError::Io(io) = &err else { panic!("{err:?}") };
        assert_eq!(io.to_string(), "the file could not be found");
    }
}
