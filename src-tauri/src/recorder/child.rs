//! The bundled ffmpeg as a child process: started without a console window and tied to a
//! kill-on-close job object, so it dies with the app even if the app crashes; a running
//! capture is stopped by writing `q` to its stdin and killed if it has not exited 2 s later.
//! Every [`FfmpegChild`] is stopped when dropped (also while a panic unwinds).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStderr, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};

use crate::error::{AppError, Result};

/// How long a capture gets to exit after `q` before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(2);
/// How many trailing stderr lines a running capture keeps for error messages.
const STDERR_LINES: usize = 20;
/// How many of the first error lines, and of the first lines naming an encoder, a capture
/// keeps besides its last lines (an encoder's own error often comes well before the end).
const FIRST_LINES: usize = 6;
/// Longest line kept, in bytes (a longer one is cut).
const LINE_BYTES: usize = 400;
/// Longest [`StderrLog::summary`], in bytes.
pub(crate) const SUMMARY_CHARS: usize = 2_000;
const POLL: Duration = Duration::from_millis(20);

/// A long-running capture process (video or audio).
pub struct FfmpegChild {
    child: Option<Child>,
    started: Instant,
    stderr: Arc<Mutex<StderrLog>>,
}

/// What a capture keeps of its stderr: the last [`STDERR_LINES`] lines, and the first
/// [`FIRST_LINES`] error lines and lines naming an encoder (see [`is_notable`]).
#[derive(Debug, Default)]
pub(crate) struct StderrLog {
    tail: VecDeque<String>,
    errors: Vec<String>,
    encoder: Vec<String>,
}

/// Lines naming an encoder (lower case): ffmpeg's stream mapping and the encoders' own
/// messages (`[h264_amf @ …]`, AMF's runtime `[AMF @ …]`, the NVENC library
/// `nvEncodeAPI64.dll`), and the encoders' GPU filters. Whole names only: a path or word that
/// merely contains `amf` or `qsv` is no encoder line.
const ENCODER_MARKERS: [&str; 7] =
    ["h264_amf", "h264_nvenc", "h264_qsv", "[amf @", "nvencodeapi", "vpp_amf", "vpp_qsv"];

/// Whether `line` says something went wrong or names a hardware encoder.
pub(crate) fn is_notable(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    is_error_line(&lower) || ENCODER_MARKERS.iter().any(|m| lower.contains(m))
}

fn is_error_line(lower: &str) -> bool {
    ["error", "fail", "invalid", "impossible", "unknown encoder", "could not"]
        .iter()
        .any(|m| lower.contains(m))
}

impl StderrLog {
    pub(crate) fn push(&mut self, line: String) {
        let line = cut(line, LINE_BYTES);
        let lower = line.to_ascii_lowercase();
        if is_error_line(&lower) {
            if self.errors.len() < FIRST_LINES {
                self.errors.push(line.clone());
            }
        } else if is_notable(&line) && self.encoder.len() < FIRST_LINES {
            self.encoder.push(line.clone());
        }
        if self.tail.len() == STDERR_LINES {
            self.tail.pop_front();
        }
        self.tail.push_back(line);
    }

