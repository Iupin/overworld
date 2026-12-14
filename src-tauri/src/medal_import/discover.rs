//! Finding Medal's clips: its folder (from Medal's settings), the clip files under
//! `Clips\<Game>\*.mp4` and the edits in `Edits` beside it (see `edits`), and what Medal's own list (`store\clips.json`, `store\game.json`)
//! says about them. Read-only throughout (see `copy::open_read_only`); only `settings.json`,
//! `clips.json` and `game.json` of Medal's `store` folder are ever opened there.
//!
//! The list is read tolerantly: every field may be missing, unknown fields are ignored, and a
//! list that cannot be read (Medal writing it) is tried again, then left out: the clips are
//! then named after their folder and dated by their file.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::copy::{read_all, unix_seconds};
use super::edits::{self, KnownGame, Source};
use crate::error::{AppError, Result};

/// Where Medal keeps its lists, under the user's roaming app-data folder.
const STORE: [&str; 2] = ["Medal", "store"];
/// How often an unreadable list is read again before it is left out.
const INDEX_ATTEMPTS: usize = 3;

/// A clip file found in Medal's folder, with what Medal's list says about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub path: PathBuf,
    pub file_name: String,
    pub size: u64,
    /// Modified time, Unix seconds.
    pub mtime: i64,
    /// The game folder it lies in (Medal names it after the game); `Edits` for an edit.
    pub folder: String,
    /// An edit from Medal's `Edits` folder (its game is worked out by `edits::resolve`).
    pub edit: bool,
    /// Medal's id of the clip, if its list has it.
    pub uuid: Option<String>,
    /// Medal's title (may be "Untitled" or empty).
    pub title: Option<String>,
    /// When Medal recorded it, Unix seconds, if its list says.
    pub created_at: Option<i64>,
    /// The game's name in Medal (its list), else the folder name; for an edit, the list's
    /// game or empty.
    pub game: String,
    /// The game's other name in Medal's list, if any (also tried when matching).
    pub game_alt: Option<String>,
    /// The size Medal's list gives, if any.
    pub listed_size: Option<u64>,
}

/// What a look at Medal's folder found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Discovery {
    pub folder: PathBuf,
    /// Whether Medal's clip list could be read.
    pub index_found: bool,
    pub candidates: Vec<Candidate>,
    /// Clips in Medal's list whose file is only in Medal's cloud.
    pub cloud_only: u32,
    /// Clips Medal lists as on this PC whose file is gone (names only).
    pub missing: Vec<String>,
    /// Games known from Medal's game list and the `Clips\<Game>` folders (for edits).
    pub known_games: Vec<KnownGame>,
}

/// Medal's clips folder as its settings name it (`<appdata>\Medal\store\settings.json` →
/// `recorder.clipFolder`), if that folder exists.
pub fn detect_folder(appdata: &Path) -> Option<PathBuf> {
    let json: Value = serde_json::from_slice(&read_all(&store_dir(appdata).join("settings.json"), SETTINGS_LIMIT).ok()?).ok()?;
    let folder = PathBuf::from(json.get("recorder")?.get("clipFolder")?.as_str()?);
    folder.is_dir().then_some(folder)
}

fn store_dir(appdata: &Path) -> PathBuf {
    STORE.iter().fold(appdata.to_path_buf(), |p, part| p.join(part))
}

/// The folder holding the game folders: `<folder>\Clips` if there is one, else `folder` itself
/// (the user chose the `Clips` folder).
/// Largest `settings.json` read.
const SETTINGS_LIMIT: u64 = 1024 * 1024;
/// Largest `clips.json` / `game.json` read (Medal's lists of thousands of clips are a few MB).
const LIST_LIMIT: u64 = 64 * 1024 * 1024;
/// Clip times outside this range (Unix seconds, 2010 to 2100) are not believed.
const SANE_TIMES: std::ops::RangeInclusive<i64> = 1_262_304_000..=4_102_444_800;

/// `t` if it is a believable clip time.
fn sane_time(t: i64) -> Option<i64> {
    SANE_TIMES.contains(&t).then_some(t)
}

pub fn clips_root(folder: &Path) -> PathBuf {
    let clips = folder.join("Clips");
    if clips.is_dir() {
        clips
    } else {
        folder.to_path_buf()
    }
}

/// Folders Medal keeps in its capture folder (and its `Clips` folder) that are never games.
const MEDAL_FOLDERS: [&str; 8] = ["Edits", "Screenshots", "Temp", "editor", "Video-Editor", ".Thumbnails", "projects", "Imported"];

fn is_medal_folder(name: &str) -> bool {
    name.starts_with('.') || MEDAL_FOLDERS.iter().any(|m| m.eq_ignore_ascii_case(name))
}

