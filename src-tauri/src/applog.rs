//! The app's log: one text file in the app data folder, capped in size.
//!
//! [`init`] opens `<dir>\overworld.log`. When a line would take the file past
//! [`MAX_LOG_BYTES`], the file becomes `overworld.log.1` (replacing an older one) and a new
//! file is started, so the log never takes more than about twice the cap. Before `init`
//! (and in unit tests) lines go to stderr only. Every line is also written to stderr, which
//! shows in a development console and is discarded in a release build.
//!
//! What is logged: decisions and failures (encoder choice and rejections, recorder and
//! detection events, library and clips-folder problems). Never file contents; paths only
//! of folders and files the user chose or the app owns.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Size at which the log file is rotated.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
pub const LOG_FILE: &str = "overworld.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
}

/// A size-capped log file with one previous generation (`<file>.1`).
pub struct LogFile {
    path: PathBuf,
    cap: u64,
    file: Option<File>,
    size: u64,
}

impl LogFile {
    /// Opens (appending to) `path`, rotating when a line would take it past `cap` bytes.
    pub fn open(path: &Path, cap: u64) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let size = file.metadata().map_or(0, |m| m.len());
        Ok(LogFile {
            path: path.to_path_buf(),
            cap,
            file: Some(file),
            size,
        })
    }

    /// Appends one line (a newline is added). Write failures are ignored: logging must
    /// never break the app. If the file is not open (reopening it after a rotation
    /// failed, e.g. while another program held it), opening it is tried again first, so
    /// logging resumes once that works.
    pub fn write_line(&mut self, line: &str) {
        if self.file.is_none() {
            self.reopen();
        }
        let bytes = line.len() as u64 + 1;
        if self.size > 0 && self.size + bytes > self.cap {
            self.rotate();
        }
        if let Some(file) = self.file.as_mut() {
            if writeln!(file, "{line}").is_ok() {
                self.size += bytes;
            }
        }
    }

    fn rotate(&mut self) {
        self.file = None;
        let mut old = self.path.clone().into_os_string();
        old.push(".1");
        let _ = fs::rename(&self.path, PathBuf::from(old));
        // If the rename failed (file locked), truncating still keeps the size capped.
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)
            .ok();
        self.size = 0;
    }

    /// Opens the file again for appending; on failure it stays closed until the next try.
    fn reopen(&mut self) {
        if let Ok(file) = OpenOptions::new().create(true).append(true).open(&self.path) {
            self.size = file.metadata().map_or(0, |m| m.len());
            self.file = Some(file);
        }
    }
}

/// `2026-12-13 10:15:00.123 [WARN] message`, with line breaks in the message flattened so
/// one entry is one line.
pub fn format_line(timestamp: &str, level: Level, message: &str) -> String {
    let flat = message
        .trim_end()
        .replace("\r\n", " | ")
        .replace(['\n', '\r'], " | ");
    format!("{timestamp} [{}] {flat}", level.label())
}

/// The last `n` non-empty lines of `text`, joined by " | " (for ffmpeg's stderr).
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines[lines.len().saturating_sub(n)..].join(" | ")
}

/// Writes one line to `out` (stderr in the app), ignoring failures: unlike `eprintln!`,
/// which panics when stderr cannot be written, logging must never stop the app.
pub fn write_console_line(out: &mut impl Write, line: &str) {
    let _ = writeln!(out, "{line}");
}

static LOG: OnceLock<Mutex<LogFile>> = OnceLock::new();

/// Starts logging to `<dir>\overworld.log`. Later calls do nothing. On failure lines keep
/// going to stderr only.
pub fn init(dir: &Path) {
    if LOG.get().is_some() {
        return;
    }
    match LogFile::open(&dir.join(LOG_FILE), MAX_LOG_BYTES) {
        Ok(file) => {
            let _ = LOG.set(Mutex::new(file));
        }
        Err(e) => write_console_line(
            &mut std::io::stderr(),
            &format!("cannot open the log file in {}: {e}", dir.display()),
        ),
    }
}

