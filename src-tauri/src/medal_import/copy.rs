//! Reading Medal's files without ever changing them, and copying a clip into the library.
//!
//! Every file under Medal's folders is opened through [`open_read_only`] and nothing else:
//! read access only (no create, truncate, append or write), shared for reading, writing and
//! deleting so Medal keeps working (it may even delete a file mid-copy), and never given new
//! attributes or times. Only files in Overworld's clips folder are created, renamed or removed.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_SEQUENTIAL_SCAN, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

/// Bytes read per step; cancelling takes effect between steps.
const CHUNK: usize = 4 * 1024 * 1024;

/// Opens a file of Medal's for reading only, sharing it fully with other programs.
pub fn open_read_only(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN.0)
        .open(path)
}

/// The whole of a (small) file of Medal's, read through [`open_read_only`].
/// The whole file (read-only, shared), refused when it is larger than `limit` bytes.
pub fn read_all(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_read_only(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("larger than {limit} bytes")));
    }
    Ok(bytes)
}

/// Why a copy did not finish.
#[derive(Debug)]
pub enum CopyError {
    /// The user cancelled.
    Cancelled,
    /// The source is in use by its writer (sharing violation) or changed while it was copied
    /// (Medal is still writing it): skipped, try again later.
    InUse,
    /// The source could not be opened or read for another reason (gone, a read error); the text
    /// says why.
    Source(String),
    /// Writing the copy failed (disk full, folder gone).
    Destination(String),
}

/// A temporary file in the clips folder that is deleted unless it is kept.
#[derive(Debug)]
pub struct TempCopy {
    path: Option<PathBuf>,
}

impl TempCopy {
    pub fn path(&self) -> &Path {
        self.path.as_deref().unwrap_or(Path::new(""))
    }

    /// The file is no longer temporary (it was renamed into place).
    pub fn keep(mut self) {
        self.path = None;
    }
}

impl Drop for TempCopy {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Copies `source` to the new file `temp` (which must not exist), calling `progress` with the
/// bytes copied so far and checking `cancelled` between chunks. The copy must end up exactly
/// `expected` bytes long, and the source must not have changed meanwhile; the copy gets the
/// source's modified time. On any failure or cancel nothing is left at `temp`.
pub fn copy_to_temp(
    source: &Path,
    temp: PathBuf,
    expected: u64,
    cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(u64),
) -> Result<TempCopy, CopyError> {
    let mut input = open_read_only(source).map_err(|e| source_error(&e, "it cannot be opened"))?;
    let before = input.metadata().map_err(|e| source_error(&e, "its details cannot be read"))?;
    let modified = before.modified().ok();
    if before.len() != expected {
        return Err(CopyError::InUse);
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| CopyError::Destination(e.to_string()))?;
    let copy = TempCopy { path: Some(temp) };

    let mut buffer = vec![0u8; CHUNK];
    let mut copied = 0u64;
    loop {
        if cancelled() {
            return Err(CopyError::Cancelled);
        }
        let read = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(source_error(&e, "a read failed")),
        };
        output.write_all(&buffer[..read]).map_err(|e| CopyError::Destination(e.to_string()))?;
        copied += read as u64;
        progress(copied);
    }
    output.sync_all().map_err(|e| CopyError::Destination(e.to_string()))?;
    let after = input.metadata().map_err(|e| source_error(&e, "its details cannot be read"))?;
    if copied != expected || after.len() != expected || after.modified().ok() != modified {
        return Err(CopyError::InUse);
    }
    let written = output.metadata().map_err(|e| CopyError::Destination(e.to_string()))?.len();
    if written != expected {
        return Err(CopyError::Destination(format!("the copy has {written} of {expected} bytes")));
    }
    if let Some(time) = modified {
        // Only the copy's time is set (a later rescan dates the file by it).
        output.set_modified(time).map_err(|e| CopyError::Destination(e.to_string()))?;
    }
    drop(input);
    Ok(copy)
}

/// A source-side error: a sharing or lock violation (Medal writing the file) is "in use",
/// anything else keeps what happened.
fn source_error(e: &io::Error, what: &str) -> CopyError {
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
    if matches!(e.raw_os_error(), Some(32 | 33)) {
        return CopyError::InUse;
    }
    let detail = match e.kind() {
        io::ErrorKind::NotFound => "the file is gone".to_string(),
        io::ErrorKind::PermissionDenied => "access is denied".to_string(),
        _ => e.to_string(),
    };
    CopyError::Source(format!("{what}: {detail}"))
}

/// Renames `from` to `to` only if nothing is at `to` (never replaces a file).
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    // SAFETY: both arguments are valid NUL-terminated wide strings for the duration of the call.
    unsafe { MoveFileExW(&HSTRING::from(from.as_os_str()), &HSTRING::from(to.as_os_str()), MOVE_FILE_FLAGS(0)) }
        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
}

