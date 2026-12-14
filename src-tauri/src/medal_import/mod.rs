//! "Import from Medal": copies the clips Medal keeps on this PC into the library, under their
//! game, with Medal's title and date, marked as imported from Medal. The edits in Medal's
//! `Edits` folder go in the same way, under the game `edits::resolve` finds for them.
//!
//! Copy only: nothing in Medal's folders is ever written, moved, renamed or deleted (see
//! `copy`); no Medal account or network service is used. Each clip is copied to a temporary
//! file in its game folder (one the start-up sweep removes), its size checked, its readability
//! checked with FFmpeg, then renamed into place and added to the library together with a record
//! of its source, so a new import skips it (also once deleted in Overworld). A cancel or a
//! failure leaves nothing of the clip being copied.

pub mod copy;
pub mod discover;
pub mod edits;
pub mod flow;
pub mod folders;
pub mod games;
#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
mod real_check;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::error::{AppError, Result};
use crate::library::names::{clip_file_stem, recorder_temp_name, sanitize_file_name, unique_path};
use crate::library::{ImportSource, Library, NewClip};
use crate::types::{Clip, ClipOrigin, Game, ImportIssue, ImportPreview, ImportProgress, ImportSummary};
use copy::CopyError;
use discover::{time_from_file_name, Candidate, Discovery};
use edits::{Known, KnownGame, Source};
use games::{GameChoice, MatchedBy};

/// A file modified more recently than this (seconds) may still be being written by Medal.
pub const IN_USE_SECONDS: i64 = 60;
/// Free space the import leaves on the clips folder's drive beyond the clips it copies.
pub const SPACE_MARGIN: u64 = 2 * 1024 * 1024 * 1024;
/// Free space each file needs beyond its own size before it is copied (other recordings may be
/// saving meanwhile).
pub const FILE_MARGIN: u64 = 512 * 1024 * 1024;
/// Longest destination path accepted (Windows' classic limit, with room for the temp name).
const MAX_DEST_PATH: usize = 250;

pub const IN_USE_REASON: &str = "Medal may still be writing it; try again later.";
pub const EMPTY_REASON: &str = "The file is empty.";
pub const UNREADABLE_REASON: &str = "It is not a video Overworld can read.";
pub const LONG_PATH_REASON: &str = "Its path in the clips folder would be too long.";
pub const NO_SPACE_REASON: &str = "Not enough free space on the clips folder's drive.";
pub const CONTAINER_REASON: &str = "Overworld imports MP4 video files only.";
pub const INTERNAL_REASON: &str = "An error inside Overworld stopped the import here (see the log).";

/// Refusals of features that rely on Overworld's own audio-track layout.
pub const NO_EDITOR_MESSAGE: &str =
    "[import-unsupported] Clips imported from Medal cannot be opened in the Editor. Play, trim, rename, tags and delete work.";
pub const NO_MIX_MESSAGE: &str =
    "[import-unsupported] Clips imported from Medal keep their own sound; their audio tracks cannot be switched.";

/// Refuses the Editor for an imported clip.
pub fn refuse_editor(clip: &Clip) -> Result<()> {
    match clip.origin {
        Some(_) => Err(AppError::InvalidInput(NO_EDITOR_MESSAGE.into())),
        None => Ok(()),
    }
}

/// Refuses a change of the audio mix for an imported clip.
pub fn refuse_mix(clip: &Clip) -> Result<()> {
    match clip.origin {
        Some(_) => Err(AppError::InvalidInput(NO_MIX_MESSAGE.into())),
        None => Ok(()),
    }
}

/// What reads clips: FFmpeg in the app, a fake in tests.
pub trait Media {
    /// The clip's length in ms if it is a readable video (a duration and a video stream).
    fn probe(&self, file: &Path) -> Option<i64>;
    /// A thumbnail of the clip, if one can be made.
    fn thumbnail(&self, clip: &Path, duration_ms: i64) -> Option<PathBuf>;
}

/// What preview and import both need.
pub struct Environment<'a> {
    pub library: &'a Library,
    pub clips_dir: &'a Path,
    pub free_space: &'a dyn Fn(&Path) -> Option<u64>,
    /// Now, Unix seconds.
    pub now: i64,
}