    /// The last lines, joined by newlines.
    pub(crate) fn tail(&self) -> String {
        self.tail.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// Every kept line once: the first error and encoder lines, then the last lines, joined
    /// by newlines (what a failure is judged by).
    pub(crate) fn text(&self) -> String {
        let mut lines: Vec<&str> = Vec::new();
        for line in self.errors.iter().chain(&self.encoder).chain(&self.tail) {
            if !lines.contains(&line.as_str()) {
                lines.push(line);
            }
        }
        lines.join("\n")
    }

    /// For the log: the first error lines and encoder lines that are not among the last
    /// `last` non-empty lines, then those last lines; joined by ` | `, at most
    /// [`SUMMARY_CHARS`] bytes (cut with `...`).
    pub(crate) fn summary(&self, last: usize) -> String {
        let tail: Vec<&str> = self.tail.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
        let tail = &tail[tail.len().saturating_sub(last)..];
        let mut early: Vec<&str> = Vec::new();
        for line in self.errors.iter().chain(&self.encoder).map(|l| l.trim()) {
            if !tail.contains(&line) && !early.contains(&line) {
                early.push(line);
            }
        }
        let tail = tail.join(" | ");
        let text = if early.is_empty() {
            tail
        } else {
            format!("first lines: {} || last lines: {tail}", early.join(" | "))
        };
        if text.len() <= SUMMARY_CHARS {
            text
        } else {
            format!("{}...", cut(text, SUMMARY_CHARS))
        }
    }
}

/// `s` cut to at most `max` bytes at a character boundary.
fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

impl FfmpegChild {
    /// Starts `ffmpeg args` with stdin piped (for `q`), stdout discarded and stderr kept.
    pub fn spawn(ffmpeg: &Path, args: &[String]) -> Result<FfmpegChild> {
        let mut child = spawn_hidden(ffmpeg, args, None, Stdio::piped())?;
        let stderr = Arc::new(Mutex::new(StderrLog::default()));
        if let Some(pipe) = child.stderr.take() {
            let tail = stderr.clone();
            // Detached: it ends when the child's stderr closes, i.e. when the child exits.
            let _ = std::thread::Builder::new()
                .name("overworld-ffmpeg-stderr".into())
                .spawn(move || keep_tail(pipe, &tail));
        }
        Ok(FfmpegChild {
            child: Some(child),
            started: Instant::now(),
            stderr,
        })
    }

    pub fn id(&self) -> u32 {
        self.child.as_ref().map_or(0, Child::id)
    }

    /// How long ago it was started.
    pub fn age(&self) -> Duration {
        self.started.elapsed()
    }

    /// `Some` once the process has exited (an error while asking counts as exited).
    pub fn exited(&mut self) -> Option<String> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(describe(status)),
            Err(err) => Some(format!("could not query ffmpeg: {err}")),
        }
    }

    /// The last lines ffmpeg wrote to stderr, joined.
    pub fn stderr_tail(&self) -> String {
        self.stderr.lock().unwrap_or_else(|p| p.into_inner()).tail()
    }

    /// The first error and encoder lines and the last lines, each once (see
    /// [`StderrLog::text`]).
    pub fn stderr_text(&self) -> String {
        self.stderr.lock().unwrap_or_else(|p| p.into_inner()).text()
    }

    /// One bounded line for the log (see [`StderrLog::summary`]).
    pub fn stderr_summary(&self, last: usize) -> String {
        self.stderr.lock().unwrap_or_else(|p| p.into_inner()).summary(last)
    }

    /// Writes `q`, waits up to [`STOP_GRACE`], then kills; always reaps the process.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if !matches!(child.try_wait(), Ok(Some(_))) {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(b"q");
                let _ = stdin.flush();
            }
            if wait_until(&mut child, Instant::now() + STOP_GRACE).is_none() {
                let _ = child.kill();
            }
        }
        let _ = child.wait();
    }
}

impl Drop for FfmpegChild {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Result of a short ffmpeg run (join, remix, thumbnail, probe).
pub struct RunOutput {
    pub status: ExitStatus,
    pub stderr: String,
}

/// Runs `ffmpeg args` to completion in `cwd` (if given), killing it after `timeout`.
pub fn run(
    ffmpeg: &Path,
    args: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<RunOutput> {
    let mut child = spawn_hidden(ffmpeg, args, cwd, Stdio::null())?;
    let reader: Option<JoinHandle<String>> = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    });
    let status = wait_until(&mut child, Instant::now() + timeout);
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(AppError::Ffmpeg(format!(
            "ffmpeg did not finish within {timeout:?}"
        )));
    };
    let stderr = reader.and_then(|r| r.join().ok()).unwrap_or_default();
    Ok(RunOutput { status, stderr })
}

/// [`run`] that stops early: `None` once `cancel` is raised (the process is killed and
/// reaped). With `background` it runs at below-normal CPU priority and very low I/O and
/// memory priority, so a game and the recorder keep the processor and the disk (the loudness
/// normalisation's runs; see [`lower_priority`]).
pub fn run_cancellable(
    ffmpeg: &Path,
    args: &[String],
    background: bool,
    timeout: Duration,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Option<RunOutput>> {
    use std::sync::atomic::Ordering;
    use windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;
    let flags = if background { BELOW_NORMAL_PRIORITY_CLASS.0 } else { 0 };
    let mut child = spawn_with(ffmpeg, args, None, Stdio::null(), Stdio::null(), flags)?;
    if background {
        lower_priority(&child);
    }
    let reader: Option<JoinHandle<String>> = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::Ffmpeg(format!("ffmpeg did not finish within {timeout:?}")));
            }
        }
    };
    let stderr = reader.and_then(|r| r.join().ok()).unwrap_or_default();
    Ok(Some(RunOutput { status, stderr }))
}

