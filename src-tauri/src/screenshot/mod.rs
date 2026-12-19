//! Screenshots: a PNG of what is being recorded, saved by the screenshot hotkey.
//!
//! - **What:** the same thing the recorder captures (see [`crate::engine::ShotTarget`]): the
//!   game's window while a game is recorded, the recorded screen in desktop capture; filed
//!   under the game a clip saved at that moment would be filed under.
//! - **How:** one frame through Windows Graphics Capture in our own process ([`wgc`]); if
//!   that is not available for the target, a one-shot FFmpeg capture of the same source
//!   ([`fallback`]). Full native size; the pointer only in desktop capture.
//! - **Where:** `<clips folder>\<game folder>\Screenshots\<game> YYYY-MM-DD HH-mm-ss.png`,
//!   named like clips and never overwriting (` (2)`, ` (3)`, ...). Library items of their own
//!   (`library::screenshots`, never clips): a saved screenshot gets its row at once, the
//!   rescan adds the PNGs of the `Screenshots` folders that have none, and a clips-folder
//!   move carries the `Screenshots` folders with their game folders and repoints the rows.
//!   Each gets a small JPEG thumbnail after its feedback ([`thumbnail`]); "Copy image" puts
//!   one on the clipboard ([`clipboard`]).
//! - **When:** the hotkey only queues a press ([`Worker::press`]). One thread captures,
//!   press after press, in order; another converts, encodes and writes. A press that finds
//!   either queue full is dropped with a log line.

pub mod clipboard;
pub mod fallback;
pub mod flow;
pub mod pixels;
pub mod thumbnail;
pub mod wgc;

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};

use crate::applog;
use crate::error::{AppError, Result};
use crate::library::names::{clip_file_stem, sanitize_file_name};

pub use pixels::{Frame, Pixels};

/// The folder in each game folder that holds its screenshots.
pub const FOLDER: &str = "Screenshots";

/// `<clips_dir>\<game folder>\Screenshots`: the game folder is named as clips' is.
pub fn folder(clips_dir: &Path, game_name: &str) -> PathBuf {
    clips_dir.join(sanitize_file_name(game_name)).join(FOLDER)
}

/// Whether `path` is a screenshot: a `.png` file directly in a [`FOLDER`] folder.
pub fn is_screenshot_path(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(FOLDER))
}

/// Creates the next free `<stem>.png` / `<stem> (n).png` in `dir` (made if missing) and
/// returns it open for writing. Never opens an existing file (`create_new`), so two writers
/// can never share a name and nothing is overwritten.
fn create_unique(dir: &Path, stem: &str) -> io::Result<(File, PathBuf)> {
    std::fs::create_dir_all(dir)?;
    for n in 1u32.. {
        let name = if n == 1 { format!("{stem}.png") } else { format!("{stem} ({n}).png") };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("the counter is unbounded")
}

/// Writes `png` as the screenshot of `game_name` taken at local time `local`, in its
/// game's [`FOLDER`] under `clips_dir` (see [`folder`]); returns its path. A file that
/// could not be written completely is deleted. `ClipsDirUnavailable` when the folder cannot
/// be made or written.
pub fn write_png(clips_dir: &Path, game_name: &str, local: chrono::NaiveDateTime, png: &[u8]) -> Result<PathBuf> {
    let dir = folder(clips_dir, game_name);
    let (mut file, path) =
        create_unique(&dir, &clip_file_stem(game_name, local)).map_err(|_| AppError::ClipsDirUnavailable(dir.clone()))?;
    if let Err(e) = file.write_all(png).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(AppError::Io(e));
    }
    Ok(path)
}

/// Keeps a screenshot's write and the start of a clips-folder move apart, so a screenshot
/// never lands in the old clips folder once the move has begun copying it: a write reads
/// whether a move runs (and where the clips folder is) under the fence; a move, once marked
/// as running, waits at the fence for a write that began before it.
#[derive(Default)]
pub struct MoveFence(std::sync::Mutex<()>);