/// Refuses a Medal folder that is the clips folder, inside it or around it, however either is
/// spelled (see `folders`): the rescan would take Medal's files for clips, the import would
/// read its own copies, or it would write into Medal's folder.
pub fn check_folders(folder: &Path, clips_dir: &Path) -> Result<()> {
    if folders::overlap(folder, clips_dir) {
        return Err(AppError::InvalidInput(
            "[import-folder] Medal's folder and Overworld's clips folder must not be inside each other.".into(),
        ));
    }
    Ok(())
}

/// How a found clip stands before anything is copied.
#[derive(Debug, PartialEq)]
enum Standing {
    New,
    AlreadyImported,
    Skip(&'static str),
}

fn source_of(c: &Candidate) -> ImportSource {
    ImportSource {
        origin: ClipOrigin::Medal,
        key: match &c.uuid {
            Some(uuid) => format!("medal:{uuid}"),
            None => ImportSource::file_key(&c.path, c.size, c.mtime),
        },
        path: c.path.clone(),
        size: c.size,
        mtime: c.mtime,
    }
}

fn standing(c: &Candidate, library: &Library, now: i64) -> Result<Standing> {
    if library.was_imported(&source_of(c))? {
        return Ok(Standing::AlreadyImported);
    }
    if !edits::is_mp4(&c.path) {
        return Ok(Standing::Skip(CONTAINER_REASON));
    }
    if c.size == 0 {
        return Ok(Standing::Skip(EMPTY_REASON));
    }
    // Written in the last minute (either way, for a clock that is off): Medal may still be
    // writing it. An older file is not, whatever Medal's list says about its size (the copy
    // itself refuses a file that changes).
    if (now - c.mtime).abs() < IN_USE_SECONDS {
        return Ok(Standing::Skip(IN_USE_REASON));
    }
    Ok(Standing::New)
}

fn issue(c: &Candidate, reason: &str) -> ImportIssue {
    ImportIssue { file: c.file_name.clone(), reason: reason.to_string() }
}


/// When the clip was recorded: Medal's list, else the time in its file name, else its file time.
/// An edit: Medal's list, else its file time (its name holds the time of the clip it was cut
/// from).
pub fn created_at(c: &Candidate) -> i64 {
    c.created_at.or_else(|| if c.edit { None } else { time_from_file_name(&c.file_name) }).unwrap_or(c.mtime)
}

/// The clip's name in Overworld: Medal's title unless it is empty or "Untitled", else
/// Overworld's usual "<Game> YYYY-MM-DD HH-mm-ss" (local time of `created`). File-name safe.
pub fn clip_name(c: &Candidate, game_name: &str, created: i64) -> String {
    match c.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() && !title.eq_ignore_ascii_case("untitled") => sanitize_file_name(title),
        _ => {
            use chrono::TimeZone;
            let local = chrono::Local.timestamp_opt(created, 0).single().map(|t| t.naive_local()).unwrap_or_default();
            clip_file_stem(game_name, local)
        }
    }
}

/// What a clip's game is looked up by (the same query gives the same game).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum GameQuery {
    /// A Medal game name and its other name: a clip's game, an edit's listed or known game.
    Medal(String, Option<String>),
    /// An edit's name split into words (step 3); "Medal edits" when nothing matches.
    Split(String),
    /// "Medal edits" (step 4).
    Edits,
}

fn game_query(c: &Candidate, known: &Known) -> GameQuery {
    if !c.edit {
        return GameQuery::Medal(c.game.clone(), c.game_alt.clone());
    }
    match edits::resolve(&c.file_name, &c.game, known) {
        edits::Step::Listed => GameQuery::Medal(c.game.clone(), c.game_alt.clone()),
        edits::Step::Known(g) => GameQuery::Medal(g.name, g.alt),
        edits::Step::Split(words) => GameQuery::Split(words),
        edits::Step::Fallback => GameQuery::Edits,
    }
}

