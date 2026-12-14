//! "Import from Medal": copies the clips Medal keeps on this PC into the library, under their
//! game, with Medal's title and date, marked as imported from Medal.
//!
//! Copy only: nothing in Medal's folders is ever written, moved, renamed or deleted (see
//! `copy`); no Medal account or network service is used. Each clip is copied to a temporary
//! file in its game folder (one the start-up sweep removes), its size checked, its readability
//! checked with FFmpeg, then renamed into place and added to the library together with a record
//! of its source, so a new import skips it (also once deleted in Overworld). A cancel or a
//! failure leaves nothing of the clip being copied.

pub mod copy;
pub mod discover;
pub mod flow;
pub mod games;
#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::error::{AppError, Result};
use crate::library::names::{clip_file_stem, recorder_temp_name, sanitize_file_name, unique_path};
use crate::library::{ImportSource, Library, NewClip};
use crate::types::{Clip, ClipOrigin, Game, ImportIssue, ImportPreview, ImportProgress, ImportSummary};
use copy::CopyError;
use discover::{time_from_file_name, Candidate, Discovery};
use games::GameChoice;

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
pub const MISSING_REASON: &str = "Medal lists it, but its file is not in the folder.";
pub const LONG_PATH_REASON: &str = "Its path in the clips folder would be too long.";
pub const NO_SPACE_REASON: &str = "Not enough free space on the clips folder's drive.";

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