impl MoveFence {
    /// Runs `write` with whether a clips-folder move runs (`moving`), read under the fence.
    pub fn write<T>(&self, moving: &std::sync::atomic::AtomicBool, write: impl FnOnce(bool) -> T) -> T {
        let _fence = self.0.lock().unwrap_or_else(|p| p.into_inner());
        write(moving.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// For a move that has just marked itself as running: returns once no write that began
    /// before runs.
    pub fn wait_for_writes(&self) {
        drop(self.0.lock().unwrap_or_else(|p| p.into_inner()));
    }
}

/// How many presses can wait for the capture thread.
pub const PRESS_QUEUE: usize = 2;
/// How many captured frames can wait for the writing thread (a 4K HDR frame is 66 MB).
pub const WRITE_QUEUE: usize = 2;

/// Serves screenshot presses: a capture thread takes each press in order and captures its
/// frame at once; a writing thread finishes each captured frame (convert, encode, write,
/// feedback) in order. Neither thread can be stopped by a panic in its work. Ends when
/// dropped (after the work already queued).
pub struct Worker<Q: Send + 'static> {
    presses: SyncSender<Q>,
}

impl<Q: Send + 'static> Worker<Q> {
    /// Starts the threads. `capture` runs on the capture thread for each press; `finish` on
    /// the writing thread with the press and its capture's result.
    pub fn start(
        capture: impl Fn(&Q) -> Result<Frame> + Send + 'static,
        finish: impl Fn(Q, Result<Frame>) + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_prepared(|| {}, capture, finish)
    }

    /// [`Worker::start`], with `prepare` run first on the capture thread (so the first press
    /// does not pay for setting up the capture).
    pub fn start_prepared(
        prepare: impl FnOnce() + Send + 'static,
        capture: impl Fn(&Q) -> Result<Frame> + Send + 'static,
        finish: impl Fn(Q, Result<Frame>) + Send + 'static,
    ) -> io::Result<Self> {
        let (presses, pressed) = mpsc::sync_channel::<Q>(PRESS_QUEUE);
        let (captured, to_write) = mpsc::sync_channel::<(Q, Result<Frame>)>(WRITE_QUEUE);
        std::thread::Builder::new()
            .name("overworld-screenshot-write".into())
            .spawn(move || write_loop(to_write, finish))?;
        std::thread::Builder::new()
            .name("overworld-screenshot-capture".into())
            .spawn(move || {
                if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(prepare)) {
                    applog::warn(&format!("preparing screenshots panicked: {}", panic_text(&*panic)));
                }
                capture_loop(pressed, captured, capture)
            })?;
        Ok(Worker { presses })
    }

    /// Queues a press; false (and a log line) when the queue is full and the press is
    /// dropped, or the worker has ended. Never blocks.
    pub fn press(&self, press: Q) -> bool {
        match self.presses.try_send(press) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                applog::warn("screenshot press dropped: earlier screenshots are still being taken");
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                applog::error("screenshot press dropped: the screenshot thread has ended");
                false
            }
        }
    }
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

fn capture_loop<Q>(pressed: Receiver<Q>, captured: SyncSender<(Q, Result<Frame>)>, capture: impl Fn(&Q) -> Result<Frame>) {
    for press in pressed {
        let frame = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| capture(&press)))
            .unwrap_or_else(|panic| Err(AppError::Io(io::Error::other(format!("the capture failed ({})", panic_text(&*panic))))));
        match captured.try_send((press, frame)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                applog::warn("screenshot dropped: earlier screenshots are still being written");
            }
            Err(TrySendError::Disconnected(_)) => return,
        }
    }
}

