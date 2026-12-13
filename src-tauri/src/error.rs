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
            AppError::NotImplemented => "notImplemented",
            AppError::RecordingOff(_) => "recordingOff",
            AppError::SaveInProgress => "saveInProgress",
            AppError::MicTest(_) => "micTest",
        }
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut s = serializer.serialize_struct("AppError", 2)?;
        s.serialize_field("kind", self.kind())?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_as_kind_and_message() {
        let value = serde_json::to_value(AppError::HotkeyTaken("Alt+F10".into())).unwrap();
        assert_eq!(
            value,
            json!({ "kind": "hotkeyTaken", "message": "hotkey Alt+F10 is already in use" })
        );
    }

    #[test]
    fn mic_test_error_serializes_its_message_as_it_is() {
        let value = serde_json::to_value(AppError::MicTest("Choose a microphone first.".into())).unwrap();
        assert_eq!(value, json!({ "kind": "micTest", "message": "Choose a microphone first." }));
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
