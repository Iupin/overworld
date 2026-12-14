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
/// A job that for this long has neither advanced its output time nor used real CPU (see
/// [`MIN_CPU`]) is killed. Decoding across a gap between cuts advances no output time for a
/// while, but it works the CPU.
const STALL_AFTER: Duration = Duration::from_secs(120);
/// However busy the CPU, a job whose output time has not advanced for this long is killed
/// (at least; see [`Limits::new`]).
const NO_OUTPUT_LIMIT: Duration = Duration::from_secs(600);
/// Wall time allowed per second of source decoded with no output (0.25x real time: a
/// 2160p60 decode at below-normal priority while a game holds most cores).
const DECODE_ALLOWANCE: f64 = 4.0;
/// How often the CPU time is checked.
const CPU_CHECK: Duration = Duration::from_secs(5);
/// CPU time per [`CPU_CHECK`] window that counts as work. A hung ffmpeg still writing its
/// progress lines uses a few milliseconds; a working one starved at below-normal priority
/// (every core busy) still gets more than this.
const MIN_CPU: Duration = Duration::from_millis(100);
const STDERR_LINES: usize = 30;

/// What one job may do before the watchdog stops it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Longest time with no output progress, however busy the CPU.
    pub no_output: Duration,
    /// Output time (s) beyond which the job is a runaway.
    pub max_out_s: f64,
}