/// `games::choose` once per looked-up name pair: a split name and the same Medal name are one
/// lookup (the store is asked once).
type Choices = HashMap<(String, Option<String>), GameChoice>;

fn choose_game(q: &GameQuery, chosen: &mut Choices, installed: &[Game], library: &[(String, String)], search: &mut dyn FnMut(&str) -> Option<u32>) -> GameChoice {
    let fallback = || GameChoice { game: edits::edits_game(), by: MatchedBy::Unmatched };
    let mut lookup = |name: &str, alt: Option<&str>| {
        chosen
            .entry((name.to_string(), alt.map(str::to_string)))
            .or_insert_with(|| games::choose(name, alt, installed, library, &mut *search))
            .clone()
    };
    match q {
        GameQuery::Medal(name, alt) => lookup(name, alt.as_deref()),
        GameQuery::Split(words) => match lookup(words, None) {
            c if c.by == MatchedBy::Unmatched => fallback(),
            c => c,
        },
        GameQuery::Edits => fallback(),
    }
}

/// The games known before any edit is looked at: Medal's game list, the `Clips` folders, the
/// library's games and (during an import) the installed games.
fn known_games(d: &Discovery, library: &[(String, String)], installed: &[Game]) -> Known {
    let mut known = d.known_games.clone();
    known.extend(library.iter().map(|(_, name)| KnownGame::named(name, Source::Library)));
    known.extend(installed.iter().map(|g| KnownGame::named(&g.name, Source::Installed)));
    Known::new(known)
}

/// The preview: counts, sizes and what would be skipped. Reads nothing but the listings.
pub fn preview(d: &Discovery, env: &Environment) -> Result<ImportPreview> {
    check_folders(&d.folder, env.clips_dir)?;
    let mut p = ImportPreview {
        folder: d.folder.clone(),
        index_found: d.index_found,
        clips: d.candidates.len() as u32,
        edits: d.candidates.iter().filter(|c| c.edit).count() as u32,
        cloud_only: d.cloud_only,
        missing: d.missing.len() as u32,
        free_bytes: (env.free_space)(env.clips_dir),
        ..Default::default()
    };
    // Installed games are looked at during the import only; the store is not searched here.
    let known = known_games(d, &env.library.game_names()?, &[]);
    let mut games = std::collections::HashSet::new();
    for c in &d.candidates {
        match standing(c, env.library, env.now)? {
            Standing::New => {
                p.new_clips += 1;
                p.new_edits += u32::from(c.edit);
                p.total_bytes += c.size;
                // An edit whose split name only the store (or an installed game) could match is
                // counted with "Medal edits": the preview looks at neither.
                games.insert(match game_query(c, &known) {
                    GameQuery::Split(_) => GameQuery::Edits,
                    q => q,
                });
            }
            Standing::AlreadyImported => p.already_imported += 1,
            Standing::Skip(reason) => p.skipped.push(issue(c, reason)),
        }
    }
    p.games = games.len() as u32;
    p.needed_bytes = if p.new_clips > 0 { p.total_bytes + SPACE_MARGIN } else { 0 };
    Ok(p)
}

/// What an import runs with, beside [`Environment`].
pub struct Run<'a> {
    pub media: &'a dyn Media,
    /// The installed games (Steam, Epic, manual).
    pub installed: &'a [Game],
    /// Steam store search for an exact name (see `games::StoreSearch`).
    pub search: &'a mut dyn FnMut(&str) -> Option<u32>,
    /// Fetches and caches a game's artwork and theme (once per matched game).
    pub fetch_artwork: &'a dyn Fn(&Game),
    pub cancelled: &'a dyn Fn() -> bool,
    pub progress: &'a mut dyn FnMut(&ImportProgress),
    /// Held while a copied clip is renamed into place and added (rescans and moves hold it).
    pub library_gate: &'a Mutex<()>,
    /// Whether something is being recorded now (the copy then runs at background priority).
    pub recording: &'a dyn Fn() -> bool,
    /// Turns background I/O priority on or off for this thread.
    pub background: &'a dyn Fn(bool),
    /// A clip was added (the UI reloads).
    pub changed: &'a dyn Fn(),
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Background mode for the copying thread, switched off again however the import ends (also
/// when it unwinds).
struct Background<'a> {
    on: Cell<bool>,
    set: &'a dyn Fn(bool),
}

