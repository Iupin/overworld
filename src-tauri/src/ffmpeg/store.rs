//! FFmpeg's place on disk: `<app data folder>\ffmpeg\ffmpeg.exe` with a sidecar
//! `ffmpeg.json` saying where it came from. Never in the install folder, whose files the
//! update installer replaces.
//!
//! Temporary files (`*.part`, `*.new`, `*.tmp`) live in the same folder, so the final move is
//! a rename on one volume. They are deleted on every failure, on cancel, and at the next start
//! after a crash ([`Store::remove_temps`]).

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The folder under the app data folder.
pub const DIR_NAME: &str = "ffmpeg";
pub const EXE_NAME: &str = "ffmpeg.exe";
pub const SIDECAR_NAME: &str = "ffmpeg.json";
/// The archive being downloaded.
pub const PART_NAME: &str = "download.zip.part";
/// The extracted exe before its check and move.
pub const NEW_NAME: &str = "ffmpeg.exe.new";
/// Marker: the existing-install dialog was shown once.
pub const OFFERED_NAME: &str = "offered";

/// Where an `ffmpeg.exe` came from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Downloaded by Overworld into its data folder.
    Managed,
    /// A file the user picked, used where it is.
    Custom,
}

/// The sidecar beside the managed exe (also describes a custom file in memory).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Sidecar {
    pub kind: Kind,
    /// The address it was downloaded from (`None` for a custom file).
    pub source_url: Option<String>,
    /// `ffmpeg -version`.
    pub version: String,
    /// Of the exe, lowercase hex.
    pub sha256: Option<String>,
    /// RFC 3339.
    pub date: String,
    /// The pinned build Overworld was tested with (false for the fallback and custom files).
    pub tested: bool,
}