impl Limits {
    /// For a job whose result should be `expected_s` long and which decodes at most
    /// `decode_ahead_s` of source in one go with no output (see `ExportCommand`): no output
    /// for `max(10 min, 4 s per such source second)`, and output up to `expected × 1.5 + 10 s`.
    pub fn new(expected_s: f64, decode_ahead_s: f64) -> Self {
        Limits {
            no_output: NO_OUTPUT_LIMIT.max(Duration::from_secs_f64((decode_ahead_s * DECODE_ALLOWANCE).max(0.0).ceil())),
            max_out_s: expected_s * 1.5 + 10.0,
        }
    }
}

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
/// it stalls or runs away (see [`Limits`]).
pub fn run(
    ffmpeg: &Path,
    args: &[String],
    limits: Limits,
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
    let watchdog = std::cell::RefCell::new(Watchdog::new(Instant::now(), limits));
    let mut handle = |s: Snapshot, frames: &mut u64| {
        *frames = s.frames;
        watchdog.borrow_mut().output(Instant::now(), s.out_time_s);
        on_snapshot(s);
    };
    let mut cpu_checked = Instant::now();
    let status = loop {
        if cpu_checked.elapsed() >= CPU_CHECK {
            cpu_checked = Instant::now();
            if let Some(cpu) = process_cpu_time(child.id()) {
                watchdog.borrow_mut().cpu(cpu_checked, cpu);
            }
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
        if let Some(why) = watchdog.borrow().stalled(Instant::now()) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(RunEnd::Failed { message: why, frames });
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

/// Decides when a job has hung: from its output time and its CPU time (100 ns units).
struct Watchdog {
    limits: Limits,
    last_out: f64,
    out_moved: Instant,
    last_cpu: Option<u64>,
    active: Instant,
}

impl Watchdog {
    fn new(now: Instant, limits: Limits) -> Self {
        Watchdog { limits, last_out: -1.0, out_moved: now, last_cpu: None, active: now }
    }

    /// A progress block with output time `out_s`.
    fn output(&mut self, now: Instant, out_s: f64) {
        if out_s > self.last_out {
            self.last_out = out_s;
            self.out_moved = now;
            self.active = now;
        }
    }

    /// The job's CPU time, sampled every [`CPU_CHECK`]: at least [`MIN_CPU`] since the last
    /// sample counts as work.
    fn cpu(&mut self, now: Instant, cpu: u64) {
        if let Some(last) = self.last_cpu {
            let used = Duration::from_nanos(cpu.saturating_sub(last).saturating_mul(100));
            if used >= MIN_CPU {
                self.active = now;
            }
        }
        self.last_cpu = Some(cpu);
    }

    /// Why the job counts as hung (or runaway), if it does.
    fn stalled(&self, now: Instant) -> Option<String> {
        if self.last_out > self.limits.max_out_s {
            return Some(format!(
                "ffmpeg wrote more than expected ({:.0} s of at most {:.0} s)",
                self.last_out, self.limits.max_out_s
            ));
        }
        if now.duration_since(self.out_moved) > self.limits.no_output {
            return Some(format!("ffmpeg wrote nothing for {} minutes", self.limits.no_output.as_secs().div_ceil(60)));
        }
        (now.duration_since(self.active) > STALL_AFTER)
            .then(|| format!("ffmpeg did nothing for {} s", STALL_AFTER.as_secs()))
    }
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

    /// A 60 s result whose first output comes right away (no long decode ahead).
    fn short() -> Limits {
        Limits::new(60.0, 3.0)
    }

    /// Runs a watchdog for `secs` seconds with CPU samples every 5 s that grow by
    /// `cpu_ms_per_window` and, if `output_every` is set, the output time advancing by that
    /// many seconds as often (otherwise none after the start); when it trips.
    fn trips_after(limits: Limits, cpu_ms_per_window: u64, output_every: Option<u64>, secs: u64) -> Option<(u64, String)> {
        let t0 = Instant::now();
        let mut w = Watchdog::new(t0, limits);
        let mut cpu = 0u64;
        for s in (5..=secs).step_by(5) {
            let now = t0 + Duration::from_secs(s);
            cpu += cpu_ms_per_window * 10_000;
            w.cpu(now, cpu);
            if let Some(every) = output_every {
                if s % every == 0 {
                    w.output(now, s as f64);
                }
            }
            if let Some(why) = w.stalled(now) {
                return Some((s, why));
            }
        }
        None
    }

    #[test]
    fn creeping_cpu_does_not_keep_a_hung_job_alive() {
        // A few ms per window (progress lines only): killed after 120 s.
        let (at, why) = trips_after(short(), 5, None, 3600).unwrap();
        assert!((120..=130).contains(&at), "{at}");
        assert!(why.contains("did nothing"));
    }

    #[test]
    fn real_decode_work_is_not_killed_until_the_ceiling() {
        // A full core decoding with no output: alive, but not past 10 minutes without output.
        let (at, why) = trips_after(short(), 5000, None, 3600).unwrap();
        assert!((600..=610).contains(&at), "{at}");
        assert!(why.contains("10 minutes"), "{why}");
        // Output advancing: never killed, even with no CPU samples growing.
        assert_eq!(trips_after(short(), 0, Some(60), 85), None);
        // Busy CPU just over the floor keeps a job alive before the ceiling.
        assert_eq!(trips_after(short(), 100, None, 590), None);
    }

    #[test]
    fn a_starved_job_at_below_normal_priority_is_not_killed() {
        // Every core busy (a game): about 100-150 ms of CPU per 5 s still counts as work.
        assert_eq!(trips_after(short(), 120, None, 590), None);
        // A hung ffmpeg (a few ms) is still told apart.
        assert!(trips_after(short(), 30, None, 590).is_some());
    }

    #[test]
    fn the_no_output_limit_grows_with_the_source_decoded_before_output() {
        // 285 s of source before the first output (a gap between cuts): 4 s per source
        // second, 19 minutes.
        let limits = Limits::new(15.0, 285.0);
        assert_eq!(limits.no_output, Duration::from_secs(1140));
        assert_eq!(trips_after(limits, 5000, None, 1135), None);
        let (at, why) = trips_after(limits, 5000, None, 3600).unwrap();
        assert!((1140..=1150).contains(&at), "{at}");
        assert!(why.contains("19 minutes"), "{why}");
        // Never below 10 minutes.
        assert_eq!(Limits::new(15.0, 3.0).no_output, Duration::from_secs(600));
    }

    #[test]
    fn output_far_beyond_the_expected_length_is_a_runaway() {
        // A 60 s result may reach 100 s (x1.5 + 10 s); a job still writing past that is stopped.
        let limits = Limits::new(60.0, 3.0);
        assert_eq!(limits.max_out_s, 100.0);
        assert_eq!(trips_after(limits, 5000, Some(5), 100), None);
        let (at, why) = trips_after(limits, 5000, Some(5), 3600).unwrap();
        assert_eq!(at, 105);
        assert!(why.contains("more than expected"), "{why}");
    }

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
