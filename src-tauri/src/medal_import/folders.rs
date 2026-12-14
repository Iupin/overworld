//! Whether Medal's folder and Overworld's clips folder overlap, however either is spelled:
//! forward slashes, a trailing separator, `\\?\`, `..`, 8.3 short names, junctions, links,
//! `subst` and mapped drives. Both are resolved to their final path and compared component by
//! component (ignoring case); as a backstop, each folder's identity (volume serial number and
//! file id) is looked for among the other's ancestors. A file id of 0 (some network shares)
//! is not an identity, so there only the paths decide.

use std::path::{Component, Path, PathBuf, Prefix};

/// The folder as Windows finally names it (links and drive aliases resolved), without the
/// `\\?\` prefix; for a folder that does not exist, its absolute path with `.` and `..`
/// resolved.
pub fn resolve(path: &Path) -> PathBuf {
    let full = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for c in full.components() {
        match c {
            Component::Prefix(p) => out.push(plain_prefix(p.kind(), p.as_os_str())),
            Component::RootDir => out.push("\\"),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(n) => out.push(n),
        }
    }
    out
}

/// `C:` for `\\?\C:`, `\\server\share` for `\\?\UNC\server\share`.
fn plain_prefix(kind: Prefix, raw: &std::ffi::OsStr) -> PathBuf {
    match kind {
        Prefix::VerbatimDisk(d) | Prefix::Disk(d) => PathBuf::from(format!("{}:", d as char)),
        Prefix::VerbatimUNC(server, share) | Prefix::UNC(server, share) => {
            let mut p = PathBuf::from(r"\\");
            p.push(server);
            p.push(share);
            p
        }
        _ => PathBuf::from(raw),
    }
}

/// The parts of a resolved path, lowercased (the prefix as one part).
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter(|c| !matches!(c, Component::RootDir))
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// Whether `inner` is `outer` or inside it, by name.
fn within(inner: &Path, outer: &Path) -> bool {
    let (i, o) = (parts(inner), parts(outer));
    o.len() <= i.len() && i[..o.len()] == o[..]
}

/// A folder's identity as Windows reports it: volume serial number and file id. Opened with
/// no access rights, only to ask (no data is read; every kind of sharing allowed).
fn raw_identity(dir: &Path) -> Option<(u32, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS};
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(dir)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is valid while `file` lives; `info` is a valid out-pointer.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    Some((info.dwVolumeSerialNumber, (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)))
}

/// An identity that can tell folders apart. Some network shares and redirectors give every
/// folder the file id 0 (or all ones, "no id"), so two unrelated folders there would look the
/// same: such an id counts as unknown, and only the resolved paths decide.
fn known(id: (u32, u64)) -> Option<(u32, u64)> {
    (id.1 != 0 && id.1 != u64::MAX).then_some(id)
}

/// Whether `inner` is `outer` or inside it by identity: `outer`'s id among the ancestors of
/// `inner`'s resolved path (itself included). Only folders that exist and have a known id
/// can be compared. `raw` asks Windows for an identity ([`raw_identity`]).
fn within_by_identity_with(inner: &Path, outer: &Path, raw: impl Fn(&Path) -> Option<(u32, u64)>) -> bool {
    let id = |p: &Path| raw(p).and_then(known);
    let Some(target) = id(outer) else { return false };
    resolve(inner).ancestors().filter_map(id).any(|i| i == target)
}

#[cfg(test)]
fn within_by_identity(inner: &Path, outer: &Path) -> bool {
    within_by_identity_with(inner, outer, raw_identity)
}

/// Whether the two folders are the same, or one is inside the other.
pub fn overlap(a: &Path, b: &Path) -> bool {
    overlap_with(a, b, raw_identity)
}

