//! Where the recorder's audio comes from: the WASAPI capture of [`crate::audio`], or in
//! tests a fake feeding a named pipe.

use crate::audio::{self, AudioCapture, SourceReport};
use crate::error::Result;
use crate::types::{AudioMode, AudioSettings};

/// Starts audio captures (the real one is WASAPI through [`crate::audio`]; tests use a
/// fake feeding a named pipe).
pub(crate) trait AudioBackend: Send + Sync {
    /// Creates the pipe server `pipe` before returning and streams the slots of
    /// `settings`. `on_report` must not block.
    fn start(
        &self,
        mode: AudioMode,
        game_pid: u32,
        settings: AudioSettings,
        pipe: &str,
        on_report: Box<dyn Fn(SourceReport) + Send>,
    ) -> Result<Box<dyn AudioHandle>>;
}

/// A running capture; stopped when dropped.
pub(crate) trait AudioHandle: Send {
    /// Applies settings in place; `false` when the slot layout would change.
    fn update(&self, settings: AudioSettings) -> bool;
    /// Why the stream ended on its own.
    fn failure(&self) -> Option<String>;
    fn labels(&self) -> Vec<String>;
}

pub(crate) struct WasapiAudio;

impl AudioBackend for WasapiAudio {
    fn start(
        &self,
        mode: AudioMode,
        game_pid: u32,
        settings: AudioSettings,
        pipe: &str,
        on_report: Box<dyn Fn(SourceReport) + Send>,
    ) -> Result<Box<dyn AudioHandle>> {
        Ok(Box::new(audio::start(
            mode, game_pid, settings, pipe, on_report,
        )?))
    }
}

impl AudioHandle for AudioCapture {
    fn update(&self, settings: AudioSettings) -> bool {
        AudioCapture::update(self, settings)
    }
    fn failure(&self) -> Option<String> {
        AudioCapture::failure(self)
    }
    fn labels(&self) -> Vec<String> {
        AudioCapture::labels(self).to_vec()
    }
}