/// The file's modified time in Unix seconds (0 if unknown).
pub fn unix_seconds(time: Option<SystemTime>) -> i64 {
    time.map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_copy_is_complete_has_the_source_time_and_leaves_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src").join("a.mp4");
        let bytes: Vec<u8> = (0..(CHUNK + 123)).map(|i| (i % 251) as u8).collect();
        write(&src, &bytes);
        let src_time = fs::metadata(&src).unwrap().modified().unwrap();
        let temp = dir.path().join("dest.tmp");
        let mut seen = Vec::new();
        let copy = copy_to_temp(&src, temp.clone(), bytes.len() as u64, &|| false, &mut |n| seen.push(n)).unwrap();
        assert_eq!(fs::read(copy.path()).unwrap(), bytes);
        assert_eq!(fs::metadata(&temp).unwrap().modified().unwrap(), src_time);
        assert_eq!(seen, [CHUNK as u64, bytes.len() as u64]);
        copy.keep();
        assert!(temp.exists());
        assert_eq!(fs::read(&src).unwrap(), bytes);
    }

    #[test]
    fn a_cancel_mid_file_leaves_no_copy() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.mp4");
        write(&src, &vec![7u8; CHUNK * 2 + 1]);
        let temp = dir.path().join("dest.tmp");
        let chunks = Cell::new(0);
        let result = copy_to_temp(&src, temp.clone(), (CHUNK * 2 + 1) as u64, &|| chunks.get() >= 1, &mut |_| {
            chunks.set(chunks.get() + 1)
        });
        assert!(matches!(result, Err(CopyError::Cancelled)));
        assert!(!temp.exists());
    }

    #[test]
    fn a_size_that_does_not_match_is_refused_without_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.mp4");
        write(&src, b"12345");
        let temp = dir.path().join("dest.tmp");
        assert!(matches!(copy_to_temp(&src, temp.clone(), 6, &|| false, &mut |_| {}), Err(CopyError::InUse)));
        assert!(!temp.exists());
    }

    #[test]
    fn a_source_growing_during_the_copy_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.mp4");
        write(&src, &vec![1u8; CHUNK + 10]);
        let temp = dir.path().join("dest.tmp");
        let mut once = false;
        let result = copy_to_temp(&src, temp.clone(), (CHUNK + 10) as u64, &|| false, &mut |_| {
            if !once {
                once = true;
                // "Medal" appends to the file while it is being copied (sharing allows it).
                let mut f = OpenOptions::new().append(true).open(&src).unwrap();
                f.write_all(b"more").unwrap();
            }
        });
        assert!(matches!(result, Err(CopyError::InUse)), "{result:?}");
        assert!(!temp.exists());
    }

    #[test]
    fn a_source_that_is_gone_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join("dest.tmp");
        match copy_to_temp(&dir.path().join("none.mp4"), temp.clone(), 5, &|| false, &mut |_| {}) {
            Err(CopyError::Source(why)) => assert_eq!(why, "it cannot be opened: the file is gone"),
            other => panic!("{other:?}"),
        }
        assert!(!temp.exists());
    }

    #[test]
    fn a_source_open_for_reading_can_still_be_renamed_and_deleted_by_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.mp4");
        write(&src, b"video");
        let held = open_read_only(&src).unwrap();
        let moved = dir.path().join("b.mp4");
        fs::rename(&src, &moved).unwrap();
        fs::remove_file(&moved).unwrap();
        drop(held);
    }

    #[test]
    fn a_file_locked_by_its_writer_cannot_be_copied_and_nothing_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.mp4");
        write(&src, b"video");
        // Another program writing it without sharing.
        let _lock = OpenOptions::new().write(true).share_mode(0).open(&src).unwrap();
        let temp = dir.path().join("dest.tmp");
        assert!(matches!(copy_to_temp(&src, temp.clone(), 5, &|| false, &mut |_| {}), Err(CopyError::InUse)));
        assert!(!temp.exists());
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)] // Windows: clears the read-only attribute
    fn a_read_only_source_copies() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.mp4");
        write(&src, b"video");
        let mut perms = fs::metadata(&src).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&src, perms.clone()).unwrap();
        let copy = copy_to_temp(&src, dir.path().join("dest.tmp"), 5, &|| false, &mut |_| {}).unwrap();
        assert_eq!(fs::read(copy.path()).unwrap(), b"video");
        perms.set_readonly(false);
        fs::set_permissions(&src, perms).unwrap();
    }

    #[test]
    fn rename_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, b"new").unwrap();
        fs::write(&b, b"old").unwrap();
        assert!(rename_no_replace(&a, &b).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"old");
        let c = dir.path().join("c");
        rename_no_replace(&a, &c).unwrap();
        assert_eq!(fs::read(&c).unwrap(), b"new");
        assert!(!a.exists());
    }
}
