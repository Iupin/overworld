//! The game of a clip in Medal's `Edits` folder, which has no game folders. Medal names those
//! files `MedalTV<Game><timestamp>.mp4`, the game's name squashed together in camel case
//! ("Ember Run" → `EmberRun`, an acronym stays in capitals). Medal's trim edits add a suffix:
//! `MedalTV<Game><yyyyMMddHHmmss>-<unix seconds>-tr-edit.mp4`.
//!
//! The game is found in this order, the first that answers winning (see [`resolve`]):
//! 1. Medal's own list, when it has an entry for the file with a game;
//! 2. the squashed name compared (ignoring case, spaces and punctuation) with every game
//!    already known (Medal's game list, the `Clips\<Game>` folders, the library, installed
//!    games): the longest match wins, a tie between different games is no match;
//! 3. the squashed name split into words ([`split_words`]), then matched like any Medal game
//!    name (installed, library, store search);
//! 4. else the "Medal edits" entry, without artwork.
//!
//! Everything here works on characters, never byte offsets inside a name, and accepts any
//! input without panicking.

use std::path::{Path, PathBuf};

use crate::types::{Game, GameSource};

/// The name of Medal's folder of edits, beside `Clips`.
pub const EDITS_FOLDER: &str = "Edits";
/// What edits whose game cannot be found go under.
pub const EDITS_GAME_NAME: &str = "Medal edits";
/// Digits of Medal's clip timestamp (`yyyyMMddHHmmssfff`), as its clips are named.
pub const STAMP_DIGITS: usize = 17;
/// Digits of the timestamp of a trim edit (`yyyyMMddHHmmss`, before `-<unix>-tr-edit`).
pub const TRIM_STAMP_DIGITS: usize = 14;
const PREFIX: &str = "MedalTV";

/// The "Medal edits" entry (no artwork; what a rescan of that folder would give).
pub fn edits_game() -> Game {
    Game {
        id: format!("folder:{}", EDITS_GAME_NAME.to_lowercase()),
        name: EDITS_GAME_NAME.to_string(),
        install_dir: PathBuf::new(),
        source: GameSource::Manual,
        steam_app_id: None,
    }
}

/// A game known before the edits are looked at, under its name and other name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownGame {
    pub name: String,
    pub alt: Option<String>,
}

impl KnownGame {
    pub fn named(name: &str) -> Self {
        KnownGame { name: name.to_string(), alt: None }
    }
}

/// The game part of an edit's file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGame {
    /// The squashed name as written (original case), prefix and timestamp removed.
    pub name: String,
    /// Trailing digits removed with the timestamp that may belong to the name: set only when
    /// fewer digits than a timestamp were present (then all were removed). Empty otherwise.
    pub digits: String,
}

/// The game part of `file_name` (`MedalTV<Game><digits>[-<digits>-…].<ext>`), or `None` when
/// the name does not start with `MedalTV` (any case) or nothing is left of a game name.
///
/// Trailing digits: a game name may end in digits itself, so when a whole timestamp is there
/// ([`STAMP_DIGITS`], or [`TRIM_STAMP_DIGITS`] before a trim edit's suffix) exactly that many
/// are removed; only when fewer are present are all trailing digits removed (and kept in
/// [`FileGame::digits`], so matching can give them back to the name).
pub fn file_game(file_name: &str) -> Option<FileGame> {
    let stem = Path::new(file_name).file_stem()?.to_str()?;
    // `get` refuses an offset inside a character, so a name of other letters is simply not
    // Medal's; after the ASCII prefix, 7 is a character boundary.
    if !stem.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let rest = stem.get(PREFIX.len()..)?;
    // A trim edit: the name and its 14-digit time end at the first '-' between two digits.
    let chars: Vec<(usize, char)> = rest.char_indices().collect();
    let suffix = chars.windows(3).find(|w| w[1].1 == '-' && w[0].1.is_ascii_digit() && w[2].1.is_ascii_digit()).map(|w| w[1].0);
    let (core, stamp) = match suffix {
        Some(at) => (rest.get(..at)?, TRIM_STAMP_DIGITS),
        None => (rest, STAMP_DIGITS),
    };
    // ASCII digits only: each is one byte, so these lengths count characters too.
    let without_digits = core.trim_end_matches(|c: char| c.is_ascii_digit());
    let run = core.len() - without_digits.len();
    let game = if run >= stamp {
        FileGame { name: core.get(..core.len() - stamp)?.to_string(), digits: String::new() }
    } else {
        FileGame { name: without_digits.to_string(), digits: core.get(without_digits.len()..)?.to_string() }
    };
    // Digits alone are a timestamp, not a game.
    (!squash(&game.name).is_empty()).then_some(game)
}