/// Refuses a Medal folder inside the clips folder or the other way round (the rescan would
/// take Medal's files for clips, or the import would read its own copies).
pub fn check_folders(folder: &Path, clips_dir: &Path) -> Result<()> {
    let key = |p: &Path| {
        let text = p.to_string_lossy().to_lowercase();
        format!("{}\\", text.trim_end_matches('\\'))
    };
    let (a, b) = (key(folder), key(clips_dir));
    if a.starts_with(&b) || b.starts_with(&a) {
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
    if c.size == 0 {
        return Ok(Standing::Skip(EMPTY_REASON));
    }
    let recent = now - c.mtime < IN_USE_SECONDS;
    let size_differs = c.listed_size.is_some_and(|s| s != c.size);
    if recent || size_differs {
        return Ok(Standing::Skip(IN_USE_REASON));
    }
    Ok(Standing::New)
}

fn issue(c: &Candidate, reason: &str) -> ImportIssue {
    ImportIssue { file: c.file_name.clone(), reason: reason.to_string() }
}

fn missing_issues(d: &Discovery) -> Vec<ImportIssue> {
    d.missing.iter().map(|file| ImportIssue { file: file.clone(), reason: MISSING_REASON.into() }).collect()
}

/// When the clip was recorded: Medal's list, else the time in its file name, else its file time.
pub fn created_at(c: &Candidate) -> i64 {
    c.created_at.or_else(|| time_from_file_name(&c.file_name)).unwrap_or(c.mtime)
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

fn game_key(c: &Candidate) -> (String, Option<String>) {
    (c.game.clone(), c.game_alt.clone())
}

/// The preview: counts, sizes and what would be skipped. Reads nothing but the listings.
pub fn preview(d: &Discovery, env: &Environment) -> Result<ImportPreview> {
    check_folders(&d.folder, env.clips_dir)?;
    let mut p = ImportPreview {
        folder: d.folder.clone(),
        index_found: d.index_found,
        clips: d.candidates.len() as u32,
        cloud_only: d.cloud_only,
        skipped: missing_issues(d),
        free_bytes: (env.free_space)(env.clips_dir),
        ..Default::default()
    };
    let mut games = std::collections::HashSet::new();
    for c in &d.candidates {
        match standing(c, env.library, env.now)? {
            Standing::New => {
                p.new_clips += 1;
                p.total_bytes += c.size;
                games.insert(game_key(c));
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

/// Imports the new clips of `d`, one at a time. Refused up front when the drive has not the
/// room for them all plus [`SPACE_MARGIN`]; stops when a cancel is asked for or the drive gets
/// too full. Never fails for one clip: its reason goes in the summary.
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
        cloud_only: d.cloud_only,
        skipped: missing_issues(d),
        ..Default::default()
    };
    let mut progress = ImportProgress { total: before.new_clips, bytes_total: before.total_bytes, ..Default::default() };
    report(&progress);

    let library_games = env.library.game_names()?;
    let mut chosen: HashMap<(String, Option<String>), GameChoice> = HashMap::new();
    let mut artwork: Vec<Game> = Vec::new();
    let mut background = false;
    let result = (|| -> Result<()> {
        for (i, c) in d.candidates.iter().enumerate() {
            if cancelled() {
                summary.cancelled = true;
                summary.not_started = remaining_new(&d.candidates[i..], env)?;
                return Ok(());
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
                for rest in &d.candidates[i..] {
                    if standing(rest, env.library, env.now)? == Standing::New {
                        summary.failed.push(issue(rest, NO_SPACE_REASON));
                    }
                }
                return Ok(());
            }
            let want_background = recording();
            if want_background != background {
                set_background(want_background);
                background = want_background;
            }
            let choice = chosen
                .entry(game_key(c))
                .or_insert_with(|| games::choose(&c.game, c.game_alt.as_deref(), installed, &library_games, &mut *search))
                .clone();
            let start_bytes = progress.bytes_done;
            let outcome = import_one(c, &choice.game, env, media, cancelled, library_gate, &mut |copied| {
                progress.bytes_done = start_bytes + copied;
                report(&progress);
            });
            progress.bytes_done = start_bytes + c.size;
            progress.done += 1;
            match outcome {
                Ok(()) => {
                    summary.imported += 1;
                    if choice.wants_artwork() && !artwork.iter().any(|g| g.id == choice.game.id) {
                        artwork.push(choice.game.clone());
                    }
                    changed();
                }
                Err(Outcome::Cancelled) => {
                    summary.cancelled = true;
                    summary.not_started = remaining_new(&d.candidates[i..], env)?;
                    return Ok(());
                }
                Err(Outcome::Skipped(reason)) => summary.skipped.push(issue(c, &reason)),
                Err(Outcome::Failed(reason)) => summary.failed.push(issue(c, &reason)),
            }
            report(&progress);
        }
        Ok(())
    })();
    if background {
        set_background(false);
    }
    result?;
    // Artwork after the copies, so the network is not used while big files copy.
    for game in &artwork {
        fetch_artwork(game);
    }
    Ok(summary)
}

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

fn remaining_new(rest: &[Candidate], env: &Environment) -> Result<u32> {
    let mut n = 0;
    for c in rest {
        if standing(c, env.library, env.now)? == Standing::New {
            n += 1;
        }
    }
    Ok(n)
}

enum Outcome {
    Cancelled,
    Skipped(String),
    Failed(String),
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
    std::fs::create_dir_all(&folder).map_err(|e| Outcome::Failed(format!("The game folder could not be made ({e}).")))?;
    let temp = folder.join(recorder_temp_name("import", std::process::id(), TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)));
    let copy = copy::copy_to_temp(&c.path, temp, c.size, cancelled, progress).map_err(|e| match e {
        CopyError::Cancelled => Outcome::Cancelled,
        CopyError::Source(_) => Outcome::Skipped(IN_USE_REASON.into()),
        CopyError::Destination(e) => Outcome::Failed(format!("The copy could not be written ({e}).")),
    })?;
    // Readability is checked on the copy, so nothing but our read-only copy touches Medal's file.
    let Some(duration_ms) = media.probe(copy.path()) else {
        return Err(Outcome::Skipped(UNREADABLE_REASON.into()));
    };
    let created = created_at(c);
    let name = clip_name(c, &game.name, created);

    let clip = {
        let _gate = library_gate.lock().unwrap_or_else(|p| p.into_inner());
        let _names = crate::recorder::save::NAME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dest = unique_path(&folder, &name, "mp4", |p| p.exists());
        if dest.as_os_str().len() > MAX_DEST_PATH {
            return Err(Outcome::Skipped(LONG_PATH_REASON.into()));
        }
        copy::rename_no_replace(copy.path(), &dest).map_err(|e| Outcome::Failed(format!("The copy could not be named ({e}).")))?;
        copy.keep();
        let stem = dest.file_stem().map_or_else(|| name.clone(), |s| s.to_string_lossy().into_owned());
        let added = env.library.add_imported_clip(
            NewClip {
                path: dest.clone(),
                game_id: game.id.clone(),
                game_name: game.name.clone(),
                name: stem,
                created_at: created,
                duration_ms,
                size_bytes: i64::try_from(c.size).unwrap_or(i64::MAX),
                thumbnail_path: None,
                tracks: Vec::new(),
            },
            &source_of(c),
            env.now,
        );
        match added {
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