pub fn log(level: Level, message: &str) {
    let timestamp = chrono::Local::now()
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string();
    let line = format_line(&timestamp, level, message);
    write_console_line(&mut std::io::stderr(), &line);
    if let Some(file) = LOG.get() {
        file.lock()
            .unwrap_or_else(|p| p.into_inner())
            .write_line(&line);
    }
}

pub fn info(message: &str) {
    log(Level::Info, message);
}

pub fn warn(message: &str) {
    log(Level::Warn, message);
}

pub fn error(message: &str) {
    log(Level::Error, message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_has_time_level_and_one_line_message() {
        assert_eq!(
            format_line(
                "2026-12-13 10:00:00.000",
                Level::Warn,
                "probe failed\r\nlast line\n"
            ),
            "2026-12-13 10:00:00.000 [WARN] probe failed | last line"
        );
        assert_eq!(
            format_line("t", Level::Info, "encoder chosen"),
            "t [INFO] encoder chosen"
        );
    }

    #[test]
    fn last_lines_keeps_the_tail() {
        assert_eq!(last_lines("a\n\nb\r\nc\n", 2), "b | c");
        assert_eq!(last_lines("", 3), "");
    }

    #[test]
    fn appends_to_an_existing_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overworld.log");
        LogFile::open(&path, 1000).unwrap().write_line("first");
        LogFile::open(&path, 1000).unwrap().write_line("second");
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");
    }

    #[test]
    fn rotates_at_the_cap_keeping_one_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logs").join("overworld.log");
        let mut log = LogFile::open(&path, 100).unwrap();
        for i in 0..50 {
            log.write_line(&format!("line {i:02} of the log"));
        }
        let current = fs::read_to_string(&path).unwrap();
        let previous = fs::read_to_string(dir.path().join("logs").join("overworld.log.1")).unwrap();
        assert!(current.len() <= 100, "{}", current.len());
        assert!(previous.len() <= 100, "{}", previous.len());
        assert!(current.ends_with("line 49 of the log\n"), "{current}");
        assert!(!previous.contains("line 49"));
        // Only the two generations exist.
        assert_eq!(fs::read_dir(dir.path().join("logs")).unwrap().count(), 2);
    }

    /// A stderr that is gone (a release build has no console; a closed pipe).
    struct BrokenStream;

    impl Write for BrokenStream {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the stream is closed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("the stream is closed"))
        }
    }

    #[test]
    fn a_broken_stderr_does_not_panic() {
        write_console_line(&mut BrokenStream, "encoder chosen");
        let mut ok = Vec::new();
        write_console_line(&mut ok, "encoder chosen");
        assert_eq!(ok, b"encoder chosen\n");
    }

    #[test]
    fn a_failed_reopen_is_retried_on_later_writes() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overworld.log");
        let mut log = LogFile::open(&path, 1000).unwrap();
        log.write_line("first");
        // As after a rotation whose reopen failed.
        log.file = None;
        // Another process holds the file exclusively: reopening fails.
        let blocker = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        log.write_line("lost while the file is held");
        drop(blocker);
        log.write_line("second");
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");
    }

    #[test]
    fn a_rotation_whose_reopen_failed_recovers() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overworld.log");
        let mut log = LogFile::open(&path, 30).unwrap();
        log.write_line("a line of twenty-two");
        // Close our handle so the blocker can take the file exclusively, as if the file
        // had been closed for the rotation.
        log.file = None;
        let blocker = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        log.write_line("triggers a rotation that cannot reopen");
        drop(blocker);
        log.write_line("after");
        let current = fs::read_to_string(&path).unwrap();
        assert!(current.ends_with("after\n"), "{current}");
    }

    #[test]
    fn a_line_longer_than_the_cap_is_still_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overworld.log");
        let mut log = LogFile::open(&path, 10).unwrap();
        log.write_line("a line well over ten bytes");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "a line well over ten bytes\n"
        );
    }
}
