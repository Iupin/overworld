//! The game of a clip in Medal's `Edits` folder, which has no game folders. Medal names those
//! files `MedalTV<Game><timestamp>.mp4`, the game's name squashed together in camel case
//! ("Ember Run" → `EmberRun`, an acronym stays in capitals). Medal's trim edits add a suffix:
//! `MedalTV<Game><yyyyMMddHHmmss>-<unix seconds>-tr-edit.mp4`.
//!
//! The game is found in this order, the first that answers winning (see [`resolve`]):
//! 1. Medal's own list, when it has an entry for the file with a game;
//! 2. the squashed name compared (ignoring case, spaces and punctuation) with every game
//!    already known (Medal's game list, the `Clips\<Game>` folders, the library, installed
//!    games): exactly one game is taken; two different entries of Medal's list are a tie, which
//!    is no match (see [`match_known`]);
//! 3. the squashed name split into words ([`split_words`]), then matched like any Medal game
//!    name (installed, library, store search);
//! 4. else the "Medal edits" entry, without artwork.
//!
//! Everything here works on characters, never byte offsets inside a name, and accepts any
//! input without panicking.

use std::collections::HashMap;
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

/// Where a known game was seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    /// An entry of Medal's game list (its own identity: two entries are two games).
    Listed,
    /// A `Clips\<Game>` folder.
    Folder,
    /// A game in Overworld's library.
    Library,
    /// An installed game.
    Installed,
}

/// A game known before the edits are looked at, under its name and other name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownGame {
    pub name: String,
    pub alt: Option<String>,
    pub source: Source,
}

impl KnownGame {
    pub fn named(name: &str, source: Source) -> Self {
        KnownGame { name: name.to_string(), alt: None, source }
    }

    /// An entry of Medal's game list.
    pub fn listed(name: &str, alt: Option<&str>) -> Self {
        KnownGame { name: name.to_string(), alt: alt.map(str::to_string), source: Source::Listed }
    }
}

/// The known games with their squashed names (and other names) worked out once.
#[derive(Debug, Default)]
pub struct Known {
    games: Vec<KnownGame>,
    by_key: HashMap<String, Vec<usize>>,
}

impl Known {
    pub fn new(games: Vec<KnownGame>) -> Self {
        let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, game) in games.iter().enumerate() {
            let mut keys: Vec<String> = std::iter::once(&game.name).chain(game.alt.as_ref()).map(|n| squash(n)).filter(|k| !k.is_empty()).collect();
            keys.dedup();
            for key in keys {
                by_key.entry(key).or_default().push(i);
            }
        }
        Known { games, by_key }
    }

    pub fn len(&self) -> usize {
        self.games.len()
    }

    pub fn is_empty(&self) -> bool {
        self.games.is_empty()
    }
}

/// The game part of an edit's file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGame {
    /// The squashed name as written (original case), prefix and timestamp removed.
    pub name: String,
}

/// The end of a trim edit's name: `<yyyyMMddHHmmss>-<unix seconds>-tr-edit`.
const TRIM_SUFFIX: &str = "-tr-edit";

/// For a trim edit's name (after the prefix), the part before `-<unix seconds>-tr-edit`, which
/// must end in a digit; `None` for any other name.
fn trim_core(rest: &str) -> Option<&str> {
    let cut = rest.len().checked_sub(TRIM_SUFFIX.len())?;
    if !rest.get(cut..)?.eq_ignore_ascii_case(TRIM_SUFFIX) {
        return None;
    }
    let before = rest.get(..cut)?;
    let unix = before.trim_end_matches(|c: char| c.is_ascii_digit());
    if unix.len() == before.len() {
        return None;
    }
    let core = unix.strip_suffix('-')?;
    core.ends_with(|c: char| c.is_ascii_digit()).then_some(core)
}