fn write_loop<Q>(to_write: Receiver<(Q, Result<Frame>)>, finish: impl Fn(Q, Result<Frame>)) {
    for (press, frame) in to_write {
        if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| finish(press, frame))) {
            applog::error(&format!("writing a screenshot panicked: {}", panic_text(&*panic)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn at(h: u32, m: u32, s: u32) -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(h, m, s).unwrap()
    }

    #[test]
    fn screenshots_go_in_the_game_folders_screenshots_folder() {
        let clips = Path::new(r"D:\Clips");
        assert_eq!(folder(clips, "Lantern: Tales of the Deep"), clips.join("Lantern Tales of the Deep").join("Screenshots"));
        assert_eq!(folder(clips, "Desktop"), clips.join("Desktop").join("Screenshots"));
        assert!(is_screenshot_path(&clips.join("Lantern Deep").join("Screenshots").join("x.png")));
        assert!(is_screenshot_path(&clips.join("Lantern Deep").join("screenshots").join("x.PNG")));
        assert!(!is_screenshot_path(&clips.join("Lantern Deep").join("x.png")));
        assert!(!is_screenshot_path(&clips.join("Lantern Deep").join("Screenshots").join("x.mp4")));
    }

    #[test]
    fn a_screenshot_is_named_like_a_clip_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_png(dir.path(), "Lantern Deep", at(9, 5, 3), b"one").unwrap();
        assert_eq!(first, dir.path().join("Lantern Deep").join("Screenshots").join("Lantern Deep 2026-12-14 09-05-03.png"));
        let second = write_png(dir.path(), "Lantern Deep", at(9, 5, 3), b"two").unwrap();
        assert_eq!(second.file_name().unwrap(), "Lantern Deep 2026-12-14 09-05-03 (2).png");
        let third = write_png(dir.path(), "Lantern Deep", at(9, 5, 3), b"three").unwrap();
        assert_eq!(third.file_name().unwrap(), "Lantern Deep 2026-12-14 09-05-03 (3).png");
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
    }

    #[test]
    fn a_clips_folder_that_cannot_be_written_is_reported_as_such() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the game folder should be.
        std::fs::write(dir.path().join("Lantern Deep"), b"x").unwrap();
        let err = write_png(dir.path(), "Lantern Deep", at(1, 2, 3), b"png").unwrap_err();
        assert!(
            matches!(&err, AppError::ClipsDirUnavailable(p) if p.ends_with(r"Lantern Deep\Screenshots")),
            "{err:?}"
        );
    }

    #[test]
    fn a_rescan_adds_screenshots_as_screenshots_never_as_clips() {
        let dir = tempfile::tempdir().unwrap();
        let png = b"\x89PNG";
        let first = write_png(dir.path(), "Lantern Deep", at(1, 2, 3), png).unwrap();
        let second = write_png(dir.path(), "Skyward Peak", at(1, 2, 4), png).unwrap();
        // Even a video someone put into a Screenshots folder is not a clip.
        std::fs::write(dir.path().join("Lantern Deep").join(FOLDER).join("odd.mp4"), b"mp4").unwrap();
        std::fs::write(dir.path().join("Lantern Deep").join("Lantern Deep 1.mp4"), b"mp4").unwrap();
        let library = crate::library::Library::open_in_memory().unwrap();
        library.rescan(dir.path(), |_| Some(1000)).unwrap();
        let clips = library.list_clips().unwrap();
        assert_eq!(clips.len(), 1, "{clips:?}");
        assert!(clips[0].path.ends_with(r"Lantern Deep\Lantern Deep 1.mp4"));
        let mut shots: Vec<PathBuf> = library.list_screenshots().unwrap().into_iter().map(|s| s.path).collect();
        shots.sort();
        assert_eq!(shots, [first, second]);
    }

    #[test]
    fn a_move_that_starts_during_a_write_waits_for_it_and_later_writes_see_the_move() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let fence = Arc::new(MoveFence::default());
        let moving = Arc::new(AtomicBool::new(false));
        let written = Arc::new(AtomicBool::new(false));
        let (began, began_rx) = mpsc::channel();
        let (finish, finish_rx) = mpsc::channel::<()>();
        let writer = {
            let (fence, moving, written) = (fence.clone(), moving.clone(), written.clone());
            std::thread::spawn(move || {
                fence.write(&moving, |move_runs| {
                    assert!(!move_runs);
                    began.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    written.store(true, Ordering::SeqCst);
                })
            })
        };
        began_rx.recv().unwrap();
        // The move starts while the screenshot is being written.
        moving.store(true, Ordering::SeqCst);
        let mover = {
            let (fence, written) = (fence.clone(), written.clone());
            std::thread::spawn(move || {
                fence.wait_for_writes();
                written.load(Ordering::SeqCst)
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!mover.is_finished(), "the move waits for the write");
        finish.send(()).unwrap();
        writer.join().unwrap();
        assert!(mover.join().unwrap(), "the move copies only after the screenshot is written");
        assert!(fence.write(&moving, |move_runs| move_runs), "a later write sees the move and is refused");
    }

    fn tiny() -> Frame {
        Frame { width: 1, height: 1, pixels: Pixels::Rgb8(vec![1, 2, 3]) }
    }

    /// A worker whose capture and writing are recorded in `log`; the writing waits for
    /// `gate` (when given) before each finish.
    fn worker(log: Arc<Mutex<Vec<String>>>, gate: Option<Receiver<()>>) -> Worker<u32> {
        let captures = log.clone();
        Worker::start(
            move |n: &u32| {
                captures.lock().unwrap().push(format!("capture {n}"));
                match n {
                    13 => panic!("capture blew up (expected by this test)"),
                    7 => Err(AppError::NotRecording),
                    _ => Ok(tiny()),
                }
            },
            move |n, frame| {
                if let Some(gate) = &gate {
                    let _ = gate.recv_timeout(Duration::from_secs(5));
                }
                let outcome = match frame {
                    Ok(_) => "ok".to_string(),
                    Err(e) => format!("failed: {e}"),
                };
                log.lock().unwrap().push(format!("write {n} {outcome}"));
            },
        )
        .unwrap()
    }

    fn wait_for(log: &Arc<Mutex<Vec<String>>>, entries: usize) -> Vec<String> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while log.lock().unwrap().len() < entries && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        log.lock().unwrap().clone()
    }

    #[test]
    fn preparing_runs_on_the_capture_thread_before_the_first_capture() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (prepared, captures) = (log.clone(), log.clone());
        let worker = Worker::start_prepared(
            move || prepared.lock().unwrap().push(format!("prepare {:?}", std::thread::current().name())),
            move |n: &u32| {
                captures.lock().unwrap().push(format!("capture {n} {:?}", std::thread::current().name()));
                Ok(tiny())
            },
            |_, _| {},
        )
        .unwrap();
        worker.press(1);
        assert_eq!(
            wait_for(&log, 2),
            [
                "prepare Some(\"overworld-screenshot-capture\")",
                "capture 1 Some(\"overworld-screenshot-capture\")"
            ]
        );
    }

    #[test]
    fn presses_are_served_in_order_and_failures_are_reported_to_finish() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let worker = worker(log.clone(), None);
        for n in [1, 7] {
            assert!(worker.press(n));
            wait_for(&log, if n == 1 { 2 } else { 4 });
        }
        assert_eq!(
            wait_for(&log, 4),
            ["capture 1", "write 1 ok", "capture 7", "write 7 failed: not recording"]
        );
    }

    #[test]
    fn a_panicking_capture_is_a_failure_and_the_next_press_still_works() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let worker = worker(log.clone(), None);
        assert!(worker.press(13));
        let seen = wait_for(&log, 2);
        assert!(seen[1].starts_with("write 13 failed: I/O error: the capture failed (capture blew up"), "{seen:?}");
        assert!(worker.press(2));
        assert_eq!(wait_for(&log, 4)[2..], ["capture 2", "write 2 ok"]);
    }

    #[test]
    fn presses_beyond_the_queues_are_dropped_never_blocking() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (open, gate) = mpsc::sync_channel(0);
        let worker = worker(log.clone(), Some(gate));
        // Writing is held: one frame in the writer, WRITE_QUEUE waiting; the frames of
        // further presses are dropped, and presses beyond PRESS_QUEUE too.
        let started = std::time::Instant::now();
        for n in 1..=12 {
            worker.press(n);
        }
        assert!(started.elapsed() < Duration::from_secs(1), "press never blocks");
        // Let the capture thread take what the press queue kept; the writer still waits, so
        // what it could not hand over has been dropped.
        let captured = |log: &Arc<Mutex<Vec<String>>>| log.lock().unwrap().iter().filter(|l| l.starts_with("capture")).count();
        let mut before = captured(&log);
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let now = captured(&log);
            if now == before {
                break;
            }
            before = now;
        }
        // Release the writer for everything that was kept, then wait until it is idle.
        while open.fill_once(()) {}
        let mut seen = log.lock().unwrap().len();
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let now = log.lock().unwrap().len();
            if now == seen {
                break;
            }
            seen = now;
        }
        let written: Vec<u32> = log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|l| l.strip_prefix("write "))
            .map(|l| l.split(' ').next().unwrap().parse().unwrap())
            .collect();
        assert!(written.windows(2).all(|w| w[0] < w[1]), "in order: {written:?}");
        assert!(!written.is_empty() && written.len() <= 1 + WRITE_QUEUE, "{written:?}");
        assert_eq!(written[0], 1);
    }

    /// `SyncSender::send` with a deadline, for releasing a gated writer in tests.
    trait FillOnce {
        fn fill_once(&self, value: ()) -> bool;
    }

    impl FillOnce for SyncSender<()> {
        fn fill_once(&self, value: ()) -> bool {
            let deadline = std::time::Instant::now() + Duration::from_millis(300);
            loop {
                match self.try_send(value) {
                    Ok(()) => return true,
                    Err(TrySendError::Disconnected(_)) => return false,
                    Err(TrySendError::Full(_)) if std::time::Instant::now() > deadline => return false,
                    Err(TrySendError::Full(_)) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        }
    }
}