/// The Medal folder to look at: `folder`, or its parent when `folder` is a `Clips` folder with
/// Medal's `Edits` folder beside it (so the edits are not left out).
pub fn medal_folder(folder: &Path) -> PathBuf {
    let is_clips = folder.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("Clips"));
    match folder.parent() {
        Some(parent) if is_clips && parent.join(edits::EDITS_FOLDER).is_dir() => parent.to_path_buf(),
        _ => folder.to_path_buf(),
    }
}

/// Whether Windows marks the file hidden or a system file.
fn hidden_or_system(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    meta.file_attributes() & (HIDDEN | SYSTEM) != 0
}

/// Whether a path Medal's list names lies in its `Edits` folder.
fn in_edits(path: &Path) -> bool {
    path.parent().and_then(Path::file_name).is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(edits::EDITS_FOLDER))
}

/// Looks at `folder` (Medal's capture folder or its `Clips` folder, see [`medal_folder`]) and,
/// when `appdata` is given, Medal's lists there. `retry_wait` is the pause before reading a
/// list again.
pub fn discover(folder: &Path, appdata: Option<&Path>, retry_wait: Duration) -> Result<Discovery> {
    let folder = medal_folder(folder);
    let folder = folder.as_path();
    let root = clips_root(folder);
    let (mut files, folders) = clip_files(&root)?;
    // `Edits` sits beside `Clips`; a `Clips` folder without it has none.
    if root != folder {
        files.extend(edit_files(&folder.join(edits::EDITS_FOLDER)));
    }
    let index = appdata.and_then(|a| read_index(&store_dir(a), retry_wait));

    let mut discovery = Discovery { folder: folder.to_path_buf(), index_found: index.is_some(), ..Default::default() };
    // Medal's games, then the folders; each once.
    let mut known: Vec<KnownGame> = index.iter().flat_map(|i| i.games.values()).map(|g| KnownGame::listed(&g.name, g.alt.as_deref())).collect();
    known.sort_by(|a, b| (&a.name, &a.alt).cmp(&(&b.name, &b.alt)));
    let mut folder_names = folders;
    folder_names.sort();
    known.extend(folder_names.iter().map(|f| KnownGame::named(f, Source::Folder)));
    let mut seen = std::collections::HashSet::new();
    known.retain(|g| seen.insert((g.name.clone(), g.alt.clone(), g.source)));
    discovery.known_games = known;
    let Some(index) = index else {
        discovery.candidates = files.into_iter().map(|f| f.candidate(None)).collect();
        return Ok(discovery);
    };

    // Entries are joined to files by full path, else by a file name only one entry has, within
    // the same kind (a clip to an entry outside `Edits`, an edit to one in `Edits`): an edit
    // named like a clip must never take that clip's entry.
    let mut by_path: HashMap<String, usize> = HashMap::new();
    let mut by_name: HashMap<(bool, String), Vec<usize>> = HashMap::new();
    for (i, entry) in index.entries.iter().enumerate() {
        if let Some(path) = &entry.path {
            by_path.insert(key(path), i);
            if let Some(name) = path.file_name() {
                by_name.entry((in_edits(path), name.to_string_lossy().to_lowercase())).or_default().push(i);
            }
        }
    }
    // Each entry goes to one file at most: first the files at the entry's own path, then a
    // file found elsewhere under the same name, if it is the only such file and no file took
    // the entry by its path (two files must never share one entry, or the second would count
    // as already imported).
    let mut used = vec![false; index.entries.len()];
    let mut joined: Vec<Option<usize>> = files.iter().map(|f| by_path.get(&key(&f.path)).copied()).collect();
    for i in joined.iter().flatten() {
        used[*i] = true;
    }
    let mut unjoined_names: HashMap<(bool, String), usize> = HashMap::new();
    for (f, j) in files.iter().zip(&joined) {
        if j.is_none() {
            *unjoined_names.entry((f.edit, f.file_name.to_lowercase())).or_default() += 1;
        }
    }
    for (f, j) in files.iter().zip(joined.iter_mut()) {
        let name = (f.edit, f.file_name.to_lowercase());
        if j.is_some() || unjoined_names.get(&name) != Some(&1) {
            continue;
        }
        if let Some([i]) = by_name.get(&name).map(Vec::as_slice) {
            if !used[*i] {
                used[*i] = true;
                *j = Some(*i);
            }
        }
    }
    for (file, found) in files.into_iter().zip(joined) {
        discovery.candidates.push(file.candidate(found.map(|i| (&index.entries[i], &index.games))));
    }

    let configured = appdata.and_then(detect_folder);
    let ours = |path: &Option<PathBuf>| match path {
        Some(p) => starts_with_ci(p, folder) || configured.as_deref().is_some_and(|c| starts_with_ci(p, c) && same_ci(c, folder)),
        None => configured.as_deref().is_some_and(|c| same_ci(c, folder)),
    };
    for (entry, _) in index.entries.iter().zip(&used).filter(|(_, used)| !**used) {
        if !ours(&entry.path) || entry.path.as_deref().is_some_and(Path::is_file) {
            continue;
        }
        if entry.local {
            discovery.missing.push(entry.path.as_deref().and_then(Path::file_name).map_or_else(String::new, |n| n.to_string_lossy().into_owned()));
        } else {
            discovery.cloud_only += 1;
        }
    }
    Ok(discovery)
}

