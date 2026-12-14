//! The screenshot fallback when Windows Graphics Capture is not available for the target: a
//! one-shot FFmpeg capture of the source the recorder uses (`gfxcapture` for a game's window
//! in window mode, `ddagrab` for a screen), one frame written as PNG to a temporary file,
//! read back and deleted. Slower than WGC by FFmpeg's start (a few hundred milliseconds).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::engine::ShotSource;
use crate::error::{AppError, Result};
use crate::recorder::child::FfmpegChild;

use super::pixels::{Frame, Pixels};

/// How long FFmpeg may take for one frame.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How often the output file is looked at.
const POLL: Duration = Duration::from_millis(20);

/// The lavfi source for `source`: what the recorder records it from. `window_mode`: the
/// recorder captures games' windows (Windows 11), else their screen.
pub fn input(source: ShotSource, window_mode: bool) -> String {
    match source {
        ShotSource::Screen { output_index } => {
            format!("ddagrab=output_idx={output_index}:framerate=30:draw_mouse=1")
        }
        ShotSource::Window { hwnd, .. } if window_mode => {
            format!("gfxcapture=hwnd={hwnd}:max_framerate=30:capture_cursor=0")
        }
        ShotSource::Window { monitor_index, .. } => {
            format!("ddagrab=output_idx={monitor_index}:framerate=30:draw_mouse=0")
        }
    }
}

/// FFmpeg's arguments: one frame of `input`, downloaded from the graphics card, to `out` as
/// PNG.
pub fn args(input: &str, out: &Path) -> Vec<String> {
    [
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        input,
        "-vf",
        "hwdownload,format=bgra",
        "-frames:v",
        "1",
        "-update",
        "1",
        "-y",
    ]
    .into_iter()
    .map(String::from)
    .chain([out.to_string_lossy().into_owned()])
    .collect()
}

/// A temporary file name of this process for one fallback capture.
fn temp_file() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "overworld-shot-{}-{}.png",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ))
}

/// One frame of `source` through `ffmpeg` (see [`input`]).
pub fn capture(ffmpeg: &Path, source: ShotSource, window_mode: bool) -> Result<Frame> {
    run(ffmpeg, &input(source, window_mode), temp_file())
}

/// One frame of `input` through a temporary file `out`, deleted once FFmpeg has stopped.
fn run(ffmpeg: &Path, input: &str, out: PathBuf) -> Result<Frame> {
    // FFmpeg writes the frame at once but may not exit: a window capture waits for the next
    // frame, which an unchanging window never sends. So the file is watched, and FFmpeg is
    // stopped as soon as it holds a whole picture.
    let mut child = FfmpegChild::spawn(ffmpeg, &args(input, &out))?;
    let deadline = Instant::now() + TIMEOUT;
    let result = loop {
        if let Some(frame) = read_frame(&out) {
            break Ok(frame);
        }
        if let Some(exit) = child.exited() {
            // It may have written the file just before exiting.
            break read_frame(&out).ok_or_else(|| {
                let tail = child.stderr_tail();
                let last = tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(&exit);
                AppError::Ffmpeg(format!("the one-frame capture failed: {}", last.trim()))
            });
        }
        if Instant::now() > deadline {
            break Err(AppError::Ffmpeg(format!(
                "the one-frame capture gave no picture within {}s",
                TIMEOUT.as_secs()
            )));
        }
        std::thread::sleep(POLL);
    };
    // Stopping waits for FFmpeg to quit (it may write the file again until then); the
    // picture is not held up by that. Should the thread not start, the cleanup runs here
    // when the closure is dropped.
    let cleanup = Cleanup { child: Some(child), file: out };
    let _ = std::thread::Builder::new()
        .name("overworld-shot-ffmpeg-stop".into())
        .spawn(move || drop(cleanup));
    result
}

/// Stops FFmpeg, then deletes its temporary file.
struct Cleanup {
    child: Option<FfmpegChild>,
    file: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            child.stop();
        }
        let _ = std::fs::remove_file(&self.file);
    }
}

/// The picture in `path` once it is a whole PNG file.
fn read_frame(path: &Path) -> Option<Frame> {
    let png = std::fs::read(path).ok()?;
    let picture = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?.to_rgb8();
    let (width, height) = picture.dimensions();
    Some(Frame {
        width,
        height,
        pixels: Pixels::Rgb8(picture.into_raw()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_captures_what_the_recorder_records() {
        let window = ShotSource::Window { hwnd: 4242, monitor_index: 1 };
        assert_eq!(input(window, true), "gfxcapture=hwnd=4242:max_framerate=30:capture_cursor=0");
        // Windows 10 (monitor mode): the game's screen, without the pointer.
        assert_eq!(input(window, false), "ddagrab=output_idx=1:framerate=30:draw_mouse=0");
        // Desktop capture: the screen, with the pointer.
        let screen = ShotSource::Screen { output_index: 2 };
        assert_eq!(input(screen, true), "ddagrab=output_idx=2:framerate=30:draw_mouse=1");
        assert_eq!(input(screen, false), input(screen, true));
    }

    /// The bundled FFmpeg's one-frame capture of a window this test makes (Windows 11:
    /// gfxcapture), read back with the window's client size; the temporary file is gone
    /// afterwards.
    #[test]
    #[ignore = "runs the bundled FFmpeg on a window of its own: cargo test --lib screenshot::fallback -- --ignored"]
    fn the_fallback_captures_a_real_window() {
        let window = crate::screenshot::wgc::tests::TestWindow::new();
        let source = ShotSource::Window { hwnd: window.0 .0 as isize, monitor_index: 0 };
        let started = std::time::Instant::now();
        // The window keeps handling its messages while FFmpeg captures it.
        let worker = std::thread::spawn(move || capture(&crate::recorder::child::ffmpeg_exe(), source, true));
        while !worker.is_finished() {
            window.pump();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let frame = worker.join().unwrap().unwrap();
        println!("FFmpeg one-frame capture: {} ms", started.elapsed().as_millis());
        assert_eq!((frame.width, frame.height), (320, 200));
        assert!(matches!(&frame.pixels, Pixels::Rgb8(p) if p.len() == 320 * 200 * 3));
        // FFmpeg is stopped and the temporary file deleted in the background.
        let leftovers = || {
            std::fs::read_dir(std::env::temp_dir())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("overworld-shot-{}-", std::process::id())))
                .count()
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while leftovers() > 0 && std::time::Instant::now() < deadline {
            window.pump();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(leftovers(), 0);
    }

    #[test]
    fn one_frame_is_written_as_png() {
        let args = args("ddagrab=output_idx=0", Path::new(r"C:\Temp\x.png"));
        let after = |flag: &str| args[args.iter().position(|a| a == flag).unwrap() + 1].clone();
        assert_eq!(after("-i"), "ddagrab=output_idx=0");
        assert_eq!(after("-frames:v"), "1");
        assert_eq!(after("-vf"), "hwdownload,format=bgra");
        assert_eq!(args.last().unwrap(), r"C:\Temp\x.png");
        assert!(temp_file() != temp_file(), "every capture has its own file");
    }
}
