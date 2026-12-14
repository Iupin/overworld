//! Takes `ffmpeg.exe` (and nothing else) out of the publisher's zip.
//!
//! The zip holds `<one folder>/bin/ffmpeg.exe` beside ffprobe, ffplay, docs and the licence.
//! Only that one entry is read, and it is written to a path chosen by the caller, never to a
//! path taken from the archive. An archive with any entry whose name is absolute or climbs
//! out of its folder (`..`) is refused as a whole: it was not made by the publisher.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

/// The largest `ffmpeg.exe` accepted (the pinned one is about 138 MB).
pub const MAX_EXE_BYTES: u64 = 300 * 1024 * 1024;

/// Why the archive gave no `ffmpeg.exe`.
#[derive(Debug, PartialEq)]
pub enum ArchiveError {
    /// Not a readable zip.
    NotAZip(String),
    /// An entry with an absolute or escaping name.
    UnsafeEntry(String),
    /// No `<folder>/bin/ffmpeg.exe` (or more than one).
    NoExe,
    /// Larger than the cap (declared or actually read).
    TooLarge(u64),
    /// Reading or writing failed (also a CRC mismatch).
    Io(String),
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ArchiveError::NotAZip(e) => write!(f, "the download is not a readable zip archive ({e})"),
            ArchiveError::UnsafeEntry(name) => {
                write!(f, "the archive contains an unsafe file name ({name}), so it was not used")
            }
            ArchiveError::NoExe => write!(f, "the archive does not contain bin/ffmpeg.exe"),
            ArchiveError::TooLarge(n) => write!(f, "ffmpeg.exe in the archive is too large ({n} bytes)"),
            ArchiveError::Io(e) => write!(f, "ffmpeg.exe could not be extracted: {e}"),
        }
    }
}

/// Whether `name` (an entry name as stored) is `<folder>/bin/ffmpeg.exe` with one plain
/// folder name.
fn is_exe_entry(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    matches!(parts.as_slice(), [root, "bin", exe]
        if exe.eq_ignore_ascii_case("ffmpeg.exe")
            && !root.is_empty()
            && *root != "."
            && *root != ".."
            && !root.contains(['\\', ':']))
}

/// Extracts the archive's `ffmpeg.exe` to `out` (created or replaced). On any error `out`
/// does not exist afterwards.
pub fn extract_ffmpeg(zip_path: &Path, out: &Path, max_bytes: u64) -> Result<u64, ArchiveError> {
    let result = extract_inner(zip_path, out, max_bytes);
    if result.is_err() {
        let _ = fs::remove_file(out);
    }
    result
}

fn extract_inner(zip_path: &Path, out: &Path, max_bytes: u64) -> Result<u64, ArchiveError> {
    let file = File::open(zip_path).map_err(|e| ArchiveError::Io(e.to_string()))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file))
        .map_err(|e| ArchiveError::NotAZip(e.to_string()))?;
    let mut found = None;
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| ArchiveError::NotAZip(e.to_string()))?;
        let name = entry.name().map_err(|e| ArchiveError::NotAZip(e.to_string()))?.into_owned();
        if entry.enclosed_name().is_none() || name.starts_with('/') || name.contains('\\') {
            return Err(ArchiveError::UnsafeEntry(name));
        }
        if !entry.is_dir() && is_exe_entry(&name) {
            if found.is_some() {
                return Err(ArchiveError::NoExe);
            }
            found = Some((i, entry.size()));
        }
    }
    let (index, declared) = found.ok_or(ArchiveError::NoExe)?;
    if declared > max_bytes {
        return Err(ArchiveError::TooLarge(declared));
    }
    let entry = archive.by_index(index).map_err(|e| ArchiveError::NotAZip(e.to_string()))?;
    let mut target = File::create(out).map_err(|e| ArchiveError::Io(e.to_string()))?;
    // One byte more than allowed: a size that lies is caught here.
    let mut limited = entry.take(max_bytes + 1);
    let written = io::copy(&mut limited, &mut target).map_err(|e| ArchiveError::Io(e.to_string()))?;
    if written > max_bytes {
        return Err(ArchiveError::TooLarge(written));
    }
    target.flush().and_then(|()| target.sync_all()).map_err(|e| ArchiveError::Io(e.to_string()))?;
    Ok(written)
}