fn overlap_with(a: &Path, b: &Path, raw: impl Fn(&Path) -> Option<(u32, u64)> + Copy) -> bool {
    let (ra, rb) = (resolve(a), resolve(b));
    within(&ra, &rb) || within(&rb, &ra) || within_by_identity_with(a, b, raw) || within_by_identity_with(b, a, raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    struct Dirs {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        medal: PathBuf,
        clips: PathBuf,
    }

    fn dirs() -> Dirs {
        let tmp = tempfile::tempdir().unwrap();
        // Resolved, so the spellings below start from Windows' own name for it.
        let root = resolve(tmp.path());
        let medal = root.join("Medal Capture");
        let clips = root.join("Overworld Clips");
        fs::create_dir_all(medal.join("Clips")).unwrap();
        fs::create_dir_all(&clips).unwrap();
        Dirs { _tmp: tmp, root, medal, clips }
    }

    #[test]
    fn a_zero_or_unavailable_file_id_is_unknown_so_only_the_paths_decide() {
        assert_eq!(known((7, 0)), None);
        assert_eq!(known((7, u64::MAX)), None);
        assert_eq!(known((7, 42)), Some((7, 42)));
        let d = dirs();
        // A network share whose server gives every folder the file id 0.
        let zero = |_: &Path| Some((7u32, 0u64));
        assert!(!overlap_with(&d.medal, &d.clips, zero), "unrelated folders on such a share are not refused");
        assert!(overlap_with(&d.medal.join("Clips"), &d.medal, zero), "the paths still decide");
        // What the zero would have meant if it were taken as a real id.
        assert!(within_by_identity_with(&d.clips, &d.medal, |_| Some((7u32, 42u64))));
    }

    fn text(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn separate_folders_do_not_overlap_and_a_shared_name_start_is_not_overlap() {
        let d = dirs();
        assert!(!overlap(&d.medal, &d.clips));
        let similar = d.root.join("Medal Capture Old");
        fs::create_dir_all(&similar).unwrap();
        assert!(!overlap(&d.medal, &similar));
    }

    #[test]
    fn the_same_folder_or_one_inside_the_other_overlap() {
        let d = dirs();
        assert!(overlap(&d.medal, &d.medal));
        assert!(overlap(&d.medal.join("Clips"), &d.medal));
        assert!(overlap(&d.medal, &d.medal.join("Clips")));
        // A clips folder that does not exist yet, inside Medal's.
        assert!(overlap(&d.medal, &d.medal.join("Not yet").join("Overworld")));
    }

    #[test]
    fn other_spellings_of_the_same_folder_overlap() {
        let d = dirs();
        let slashes = PathBuf::from(text(&d.medal).replace('\\', "/"));
        let trailing = PathBuf::from(format!("{}\\", text(&d.medal)));
        let upper = PathBuf::from(text(&d.medal).to_uppercase());
        let verbatim = PathBuf::from(format!(r"\\?\{}", text(&d.medal)));
        let dots = d.clips.join("..").join("Medal Capture").join(".");
        for spelling in [&slashes, &trailing, &upper, &verbatim, &dots] {
            assert!(overlap(spelling, &d.medal), "{}", spelling.display());
            assert!(overlap(&d.medal.join("Clips"), spelling), "{}", spelling.display());
            assert!(!overlap(spelling, &d.clips), "{}", spelling.display());
        }
    }

    #[test]
    fn a_short_8_3_name_overlaps() {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::GetShortPathNameW;
        let d = dirs();
        let long = HSTRING::from(d.medal.as_os_str());
        let mut buf = vec![0u16; 1024];
        // SAFETY: `long` is NUL-terminated; `buf` is writable for its length.
        let n = unsafe { GetShortPathNameW(&long, Some(&mut buf)) } as usize;
        assert!(n > 0 && n < buf.len());
        let short = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        if short == d.medal {
            eprintln!("8.3 names are off on this volume; the short spelling is the long one");
        }
        assert!(overlap(&short, &d.medal));
        assert!(overlap(&d.medal.join("Clips"), &short));
    }

    #[test]
    fn a_junction_to_the_folder_overlaps_by_name_and_by_identity() {
        let d = dirs();
        let link = d.root.join("Link to Medal");
        let made = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&d.medal).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        // The clips folder set inside Medal's folder through the junction.
        let clips_through_link = link.join("Clips").join("Overworld");
        fs::create_dir_all(&clips_through_link).unwrap();
        assert!(overlap(&d.medal, &clips_through_link));
        assert!(overlap(&link, &d.medal.join("Clips")));
        // The backstop alone sees it too.
        assert!(within_by_identity(&clips_through_link, &d.medal));
        assert!(within_by_identity(&d.medal.join("Clips"), &link));
        assert!(!within_by_identity(&d.clips, &d.medal));
        fs::remove_dir(clips_through_link).unwrap();
        // Removes the junction only (not what it points to).
        fs::remove_dir(&link).unwrap();
        assert!(d.medal.join("Clips").is_dir());
    }
}