/// A `.mp4` file directly in a game folder, or a video file directly in `Edits`.
struct ClipFile {
    path: PathBuf,
    file_name: String,
    folder: String,
    size: u64,
    mtime: i64,
    edit: bool,
}

impl ClipFile {
    fn candidate(self, listed: Option<(&Entry, &HashMap<String, MedalGame>)>) -> Candidate {
        let (entry, game) = match listed {
            Some((entry, games)) => (Some(entry), entry.category.as_ref().and_then(|c| games.get(c))),
            None => (None, None),
        };
        Candidate {
            uuid: entry.and_then(|e| e.uuid.clone()),
            title: entry.and_then(|e| e.title.clone()),
            created_at: entry.and_then(|e| e.created_at),
            listed_size: entry.and_then(|e| e.size),
            game: match game {
                Some(g) => g.name.clone(),
                None if self.edit => String::new(),
                None => self.folder.clone(),
            },
            game_alt: game.and_then(|g| g.alt.clone()),
            path: self.path,
            file_name: self.file_name,
            size: self.size,
            mtime: self.mtime,
            folder: self.folder,
            edit: self.edit,
        }
    }
}

/// The `.mp4` files one level down in `root` (`<root>\<Game>\*.mp4`), from directory listings
/// only (no file is opened), and the names of the game folders. Hidden folders
/// (`.Thumbnails`) and Medal's own folders ([`MEDAL_FOLDERS`]) are never game folders.
fn clip_files(root: &Path) -> Result<(Vec<ClipFile>, Vec<String>)> {
    let entries = fs::read_dir(root).map_err(|e| AppError::InvalidInput(format!("Medal's folder {} cannot be read: {e}", root.display())))?;
    let mut found = Vec::new();
    let mut folders = Vec::new();
    for dir in entries.flatten() {
        let folder = dir.file_name().to_string_lossy().into_owned();
        if is_medal_folder(&folder) || !dir.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        folders.push(folder.clone());
        let Ok(files) = fs::read_dir(dir.path()) else { continue };
        for file in files.flatten() {
            let path = file.path();
            let is_mp4 = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
            let Ok(meta) = file.metadata() else { continue };
            if !is_mp4 || !meta.is_file() {
                continue;
            }
            found.push(ClipFile {
                file_name: file.file_name().to_string_lossy().into_owned(),
                folder: folder.clone(),
                size: meta.len(),
                mtime: unix_seconds(meta.modified().ok()),
                path,
                edit: false,
            });
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((found, folders))
}

/// The video files directly in Medal's `Edits` folder (it has no game folders): MP4s and other
/// video containers (those are skipped with a reason). Subfolders, hidden files (a leading dot,
/// or Windows' hidden or system attribute) and other files are left out; a missing or
/// unreadable folder has none.
fn edit_files(dir: &Path) -> Vec<ClipFile> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut found = Vec::new();
    for file in entries.flatten() {
        let path = file.path();
        let name = file.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !(edits::is_mp4(&path) || edits::is_other_video(&path)) {
            continue;
        }
        let Ok(meta) = file.metadata() else { continue };
        if !meta.is_file() || hidden_or_system(&meta) {
            continue;
        }
        found.push(ClipFile {
            file_name: name,
            folder: edits::EDITS_FOLDER.to_string(),
            size: meta.len(),
            mtime: unix_seconds(meta.modified().ok()),
            path,
            edit: true,
        });
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// One clip of Medal's list.
#[derive(Debug, Clone, PartialEq, Default)]
struct Entry {
    uuid: Option<String>,
    path: Option<PathBuf>,
    size: Option<u64>,
    created_at: Option<i64>,
    category: Option<String>,
    title: Option<String>,
    /// Medal says the file is on this PC only (`Status: local`); otherwise it was uploaded.
    local: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct MedalGame {
    name: String,
    alt: Option<String>,
}

struct Index {
    entries: Vec<Entry>,
    games: HashMap<String, MedalGame>,
}

/// Medal's lists, read whole and parsed; tried [`INDEX_ATTEMPTS`] times, `None` if the clip
/// list cannot be read (a game list that cannot be read only loses the game names).
fn read_index(store: &Path, retry_wait: Duration) -> Option<Index> {
    let clips = (0..INDEX_ATTEMPTS).find_map(|attempt| {
        if attempt > 0 {
            std::thread::sleep(retry_wait);
        }
        read_all(&store.join("clips.json"), LIST_LIMIT).ok().and_then(|b| parse_clips(&b))
    })?;
    let games = read_all(&store.join("game.json"), LIST_LIMIT).ok().and_then(|b| parse_games(&b)).unwrap_or_default();
    Some(Index { entries: clips, games })
}

/// The clips of `clips.json`: an object of clip objects keyed by id (other values are
/// ignored). Deleted clips, projects, renders and screenshots are left out. `None` if it is
/// not such an object.
fn parse_clips(bytes: &[u8]) -> Option<Vec<Entry>> {
    let json: Value = serde_json::from_slice(bytes).ok()?;
    let object = json.as_object()?;
    let mut entries = Vec::new();
    for (id, value) in object {
        let Some(clip) = value.as_object() else { continue };
        let flag = |k: &str| clip.get(k).and_then(Value::as_bool).unwrap_or(false);
        let text = |k: &str| clip.get(k).and_then(Value::as_str).map(str::to_string);
        if flag("Deleted") || flag("isProject") || flag("isRender") {
            continue;
        }
        let kind = text("clipType");
        if kind.as_deref().is_some_and(|k| !matches!(k.to_ascii_lowercase().as_str(), "clip" | "session")) {
            continue;
        }
        let content = clip.get("Content").and_then(Value::as_object);
        let content_text = |k: &str| content.and_then(|c| c.get(k)).and_then(Value::as_str).map(str::to_string);
        let created = clip.get("TimeCreated").and_then(Value::as_f64).filter(|t| t.is_finite() && *t > 0.0).and_then(|t| {
            // Seconds; a value in milliseconds is recognised by its size.
            sane_time(if t > 1e11 { (t / 1000.0) as i64 } else { t as i64 })
        });
        entries.push(Entry {
            uuid: text("uuid").or_else(|| Some(id.clone())),
            path: text("FilePath").filter(|p| !p.is_empty()).map(PathBuf::from),
            size: clip.get("Size").and_then(Value::as_u64),
            created_at: created,
            category: text("GameCategory").or_else(|| content_text("categoryId")),
            title: content_text("contentTitle"),
            local: text("Status").is_some_and(|s| s.eq_ignore_ascii_case("local")),
        });
    }
    Some(entries)
}

/// Game names by Medal category id from `game.json` (`{ games: [{ categoryId,
/// categoryName, alternativeName }] }`).
fn parse_games(bytes: &[u8]) -> Option<HashMap<String, MedalGame>> {
    let json: Value = serde_json::from_slice(bytes).ok()?;
    let mut games = HashMap::new();
    for game in json.get("games")?.as_array()? {
        let text = |k: &str| game.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if let (Some(id), Some(name)) = (text("categoryId"), text("categoryName")) {
            games.insert(id, MedalGame { name, alt: text("alternativeName") });
        }
    }
    Some(games)
}

/// When Medal recorded a clip by its file name `MedalTV<Game><yyyyMMddHHmmssfff>.mp4` (local
/// time), Unix seconds.
pub fn time_from_file_name(file_name: &str) -> Option<i64> {
    use chrono::{Local, NaiveDateTime, TimeZone};
    let stem = Path::new(file_name).file_stem()?.to_str()?;
    if !stem.starts_with("MedalTV") || stem.len() < 7 + 17 {
        return None;
    }
    // By characters' bytes only where they are ASCII digits: any other name is left alone.
    let digits = stem.get(stem.len().checked_sub(17)?..)?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let at = NaiveDateTime::parse_from_str(&digits[..14], "%Y%m%d%H%M%S").ok()?;
    sane_time(Local.from_local_datetime(&at).earliest()?.timestamp())
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn same_ci(a: &Path, b: &Path) -> bool {
    key(a).trim_end_matches('\\') == key(b).trim_end_matches('\\')
}

fn starts_with_ci(path: &Path, dir: &Path) -> bool {
    let mut rest = path.components();
    dir.components().all(|want| rest.next().is_some_and(|got| got.as_os_str().to_string_lossy().to_lowercase() == want.as_os_str().to_string_lossy().to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::medal_import::fixture::{FakeMedal, ListedClip};
    use serde_json::json;

    #[test]
    fn the_folder_is_found_from_medals_settings_only_when_it_exists() {
        let medal = FakeMedal::new();
        assert_eq!(detect_folder(medal.appdata()), Some(medal.folder().to_path_buf()));
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(detect_folder(empty.path()), None);
        medal.write_settings(r#"{"recorder":{"clipFolder":"Z:\\nowhere\\Medal"}}"#);
        assert_eq!(detect_folder(medal.appdata()), None);
        medal.write_settings("{ not json");
        assert_eq!(detect_folder(medal.appdata()), None);
    }

    #[test]
    fn clips_get_title_game_and_time_from_medals_list() {
        let medal = FakeMedal::new();
        medal.add_game("cat-1", "Ember Run", Some("Ember Run: Remastered"));
        let clip = medal.add_clip(ListedClip { title: "Big jump", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000123.mp4") });
        medal.write_index();
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert!(found.index_found);
        assert_eq!(found.candidates.len(), 1);
        let c = &found.candidates[0];
        assert_eq!(c.uuid.as_deref(), Some(clip.uuid.as_str()));
        assert_eq!(c.title.as_deref(), Some("Big jump"));
        assert_eq!(c.game, "Ember Run");
        assert_eq!(c.game_alt.as_deref(), Some("Ember Run: Remastered"));
        assert_eq!(c.created_at, Some(crate::medal_import::fixture::CREATED));
        assert_eq!(c.listed_size, Some(c.size));
        assert_eq!(c.folder, "Ember Run");
        assert_eq!((found.cloud_only, found.missing.len()), (0, 0));
    }

    #[test]
    fn unknown_keys_missing_fields_and_odd_values_are_tolerated() {
        let medal = FakeMedal::new();
        medal.write_file("Clips/Ember Run/MedalTVEmberRun20261201120000000.mp4", b"video");
        let path = medal.folder().join("Clips").join("Ember Run").join("MedalTVEmberRun20261201120000000.mp4");
        medal.write_clips_json(&serde_json::json!({
            "version": 7,
            "a-uuid": { "FilePath": path, "someNewKey": { "x": [1, 2] }, "Content": { "contentTitle": 5 } },
            "b-uuid": "not an object",
            "c-uuid": { "Deleted": true, "FilePath": "C:\\gone.mp4", "Status": "published" },
            "d-uuid": { "isProject": true },
            "e-uuid": { "clipType": "screenshot", "Status": "published" }
        }));
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert!(found.index_found);
        let c = &found.candidates[0];
        assert_eq!(c.uuid.as_deref(), Some("a-uuid"), "the key stands in for a missing uuid");
        assert_eq!((c.title.clone(), c.created_at), (None, None));
        assert_eq!(c.game, "Ember Run", "no category: the folder name");
        assert_eq!(found.cloud_only, 0, "deleted, projects and screenshots are not counted");
    }

    #[test]
    fn cloud_only_clips_are_counted_and_lost_local_ones_listed() {
        let medal = FakeMedal::new();
        medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
        medal.add_clip(ListedClip::cloud_only("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
        medal.add_clip(ListedClip::cloud_only("Ember Run", "MedalTVEmberRun20261201140000000.mp4"));
        medal.add_clip(ListedClip { file: false, ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201150000000.mp4") });
        medal.add_unlisted_path_cloud_clip();
        medal.write_index();
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert_eq!(found.candidates.len(), 1);
        assert_eq!(found.cloud_only, 3);
        assert_eq!(found.missing, ["MedalTVEmberRun20261201150000000.mp4"]);
    }

    #[test]
    fn an_unreadable_list_is_tried_again_then_the_folders_are_used() {
        let medal = FakeMedal::new();
        medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
        medal.add_clip(ListedClip::cloud_only("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
        medal.write_index();
        medal.write_clips_raw(b"{\"half\": ");
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert!(!found.index_found);
        assert_eq!(found.candidates.len(), 1);
        let c = &found.candidates[0];
        assert_eq!((c.uuid.clone(), c.title.clone(), c.created_at), (None, None, None));
        assert_eq!(c.game, "Ember Run");
        assert_eq!(found.cloud_only, 0, "unknown without the list");
    }

    #[test]
    fn without_medals_app_data_the_folder_alone_is_scanned_and_odd_files_ignored() {
        let medal = FakeMedal::new();
        medal.write_file("Clips/Ember Run/a.mp4", b"a");
        medal.write_file("Clips/Ember Run/b.MP4", b"bb");
        medal.write_file("Clips/Ember Run/edit.mkv", b"x");
        medal.write_file("Clips/Ember Run/deeper/c.mp4", b"x");
        medal.write_file("Clips/top.mp4", b"x");
        medal.write_file("Clips/.Thumbnails/a.mp4", b"x");
        medal.write_file("Screenshots/Ember Run/s.mp4", b"x");
        let found = discover(medal.folder(), None, Duration::ZERO).unwrap();
        let names: Vec<&str> = found.candidates.iter().map(|c| c.file_name.as_str()).collect();
        assert_eq!(names, ["a.mp4", "b.MP4"]);
        assert_eq!(found.candidates[1].size, 2);
        // The Clips folder itself may be chosen.
        let direct = discover(&medal.folder().join("Clips"), None, Duration::ZERO).unwrap();
        assert_eq!(direct.candidates.len(), 2);
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(discover(&dir.path().join("missing"), None, Duration::ZERO).is_err());
    }

    #[test]
    fn a_clip_in_another_folder_than_the_list_says_is_joined_by_its_name() {
        let medal = FakeMedal::new();
        medal.add_game("cat-1", "Ember Run", None);
        medal.add_clip(ListedClip { title: "Moved", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
        medal.write_index();
        let copy = tempfile::tempdir().unwrap();
        let dest = copy.path().join("Clips").join("Renamed folder");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("MedalTVEmberRun20261201120000000.mp4"), b"video").unwrap();
        let found = discover(copy.path(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert_eq!(found.candidates[0].title.as_deref(), Some("Moved"));
        assert_eq!(found.candidates[0].game, "Ember Run");
        assert_eq!(found.cloud_only, 0, "the list's clips belong to another folder");
    }

    #[test]
    fn the_time_in_medals_file_names_is_read_as_local_time() {
        use chrono::{Local, TimeZone};
        let expected = Local.with_ymd_and_hms(2026, 12, 1, 12, 30, 5).unwrap().timestamp();
        assert_eq!(time_from_file_name("MedalTVEmberRun20261201123005123.mp4"), Some(expected));
        assert_eq!(time_from_file_name("EmberRun20261201123005123.mp4"), None);
        assert_eq!(time_from_file_name("MedalTVEmberRun.mp4"), None);
        assert_eq!(time_from_file_name("MedalTVEmberRun20261399123005123.mp4"), None);
    }

    #[test]
    fn file_names_in_other_alphabets_have_no_time_and_do_not_fail() {
        for name in ["MedalTV星庭のクリップ.mp4", "MedalTVÉtéàÀçéèêëîïôûùüÿ.mp4", "MedalTVクリップ12345678901234567.mp4", "MedalTV.mp4", "MedalTV"] {
            let _ = time_from_file_name(name);
        }
        assert_eq!(time_from_file_name("MedalTV星庭のクリップ.mp4"), None);
        assert!(time_from_file_name("MedalTV星庭20261201123005123.mp4").is_some());
    }

    #[test]
    fn times_outside_a_believable_range_are_not_used() {
        let medal = FakeMedal::new();
        medal.add_game("cat-1", "Ember Run", None);
        for n in 1..=4 {
            medal.add_clip(ListedClip::local("Ember Run", Box::leak(format!("MedalTVEmberRun2026120112000000{n}.mp4").into_boxed_str())));
        }
        medal.write_index();
        let mut list: serde_json::Value = serde_json::from_slice(&fs::read(medal.appdata().join("Medal/store/clips.json")).unwrap()).unwrap();
        let times = [json!(1e300), json!(-5), json!(9_999_999_999_999_999u64), json!(86_400)];
        for (entry, t) in list.as_object_mut().unwrap().values_mut().filter(|v| v.is_object()).zip(times) {
            entry["TimeCreated"] = t;
        }
        medal.write_clips_json(&list);
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert_eq!(found.candidates.len(), 4);
        assert!(found.candidates.iter().all(|c| c.created_at.is_none()), "{:?}", found.candidates);
        // The file name's time is used instead.
        assert!(found.candidates.iter().all(|c| time_from_file_name(&c.file_name).is_some()));
    }

    #[test]
    fn an_oversized_list_is_not_read_and_the_folders_are_used() {
        let medal = FakeMedal::new();
        medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
        let mut big = b"{\"x\": \"".to_vec();
        big.resize((LIST_LIMIT + 10) as usize, b'a');
        big.extend_from_slice(b"\"}");
        medal.write_clips_raw(&big);
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert!(!found.index_found);
        assert_eq!(found.candidates.len(), 1);
    }

    #[test]
    fn edits_are_found_beside_the_clips_and_other_medal_folders_stay_out() {
        let medal = FakeMedal::new();
        medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
        medal.write_edit("MedalTVMossLantern20261201120000000.mp4", b"edit");
        medal.write_edit("MedalTVMossLantern20261201130000000.MKV", b"edit mkv");
        medal.write_edit("notes.txt", b"x");
        medal.write_edit("MedalTVMossLantern20261201140000000.jpg", b"x");
        medal.write_edit(".hidden.mp4", b"x");
        medal.write_file("Edits/project/inner.mp4", b"x");
        for other in ["Screenshots/Ember Run/s.mp4", "editor/e.mp4", "Video-Editor/v.mp4", "Temp/t.mp4", ".Thumbnails/a.mp4"] {
            medal.write_file(other, b"x");
        }
        medal.write_index();
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        let names: Vec<(&str, bool)> = found.candidates.iter().map(|c| (c.file_name.as_str(), c.edit)).collect();
        assert_eq!(
            names,
            [
                ("MedalTVEmberRun20261201120000000.mp4", false),
                ("MedalTVMossLantern20261201120000000.mp4", true),
                ("MedalTVMossLantern20261201130000000.MKV", true),
            ]
        );
        let edit = &found.candidates[1];
        assert_eq!((edit.folder.as_str(), edit.game.as_str(), edit.uuid.clone()), ("Edits", "", None), "no game until it is worked out");

        // Without the list, too.
        assert_eq!(discover(medal.folder(), None, Duration::ZERO).unwrap().candidates.len(), 3);
        // The Clips folder chosen itself, with Edits beside it: Medal's folder is used.
        let direct = discover(&medal.folder().join("Clips"), None, Duration::ZERO).unwrap();
        assert_eq!(direct.folder, medal.folder());
        assert_eq!(direct.candidates.iter().filter(|c| c.edit).count(), 2);
        assert_eq!(medal_folder(&medal.folder().join("clips")), medal.folder());
        // A Clips folder without Edits beside it, or another folder: as chosen.
        let plain = tempfile::tempdir().unwrap();
        fs::create_dir_all(plain.path().join("Clips").join("Ember Run")).unwrap();
        assert_eq!(medal_folder(&plain.path().join("Clips")), plain.path().join("Clips"));
        assert_eq!(medal_folder(medal.folder()), medal.folder());
    }

    #[test]
    fn an_edit_never_takes_a_clips_list_entry_by_its_name_nor_a_clip_an_edits() {
        let medal = FakeMedal::new();
        medal.add_game("cat-1", "Ember Run", None);
        // A clip only in Medal's cloud, and an edit file of the same name.
        medal.add_clip(ListedClip::cloud_only("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
        medal.write_edit("MedalTVEmberRun20261201120000000.mp4", b"edit");
        // An edit only in Medal's cloud, and a clip file of the same name in a game folder.
        medal.add_clip(ListedClip { file: false, status: "published", ..ListedClip::edit("MedalTVEmberRun20261201130000000.mp4") });
        medal.write_file("Clips/Ember Run/MedalTVEmberRun20261201130000000.mp4", b"clip");
        medal.write_index();
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert_eq!(found.candidates.len(), 2);
        assert!(found.candidates.iter().all(|c| c.uuid.is_none() && c.title.is_none()), "{:?}", found.candidates);
        assert_eq!(found.cloud_only, 2, "both stay counted as only in the cloud");

        // Within its kind the name join still works: Medal's folder copied elsewhere.
        let copy = tempfile::tempdir().unwrap();
        fs::create_dir_all(copy.path().join("Clips")).unwrap();
        fs::create_dir_all(copy.path().join("Edits")).unwrap();
        fs::write(copy.path().join("Edits").join("MedalTVEmberRun20261201130000000.mp4"), b"edit").unwrap();
        let moved = discover(copy.path(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert_eq!(moved.candidates.len(), 1);
        assert!(moved.candidates[0].edit && moved.candidates[0].uuid.is_some());
    }

    #[test]
    fn medals_own_folders_are_never_games() {
        // A chosen folder without Clips: its subfolders are the game folders, but not Medal's own.
        let dir = tempfile::tempdir().unwrap();
        for rel in ["Ember Run/a.mp4", "Edits/e.mp4", "EDITS2/x.mp4", "Screenshots/s.mp4", "Temp/t.mp4", "editor/x.mp4", "Video-Editor/v.mp4", "projects/p.mp4", "Imported/i.mp4"] {
            let path = rel.split('/').fold(dir.path().to_path_buf(), |p, part| p.join(part));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"x").unwrap();
        }
        let found = discover(dir.path(), None, Duration::ZERO).unwrap();
        let mut folders: Vec<&str> = found.candidates.iter().map(|c| c.folder.as_str()).collect();
        folders.sort();
        assert_eq!(folders, ["EDITS2", "Ember Run"]);
        let mut known: Vec<&str> = found.known_games.iter().map(|g| g.name.as_str()).collect();
        known.sort();
        assert_eq!(known, ["EDITS2", "Ember Run"]);
    }

    #[test]
    fn hidden_and_system_files_in_edits_are_left_out() {
        let medal = FakeMedal::new();
        let seen = medal.write_edit("MedalTVEmberRun20261201120000000.mp4", b"edit");
        let hidden = medal.write_edit("MedalTVEmberRun20261201130000000.mp4", b"edit");
        let system = medal.write_edit("MedalTVEmberRun20261201140000000.mp4", b"edit");
        for (flag, path) in [("+h", &hidden), ("+s", &system)] {
            assert!(std::process::Command::new("attrib").arg(flag).arg(path).status().unwrap().success());
        }
        let found = discover(medal.folder(), None, Duration::ZERO).unwrap();
        let names: Vec<&str> = found.candidates.iter().map(|c| c.file_name.as_str()).collect();
        assert_eq!(names, [seen.file_name().unwrap().to_str().unwrap()]);
        for path in [&hidden, &system] {
            let _ = std::process::Command::new("attrib").args(["-h", "-s"]).arg(path).status();
        }
    }

    #[test]
    fn a_listed_edit_takes_its_game_title_and_time_from_the_list_and_an_unlisted_one_its_file_time() {
        let medal = FakeMedal::new();
        medal.add_game("cat-2", "Moss Lantern", Some("Moss Lantern: Deluxe"));
        medal.add_clip(ListedClip { title: "Best bits", category: "cat-2", ..ListedClip::edit("MedalTVSomething20261201120000000.mp4") });
        medal.add_clip(ListedClip { category: "cat-unknown", ..ListedClip::edit("MedalTVOther20261201120000000.mp4") });
        let loose = medal.write_edit("MedalTVEmberRun20261201130000000.mp4", b"edit");
        medal.write_index();
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        let by = |f: &str| found.candidates.iter().find(|c| c.file_name == f).unwrap().clone();
        let listed = by("MedalTVSomething20261201120000000.mp4");
        assert_eq!((listed.game.as_str(), listed.game_alt.as_deref(), listed.title.as_deref()), ("Moss Lantern", Some("Moss Lantern: Deluxe"), Some("Best bits")));
        assert_eq!(listed.created_at, Some(crate::medal_import::fixture::CREATED));
        assert!(listed.uuid.is_some());
        let unknown_game = by("MedalTVOther20261201120000000.mp4");
        assert_eq!(unknown_game.game, "", "a category Medal's game list lacks is no game");
        assert!(unknown_game.uuid.is_some());
        let unlisted = by("MedalTVEmberRun20261201130000000.mp4");
        assert_eq!((unlisted.created_at, unlisted.uuid.clone()), (None, None));
        let mtime = unix_seconds(fs::metadata(&loose).unwrap().modified().ok());
        assert_eq!(crate::medal_import::created_at(&unlisted), mtime, "an edit's date: the list, else its file time (not its name)");
        assert_eq!((found.cloud_only, found.missing.len()), (0, 0));
    }

    #[test]
    fn the_games_already_known_are_medals_game_list_and_the_clips_folders() {
        let medal = FakeMedal::new();
        medal.add_game("cat-1", "Ember Run", Some("Ember Run: Remastered"));
        medal.add_game("cat-9", "Pale Tide", None);
        medal.add_clip(ListedClip::local("Sky Harbor", "MedalTVSkyHarbor20261201120000000.mp4"));
        fs::create_dir_all(medal.folder().join("Clips").join("Quiet Valley")).unwrap();
        medal.write_index();
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        let mut known: Vec<(String, Option<String>)> = found.known_games.iter().map(|g| (g.name.clone(), g.alt.clone())).collect();
        assert!(found.known_games.iter().take(2).all(|g| g.source == Source::Listed), "Medal's list first");
        known.sort();
        assert_eq!(
            known,
            [
                ("Ember Run".to_string(), Some("Ember Run: Remastered".to_string())),
                ("Pale Tide".to_string(), None),
                ("Quiet Valley".to_string(), None),
                ("Sky Harbor".to_string(), None),
            ]
        );
        let blind = discover(medal.folder(), None, Duration::ZERO).unwrap();
        assert_eq!(blind.known_games.len(), 2, "the folders only");
    }

    #[test]
    fn two_files_never_share_one_entry_of_the_list() {
        let medal = FakeMedal::new();
        medal.add_game("cat-1", "Ember Run", None);
        medal.add_clip(ListedClip { title: "Listed", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
        medal.write_index();
        // The listed file at its own path, and a file of the same name in another game folder.
        medal.write_file("Clips/Other/MedalTVEmberRun20261201120000000.mp4", b"another video");
        let found = discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        let listed: Vec<_> = found.candidates.iter().filter(|c| c.uuid.is_some()).collect();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].folder, "Ember Run");
        // Elsewhere only, twice: neither takes the entry.
        let copy = tempfile::tempdir().unwrap();
        for folder in ["A", "B"] {
            let dir = copy.path().join("Clips").join(folder);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("MedalTVEmberRun20261201120000000.mp4"), folder.as_bytes()).unwrap();
        }
        let found = discover(copy.path(), Some(medal.appdata()), Duration::ZERO).unwrap();
        assert!(found.candidates.iter().all(|c| c.uuid.is_none()));
    }
}