impl Background<'_> {
    fn want(&self, on: bool) {
        if on != self.on.get() {
            (self.set)(on);
            self.on.set(on);
        }
    }
}

impl Drop for Background<'_> {
    fn drop(&mut self) {
        if self.on.get() {
            (self.set)(false);
        }
    }
}

/// Why an import ended before the last clip.
#[derive(Clone, Copy, PartialEq)]
enum Stop {
    Cancelled,
    NoSpace,
    Internal,
}

/// Imports the new clips of `d`, one at a time. Refused up front when the drive has not the
/// room for them all plus [`SPACE_MARGIN`]; stops when a cancel is asked for, the drive gets
/// too full, or something inside fails unexpectedly (a panic is caught and reported for that
/// clip). Never fails for one clip: its reason goes in the summary. However it ends, every
/// clip found is counted once: imported, already imported, skipped, failed or not started.
pub fn run(d: &Discovery, env: &Environment, r: Run) -> Result<ImportSummary> {
    let Run { media, installed, search, fetch_artwork, cancelled, progress: report, library_gate, recording, background: set_background, changed } = r;
    let before = preview(d, env)?;
    if before.new_clips > 0 {
        if let Some(free) = before.free_bytes {
            if free < before.needed_bytes {
                return Err(AppError::InvalidInput(format!(
                    "[import-space] The clips need {} GB free on the clips folder's drive (with room to spare); {} GB are free.",
                    gb(before.needed_bytes),
                    gb(free)
                )));
            }
        }
    }
    let mut summary = ImportSummary {
        total: d.candidates.len() as u32,
        edits: d.candidates.iter().filter(|c| c.edit).count() as u32,
        cloud_only: d.cloud_only,
        missing: d.missing.len() as u32,
        index_found: d.index_found,
        ..Default::default()
    };
    let mut progress = ImportProgress { total: before.new_clips, bytes_total: before.total_bytes, ..Default::default() };
    report(&progress);

    let library_games = env.library.game_names()?;
    let known = known_games(d, &library_games, installed);
    let mut chosen: Choices = HashMap::new();
    let mut artwork: Vec<Game> = Vec::new();
    let background = Background { on: Cell::new(false), set: set_background };
    let mut stop: Option<(usize, Stop)> = None;
    for (i, c) in d.candidates.iter().enumerate() {
        if cancelled() {
            stop = Some((i, Stop::Cancelled));
            break;
        }
        match standing(c, env.library, env.now)? {
            Standing::AlreadyImported => {
                summary.already_imported += 1;
                continue;
            }
            Standing::Skip(reason) => {
                summary.skipped.push(issue(c, reason));
                continue;
            }
            Standing::New => {}
        }
        if (env.free_space)(env.clips_dir).is_some_and(|free| free < c.size + FILE_MARGIN) {
            stop = Some((i, Stop::NoSpace));
            break;
        }
        background.want(recording());
        let start_bytes = progress.bytes_done;
        let attempt = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let choice = choose_game(&game_query(c, &known), &mut chosen, installed, &library_games, &mut *search);
            let outcome = import_one(c, &choice.game, env, media, cancelled, library_gate, &mut |copied| {
                // A recording that starts during a long copy lowers it from the next chunk on.
                background.want(recording());
                progress.bytes_done = start_bytes + copied;
                report(&progress);
            });
            (choice, outcome)
        }));
        progress.bytes_done = start_bytes + c.size;
        progress.done += 1;
        match attempt {
            Err(panic) => {
                let what = panic
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                crate::applog::error(&format!("Medal import stopped by an internal error: {what}"));
                summary.failed.push(issue(c, INTERNAL_REASON));
                stop = Some((i + 1, Stop::Internal));
                break;
            }
            Ok((choice, Ok(()))) => {
                summary.imported += 1;
                summary.imported_edits += u32::from(c.edit);
                if choice.wants_artwork() && !artwork.iter().any(|g| g.id == choice.game.id) {
                    artwork.push(choice.game.clone());
                }
                changed();
            }
            Ok((_, Err(Outcome::Cancelled))) => {
                stop = Some((i, Stop::Cancelled));
                break;
            }
            Ok((_, Err(Outcome::Skipped(reason)))) => summary.skipped.push(issue(c, &reason)),
            Ok((_, Err(Outcome::Failed(reason)))) => summary.failed.push(issue(c, &reason)),
        }
        report(&progress);
    }
    drop(background);
    if let Some((from, why)) = stop {
        summary.cancelled = why == Stop::Cancelled;
        for rest in &d.candidates[from..] {
            match standing(rest, env.library, env.now)? {
                Standing::AlreadyImported => summary.already_imported += 1,
                Standing::Skip(reason) => summary.skipped.push(issue(rest, reason)),
                Standing::New if why == Stop::NoSpace => summary.failed.push(issue(rest, NO_SPACE_REASON)),
                Standing::New => summary.not_started += 1,
            }
        }
    }
    // Artwork after the copies, so the network is not used while big files copy.
    for game in &artwork {
        fetch_artwork(game);
    }
    Ok(summary)
}

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