/// Gives `child` very low I/O priority and low memory priority (best effort; logged when
/// Windows refuses). Windows has no documented call for another process's I/O priority:
/// `NtSetInformationProcess(ProcessIoPriority)` is the one Task Manager-like tools use; the
/// memory priority is `SetProcessInformation(ProcessMemoryPriority)`.
fn lower_priority(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::Threading::{
        ProcessMemoryPriority, SetProcessInformation, MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_LOW,
    };
    let process = HANDLE(child.as_raw_handle());
    let memory = MEMORY_PRIORITY_INFORMATION { MemoryPriority: MEMORY_PRIORITY_LOW };
    // SAFETY: `process` is the child's own handle (full access), valid while `child` lives;
    // the information has the size passed.
    let set = unsafe {
        SetProcessInformation(
            process,
            ProcessMemoryPriority,
            (&memory as *const MEMORY_PRIORITY_INFORMATION).cast(),
            std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    };
    if let Err(e) = set {
        crate::applog::warn(&format!("cannot lower ffmpeg's memory priority: {e}"));
    }
    if let Err(status) = set_io_priority_very_low(process) {
        crate::applog::warn(&format!("cannot lower ffmpeg's I/O priority (status {status:#x})"));
    }
}

/// `ProcessIoPriority` information class and `IoPriorityVeryLow`.
const PROCESS_IO_PRIORITY: u32 = 33;
const IO_PRIORITY_VERY_LOW: u32 = 0;

/// Sets `process`'s I/O priority to very low through ntdll (looked up at run time).
fn set_io_priority_very_low(process: HANDLE) -> std::result::Result<(), i32> {
    type SetInformation = unsafe extern "system" fn(HANDLE, u32, *const std::ffi::c_void, u32) -> i32;
    use windows::core::{s, w};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    // SAFETY: ntdll is loaded in every process; the looked-up function has the signature of
    // `NtSetInformationProcess`; the value outlives the call and has the size passed.
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).map_err(|e| e.code().0)?;
        let Some(f) = GetProcAddress(ntdll, s!("NtSetInformationProcess")) else {
            return Err(-1);
        };
        let set: SetInformation = std::mem::transmute(f);
        let value = IO_PRIORITY_VERY_LOW;
        match set(process, PROCESS_IO_PRIORITY, (&value as *const u32).cast(), 4) {
            0 => Ok(()),
            status => Err(status),
        }
    }
}

/// The I/O priority of `pid` (test helper): `NtQueryInformationProcess(ProcessIoPriority)`.
#[cfg(test)]
pub(crate) fn io_priority(pid: u32) -> Option<u32> {
    type QueryInformation = unsafe extern "system" fn(HANDLE, u32, *mut std::ffi::c_void, u32, *mut u32) -> i32;
    use windows::core::{s, w};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION};
    // SAFETY: as in `set_io_priority_very_low`; the handle is closed before returning.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_INFORMATION, false, pid).ok()?;
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let query: QueryInformation = std::mem::transmute(GetProcAddress(ntdll, s!("NtQueryInformationProcess"))?);
        let mut value = 0u32;
        let status = query(process, PROCESS_IO_PRIORITY, (&mut value as *mut u32).cast(), 4, std::ptr::null_mut());
        let _ = windows::Win32::Foundation::CloseHandle(process);
        (status == 0).then_some(value)
    }
}

/// Like the processes of [`run`] (no console window, in the app's kill-on-close job), but
/// with stdout and stderr both piped, stdin closed, and `extra_flags` added to the creation
/// flags (e.g. a below-normal priority class). The caller owns the child and must reap it.
/// For the editor's long runs, which read `-progress` from stdout.
pub(crate) fn spawn_piped(ffmpeg: &Path, args: &[String], extra_flags: u32) -> Result<Child> {
    spawn_with(ffmpeg, args, None, Stdio::null(), Stdio::piped(), extra_flags)
}