/// Builds a zip for tests: `(name, contents)` entries, deflated.
#[cfg(test)]
pub fn test_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ffmpeg_exe_is_extracted_to_the_given_path() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        test_zip(&zip, &[
            ("ffmpeg-n9.1-latest-win64-lgpl-9.1/LICENSE.txt", b"lgpl"),
            ("ffmpeg-n9.1-latest-win64-lgpl-9.1/bin/ffprobe.exe", b"probe"),
            ("ffmpeg-n9.1-latest-win64-lgpl-9.1/bin/ffmpeg.exe", b"MZ ffmpeg"),
        ]);
        let out = dir.path().join("ffmpeg.exe.new");
        assert_eq!(extract_ffmpeg(&zip, &out, MAX_EXE_BYTES), Ok(9));
        assert_eq!(fs::read(&out).unwrap(), b"MZ ffmpeg");
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 2, "nothing else written: {names:?}");
    }

    #[test]
    fn a_traversal_or_absolute_entry_refuses_the_whole_archive() {
        let dir = tempfile::tempdir().unwrap();
        for hostile in ["../evil.exe", "root/../../evil.exe", "/abs/evil.exe", "root\\..\\..\\evil.exe"] {
            let zip = dir.path().join("h.zip");
            test_zip(&zip, &[(hostile, b"x"), ("root/bin/ffmpeg.exe", b"MZ")]);
            let out = dir.path().join("out.exe");
            assert!(
                matches!(extract_ffmpeg(&zip, &out, MAX_EXE_BYTES), Err(ArchiveError::UnsafeEntry(_))),
                "{hostile}"
            );
            assert!(!out.exists());
            assert!(!dir.path().parent().unwrap().join("evil.exe").exists());
        }
    }

    #[test]
    fn an_oversized_exe_is_refused_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("big.zip");
        test_zip(&zip, &[("root/bin/ffmpeg.exe", &[0u8; 2048])]);
        let out = dir.path().join("out.exe");
        assert_eq!(extract_ffmpeg(&zip, &out, 1024), Err(ArchiveError::TooLarge(2048)));
        assert!(!out.exists());
    }

    #[test]
    fn a_zip_without_the_exe_or_not_a_zip_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.exe");
        let zip = dir.path().join("none.zip");
        test_zip(&zip, &[("root/bin/ffprobe.exe", b"x"), ("ffmpeg.exe", b"top level"), ("a/b/bin/ffmpeg.exe", b"deep")]);
        assert_eq!(extract_ffmpeg(&zip, &out, MAX_EXE_BYTES), Err(ArchiveError::NoExe));
        let two = dir.path().join("two.zip");
        test_zip(&two, &[("a/bin/ffmpeg.exe", b"1"), ("b/bin/ffmpeg.exe", b"2")]);
        assert_eq!(extract_ffmpeg(&two, &out, MAX_EXE_BYTES), Err(ArchiveError::NoExe));
        let junk = dir.path().join("junk.zip");
        fs::write(&junk, b"<html>not found</html>").unwrap();
        assert!(matches!(extract_ffmpeg(&junk, &out, MAX_EXE_BYTES), Err(ArchiveError::NotAZip(_))));
        assert!(!out.exists());
    }

    #[test]
    fn entry_names() {
        assert!(is_exe_entry("ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1/bin/ffmpeg.exe"));
        assert!(is_exe_entry("x/bin/FFMPEG.EXE"));
        assert!(!is_exe_entry("bin/ffmpeg.exe"));
        assert!(!is_exe_entry("../bin/ffmpeg.exe"));
        assert!(!is_exe_entry("x/bin/ffmpeg.exe/"));
        assert!(!is_exe_entry("C:/bin/ffmpeg.exe"));
    }
}