enum Outcome {
    Cancelled,
    Skipped(String),
    Failed(String),
}

/// Space a name needs beyond its stem: ".mp4" and a collision suffix up to " (999)".
const NAME_EXTRA: usize = ".mp4".len() + " (999)".len();
/// The shortest stem worth keeping when a name is shortened to fit.
const MIN_STEM: usize = 12;

/// `name` shortened (at a character boundary) so a clip in `folder` stays within
/// [`MAX_DEST_PATH`]; `None` when the folder leaves no room for a name or for the temporary
/// copy.
fn fit_name(folder: &Path, name: &str) -> Option<String> {
    let folder_len = folder.as_os_str().len() + 1;
    let temp_len = recorder_temp_name("import", u32::MAX, u64::MAX).len();
    if folder_len + temp_len > MAX_DEST_PATH {
        return None;
    }
    let room = MAX_DEST_PATH.checked_sub(folder_len + NAME_EXTRA)?;
    if room < MIN_STEM {
        return None;
    }
    let mut fitted = String::new();
    for ch in name.chars() {
        if fitted.len() + ch.len_utf8() > room {
            break;
        }
        fitted.push(ch);
    }
    let fitted = fitted.trim_end_matches([' ', '.']).to_string();
    Some(if fitted.is_empty() { "Clip".into() } else { fitted })
}

/// A copy an earlier import renamed into place but never recorded (the app stopped in
/// between): a file at `name` (or a collision name) in `folder` with the source's size and
/// modified time, which the copy keeps.
fn leftover(folder: &Path, name: &str, c: &Candidate) -> Option<PathBuf> {
    (1..=20)
        .map(|n| if n == 1 { folder.join(format!("{name}.mp4")) } else { folder.join(format!("{name} ({n}).mp4")) })
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == c.size && copy::unix_seconds(m.modified().ok()) == c.mtime)
        })
}

/// The first free `folder\name[ (n)].mp4`: no file and no library row has it (a row whose file
/// is gone would make the insert fail on every run). The first failed library check ends the
/// search with its error, so a database that keeps failing cannot keep the search (and the
/// locks its caller holds) going forever.
fn free_dest(folder: &Path, name: &str, in_library: impl Fn(&Path) -> Result<bool>) -> Result<PathBuf> {
    let failed = Cell::new(None);
    let dest = unique_path(folder, name, "mp4", |p| {
        p.exists()
            || match in_library(p) {
                Ok(taken) => taken,
                Err(e) => {
                    failed.set(Some(e));
                    false
                }
            }
    });
    match failed.into_inner() {
        Some(e) => Err(e),
        None => Ok(dest),
    }
}

fn new_clip(c: &Candidate, game: &Game, path: PathBuf, name: String, created: i64, duration_ms: i64) -> NewClip {
    NewClip {
        path,
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        name,
        created_at: created,
        duration_ms,
        size_bytes: i64::try_from(c.size).unwrap_or(i64::MAX),
        thumbnail_path: None,
        tracks: Vec::new(),
    }
}

