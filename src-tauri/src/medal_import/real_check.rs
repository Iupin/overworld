//! The owner's check of the import against the Medal install on their own PC, into a
//! throwaway library: detect, preview and import through the import's code, with real
//! FFmpeg and the real (throttled) store search, into a new temporary folder and an
//! in-memory database. Medal's clips folder and its `store` files are snapshotted before and
//! after (names, sizes, times; hashes of the list files) and must be unchanged. The temporary
//! folder is deleted at the end. Prints counts only, never names.
//!
//! ```text
//! set OVERWORLD_MEDAL_REAL_CHECK=1
//! rem optional: most bytes to copy (default 20 GiB); a larger library is imported in part
//! set OVERWORLD_MEDAL_REAL_LIMIT_GB=20
//! cargo test --lib real_medal_folder_check -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::flow::FfmpegMedia;
use super::*;
use crate::library::Library;

type Snapshot = BTreeMap<PathBuf, (bool, u64, Option<SystemTime>, Option<SystemTime>, String)>;

/// Every entry under `root` (no file is opened, except the `hashed` ones, which are read).
fn snapshot(root: &Path, hashed: &dyn Fn(&Path) -> bool, out: &mut Snapshot) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let Ok(m) = fs::symlink_metadata(&p) else { continue };
        let hash = if m.is_file() && hashed(&p) {
            fs::read(&p).map(|b| Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()).unwrap_or_default()
        } else {
            String::new()
        };
        out.insert(p.clone(), (m.is_dir(), m.len(), m.modified().ok(), m.created().ok(), hash));
        if m.is_dir() {
            snapshot(&p, hashed, out);
        }
    }
}

fn medal_snapshot(appdata: &Path, folder: &Path) -> Snapshot {
    let mut s = Snapshot::new();
    let store = appdata.join("Medal").join("store");
    for name in ["settings.json", "clips.json", "game.json"] {
        let p = store.join(name);
        if let Ok(m) = fs::metadata(&p) {
            let hash: String = fs::read(&p).map(|b| Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()).unwrap_or_default();
            s.insert(p, (false, m.len(), m.modified().ok(), m.created().ok(), hash));
        }
    }
    snapshot(folder, &|_| false, &mut s);
    s
}

fn count_by(issues: &[ImportIssue]) -> BTreeMap<String, usize> {
    let known = [IN_USE_REASON, EMPTY_REASON, UNREADABLE_REASON, LONG_PATH_REASON, NO_SPACE_REASON];
    let mut out = BTreeMap::new();
    for i in issues {
        let key = if known.contains(&i.reason.as_str()) { i.reason.clone() } else { "other (message not shown)".into() };
        *out.entry(key).or_insert(0) += 1;
    }
    out
}

/// The codec of a copied clip's first video stream (read from the copy, not from Medal's file).
fn codec(ffmpeg: &Path, file: &Path) -> String {
    let out = Command::new(ffmpeg).args(["-hide_banner", "-i"]).arg(file).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stderr).into_owned()).unwrap_or_default();
    text.lines()
        .find(|l| l.contains("Video:"))
        .and_then(|l| l.split("Video:").nth(1))
        .and_then(|v| v.split_whitespace().next())
        .map(|c| c.trim_end_matches(',').to_string())
        .unwrap_or_else(|| "none".into())
}

/// The four steps' share of a set of file names, as `(listed game, file name)`.
fn steps(names: &[(String, String)], known: &edits::Known) -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::new();
    for (listed, file) in names {
        let step = match edits::resolve(file, listed, known) {
            edits::Step::Listed => "1 list",
            edits::Step::Known(_) => "2 known name",
            edits::Step::Split(_) => "3 split (then installed/library/store)",
            edits::Step::Fallback => "4 Medal edits",
        };
        *out.entry(step).or_insert(0) += 1;
    }
    out
}

