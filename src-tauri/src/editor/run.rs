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
/// A job that has neither advanced its output time nor used any CPU for this long is
/// killed. (Decoding up to a late first cut advances no output time for a long while, but
/// it uses CPU; a job that is starved of CPU by a game also counts as alive as long as it
/// gets some.)
const STALL_AFTER: Duration = Duration::from_secs(120);
/// How often the CPU time is checked.
const CPU_CHECK: Duration = Duration::from_secs(5);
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
    let mut cpu = process_cpu_time(child.id());
    let mut cpu_checked = Instant::now();
    let status = loop {
        if cpu_checked.elapsed() >= CPU_CHECK {
            cpu_checked = Instant::now();
            let now = process_cpu_time(child.id());
            if now.is_some() && now != cpu {
                last_move.set(Instant::now());
            }
            cpu = now;
        }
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
                message: format!("ffmpeg did nothing for {} s", STALL_AFTER.as_secs()),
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

/// Kernel plus user CPU time of process `pid` (100 ns units), or `None` if it cannot be read.
fn process_cpu_time(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let value = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    // SAFETY: the handle is closed before returning; the FILETIMEs outlive the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut created, mut exited, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let queried = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(process);
        queried.ok()?;
        Some(value(kernel) + value(user))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_time_of_this_process_grows_with_work() {
        let me = std::process::id();
        let before = process_cpu_time(me).unwrap();
        let start = Instant::now();
        let mut x = 0u64;
        while start.elapsed() < Duration::from_millis(100) {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        }
        std::hint::black_box(x);
        assert!(process_cpu_time(me).unwrap() > before);
        assert_eq!(process_cpu_time(0), None);
    }
}