/// The game part of `file_name` (`MedalTV<Game><digits>.<ext>`, or a trim edit's
/// `MedalTV<Game><14 digits>-<unix>-tr-edit.<ext>`), or `None` when the name does not start
/// with `MedalTV` (any case) or nothing is left of a game name.
///
/// Trailing digits: the timestamp's length is known per pattern ([`STAMP_DIGITS`] for plain
/// names, [`TRIM_STAMP_DIGITS`] for trim edits). A run at least that long loses exactly that
/// many from its end (the rest belongs to the name, which may end in digits); a shorter run is
/// removed whole. Removed digits are never given back.
pub fn file_game(file_name: &str) -> Option<FileGame> {
    let stem = Path::new(file_name).file_stem()?.to_str()?;
    // `get` refuses an offset inside a character, so a name of other letters is simply not
    // Medal's; after the ASCII prefix, 7 is a character boundary.
    if !stem.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let rest = stem.get(PREFIX.len()..)?;
    let (core, stamp) = match trim_core(rest) {
        Some(core) => (core, TRIM_STAMP_DIGITS),
        None => (rest, STAMP_DIGITS),
    };
    // ASCII digits only: each is one byte, so these lengths count characters too.
    let without_digits = core.trim_end_matches(|c: char| c.is_ascii_digit());
    let run = core.len() - without_digits.len();
    let name = if run >= stamp { core.get(..core.len() - stamp)? } else { without_digits };
    // Digits alone are a timestamp, not a game.
    (!squash(name).is_empty()).then(|| FileGame { name: name.to_string() })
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

/// The known game whose squashed name (or other name) equals the file's squashed name. Names
/// are compared whole, so all matches have the same length. Entries of Medal's game list are
/// games of their own: two of them matching is a tie, which is no match. Folders, library and
/// installed games carry no identity beyond their name, so they are the game of the one list
/// entry that matches too (it is taken, with both its names), or else the same game seen from
/// several places (the first is taken).
pub fn match_known<'a>(file: &FileGame, known: &'a Known) -> Option<&'a KnownGame> {
    let found: Vec<&KnownGame> = known.by_key.get(&squash(&file.name)).into_iter().flatten().filter_map(|&i| known.games.get(i)).collect();
    let mut listed = found.iter().filter(|g| g.source == Source::Listed);
    match (listed.next(), listed.next()) {
        (Some(_), Some(_)) => None,
        (Some(game), None) => Some(game),
        (None, _) => found.first().copied(),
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
pub fn resolve(file_name: &str, listed_game: &str, known: &Known) -> Step {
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

    fn name_of(file: &str) -> Option<String> {
        file_game(file).map(|g| g.name)
    }

    #[test]
    fn the_game_part_of_a_file_name() {
        let table: &[(&str, Option<&str>)] = &[
            // Two words, the full 17-digit timestamp.
            ("MedalTVEmberRun20261201120000123.mp4", Some("EmberRun")),
            // A single word.
            ("MedalTVEmber20261201120000123.mp4", Some("Ember")),
            // A name ending in digits before the 17-digit timestamp keeps them.
            ("MedalTVEmberRun220261201120000123.mp4", Some("EmberRun2")),
            ("MedalTVEmberRun202420261201120000123.mp4", Some("EmberRun2024")),
            // Digits inside the name.
            ("MedalTVEmber2Run20261201120000123.mp4", Some("Ember2Run")),
            // Fewer digits than a timestamp: all are removed.
            ("MedalTVEmberRun12345.mp4", Some("EmberRun")),
            ("MedalTVEmberRun2.mp4", Some("EmberRun")),
            ("MedalTVEmberRun20261201120000.mp4", Some("EmberRun")),
            // No digits at all.
            ("MedalTVEmberRun.mp4", Some("EmberRun")),
            // A leading acronym, all capitals.
            ("MedalTVXYZQuest20261201120000123.mp4", Some("XYZQuest")),
            ("MedalTVEMBERRUN20261201120000123.mp4", Some("EMBERRUN")),
            // Trim edits: `<14 digits>-<unix>-tr-edit` at the end; 14 digits are the timestamp.
            ("MedalTVEmberRun20261201120000-1796126400-tr-edit.mp4", Some("EmberRun")),
            ("MedalTVEmberRun220261201120000-1796126400-tr-edit.mp4", Some("EmberRun2")),
            ("MedalTVEmberRun2-1796126400-tr-edit.mp4", Some("EmberRun")),
            ("MedalTVEmberRun20261201120000-1796126400-TR-EDIT.mp4", Some("EmberRun")),
            // Only that suffix, at the end: a hyphen between digits elsewhere is part of the name.
            ("MedalTVA1-2B20261201120000123.mp4", Some("A1-2B")),
            ("MedalTVEmberRun20261201120000123-2.mp4", Some("EmberRun20261201120000123-")),
            ("MedalTVEmberRun20261201120000-1796126400-xx-edit.mp4", Some("EmberRun20261201120000-1796126400-xx-edit")),
            ("MedalTVEmber-Run20261201120000123.mp4", Some("Ember-Run")),
            // Other alphabets (invented names).
            ("MedalTV影港20261201120000123.mp4", Some("影港")),
            ("MedalTVÉtéBrûlant20261201120000123.mp4", Some("ÉtéBrûlant")),
            ("MedalTVクリップ", Some("クリップ")),
            // Digits of other scripts are letters of the name here, never a timestamp.
            ("MedalTVÉté١٢٣.mp4", Some("Été١٢٣")),
            // The prefix in any case.
            ("medaltvEmberRun20261201120000123.MP4", Some("EmberRun")),
            // Nothing of a game left, or not Medal's name.
            ("MedalTV20261201120000123.mp4", None),
            ("MedalTV12345.mp4", None),
            ("MedalTV20261201120000-1796126400-tr-edit.mp4", None),
            ("MedalTV.mp4", None),
            ("MedalTV", None),
            ("Medal", None),
            ("", None),
            ("EmberRun20261201120000123.mp4", None),
            ("My edit.mp4", None),
            ("MedalT影港.mp4", None),
            ("影港MedalTV.mp4", None),
        ];
        for (file, want) in table {
            assert_eq!(name_of(file).as_deref(), *want, "{file}");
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
            ("影港", "影港"),
            ("影港Ember", "影港Ember"),
            ("ПесокБури", "Песок Бури"),
            ("A", "A"),
            ("", ""),
            ("--", ""),
        ];
        for (squashed, words) in table {
            assert_eq!(split_words(squashed), words, "{squashed}");
        }
    }

    /// Games known from Medal's game list (each its own game).
    fn listed(names: &[&str]) -> Vec<KnownGame> {
        names.iter().map(|n| KnownGame::listed(n, None)).collect()
    }

    fn matched(file: &str, games: Vec<KnownGame>) -> Option<String> {
        let known = Known::new(games);
        match_known(&file_game(file).unwrap(), &known).map(|g| g.name.clone())
    }

    #[test]
    fn squashed_names_match_known_games_ignoring_case_spaces_and_punctuation() {
        let games = listed(&["Ember Run", "Moss: Lantern!", "XYZ Quest", "Été Brûlant", "影港", "Ember"]);
        let table = [
            ("MedalTVEmberRun20261201120000123.mp4", Some("Ember Run")),
            ("MedalTVMossLantern20261201120000123.mp4", Some("Moss: Lantern!")),
            ("MedalTVXYZQuest20261201120000123.mp4", Some("XYZ Quest")),
            ("MedalTVxyzquest20261201120000123.mp4", Some("XYZ Quest")),
            ("MedalTVÉtéBrûlant20261201120000123.mp4", Some("Été Brûlant")),
            ("MedalTVÉTÉBRÛLANT20261201120000123.mp4", Some("Été Brûlant")),
            ("MedalTV影港20261201120000123.mp4", Some("影港")),
            ("MedalTVEmber20261201120000123.mp4", Some("Ember")),
            // A known name is not taken for a longer file name ("Ember" is not "EmberRunner").
            ("MedalTVEmberRunner20261201120000123.mp4", None),
            ("MedalTVQuietValley20261201120000123.mp4", None),
        ];
        for (file, want) in table {
            assert_eq!(matched(file, games.clone()).as_deref(), want, "{file}");
        }
    }

    #[test]
    fn digits_are_never_given_back_so_a_sequel_is_not_taken_for_its_original() {
        let both = || listed(&["Ember 4 Run", "Ember 4 Run 2"]);
        let sequel_only = || listed(&["Ember 4 Run 2"]);
        // A whole 17-digit timestamp: the digits before it belong to the name.
        assert_eq!(matched("MedalTVEmber4Run20261201120000123.mp4", both()).as_deref(), Some("Ember 4 Run"));
        assert_eq!(matched("MedalTVEmber4Run220261201120000123.mp4", both()).as_deref(), Some("Ember 4 Run 2"));
        // A whole 14-digit timestamp of a trim edit, the same.
        assert_eq!(matched("MedalTVEmber4Run20261201120000-1796126400-tr-edit.mp4", both()).as_deref(), Some("Ember 4 Run"));
        assert_eq!(matched("MedalTVEmber4Run220261201120000-1796126400-tr-edit.mp4", both()).as_deref(), Some("Ember 4 Run 2"));
        // Fewer digits than a timestamp (a 14-digit stamp without the trim suffix): all removed,
        // none given back, so never the sequel.
        assert_eq!(matched("MedalTVEmber4Run20261201120000.mp4", both()).as_deref(), Some("Ember 4 Run"));
        assert_eq!(matched("MedalTVEmber4Run20261201120000.mp4", sequel_only()), None);
        assert_eq!(matched("MedalTVEmber4Run2.mp4", sequel_only()), None);
        assert_eq!(matched("MedalTVEmber4Run2-1796126400-tr-edit.mp4", sequel_only()), None);
    }

    #[test]
    fn two_entries_of_medals_list_are_a_tie_but_other_sources_join_a_list_entry() {
        let file = "MedalTVEmberRun20261201120000123.mp4";
        // Two list entries, related only by an other name: a tie, no match.
        let two = vec![KnownGame::listed("Ember Run Remastered", Some("Ember Run")), KnownGame::listed("Ember Run", None)];
        assert_eq!(matched(file, two), None);
        // Two list entries of the same squashed name: a tie too.
        assert_eq!(matched(file, vec![KnownGame::listed("Ember Run", None), KnownGame::listed("Ember-Run", None)]), None);
        // ... also when a folder of that name is known as well.
        let mut with_folder = vec![KnownGame::listed("Ember Run Remastered", Some("Ember Run")), KnownGame::listed("Ember Run", None)];
        with_folder.push(KnownGame::named("Ember Run", Source::Folder));
        assert_eq!(matched(file, with_folder), None);
        // One list entry known by its other name as a folder, the library and an installed game:
        // one game, the list entry (it has both names), wherever it stands.
        let one = vec![
            KnownGame::named("Ember Run", Source::Folder),
            KnownGame::named("EMBER RUN", Source::Library),
            KnownGame::named("Ember-Run", Source::Installed),
            KnownGame::listed("Cinder Path", Some("Ember Run")),
        ];
        assert_eq!(matched(file, one).as_deref(), Some("Cinder Path"));
        // No list entry: the same game from several sources, the first is taken.
        let sources = vec![KnownGame::named("Ember Run", Source::Folder), KnownGame::named("Ember-Run", Source::Installed)];
        assert_eq!(matched(file, sources).as_deref(), Some("Ember Run"));
        // A game's own other name.
        assert_eq!(matched(file, vec![KnownGame::listed("ER", Some("Ember Run"))]).as_deref(), Some("ER"));
        // Names with nothing to compare are never matched.
        let empty = Known::new(listed(&["", "!!", "--"]));
        assert_eq!(match_known(&FileGame { name: "!!".into() }, &empty), None);
    }

    #[test]
    fn the_four_steps_in_order() {
        let games = Known::new(listed(&["Ember Run"]));
        let file = "MedalTVEmberRun20261201120000123.mp4";
        assert_eq!(resolve(file, "Moss Lantern", &games), Step::Listed, "Medal's list first");
        assert_eq!(resolve(file, "  ", &games), Step::Known(KnownGame::listed("Ember Run", None)));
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
        let pieces = ["", "A", "a", "1", "-", "_", " ", ".", "É", "é", "影", "١", "Ⅻ", "ß", "İ", "\u{301}", "MedalTV", "-1-", "mp4", "-tr-edit"];
        let games = Known::new(vec![
            KnownGame::listed("A", Some("a1")),
            KnownGame::listed("É", None),
            KnownGame::named("影", Source::Folder),
            KnownGame::named("ß", Source::Installed),
            KnownGame::named("", Source::Library),
        ]);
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
