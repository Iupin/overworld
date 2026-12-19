//! Clip folder and file naming.

use std::path::{Path, PathBuf};

/// Longest file name (in chars) `sanitize_file_name` produces.
const MAX_NAME_CHARS: usize = 120;

/// Used when a name sanitises to nothing.
const FALLBACK_NAME: &str = "Clip";

/// A screenshot's name when the one it was given sanitises to nothing.
pub const SCREENSHOT_FALLBACK_NAME: &str = "Screenshot";

/// Device names Windows reserves regardless of extension.
const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Makes `raw` safe to use as a Windows file or folder name.
///
/// Forbidden characters (`< > : " / \ | ? *`) and control characters become spaces,
/// whitespace runs collapse to one space, spaces and dots are trimmed from both ends, a
/// reserved device name gets `_` appended to its base name, the result is cut to 120 chars,
/// and an empty result becomes `Clip`. Non-ASCII letters and symbols such as `™` are kept.
pub fn sanitize_file_name(raw: &str) -> String {
    sanitize_file_name_or(raw, FALLBACK_NAME)
}

/// [`sanitize_file_name`], with `fallback` for a name that sanitises to nothing (e.g.
/// `Screenshot` for a screenshot).
pub fn sanitize_file_name_or(raw: &str, fallback: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| if is_forbidden(c) { ' ' } else { c })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut name = trim_spaces_and_dots(&collapsed).to_string();

    // Windows treats `CON`, `con.txt` and `CON .txt` alike, so test the part before the
    // first dot and put the `_` there, keeping any extension intact.
    let base_len = name.find('.').unwrap_or(name.len());
    let base = name[..base_len].trim_end();
    if RESERVED_NAMES.iter().any(|r| r.eq_ignore_ascii_case(base)) {
        name.insert(base.len(), '_');
    }

    if let Some((cut, _)) = name.char_indices().nth(MAX_NAME_CHARS) {
        name.truncate(cut);
        // A cut can expose a trailing space or dot, which Windows strips or rejects.
        name.truncate(trim_spaces_and_dots(&name).len());
    }

    if name.is_empty() {
        fallback.to_string()
    } else {
        name
    }
}

fn is_forbidden(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
}

fn trim_spaces_and_dots(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '.')
}

/// Returns `dir\stem.ext`, or the first free `dir\stem (n).ext` for n = 2, 3, ...
/// `ext` may be given with or without its leading dot.
pub fn unique_path(dir: &Path, stem: &str, ext: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let ext = ext.trim_start_matches('.');
    let first = dir.join(format!("{stem}.{ext}"));
    if !exists(&first) {
        return first;
    }
    (2u64..)
        .map(|n| dir.join(format!("{stem} ({n}).{ext}")))
        .find(|p| !exists(p))
        .unwrap_or(first) // unreachable: the counter is unbounded
}

/// `"<sanitized game> YYYY-MM-DD HH-mm-ss"` for a clip saved at local time `local`.
pub fn clip_file_stem(game_name: &str, local: chrono::NaiveDateTime) -> String {
    format!(
        "{} {}",
        sanitize_file_name(game_name),
        local.format("%Y-%m-%d %H-%M-%S")
    )
}

/// Kinds of temporary file the app writes beside clips: a clip being joined in the game's
/// folder and a re-mixed clip beside the original (`recorder/save.rs`), an edited clip
/// being exported beside its source (`editor/export.rs`), a trimmed clip beside the
/// original (`trim.rs`), a clip being copied in by an import (`medal_import`), and a clip
/// whose mix is being normalised (`loudness::job`).
pub const RECORDER_TEMP_KINDS: [&str; 6] = ["clip", "remix", "edit", "trim", "import", "loudness"];

/// The recorder's temporary file name: `.overworld-<kind>-<pid>-<n>.tmp.mp4`.
pub fn recorder_temp_name(kind: &str, pid: u32, n: u64) -> String {
    format!(".overworld-{kind}-{pid}-{n}.tmp.mp4")
}

