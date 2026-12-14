//! Running one long ffmpeg job (the export) at below-normal priority: progress from
//! `-progress pipe:1`, cancellation, and a watchdog for a job that stops making progress.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;

use super::progress::{Parser, Snapshot};
use crate::error::Result;
use crate::recorder::child;

const POLL: Duration = Duration::from_millis(50);
/// A job whose output time has not moved for this long is killed.
const STALL_AFTER: Duration = Duration::from_secs(120);
const STDERR_LINES: usize = 30;

/// How a run ended.
#[derive(Debug, PartialEq)]
pub enum RunEnd {
    Done,
    /// Exited with an error (or stalled); `frames` encoded before that.
    Failed { message: String, frames: u64 },
    Cancelled,
}

/// Runs `ffmpeg args` (which must include `-progress pipe:1`), calling `on_snapshot` with
/// every progress block, until it exits, `cancel` is set (it is killed within ~50 ms) or
/// it stalls.
pub fn run(
    ffmpeg: &Path,
    args: &[String],
    cancel: &AtomicBool,
    on_snapshot: &mut dyn FnMut(Snapshot),
) -> Result<RunEnd> {
    let mut child = child::spawn_piped(ffmpeg, args, BELOW_NORMAL_PRIORITY_CLASS.0)?;
    let (tx, rx) = mpsc::channel::<Snapshot>();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut parser = Parser::default();
            for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                if let Some(snapshot) = parser.line(&line) {
                    if tx.send(snapshot).is_err() {
                        break;
                    }
                }
            }
        });
    }
    let tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
    let stderr_reader = child.stderr.take().map(|stderr| {
        let tail = tail.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                let mut lines = tail.lock().unwrap_or_else(|p| p.into_inner());
                if lines.len() == STDERR_LINES {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
        })
    });
    let mut frames = 0;
    let last_time = std::cell::Cell::new(-1.0);
    let last_move = std::cell::Cell::new(Instant::now());
    let mut handle = |s: Snapshot, frames: &mut u64| {
        *frames = s.frames;
        if s.out_time_s > last_time.get() {
            last_time.set(s.out_time_s);
            last_move.set(Instant::now());
        }
        on_snapshot(s);
    };
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(RunEnd::Cancelled);
        }
        match rx.recv_timeout(POLL) {
            Ok(s) => handle(s, &mut frames),
            Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {}
        }
        if let Ok(Some(status)) = child.try_wait() {
            break status;
        }
        if last_move.get().elapsed() > STALL_AFTER {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(RunEnd::Failed {
                message: format!("ffmpeg made no progress for {} s", STALL_AFTER.as_secs()),
                frames,
            });
        }
    };
    // The last blocks may still be in the pipe.
    while let Ok(s) = rx.recv_timeout(Duration::from_millis(200)) {
        handle(s, &mut frames);
    }
    if let Some(reader) = stderr_reader {
        let _ = reader.join();
    }
    if status.success() {
        return Ok(RunEnd::Done);
    }
    let lines = tail.lock().unwrap_or_else(|p| p.into_inner());
    let text = lines.iter().cloned().collect::<Vec<_>>().join("\n");
    Ok(RunEnd::Failed {
        message: format!(
            "ffmpeg exited with code {}: {}",
            status.code().map_or("?".into(), |c| c.to_string()),
            crate::applog::last_lines(&text, 5)
        ),
        frames,
    })
}
