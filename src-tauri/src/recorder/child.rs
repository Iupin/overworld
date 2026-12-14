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
const POLL: Duration = Duration::from_millis(20);

/// A long-running capture process (video or audio).
pub struct FfmpegChild {
    child: Option<Child>,
    started: Instant,
    stderr: Arc<Mutex<VecDeque<String>>>,
}

impl FfmpegChild {
    /// Starts `ffmpeg args` with stdin piped (for `q`), stdout discarded and stderr kept.
    pub fn spawn(ffmpeg: &Path, args: &[String]) -> Result<FfmpegChild> {
        let mut child = spawn_hidden(ffmpeg, args, None, Stdio::piped())?;
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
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
        let lines = self.stderr.lock().unwrap_or_else(|p| p.into_inner());
        lines.iter().cloned().collect::<Vec<_>>().join("\n")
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

/// Like the processes of [`run`] (no console window, in the app's kill-on-close job), but
/// with stdout and stderr both piped, stdin closed, and `extra_flags` added to the creation
/// flags (e.g. a below-normal priority class). The caller owns the child and must reap it.
/// For the editor's long runs, which read `-progress` from stdout.
pub(crate) fn spawn_piped(ffmpeg: &Path, args: &[String], extra_flags: u32) -> Result<Child> {
    spawn_with(ffmpeg, args, None, Stdio::null(), Stdio::piped(), extra_flags)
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

fn keep_tail(pipe: ChildStderr, tail: &Mutex<VecDeque<String>>) {
    for line in BufReader::new(pipe)
        .split(b'\n')
        .map_while(std::result::Result::ok)
    {
        let line = String::from_utf8_lossy(&line).trim_end().to_string();
        let mut lines = tail.lock().unwrap_or_else(|p| p.into_inner());
        if lines.len() == STDERR_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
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
