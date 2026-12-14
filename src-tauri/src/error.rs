//! The one error type for the whole backend. Serialised to the UI as `{ kind, message }`.

use std::path::PathBuf;

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

#[derive(thiserror::Error, Debug)]
pub enum AppError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("ffmpeg error: {0}")]
    Ffmpeg(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not recording")]
    NotRecording,
    #[error("clips folder unavailable: {}", .0.display())]
    ClipsDirUnavailable(PathBuf),
    #[error("hotkey {0} is already in use")]
    HotkeyTaken(String),
    /// A mouse-button hotkey Windows would not let Overworld watch; the message says so and is
    /// shown as it is.
    #[error("{0}")]
    HotkeyUnavailable(String),
    /// A hotkey that the other hotkey already is (save and screenshot hotkeys must differ);
    /// the message says so and is shown as it is.
    #[error("{0}")]
    HotkeyClash(String),
    #[error("not implemented")]
    NotImplemented,
    /// Nothing can be saved because recording is off; the message says why and is shown
    /// to the user as it is (e.g. "Finish setup first").
    #[error("{0}")]
    RecordingOff(String),
    /// A save was asked for while another one (hotkey, tray or header button) is running.
    #[error("a clip is already being saved")]
    SaveInProgress,
    /// The microphone test could not start; the message is for the user as it is (e.g.
    /// "The microphone is not connected.").
    #[error("{0}")]
    MicTest(String),
    /// FFmpeg is not there (not downloaded yet, or the user's own file is gone); the message
    /// says so and is shown as it is. The UI offers the download on this kind.
    #[error("{0}")]
    FfmpegMissing(String),
}

pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    /// Stable camelCase discriminant sent to the UI as `kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            AppError::Io(_) => "io",
            AppError::Db(_) => "db",
            AppError::Ffmpeg(_) => "ffmpeg",
            AppError::Network(_) => "network",
            AppError::InvalidInput(_) => "invalidInput",
            AppError::NotRecording => "notRecording",
            AppError::ClipsDirUnavailable(_) => "clipsDirUnavailable",
            AppError::HotkeyTaken(_) => "hotkeyTaken",
            AppError::HotkeyUnavailable(_) => "hotkeyUnavailable",
            AppError::HotkeyClash(_) => "hotkeyClash",
            AppError::NotImplemented => "notImplemented",
            AppError::RecordingOff(_) => "recordingOff",
            AppError::SaveInProgress => "saveInProgress",
            AppError::MicTest(_) => "micTest",
            AppError::FfmpegMissing(_) => "ffmpegMissing",
        }
    }
}

/// Messages that start with one of these are sent to the UI as they are, without the kind's
/// "invalid input: ", "I/O error: " or "ffmpeg error: " label, so the UI can match their
/// fixed start (the editor's export errors, see `editor::export`; the quick trim's, see
/// `trim`; the Medal import's, see `medal_import`; the loudness normalisation's, see
/// `loudness`).
const MARKED: [&str; 4] = ["[export-", "[trim-", "[import-", "[normalise-"];

fn marked(message: &str) -> bool {
    MARKED.iter().any(|m| message.starts_with(m))
}

impl AppError {
    /// The message the UI gets.
    pub fn message(&self) -> String {
        match self {
            AppError::InvalidInput(m) | AppError::Ffmpeg(m) if marked(m) => m.clone(),
            AppError::Io(e) if marked(&e.to_string()) => e.to_string(),
            _ => self.to_string(),
        }
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut s = serializer.serialize_struct("AppError", 2)?;
        s.serialize_field("kind", self.kind())?;
        s.serialize_field("message", &self.message())?;
        s.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn marked_export_messages_are_sent_without_the_kind_label() {
        let busy = AppError::InvalidInput("[export-busy] Wait.".into());
        assert_eq!(serde_json::to_value(busy).unwrap(), json!({ "kind": "invalidInput", "message": "[export-busy] Wait." }));
        let kept = AppError::Io(std::io::Error::other("[export-kept-as-new] [clip 3] x"));
        assert_eq!(serde_json::to_value(kept).unwrap()["message"], "[export-kept-as-new] [clip 3] x");
        let plain = AppError::InvalidInput("bad".into());
        assert_eq!(serde_json::to_value(plain).unwrap()["message"], "invalid input: bad");
    }

    #[test]
    fn marked_trim_messages_are_sent_without_the_kind_label() {
        let busy = AppError::InvalidInput("[trim-busy] Wait.".into());
        assert_eq!(serde_json::to_value(busy).unwrap(), json!({ "kind": "invalidInput", "message": "[trim-busy] Wait." }));
        let check = AppError::Ffmpeg("[trim-check] Not right.".into());
        assert_eq!(serde_json::to_value(check).unwrap(), json!({ "kind": "ffmpeg", "message": "[trim-check] Not right." }));
        let in_use = AppError::Io(std::io::Error::other("[trim-in-use] Open elsewhere."));
        assert_eq!(serde_json::to_value(in_use).unwrap()["message"], "[trim-in-use] Open elsewhere.");
        let plain = AppError::Ffmpeg("trimming failed".into());
        assert_eq!(serde_json::to_value(plain).unwrap()["message"], "ffmpeg error: trimming failed");
    }

    #[test]
    fn serializes_as_kind_and_message() {
        let value = serde_json::to_value(AppError::HotkeyTaken("Alt+F10".into())).unwrap();
        assert_eq!(
            value,
            json!({ "kind": "hotkeyTaken", "message": "hotkey Alt+F10 is already in use" })
        );
    }

    #[test]
    fn hotkey_clash_serializes_its_message_as_it_is() {
        let clash = AppError::HotkeyClash("Ctrl+F9 is already the save hotkey.".into());
        assert_eq!(
            serde_json::to_value(clash).unwrap(),
            json!({ "kind": "hotkeyClash", "message": "Ctrl+F9 is already the save hotkey." })
        );
    }

    #[test]
    fn mic_test_error_serializes_its_message_as_it_is() {
        let value = serde_json::to_value(AppError::MicTest("Choose a microphone first.".into())).unwrap();
        assert_eq!(value, json!({ "kind": "micTest", "message": "Choose a microphone first." }));
    }

    #[test]
    fn ffmpeg_missing_serializes_its_message_as_it_is() {
        let value = serde_json::to_value(AppError::FfmpegMissing("FFmpeg is needed for this.".into())).unwrap();
        assert_eq!(value, json!({ "kind": "ffmpegMissing", "message": "FFmpeg is needed for this." }));
    }

    #[test]
    fn save_in_progress_serializes() {
        let value = serde_json::to_value(AppError::SaveInProgress).unwrap();
        assert_eq!(
            value,
            json!({ "kind": "saveInProgress", "message": "a clip is already being saved" })
        );
    }

    #[test]
    fn not_implemented_serializes() {
        let value = serde_json::to_value(AppError::NotImplemented).unwrap();
        assert_eq!(value, json!({ "kind": "notImplemented", "message": "not implemented" }));
    }

    #[test]
    fn recording_off_serializes_its_message_as_it_is() {
        let value = serde_json::to_value(AppError::RecordingOff("Finish setup first".into())).unwrap();
        assert_eq!(value, json!({ "kind": "recordingOff", "message": "Finish setup first" }));
    }

    #[test]
    fn io_errors_convert() {
        let err: AppError = std::io::Error::other("disk gone").into();
        assert_eq!(err.kind(), "io");
        assert_eq!(err.to_string(), "I/O error: disk gone");
    }
}