/// Like [`spawn_piped`], but stdout discarded: for the encoder probes, so that a probe that
/// hangs is killed with the app (the probe's own timeout kills it before that).
pub(crate) fn spawn_probe(ffmpeg: &Path, args: &[String]) -> Result<Child> {
    spawn_with(ffmpeg, args, None, Stdio::null(), Stdio::null(), 0)
}

/// Spawns with no console window, stdout discarded and stderr piped. The process is
/// created suspended, put in the app's kill-on-close job and only then resumed, so ffmpeg
/// never runs outside the job.
fn spawn_hidden(ffmpeg: &Path, args: &[String], cwd: Option<&Path>, stdin: Stdio) -> Result<Child> {
    spawn_with(ffmpeg, args, cwd, stdin, Stdio::null(), 0)
}

fn spawn_with(
    ffmpeg: &Path,
    args: &[String],
    cwd: Option<&Path>,
    stdin: Stdio,
    stdout: Stdio,
    extra_flags: u32,
) -> Result<Child> {
    let mut command = Command::new(ffmpeg);
    command
        .args(args)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0 | CREATE_SUSPENDED.0 | extra_flags);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .spawn()
        .map_err(|e| AppError::Ffmpeg(format!("cannot start {}: {e}", ffmpeg.display())))?;
    assign_to_job(&child);
    if let Err(err) = resume(child.id()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(AppError::Ffmpeg(format!(
            "cannot start {}: {err}",
            ffmpeg.display()
        )));
    }
    Ok(child)
}

/// Resumes the threads of a process created suspended (std's `Child` does not expose the
/// primary thread handle, so the threads are found with a Toolhelp snapshot; a process
/// created suspended has exactly its primary thread). Errors if none was resumed.
fn resume(pid: u32) -> std::io::Result<()> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    let mut resumed = 0;
    // SAFETY: the snapshot and thread handles are closed before returning; `entry` is
    // properly sized; only threads of our own suspended child are resumed.
    unsafe {
        let snapshot =
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).map_err(std::io::Error::from)?;
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == pid {
                if let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID) {
                    if ResumeThread(thread) != u32::MAX {
                        resumed += 1;
                    }
                    let _ = CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    if resumed == 0 {
        return Err(std::io::Error::other(
            "its main thread could not be resumed",
        ));
    }
    Ok(())
}

/// Polls until the child exits or `deadline` passes.
fn wait_until(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            _ => return None,
        }
    }
}

fn keep_tail(pipe: ChildStderr, log: &Mutex<StderrLog>) {
    for line in BufReader::new(pipe)
        .split(b'\n')
        .map_while(std::result::Result::ok)
    {
        let line = String::from_utf8_lossy(&line).trim_end().to_string();
        log.lock().unwrap_or_else(|p| p.into_inner()).push(line);
    }
}

fn describe(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("ffmpeg exited with code {code}"),
        None => "ffmpeg exited".to_string(),
    }
}

// ---- job object ----

/// The app's job object. Its handle is never closed, so the system closes it when the app
/// exits for any reason, which kills every process still in it.
struct Job(HANDLE);

// SAFETY: a job handle may be used from any thread.
unsafe impl Send for Job {}
// SAFETY: as above; AssignProcessToJobObject is thread-safe.
unsafe impl Sync for Job {}

static JOB: OnceLock<Option<Job>> = OnceLock::new();

fn job() -> Option<&'static Job> {
    JOB.get_or_init(create_job).as_ref()
}

fn create_job() -> Option<Job> {
    use windows::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: an unnamed job with default security; `limits` outlives the call and has the
    // size passed.
    unsafe {
        let handle = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
        let set = SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set.is_err() {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            return None;
        }
        Some(Job(handle))
    }
}

/// Puts the (still suspended) child in the job. Not fatal if it fails (the child is still
/// stopped by [`FfmpegChild`]'s drop; only an app crash could then leave it running).
fn assign_to_job(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    if let Some(job) = job() {
        // SAFETY: both handles are valid; the child's handle is owned by `child`.
        let _ = unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) };
    }
}