/// Counts about the edits (and, as a check of the name rules on real names, the clips' names
/// treated as if they were edits). Never prints a name.
fn edit_counts(found: &discover::Discovery) {
    let edit_list: Vec<&Candidate> = found.candidates.iter().filter(|c| c.edit).collect();
    let mut exts: BTreeMap<String, usize> = BTreeMap::new();
    let mut runs: BTreeMap<usize, usize> = BTreeMap::new();
    for c in &edit_list {
        let ext = Path::new(&c.file_name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        *exts.entry(ext).or_insert(0) += 1;
        let stem = Path::new(&c.file_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        *runs.entry(stem.chars().rev().take_while(char::is_ascii_digit).count()).or_insert(0) += 1;
    }
    let installed = crate::detect::watcher::installed_games(&[]);
    let mut all = found.known_games.clone();
    all.extend(installed.iter().map(|g| edits::KnownGame::named(&g.name, edits::Source::Installed)));
    let known = edits::Known::new(all);
    let named: Vec<(String, String)> = edit_list.iter().map(|c| (c.game.clone(), c.file_name.clone())).collect();
    println!(
        "edits: {} ({} listed in Medal's list); extensions {exts:?}; trailing digit runs {runs:?}; steps {:?}; known games {}",
        edit_list.len(),
        edit_list.iter().filter(|c| c.uuid.is_some()).count(),
        steps(&named, &known),
        known.len()
    );
    // The clips' names as if they were edits without a list entry: with every known game, and
    // with only the installed games (no Medal list, no folders), checking the split against
    // the clip's own game.
    let clips: Vec<&Candidate> = found.candidates.iter().filter(|c| !c.edit).collect();
    let as_edits: Vec<(String, String)> = clips.iter().map(|c| (String::new(), c.file_name.clone())).collect();
    let only_installed = edits::Known::new(installed.iter().map(|g| edits::KnownGame::named(&g.name, edits::Source::Installed)).collect());
    let agree = |known: &edits::Known| {
        clips
            .iter()
            .filter(|c| match edits::resolve(&c.file_name, "", known) {
                edits::Step::Known(g) => edits::squash(&g.name) == edits::squash(&c.game) || g.alt.is_some_and(|a| edits::squash(&a) == edits::squash(&c.game)),
                edits::Step::Split(words) => edits::squash(&words) == edits::squash(&c.game),
                _ => false,
            })
            .count()
    };
    println!(
        "clip names as edits: {}; steps with every known game {:?} ({} give the clip's own game); with installed games only {:?} ({} give it)",
        clips.len(),
        steps(&as_edits, &known),
        agree(&known),
        steps(&as_edits, &only_installed),
        agree(&only_installed)
    );
}

#[test]
#[ignore = "reads the Medal install on this PC; the owner's check (see the module docs)"]
fn real_medal_folder_check() {
    if std::env::var("OVERWORLD_MEDAL_REAL_CHECK").as_deref() != Ok("1") {
        eprintln!("set OVERWORLD_MEDAL_REAL_CHECK=1 to run this check");
        return;
    }
    let appdata = PathBuf::from(std::env::var_os("APPDATA").expect("APPDATA"));
    let Some(folder) = discover::detect_folder(&appdata) else {
        println!("Medal's folder: not found from its settings");
        return;
    };
    println!("Medal's folder: found from its settings");
    let before = medal_snapshot(&appdata, &folder);
    println!("snapshot: {} entries", before.len());

    let found = discover::discover(&folder, Some(&appdata), Duration::from_secs(1)).expect("discover");
    let listed_with_file = found.candidates.iter().filter(|c| c.uuid.is_some()).count();
    println!(
        "index read: {}; local clip files: {} ({} matched to the list); cloud-only: {}; listed but missing: {}",
        found.index_found,
        found.candidates.len(),
        listed_with_file,
        found.cloud_only,
        found.missing.len()
    );
    let titled = found.candidates.iter().filter(|c| c.title.as_deref().is_some_and(|t| !t.trim().is_empty())).count();
    let with_time = found.candidates.iter().filter(|c| c.created_at.is_some()).count();
    let with_game_alt = found.candidates.iter().filter(|c| c.game_alt.is_some()).count();
    let size_differs = found.candidates.iter().filter(|c| c.listed_size.is_some_and(|s| s != c.size)).count();
    println!("with a title: {titled}; with the list's time: {with_time}; game with another name: {with_game_alt}; listed size differs: {size_differs}");
    edit_counts(&found);
    let mut games: Vec<&str> = found.candidates.iter().map(|c| c.game.as_str()).collect();
    games.sort_unstable();
    games.dedup();
    println!("games among local clips: {}", games.len());

    let dest = tempfile::Builder::new().prefix("overworld-medal-check-").tempdir().expect("temp");
    let clips_dir = dest.path().join("Clips");
    let thumbs = dest.path().join("thumbs");
    fs::create_dir_all(&clips_dir).unwrap();
    let library = Library::open_in_memory().unwrap();
    let free_space = |d: &Path| crate::ffmpeg::store::free_space(d);
    let now = copy::unix_seconds(Some(SystemTime::now()));
    let env = Environment { library: &library, clips_dir: &clips_dir, free_space: &free_space, now };
    let p = preview(&found, &env).expect("preview");
    println!(
        "preview: new {} from {} games, {:.2} GiB; needs {:.2} GiB, free {:.2} GiB; already {}; cloud-only {}; file gone {}; skipped {:?}",
        p.new_clips,
        p.games,
        p.total_bytes as f64 / (1u64 << 30) as f64,
        p.needed_bytes as f64 / (1u64 << 30) as f64,
        p.free_bytes.unwrap_or(0) as f64 / (1u64 << 30) as f64,
        p.already_imported,
        p.cloud_only,
        p.missing,
        count_by(&p.skipped)
    );

    // Copy at most the limit (smallest clips first, so many clips are tried).
    let limit_gb: u64 = std::env::var("OVERWORLD_MEDAL_REAL_LIMIT_GB").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let free = p.free_bytes.unwrap_or(0).saturating_sub(SPACE_MARGIN);
    let budget = (limit_gb << 30).min(free);
    let mut part = discover::Discovery { candidates: Vec::new(), missing: Vec::new(), ..found.clone() };
    let mut sorted = found.candidates.clone();
    sorted.sort_by_key(|c| c.size);
    let mut used = 0u64;
    for c in sorted {
        if used + c.size <= budget {
            used += c.size;
            part.candidates.push(c);
        }
    }
    println!("importing {} of {} local clips ({:.2} GiB; limit {limit_gb} GiB)", part.candidates.len(), found.candidates.len(), used as f64 / (1u64 << 30) as f64);

    let ffmpeg = crate::editor::samples::ffmpeg();
    let media = FfmpegMedia { ffmpeg: &ffmpeg, thumbs_dir: &thumbs };
    let installed = crate::detect::watcher::installed_games(&[]);
    let never = || false;
    let clock = games::RealClock;
    let mut store = games::StoreSearch::new(&games::http_get, &clock, &never);
    let (mut searches, mut hits) = (0u32, 0u32);
    let mut search = |name: &str| {
        searches += 1;
        let id = store.app_id(name);
        hits += u32::from(id.is_some());
        id
    };
    let artwork = std::cell::Cell::new(0u32);
    let gate = std::sync::Mutex::new(());
    let started = std::time::Instant::now();
    let summary = run(
        &part,
        &env,
        Run {
            media: &media,
            installed: &installed,
            search: &mut search,
            fetch_artwork: &|_| artwork.set(artwork.get() + 1),
            cancelled: &never,
            progress: &mut |_| {},
            library_gate: &gate,
            recording: &|| false,
            background: &|_| {},
            changed: &|| {},
        },
    )
    .expect("import");
    println!(
        "import: {} of {} imported in {:.0} s; already {}; skipped {:?}; failed {:?}; cloud-only {}",
        summary.imported,
        summary.total,
        started.elapsed().as_secs_f64(),
        summary.already_imported,
        count_by(&summary.skipped),
        count_by(&summary.failed),
        summary.cloud_only
    );
    println!("store searches: {searches}, exact matches: {hits}; games given artwork: {}", artwork.get());
    println!("edits: {} of {} imported", summary.imported_edits, summary.edits);

    let clips = library.list_clips().unwrap();
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    let mut game_kinds: BTreeMap<&str, std::collections::BTreeSet<&str>> = BTreeMap::new();
    for c in &clips {
        let kind = c.game_id.split(':').next().unwrap_or("?");
        *by_kind.entry(kind).or_insert(0) += 1;
        game_kinds.entry(kind).or_default().insert(&c.game_id);
    }
    let games_by_kind: BTreeMap<&str, usize> = game_kinds.iter().map(|(k, v)| (*k, v.len())).collect();
    println!("clips by game kind: {by_kind:?}; games by kind: {games_by_kind:?}");
    let medal_named = clips.iter().filter(|c| !c.name.contains(" 20")).count();
    println!(
        "with a thumbnail: {}/{}; with a duration: {}; origin medal: {}; named from Medal's title (roughly): {medal_named}",
        clips.iter().filter(|c| c.thumbnail_path.is_some()).count(),
        clips.len(),
        clips.iter().filter(|c| c.duration_ms > 0).count(),
        clips.iter().filter(|c| c.origin == Some(ClipOrigin::Medal)).count()
    );
    let mut codecs: BTreeMap<String, usize> = BTreeMap::new();
    for c in &clips {
        *codecs.entry(codec(&ffmpeg, &c.path)).or_insert(0) += 1;
    }
    println!("video codecs of the copies: {codecs:?}");

    // A second run copies nothing.
    let again = run(
        &part,
        &env,
        Run {
            media: &media,
            installed: &installed,
            search: &mut |_| None,
            fetch_artwork: &|_| {},
            cancelled: &never,
            progress: &mut |_| {},
            library_gate: &gate,
            recording: &|| false,
            background: &|_| {},
            changed: &|| {},
        },
    )
    .expect("second import");
    println!("second run: imported {}, already {}", again.imported, again.already_imported);

    let after = medal_snapshot(&appdata, &folder);
    let changed: Vec<_> = before.iter().filter(|(k, v)| after.get(*k) != Some(*v)).collect();
    let added = after.keys().filter(|k| !before.contains_key(*k)).count();
    println!("Medal unchanged: {} ({} changed or gone, {} new entries)", changed.is_empty() && added == 0, changed.len(), added);
    let index_changed = changed.iter().any(|(k, _)| k.starts_with(appdata.join("Medal")));
    if !changed.is_empty() || added > 0 {
        println!("(Medal itself may be running and writing; index files changed: {index_changed})");
    }
    drop(library);
    dest.close().expect("delete the temporary library");
    println!("temporary library deleted");
}