/// Lower case, letters and digits only: how names are compared.
pub fn squash(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()).collect()
}

/// `name` split into words: a capital after a lower-case letter or a digit starts a word; the
/// last capital of a run of capitals starts a word when a lower-case letter follows; digits stay
/// with the word before them; anything not a letter or digit separates words.
pub fn split_words(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            continue;
        }
        let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
        let next = chars.get(i + 1).copied();
        let starts = c.is_uppercase()
            && !word.is_empty()
            && prev.is_some_and(|p| p.is_lowercase() || p.is_numeric() || (p.is_uppercase() && next.is_some_and(char::is_lowercase)));
        if starts {
            words.push(std::mem::take(&mut word));
        }
        word.push(c);
    }
    if !word.is_empty() {
        words.push(word);
    }
    words.join(" ")
}

/// Whether two known games are one: their squashed names are equal, or one's name is the
/// other's other name (Medal lists a game under one name; its folder may carry the other).
fn same_game(a: &KnownGame, b: &KnownGame) -> bool {
    let (na, nb) = (squash(&a.name), squash(&b.name));
    na == nb || a.alt.as_deref().is_some_and(|alt| squash(alt) == nb) || b.alt.as_deref().is_some_and(|alt| squash(alt) == na)
}

/// The known game whose squashed name (or other name) equals the file's squashed name (with,
/// when the timestamp's length was not certain, any of the removed digits given back): the
/// longest such name wins; when different games (see [`same_game`]) are tied for longest it is
/// no match. Of several entries for one game the first in `known` is taken.
pub fn match_known<'a>(file: &FileGame, known: &'a [KnownGame]) -> Option<&'a KnownGame> {
    let base = squash(&file.name);
    // The digits are ASCII, so every prefix of them ends on a character boundary.
    let wanted: Vec<String> = (0..=file.digits.len()).filter_map(|k| file.digits.get(..k)).map(|d| format!("{base}{d}")).collect();
    let mut longest = 0;
    let mut found: Vec<&KnownGame> = Vec::new();
    for game in known {
        let len = std::iter::once(&game.name)
            .chain(game.alt.as_ref())
            .map(|name| squash(name))
            .filter(|key| !key.is_empty() && wanted.contains(key))
            .map(|key| key.chars().count())
            .max();
        match len {
            Some(len) if len > longest => {
                longest = len;
                found = vec![game];
            }
            Some(len) if len == longest => found.push(game),
            _ => {}
        }
    }
    let tie = found.iter().enumerate().any(|(i, a)| found[i + 1..].iter().any(|b| !same_game(a, b)));
    if tie {
        None
    } else {
        found.first().copied()
    }
}

/// Which of the four steps found an edit's game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// 1: Medal's list names the game.
    Listed,
    /// 2: a known game by its squashed name.
    Known(KnownGame),
    /// 3: the split name, to be matched like a Medal game name.
    Split(String),
    /// 4: the "Medal edits" entry.
    Fallback,
}

/// How the game of the edit `file_name` is found. `listed_game`: the game Medal's list gives
/// it (empty when none).
pub fn resolve(file_name: &str, listed_game: &str, known: &[KnownGame]) -> Step {
    if !listed_game.trim().is_empty() {
        return Step::Listed;
    }
    let Some(file) = file_game(file_name) else { return Step::Fallback };
    if let Some(game) = match_known(&file, known) {
        return Step::Known(game.clone());
    }
    let words = split_words(&file.name);
    if words.is_empty() {
        Step::Fallback
    } else {
        Step::Split(words)
    }
}

/// Video files the import takes; other video containers are listed as skipped.
pub fn is_mp4(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
}