/// The process id in a recorder temporary file name (see [`recorder_temp_name`]), compared
/// case-insensitively; `None` for any other name.
fn recorder_temp_pid(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let rest = name.strip_prefix(".overworld-")?.strip_suffix(".tmp.mp4")?;
    let (kind, numbers) = rest.split_once('-')?;
    if !RECORDER_TEMP_KINDS.contains(&kind) {
        return None;
    }
    let (pid, n) = numbers.split_once('-')?;
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(pid) || !all_digits(n) {
        return None;
    }
    pid.parse().ok()
}

/// Whether `path` is one of the recorder's temporary files (a clip or remix being written),
/// which is never a clip of its own.
pub fn is_recorder_temp(path: &Path) -> bool {
    recorder_temp_pid(path).is_some()
}

/// Deletes recorder temporary files left in the game folders (first-level subfolders) of
/// `clips_dir` by an earlier run, e.g. after a crash. Files of this process (`own_pid`) are
/// kept, and a file still open elsewhere cannot be deleted and is left. Returns how many
/// were deleted. Best effort: unreadable folders are skipped.
pub fn remove_stale_recorder_temps(clips_dir: &Path, own_pid: u32) -> usize {
    let mut removed = 0;
    let folders = std::fs::read_dir(clips_dir).into_iter().flatten().flatten();
    for folder in folders.map(|e| e.path()).filter(|p| p.is_dir()) {
        let files = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        for path in files.map(|e| e.path()) {
            let stale = recorder_temp_pid(&path).is_some_and(|pid| pid != own_pid);
            if stale && path.is_file() && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn recorder_temp_names_are_recognised_exactly() {
        let dir = Path::new(r"C:\Clips\Hades");
        assert_eq!(
            recorder_temp_name("clip", 12, 3),
            ".overworld-clip-12-3.tmp.mp4"
        );
        for name in [
            ".overworld-clip-12-3.tmp.mp4",
            ".overworld-remix-4242-0.tmp.mp4",
            ".overworld-edit-77-2.tmp.mp4",
            ".overworld-trim-77-3.tmp.mp4",
            ".overworld-import-77-4.tmp.mp4",
            ".Overworld-Clip-1-1.TMP.MP4",
        ] {
            assert!(is_recorder_temp(&dir.join(name)), "{name}");
        }
        for name in [
            "Hades 2026-12-13 10-00-00.mp4",
            ".overworld-clip-12-3.mp4",
            ".overworld-other-12-3.tmp.mp4",
            ".overworld-clip-x-3.tmp.mp4",
            ".overworld-clip-12-.tmp.mp4",
            ".overworld-clip-12-3-4.tmp.mp4",
            "overworld-clip-12-3.tmp.mp4",
            ".overworld-write-test-12-99",
        ] {
            assert!(!is_recorder_temp(&dir.join(name)), "{name}");
        }
    }

    #[test]
    fn stale_recorder_temps_are_deleted_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Hades");
        std::fs::create_dir_all(game.join("deeper")).unwrap();
        let write = |p: PathBuf| {
            std::fs::write(&p, b"x").unwrap();
            p
        };
        let stale_clip = write(game.join(recorder_temp_name("clip", 111, 0)));
        let stale_remix = write(game.join(recorder_temp_name("remix", 222, 5)));
        let stale_edit = write(game.join(recorder_temp_name("edit", 333, 7)));
        let own = write(game.join(recorder_temp_name("clip", 999, 1)));
        let clip = write(game.join("Hades 2026-12-13 10-00-00.mp4"));
        let lookalike = write(game.join(".overworld-notes.tmp.mp4"));
        let top = write(dir.path().join(recorder_temp_name("clip", 111, 1)));
        let deep = write(game.join("deeper").join(recorder_temp_name("clip", 111, 2)));

        assert_eq!(remove_stale_recorder_temps(dir.path(), 999), 3);
        assert!(!stale_clip.exists() && !stale_remix.exists() && !stale_edit.exists());
        for kept in [own, clip, lookalike, top, deep] {
            assert!(kept.exists(), "{}", kept.display());
        }
        assert_eq!(remove_stale_recorder_temps(&dir.path().join("missing"), 999), 0);
    }

    #[test]
    fn forbidden_characters_become_spaces_and_collapse() {
        assert_eq!(
            sanitize_file_name("Ori: Will of the Wisps"),
            "Ori Will of the Wisps"
        );
        assert_eq!(sanitize_file_name("a/b\\c?"), "a b c");
        assert_eq!(sanitize_file_name("a<b>c\"d|e*f"), "a b c d e f");
        assert_eq!(sanitize_file_name("tab\there\u{7}bell"), "tab here bell");
    }

    #[test]
    fn non_ascii_is_kept() {
        assert_eq!(sanitize_file_name("ELDEN RING™"), "ELDEN RING™");
        assert_eq!(sanitize_file_name("東方"), "東方");
        assert_eq!(sanitize_file_name("东方"), "东方");
    }

    #[test]
    fn trims_spaces_and_dots() {
        assert_eq!(sanitize_file_name("  ..name.. "), "name");
    }

    #[test]
    fn reserved_device_names_get_underscore() {
        assert_eq!(sanitize_file_name("CON"), "CON_");
        assert_eq!(sanitize_file_name("con"), "con_");
        assert_eq!(sanitize_file_name("LPT9"), "LPT9_");
        assert_eq!(sanitize_file_name("Nul.txt"), "Nul_.txt");
        assert_eq!(sanitize_file_name("CONTROL"), "CONTROL");
        assert_eq!(sanitize_file_name("COM10"), "COM10");
    }

    #[test]
    fn empty_becomes_clip() {
        assert_eq!(sanitize_file_name(""), "Clip");
        assert_eq!(sanitize_file_name(" ?*. "), "Clip");
    }

    #[test]
    fn empty_becomes_the_given_fallback() {
        assert_eq!(sanitize_file_name_or("***", SCREENSHOT_FALLBACK_NAME), "Screenshot");
        assert_eq!(sanitize_file_name_or("", "Screenshot"), "Screenshot");
        assert_eq!(sanitize_file_name_or("Best: run?", "Screenshot"), "Best run");
        assert_eq!(sanitize_file_name_or("con", "Screenshot"), "con_");
    }

    #[test]
    fn long_names_are_truncated_to_120_chars() {
        let long = "a".repeat(300);
        assert_eq!(sanitize_file_name(&long).chars().count(), 120);
        let wide = "東".repeat(300);
        assert_eq!(sanitize_file_name(&wide), "東".repeat(120));
    }

    #[test]
    fn truncation_does_not_leave_trailing_space_or_dot() {
        let raw = format!("{} . tail", "a".repeat(119));
        assert_eq!(sanitize_file_name(&raw), "a".repeat(119));
    }

    #[test]
    fn unique_path_uses_plain_name_when_free() {
        let dir = Path::new(r"C:\Clips\Hades");
        assert_eq!(
            unique_path(dir, "stem", "mp4", |_| false),
            dir.join("stem.mp4")
        );
        assert_eq!(
            unique_path(dir, "stem", ".mp4", |_| false),
            dir.join("stem.mp4")
        );
    }

    #[test]
    fn unique_path_counts_up_past_taken_names() {
        let dir = Path::new(r"C:\Clips\Hades");
        let taken = [dir.join("stem.mp4"), dir.join("stem (2).mp4")];
        let path = unique_path(dir, "stem", "mp4", |p| taken.iter().any(|t| t == p));
        assert_eq!(path, dir.join("stem (3).mp4"));
    }

    #[test]
    fn clip_file_stem_formats_local_time() {
        let at = NaiveDate::from_ymd_opt(2026, 12, 12)
            .unwrap()
            .and_hms_opt(9, 5, 3)
            .unwrap();
        assert_eq!(clip_file_stem("Hades", at), "Hades 2026-12-12 09-05-03");
        assert_eq!(
            clip_file_stem("Ori: Will of the Wisps", at),
            "Ori Will of the Wisps 2026-12-12 09-05-03"
        );
    }
}