#[derive(Debug, Clone)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn under(data_dir: &Path) -> Self {
        Store { dir: data_dir.join(DIR_NAME) }
    }
    pub fn exe(&self) -> PathBuf {
        self.dir.join(EXE_NAME)
    }
    pub fn sidecar_path(&self) -> PathBuf {
        self.dir.join(SIDECAR_NAME)
    }
    pub fn part(&self) -> PathBuf {
        self.dir.join(PART_NAME)
    }
    pub fn new_exe(&self) -> PathBuf {
        self.dir.join(NEW_NAME)
    }
    pub fn offered_marker(&self) -> PathBuf {
        self.dir.join(OFFERED_NAME)
    }

    pub fn ensure_dir(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)
    }

    /// The managed exe's sidecar, if both exist and the sidecar reads.
    pub fn load_sidecar(&self) -> Option<Sidecar> {
        if !self.exe().is_file() {
            return None;
        }
        serde_json::from_slice(&fs::read(self.sidecar_path()).ok()?).ok()
    }

    /// Writes the sidecar (temporary file, flushed, then renamed).
    pub fn save_sidecar(&self, sidecar: &Sidecar) -> io::Result<()> {
        let tmp = self.dir.join(format!("{SIDECAR_NAME}.tmp"));
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(sidecar).map_err(io::Error::other)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, self.sidecar_path()).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }

    /// Deletes every temporary file of a download (`*.part`, `*.new`, `*.tmp`); returns how
    /// many. At start-up this clears what a crash left.
    pub fn remove_temps(&self) -> usize {
        let Ok(entries) = fs::read_dir(&self.dir) else { return 0 };
        entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| ["part", "new", "tmp"].contains(&e.to_ascii_lowercase().as_str()))
            })
            .filter(|p| fs::remove_file(p).is_ok())
            .count()
    }

    /// Puts the checked `new_exe` in place of the managed exe and writes its sidecar. The
    /// rename replaces the old exe in one step; it fails (changing nothing) while the old exe
    /// is running. The sidecar is written after: a crash in between leaves an exe without a
    /// matching sidecar, which the next start checks again like any other.
    pub fn install(&self, sidecar: &Sidecar) -> io::Result<()> {
        fs::rename(self.new_exe(), self.exe())?;
        self.save_sidecar(sidecar)
    }

    /// Removes the managed exe and its sidecar ("remove FFmpeg" is done by deleting the
    /// folder; this is for a failed start-up check of a managed file).
    pub fn remove_managed(&self) -> io::Result<()> {
        let _ = fs::remove_file(self.sidecar_path());
        match fs::remove_file(self.exe()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// The SHA-256 of a file, lowercase hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `actual` is `expected` (both hex; case ignored).
pub fn hash_matches(actual: &str, expected: &str) -> bool {
    !expected.is_empty() && actual.eq_ignore_ascii_case(expected)
}

/// Free bytes for the current user on the volume of `dir` (`None` if unknown).
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0u64;
    // SAFETY: `wide` is a NUL-terminated path; the out pointer is a valid u64.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut available), None, None) }.ok()?;
    Some(available)
}

/// How much free space a download needs: the archive, the extracted exe, and a margin.
pub fn space_needed(zip_bytes: u64) -> u64 {
    zip_bytes + super::archive::MAX_EXE_BYTES / 2 + 64 * 1024 * 1024
}

/// The plain message when `free` is less than `needed`.
pub fn space_message(free: u64, needed: u64) -> Option<String> {
    (free < needed).then(|| {
        format!(
            "Not enough free disk space for FFmpeg: about {} MB is needed on the drive of Overworld's \
             data folder and {} MB is free. Free up some space and press Retry.",
            needed.div_ceil(1_000_000),
            free / 1_000_000
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sidecar() -> Sidecar {
        Sidecar {
            kind: Kind::Managed,
            source_url: Some("https://github.com/x.zip".into()),
            version: "n9.1".into(),
            sha256: Some("ab".into()),
            date: "2026-12-14T10:00:00Z".into(),
            tested: true,
        }
    }

    #[test]
    fn the_folder_is_under_the_data_folder() {
        let s = Store::under(Path::new(r"C:\Data"));
        assert_eq!(s.exe(), PathBuf::from(r"C:\Data\ffmpeg\ffmpeg.exe"));
        assert_eq!(s.sidecar_path(), PathBuf::from(r"C:\Data\ffmpeg\ffmpeg.json"));
        assert_eq!(s.part(), PathBuf::from(r"C:\Data\ffmpeg\download.zip.part"));
    }

    #[test]
    fn the_sidecar_round_trips_and_needs_the_exe() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::under(dir.path());
        s.ensure_dir().unwrap();
        s.save_sidecar(&sidecar()).unwrap();
        assert_eq!(s.load_sidecar(), None, "no exe: no sidecar");
        fs::write(s.exe(), b"MZ").unwrap();
        assert_eq!(s.load_sidecar(), Some(sidecar()));
        let text = fs::read_to_string(s.sidecar_path()).unwrap();
        for key in ["\"kind\": \"managed\"", "sourceUrl", "version", "sha256", "date", "tested"] {
            assert!(text.contains(key), "{key} in {text}");
        }
        fs::write(s.sidecar_path(), b"{broken").unwrap();
        assert_eq!(s.load_sidecar(), None);
    }

    #[test]
    fn temporary_files_are_removed_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::under(dir.path());
        s.ensure_dir().unwrap();
        for name in [PART_NAME, NEW_NAME, "ffmpeg.json.tmp", EXE_NAME, SIDECAR_NAME, OFFERED_NAME] {
            fs::write(s.dir.join(name), b"x").unwrap();
        }
        assert_eq!(s.remove_temps(), 3);
        let mut left: Vec<_> = fs::read_dir(&s.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, [EXE_NAME, SIDECAR_NAME, OFFERED_NAME]);
        assert_eq!(Store::under(&dir.path().join("none")).remove_temps(), 0);
    }

    #[test]
    fn install_replaces_the_exe_in_one_rename_and_writes_the_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::under(dir.path());
        s.ensure_dir().unwrap();
        fs::write(s.exe(), b"old").unwrap();
        fs::write(s.new_exe(), b"new").unwrap();
        s.install(&sidecar()).unwrap();
        assert_eq!(fs::read(s.exe()).unwrap(), b"new");
        assert!(!s.new_exe().exists());
        assert_eq!(s.load_sidecar(), Some(sidecar()));
        // Nothing to install: fails, the exe stays.
        assert!(s.install(&sidecar()).is_err());
        assert_eq!(fs::read(s.exe()).unwrap(), b"new");
    }

    #[test]
    fn hashes() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a");
        fs::write(&f, b"abc").unwrap();
        let h = sha256_file(&f).unwrap();
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(hash_matches(&h, &h.to_uppercase()));
        assert!(!hash_matches(&h, "ba7816bf"));
        assert!(!hash_matches(&h, ""));
    }

    #[test]
    fn disk_space() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_space(dir.path()).is_some_and(|n| n > 0));
        assert!(space_needed(178_485_182) > 178_485_182 + 100_000_000);
        assert_eq!(space_message(10, 5), None);
        let m = space_message(50_000_000, 400_000_000).unwrap();
        assert!(m.contains("400 MB") && m.contains("50 MB is free"), "{m}");
    }
}