/// Containers of video files Medal or its editor may leave in `Edits` (besides MP4).
const OTHER_VIDEO: [&str; 10] = ["mkv", "mov", "webm", "avi", "m4v", "wmv", "flv", "ts", "mts", "m2ts"];

/// Whether `path` is a video file of a container the import does not take.
pub fn is_other_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| OTHER_VIDEO.iter().any(|v| v.eq_ignore_ascii_case(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg(name: &str, digits: &str) -> Option<FileGame> {
        Some(FileGame { name: name.into(), digits: digits.into() })
    }

    #[test]
    fn the_game_part_of_a_file_name() {
        let table: &[(&str, Option<FileGame>)] = &[
            // Two words, the full 17-digit timestamp.
            ("MedalTVEmberRun20261201120000123.mp4", fg("EmberRun", "")),
            // A single word.
            ("MedalTVEmber20261201120000123.mp4", fg("Ember", "")),
            // A name ending in digits before the 17-digit timestamp keeps them.
            ("MedalTVEmberRun220261201120000123.mp4", fg("EmberRun2", "")),
            ("MedalTVEmberRun202420261201120000123.mp4", fg("EmberRun2024", "")),
            // Digits inside the name.
            ("MedalTVEmber2Run20261201120000123.mp4", fg("Ember2Run", "")),
            // Fewer digits than a timestamp: all removed, kept aside.
            ("MedalTVEmberRun12345.mp4", fg("EmberRun", "12345")),
            ("MedalTVEmberRun2.mp4", fg("EmberRun", "2")),
            // No digits at all.
            ("MedalTVEmberRun.mp4", fg("EmberRun", "")),
            // A leading acronym, all capitals.
            ("MedalTVXYZQuest20261201120000123.mp4", fg("XYZQuest", "")),
            ("MedalTVEMBERRUN20261201120000123.mp4", fg("EMBERRUN", "")),
            // Trim edits: 14-digit timestamp, then the Unix time and a suffix.
            ("MedalTVEmberRun20261201120000-1796126400-tr-edit.mp4", fg("EmberRun", "")),
            ("MedalTVEmberRun220261201120000-1796126400-tr-edit.mp4", fg("EmberRun2", "")),
            ("MedalTVEmberRun2-1796126400-tr-edit.mp4", fg("EmberRun", "2")),
            // A hyphen not between digits is part of the name.
            ("MedalTVEmber-Run20261201120000123.mp4", fg("Ember-Run", "")),
            // Other alphabets.
            ("MedalTV原神20261201120000123.mp4", fg("原神", "")),
            ("MedalTVÉtéBrûlant20261201120000123.mp4", fg("ÉtéBrûlant", "")),
            ("MedalTVクリップ", fg("クリップ", "")),
            // Digits of other scripts are letters of the name here, never a timestamp.
            ("MedalTVÉté١٢٣.mp4", fg("Été١٢٣", "")),
            // The prefix in any case.
            ("medaltvEmberRun20261201120000123.MP4", fg("EmberRun", "")),
            // Nothing of a game left, or not Medal's name.
            ("MedalTV20261201120000123.mp4", None),
            ("MedalTV12345.mp4", None),
            ("MedalTV.mp4", None),
            ("MedalTV", None),
            ("Medal", None),
            ("", None),
            ("EmberRun20261201120000123.mp4", None),
            ("My edit.mp4", None),
            ("MedalT原神.mp4", None),
            ("原神MedalTV.mp4", None),
        ];
        for (file, want) in table {
            assert_eq!(&file_game(file), want, "{file}");
        }
    }

    #[test]
    fn squashed_names_are_split_into_words() {
        let table = [
            ("EmberRun", "Ember Run"),
            ("Ember", "Ember"),
            ("emberRun", "ember Run"),
            ("XYZQuest", "XYZ Quest"),
            ("XYZ", "XYZ"),
            ("EMBERRUN", "EMBERRUN"),
            ("EmberRun2", "Ember Run2"),
            ("EmberRun2024", "Ember Run2024"),
            ("Ember2Run", "Ember2 Run"),
            ("Ember2run", "Ember2run"),
            ("Moss3DLantern", "Moss3 D Lantern"),
            ("2Fast", "2 Fast"),
            ("iOSHarbor", "i OS Harbor"),
            ("AbcDEF", "Abc DEF"),
            ("Ember-Run", "Ember Run"),
            ("Ember_Run", "Ember Run"),
            ("ÉtéBrûlant", "Été Brûlant"),
            ("ÅngströmÖDE", "Ångström ÖDE"),
            ("原神", "原神"),
            ("原神Ember", "原神Ember"),
            ("ПесокБури", "Песок Бури"),
            ("A", "A"),
            ("", ""),
            ("--", ""),
        ];
        for (squashed, words) in table {
            assert_eq!(split_words(squashed), words, "{squashed}");
        }
    }

    fn known(names: &[&str]) -> Vec<KnownGame> {
        names.iter().map(|n| KnownGame::named(n)).collect()
    }

    fn matched(file: &str, games: &[KnownGame]) -> Option<String> {
        match_known(&file_game(file).unwrap(), games).map(|g| g.name.clone())
    }

    #[test]
    fn squashed_names_match_known_games_ignoring_case_spaces_and_punctuation() {
        let games = known(&["Ember Run", "Moss: Lantern!", "XYZ Quest", "Été Brûlant", "原神", "Ember"]);
        let table = [
            ("MedalTVEmberRun20261201120000123.mp4", Some("Ember Run")),
            ("MedalTVMossLantern20261201120000123.mp4", Some("Moss: Lantern!")),
            ("MedalTVXYZQuest20261201120000123.mp4", Some("XYZ Quest")),
            ("MedalTVxyzquest20261201120000123.mp4", Some("XYZ Quest")),
            ("MedalTVÉtéBrûlant20261201120000123.mp4", Some("Été Brûlant")),
            ("MedalTVÉTÉBRÛLANT20261201120000123.mp4", Some("Été Brûlant")),
            ("MedalTV原神20261201120000123.mp4", Some("原神")),
            ("MedalTVEmber20261201120000123.mp4", Some("Ember")),
            // A known name is not taken for a longer file name ("Ember" is not "EmberRunner").
            ("MedalTVEmberRunner20261201120000123.mp4", None),
            ("MedalTVQuietValley20261201120000123.mp4", None),
        ];
        for (file, want) in table {
            assert_eq!(matched(file, &games).as_deref(), want, "{file}");
        }
    }

    #[test]
    fn names_ending_in_digits_take_the_longest_match() {
        let games = known(&["Ember Run", "Ember Run 2", "Ember Run 20"]);
        // The whole timestamp is there: exactly the name before it.
        assert_eq!(matched("MedalTVEmberRun20261201120000123.mp4", &games).as_deref(), Some("Ember Run"));
        assert_eq!(matched("MedalTVEmberRun220261201120000123.mp4", &games).as_deref(), Some("Ember Run 2"));
        // Fewer digits: the removed ones may belong to the name; the longest known name wins.
        assert_eq!(matched("MedalTVEmberRun2-1796126400-tr-edit.mp4", &games).as_deref(), Some("Ember Run 2"));
        assert_eq!(matched("MedalTVEmberRun2012.mp4", &games).as_deref(), Some("Ember Run 20"));
        assert_eq!(matched("MedalTVEmberRun.mp4", &games).as_deref(), Some("Ember Run"));
        // Only the shorter name known: it is taken.
        assert_eq!(matched("MedalTVEmberRun2012.mp4", &known(&["Ember Run"])).as_deref(), Some("Ember Run"));
        // Known names that need more digits than were removed do not match.
        assert_eq!(matched("MedalTVEmberRun2.mp4", &known(&["Ember Run 20"])), None);
    }

    #[test]
    fn a_tie_between_different_games_is_no_match_but_one_game_known_twice_is_one() {
        // Two different games (names unrelated) share the other name: ambiguous, also when a
        // game folder of that name is known too.
        let tie = vec![
            KnownGame { name: "Ember Run: Remastered".into(), alt: Some("Ember Run".into()) },
            KnownGame { name: "Ember Run Classic".into(), alt: Some("Ember-Run".into()) },
            KnownGame::named("Ember Run"),
        ];
        assert_eq!(matched("MedalTVEmberRun20261201120000123.mp4", &tie), None);
        // A game Medal lists under another name, known by its other name as a folder: one
        // game; the first known (Medal's entry, with both names) is taken.
        let one = vec![KnownGame { name: "Cinder Path".into(), alt: Some("Ember-Run".into()) }, KnownGame::named("Ember Run")];
        assert_eq!(matched("MedalTVEmberRun20261201120000123.mp4", &one).as_deref(), Some("Cinder Path"));
        // A longer match still wins over a tie of shorter ones.
        let mut longer = tie.clone();
        longer.push(KnownGame::named("Ember Run 2"));
        assert_eq!(matched("MedalTVEmberRun212.mp4", &longer).as_deref(), Some("Ember Run 2"));
        // The same game from several sources, spelled differently: one game.
        let same = known(&["Ember Run", "EMBER RUN", "Ember-Run", "EmberRun"]);
        assert_eq!(matched("MedalTVEmberRun20261201120000123.mp4", &same).as_deref(), Some("Ember Run"));
        // A game's own other name.
        let alt = vec![KnownGame { name: "ER".into(), alt: Some("Ember Run".into()) }];
        assert_eq!(matched("MedalTVEmberRun20261201120000123.mp4", &alt).as_deref(), Some("ER"));
        // Names with nothing to compare are never matched.
        assert_eq!(match_known(&FileGame { name: "!!".into(), digits: String::new() }, &known(&["", "!!", "--"])), None);
    }

    #[test]
    fn the_four_steps_in_order() {
        let games = known(&["Ember Run"]);
        let file = "MedalTVEmberRun20261201120000123.mp4";
        assert_eq!(resolve(file, "Moss Lantern", &games), Step::Listed, "Medal's list first");
        assert_eq!(resolve(file, "  ", &games), Step::Known(KnownGame::named("Ember Run")));
        assert_eq!(resolve("MedalTVXYZQuest20261201120000123.mp4", "", &games), Step::Split("XYZ Quest".into()));
        assert_eq!(resolve("MedalTVEmberRunner2-1796126400-tr-edit.mp4", "", &games), Step::Split("Ember Runner".into()));
        assert_eq!(resolve("MedalTV20261201120000123.mp4", "", &games), Step::Fallback);
        assert_eq!(resolve("My edit.mp4", "", &games), Step::Fallback);
        assert_eq!(resolve("MedalTV--__.mp4", "", &games), Step::Fallback, "nothing to split");
    }

    #[test]
    fn no_input_makes_it_panic() {
        // Every short string over a mix of ASCII, digits, separators, multi-byte letters and
        // other-script digits, with and without the prefix and a suffix.
        let pieces = ["", "A", "a", "1", "-", "_", " ", ".", "É", "é", "原", "١", "Ⅻ", "ß", "İ", "\u{301}", "MedalTV", "-1-", "mp4"];
        let games = known(&["A", "a1", "É", "原", "ß", ""]);
        let mut n = 0;
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    for d in ["", "20261201120000123", "20261201120000-1796126400-tr-edit", "9", ".mp4"] {
                        let name = format!("{a}{b}{c}{d}");
                        for file in [name.clone(), format!("MedalTV{name}"), format!("MedalTV{name}.mp4")] {
                            let _ = split_words(&file);
                            let _ = squash(&file);
                            if let Some(g) = file_game(&file) {
                                let _ = match_known(&g, &games);
                            }
                            let _ = resolve(&file, "", &games);
                            n += 1;
                        }
                    }
                }
            }
        }
        assert!(n > 100_000);
    }

    #[test]
    fn video_files_by_container() {
        assert!(is_mp4(Path::new("a.mp4")) && is_mp4(Path::new("a.MP4")));
        assert!(!is_mp4(Path::new("a.mkv")) && !is_mp4(Path::new("mp4")));
        assert!(is_other_video(Path::new("a.mkv")) && is_other_video(Path::new("a.MOV")) && is_other_video(Path::new("a.webm")));
        assert!(!is_other_video(Path::new("a.mp4")) && !is_other_video(Path::new("a.json")) && !is_other_video(Path::new("a.jpg")));
    }
}