#[cfg(test)]
pub(crate) fn in_app_job(pid: u32) -> bool {
    use windows::Win32::System::JobObjects::IsProcessInJob;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let Some(job) = job() else { return false };
    // SAFETY: query-only handle to a process this test started, closed before returning.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut result = windows::core::BOOL::default();
        let ok = IsProcessInJob(process, Some(job.0), &mut result).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(process);
        ok && result.as_bool()
    }
}

#[cfg(test)]
pub(crate) fn ffmpeg_exe() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe")
}

/// Whether a process with this id is still running (test helper).
#[cfg(test)]
pub(crate) fn process_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: query-only handle, closed before returning.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(process, &mut code).is_ok();
        let _ = CloseHandle(process);
        ok && code == STILL_ACTIVE.0 as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endless() -> Vec<String> {
        [
            "-hide_banner",
            "-v",
            "error",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "anullsrc",
            "-f",
            "null",
            "-",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    /// The end of the field report's video ffmpeg (an AMD machine), with the encoder's
    /// own error line early on and a few info lines before it.
    fn amf_failure() -> Vec<&'static str> {
        vec![
            "Input #0, lavfi, from 'gfxcapture=hwnd=1:max_framerate=60:capture_cursor=0':",
            "  Stream #0:0: Video: wrapped_avframe, d3d11(pc, gbr/bt709/iec61966-2-1, progressive), 1920x1080",
            "Stream mapping:",
            "  Stream #0:0 -> #0:0 (wrapped_avframe (native) -> h264 (h264_amf))",
            "Press [q] to stop, [?] for help",
            "[h264_amf @ 000001] AMF failed to submit surface: AMF_INVALID_FORMAT",
            "[vost#0:0/h264_amf @ 000002] Error submitting video frame to the encoder",
            "[vost#0:0/h264_amf @ 000002] Task finished with error: Unknown error occurred",
            "[vost#0:0/h264_amf @ 000002] Terminating thread with error: Unknown error occurred",
            "[out#0/segment @ 000003] video:0KiB audio:0KiB subtitle:0KiB other streams:0KiB global headers:0KiB muxing overhead: unknown",
            "[out#0/segment @ 000003] Output file is empty, nothing was encoded",
            "frame=    0 fps=0.0 q=0.0 Lsize=N/A time=N/A bitrate=N/A speed=N/A elapsed=0:00:00.80",
            "Conversion failed!",
        ]
    }

    #[test]
    fn the_summary_keeps_the_first_error_and_encoder_lines_and_the_last_lines() {
        let mut stderr = StderrLog::default();
        for line in amf_failure() {
            stderr.push(line.to_string());
        }
        // Push the encoder's line out of the 20-line tail.
        for i in 0..30 {
            stderr.push(format!("[segment @ 0] info line {i}"));
        }
        let summary = stderr.summary(6);
        assert!(summary.contains("AMF failed to submit surface"), "{summary}");
        assert!(summary.contains("-> h264 (h264_amf)"), "the encoder line: {summary}");
        assert!(summary.contains("info line 29") && !summary.contains("info line 23"), "{summary}");
        let text = stderr.text();
        assert!(text.contains("AMF failed to submit surface") && text.contains("info line 10"), "{text}");
    }

    #[test]
    fn the_summary_is_bounded_and_lines_are_not_repeated() {
        let mut stderr = StderrLog::default();
        for i in 0..200 {
            stderr.push(format!("[h264_nvenc @ 0] error {i}: {}", "x".repeat(1000)));
        }
        let summary = stderr.summary(6);
        assert!(summary.len() <= SUMMARY_CHARS + 3, "{}", summary.len());
        let mut short = StderrLog::default();
        short.push("[vost#0:0/h264_amf] Task finished with error: Unknown error occurred".into());
        let summary = short.summary(6);
        assert_eq!(summary.matches("Task finished").count(), 1, "{summary}");
    }

    #[test]
    fn notable_lines_are_errors_and_lines_naming_an_encoder() {
        for line in [
            "[AMF @ 0] DLL amfrt64.dll failed to open",
            "[vf#0:0 @ 0] Error reinitializing filters!",
            "  Stream #0:0 -> #0:0 (wrapped_avframe (native) -> h264 (h264_qsv))",
            "      encoder         : Lavc63.24.100 h264_nvenc",
        ] {
            assert!(is_notable(line), "{line}");
        }
        for line in [
            "[AMF @ 0] AMF initialisation succeeded via D3D11",
            "[h264_nvenc @ 0] Loaded Nvenc version 13.0",
            "Cannot load nvEncodeAPI64.dll",
            "[vf#0:0 @ 0] filter: vpp_amf",
        ] {
            assert!(is_notable(line), "{line}");
        }
        for line in [
            "Press [q] to stop, [?] for help",
            "  Duration: N/A, start: 0.000000",
            "Stream mapping:",
            // Words and paths that only contain the letters of an encoder's name.
            r"[segment @ 0] Opening 'C:\Users\samfisher\AppData\Local\Temp\v_000001.ts' for writing",
            "  Metadata: title: amfibian qsvtest",
        ] {
            assert!(!is_notable(line), "{line}");
        }
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg"]
    fn encoder_probes_run_in_the_kill_on_close_job() {
        let mut child = spawn_probe(&ffmpeg_exe(), &endless()).unwrap();
        let pid = child.id();
        assert!(in_app_job(pid), "a probe must not outlive the app");
        let _ = child.kill();
        let _ = child.wait();
        assert!(!process_alive(pid));
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg"]
    fn background_runs_get_very_low_io_priority_and_stop_when_cancelled() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;
        // The priority step on its own: a normal child reports normal (2), then very low (0).
        let mut child = spawn_with(&ffmpeg_exe(), &endless(), None, Stdio::null(), Stdio::null(), BELOW_NORMAL_PRIORITY_CLASS.0).unwrap();
        assert_eq!(io_priority(child.id()), Some(2));
        lower_priority(&child);
        assert_eq!(io_priority(child.id()), Some(IO_PRIORITY_VERY_LOW));
        let _ = child.kill();
        let _ = child.wait();
        // A cancelled run returns soon with nothing.
        let cancel = Arc::new(AtomicBool::new(false));
        let raise = cancel.clone();
        let raiser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            raise.store(true, Ordering::SeqCst);
        });
        let begun = Instant::now();
        let out = run_cancellable(&ffmpeg_exe(), &endless(), true, Duration::from_secs(30), &cancel).unwrap();
        raiser.join().unwrap();
        assert!(out.is_none());
        assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
        // A run that finishes returns its stderr.
        let quick: Vec<String> = ["-hide_banner", "-f", "lavfi", "-i", "anullsrc=d=0.1", "-f", "null", "-"]
            .map(String::from)
            .to_vec();
        let out = run_cancellable(&ffmpeg_exe(), &quick, true, Duration::from_secs(30), &AtomicBool::new(false)).unwrap().unwrap();
        assert!(out.status.success(), "{}", out.stderr);
    }

    #[test]
    fn spawning_a_missing_exe_is_an_ffmpeg_error() {
        let result = FfmpegChild::spawn(Path::new(r"C:\no\such\ffmpeg.exe"), &endless());
        assert!(matches!(result, Err(AppError::Ffmpeg(_))));
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg"]
    fn stop_with_q_is_graceful_and_the_child_is_in_the_job() {
        let child = FfmpegChild::spawn(&ffmpeg_exe(), &endless()).unwrap();
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(500));
        assert!(in_app_job(pid), "child not in the kill-on-close job");
        let begun = Instant::now();
        child.stop();
        assert!(
            begun.elapsed() < STOP_GRACE,
            "q did not stop ffmpeg: {:?}",
            begun.elapsed()
        );
        assert!(!process_alive(pid));
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg"]
    fn drop_stops_the_child_even_while_panicking() {
        let pid = Arc::new(Mutex::new(0));
        let seen = pid.clone();
        let result = std::thread::spawn(move || {
            let child = FfmpegChild::spawn(&ffmpeg_exe(), &endless()).unwrap();
            *seen.lock().unwrap() = child.id();
            panic!("boom");
        })
        .join();
        assert!(result.is_err());
        let pid = *pid.lock().unwrap();
        assert!(
            pid != 0 && !process_alive(pid),
            "ffmpeg {pid} outlived the panic"
        );
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg"]
    fn run_kills_on_timeout() {
        let begun = Instant::now();
        let result = run(&ffmpeg_exe(), &endless(), None, Duration::from_millis(500));
        assert!(matches!(result, Err(AppError::Ffmpeg(_))));
        assert!(begun.elapsed() < Duration::from_secs(5));
    }
}
