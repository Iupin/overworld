//! Game detection: installed-game catalogue and running-game watcher.

pub mod catalogue;
pub mod epic;
pub mod matcher;
pub mod steam;
pub mod watcher;

use std::path::PathBuf;

/// An install directory as stored in `Game.install_dir`: trimmed, with `/` turned into `\`,
/// runs of separators collapsed (a leading `\\` UNC prefix is kept) and no trailing
/// separator, except that a drive root stays `X:\`.
pub(crate) fn normalise_dir(raw: &str) -> PathBuf {
    let raw = raw.trim().replace('/', "\\");
    let mut path = String::with_capacity(raw.len());
    let mut previous_was_separator = false;
    for c in raw.trim_start_matches('\\').chars() {
        let separator = c == '\\';
        if !(separator && previous_was_separator) {
            path.push(c);
        }
        previous_was_separator = separator;
    }
    let mut path = path.trim_end_matches('\\').to_string();
    if raw.starts_with("\\\\") {
        path.insert_str(0, "\\\\");
    } else if raw.starts_with('\\') {
        path.insert(0, '\\');
    }
    if path.len() == 2 && path.ends_with(':') {
        path.push('\\');
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::normalise_dir;

    fn normalised(raw: &str) -> String {
        normalise_dir(raw).to_string_lossy().into_owned()
    }

    #[test]
    fn separators_become_single_backslashes_without_a_trailing_one() {
        assert_eq!(normalised("D:/Games/Hades/"), r"D:\Games\Hades");
        assert_eq!(normalised(r"D:\\Games\\Hades\\"), r"D:\Games\Hades");
        assert_eq!(normalised(r" C:\Epic Games\Fortnite "), r"C:\Epic Games\Fortnite");
    }

    #[test]
    fn drive_roots_and_unc_prefixes_survive() {
        assert_eq!(normalised("E:/"), r"E:\");
        assert_eq!(normalised("E:"), r"E:\");
        assert_eq!(normalised("//server/share/Games/"), r"\\server\share\Games");
    }
}