/// Copies one clip into `game`'s folder and adds it to the library.
fn import_one(
    c: &Candidate,
    game: &Game,
    env: &Environment,
    media: &dyn Media,
    cancelled: &dyn Fn() -> bool,
    library_gate: &Mutex<()>,
    progress: &mut dyn FnMut(u64),
) -> std::result::Result<(), Outcome> {
    let folder = env.clips_dir.join(sanitize_file_name(&game.name));
    let created = created_at(c);
    // The name is fitted before anything is copied, so a long title shortens rather than
    // fails after the copy.
    let Some(name) = fit_name(&folder, &clip_name(c, &game.name, created)) else {
        return Err(Outcome::Skipped(LONG_PATH_REASON.into()));
    };
    std::fs::create_dir_all(&folder).map_err(|e| Outcome::Failed(format!("The game folder could not be made ({e}).")))?;

    if let Some(path) = leftover(&folder, &name, c) {
        if let Some(duration_ms) = media.probe(&path) {
            let stem = path.file_stem().map_or_else(|| name.clone(), |s| s.to_string_lossy().into_owned());
            let adopted = {
                let _gate = library_gate.lock().unwrap_or_else(|p| p.into_inner());
                env.library.adopt_imported_file(new_clip(c, game, path.clone(), stem, created, duration_ms), &source_of(c), env.now)
            };
            if let Ok(clip) = adopted {
                if clip.thumbnail_path.is_none() {
                    if let Some(thumbnail) = media.thumbnail(&clip.path, duration_ms) {
                        let _ = env.library.fill_missing_media(clip.id, None, &[], Some(&thumbnail));
                    }
                }
                return Ok(());
            }
        }
    }

    let temp = folder.join(recorder_temp_name("import", std::process::id(), TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)));
    let copy = copy::copy_to_temp(&c.path, temp, c.size, cancelled, progress).map_err(|e| match e {
        CopyError::Cancelled => Outcome::Cancelled,
        CopyError::InUse => Outcome::Skipped(IN_USE_REASON.into()),
        CopyError::Source(why) => Outcome::Skipped(format!("It could not be read ({why}).")),
        CopyError::Destination(e) => Outcome::Failed(format!("The copy could not be written ({e}).")),
    })?;
    // Readability is checked on the copy, so nothing but our read-only copy touches Medal's file.
    let Some(duration_ms) = media.probe(copy.path()) else {
        return Err(Outcome::Skipped(UNREADABLE_REASON.into()));
    };

    let clip = {
        let _gate = library_gate.lock().unwrap_or_else(|p| p.into_inner());
        let _names = crate::recorder::save::NAME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // A failed library check fails this clip; the temporary copy is removed on return.
        let dest = free_dest(&folder, &name, |p| env.library.has_clip_at(p))
            .map_err(|e| Outcome::Failed(format!("It could not be added to the library ({e}).")))?;
        if dest.as_os_str().len() > MAX_DEST_PATH {
            return Err(Outcome::Skipped(LONG_PATH_REASON.into()));
        }
        copy::rename_no_replace(copy.path(), &dest).map_err(|e| Outcome::Failed(format!("The copy could not be named ({e}).")))?;
        copy.keep();
        let stem = dest.file_stem().map_or_else(|| name.clone(), |s| s.to_string_lossy().into_owned());
        match env.library.add_imported_clip(new_clip(c, game, dest.clone(), stem, created, duration_ms), &source_of(c), env.now) {
            Ok(clip) => clip,
            Err(e) => {
                // Our own copy, never Medal's file.
                let _ = std::fs::remove_file(&dest);
                return Err(Outcome::Failed(format!("It could not be added to the library ({e}).")));
            }
        }
    };
    if let Some(thumbnail) = media.thumbnail(&clip.path, duration_ms) {
        let _ = env.library.fill_missing_media(clip.id, None, &[], Some(&thumbnail));
    }
    Ok(())
}
