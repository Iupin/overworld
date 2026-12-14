//! Preview media for the editor: per source track an audio file the webview's `<audio>`
//! plays and its waveform peaks, and one filmstrip sprite of the video.
//!
//! Everything is cached in `<cache root>/<clip id>-<key>/`, the key a hash of the clip's
//! path, size and modification time, so an edited or replaced file gets fresh media. The
//! folder's `media.json` (written last, atomically) is the proof that it is complete: a
//! folder without it is rebuilt from scratch. Callers serialise work per clip (see
//! `Editor`); this module does not lock.
//!
//! Per track one ffmpeg run decodes the track once and writes two outputs: FLAC (lossless,
//! quick to write, played by WebView2's `<audio>`) and 8 kHz mono 16-bit samples on stdout
//! for the peaks. Both go through `aresample=async=1:first_pts=0`, so the audio file starts
//! at clip time 0 exactly like the export's tracks (no reliance on the browser honouring
//! the MP4's edit lists). The filmstrip decodes key frames only (the recorder writes one
//! about every second) and tiles them into one JPEG.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;

use serde::{Deserialize, Serialize};

use super::model::EditProject;
use super::probe::{self, MediaFacts, SourceTrack};
use crate::applog;
use crate::error::{AppError, Result};
use crate::recorder::child;
use crate::types::Clip;

/// Waveform peaks per second of source.
pub const PEAKS_PER_S: f64 = 100.0;
/// Sample rate of the decode the peaks come from.
const PEAK_RATE: usize = 8_000;
/// Filmstrip tile width (px); the height follows the clip's aspect ratio.
pub const TILE_WIDTH: u32 = 160;
/// At most this many filmstrip tiles.
pub const MAX_TILES: u32 = 120;
/// Tiles per sprite row.
const COLUMNS: u32 = 10;
/// Filmstrip intervals (s) to choose from: the smallest that keeps the count in bounds.
const INTERVALS: [u32; 12] = [1, 2, 3, 5, 10, 15, 20, 30, 60, 120, 300, 600];
const MANIFEST: &str = "media.json";
/// At most this many ffmpeg processes prepare one clip's media at a time.
const WORKERS: usize = 3;
/// Longest an ffmpeg run of the preparation may take.
const RUN_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filmstrip {
    pub path: PathBuf,
    pub tile_width: u32,
    pub tile_height: u32,
    pub columns: u32,
    pub rows: u32,
    pub count: u32,
    /// Tile `i` shows the clip at `i * interval_s`.
    pub interval_s: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackMedia {
    /// The library's track index (1-based; the file's audio stream `index`).
    pub index: u32,
    pub label: String,
    pub audio_path: PathBuf,
    /// 0..1, `PEAKS_PER_S` per second of source, `round(duration_s * 100)` values.
    pub peaks: Vec<f32>,
}

/// What `editor_open` returns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorMedia {
    pub clip_id: i64,
    pub duration_s: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_path: PathBuf,
    pub tracks: Vec<TrackMedia>,
    pub filmstrip: Option<Filmstrip>,
    /// The saved draft, if it still fits the clip. Never stored in the cache.
    #[serde(default, skip_deserializing)]
    pub project: Option<EditProject>,
}

/// The filmstrip's layout for a clip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilmstripPlan {
    pub interval_s: u32,
    pub count: u32,
    pub columns: u32,
    pub rows: u32,
    pub tile_width: u32,
    pub tile_height: u32,
}

/// The smallest interval from `INTERVALS` giving at most `MAX_TILES` tiles (one tile per
/// interval started before the end), tiles `TILE_WIDTH` wide with the clip's aspect ratio
/// (height even). `None` for an empty clip or one without a size.
pub fn filmstrip_plan(duration_s: f64, width: u32, height: u32) -> Option<FilmstripPlan> {
    if duration_s <= 0.0 || width == 0 || height == 0 {
        return None;
    }
    let tiles = |n: u32| ((duration_s / f64::from(n)).ceil() as u32).max(1);
    let interval_s = INTERVALS
        .iter()
        .copied()
        .find(|&n| tiles(n) <= MAX_TILES)
        .unwrap_or_else(|| (duration_s / f64::from(MAX_TILES)).ceil() as u32);
    let count = tiles(interval_s).min(MAX_TILES);
    let columns = count.min(COLUMNS);
    let tile_height =
        ((f64::from(TILE_WIDTH) * f64::from(height) / f64::from(width) / 2.0).round() as u32 * 2).max(2);
    Some(FilmstripPlan {
        interval_s,
        count,
        columns,
        rows: count.div_ceil(columns),
        tile_width: TILE_WIDTH,
        tile_height,
    })
}

/// Waveform peaks from 8 kHz mono samples: the largest magnitude of each 1/100 s, scaled
/// to 0..1 and rounded to 0.001; exactly `count` values (missing audio is silence).
pub fn peaks(samples: &[i16], count: usize) -> Vec<f32> {
    let per = PEAK_RATE / PEAKS_PER_S as usize;
    let mut out: Vec<f32> = samples
        .chunks(per)
        .take(count)
        .map(|chunk| {
            let max = chunk.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            ((f64::from(max) / 32768.0 * 1000.0).round() / 1000.0).min(1.0) as f32
        })
        .collect();
    out.resize(count, 0.0);
    out
}

/// The number of peaks for a clip of `duration_s`.
pub fn peak_count(duration_s: f64) -> usize {
    (duration_s * PEAKS_PER_S).round().max(0.0) as usize
}

/// The cache folder name of a clip file: `<id>-<hash of path, size, mtime>`.
pub fn cache_key(clip_id: i64, path: &Path, size: u64, mtime_ms: u128) -> String {
    let mut bytes = path.to_string_lossy().to_lowercase().into_bytes();
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&mtime_ms.to_le_bytes());
    let hash = bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    format!("{clip_id}-{hash:016x}")
}

/// The cache folder of `clip` as its file is now.
pub fn cache_dir(root: &Path, clip: &Clip) -> Result<PathBuf> {
    let meta = std::fs::metadata(&clip.path)?;
    let mtime_ms = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Ok(root.join(cache_key(clip.id, &clip.path, meta.len(), mtime_ms)))
}

/// The preview media of `clip`, from the cache or made now. Removes the clip's other
/// (stale) cache folders. The result's `project` is `None`.
pub fn prepare(ffmpeg: &Path, clip: &Clip, root: &Path) -> Result<EditorMedia> {
    let dir = cache_dir(root, clip)?;
    let media = match load(&dir) {
        Some(media) => media,
        None => build(ffmpeg, clip, &dir)?,
    };
    remove_clip_except(root, clip.id, Some(&dir));
    Ok(media)
}

fn load(dir: &Path) -> Option<EditorMedia> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    let media: EditorMedia = serde_json::from_str(&text).ok()?;
    let files_there = media.tracks.iter().all(|t| t.audio_path.is_file())
        && media.filmstrip.as_ref().is_none_or(|f| f.path.is_file());
    files_there.then_some(media)
}

fn build(ffmpeg: &Path, clip: &Clip, dir: &Path) -> Result<EditorMedia> {
    let started = Instant::now();
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    let facts = probe::media_facts(&probe::probe(ffmpeg, &clip.path)?, &clip.tracks)?;
    let count = peak_count(facts.duration_s);
    // The filmstrip first (it is the slowest), then the tracks, on at most `WORKERS`
    // ffmpeg processes at a time.
    let jobs = facts.tracks.len() + 1;
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result<TrackMedia>>>> = Mutex::new((0..facts.tracks.len()).map(|_| None).collect());
    let strip: Mutex<Option<Filmstrip>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(jobs) {
            scope.spawn(|| loop {
                let job = next.fetch_add(1, Ordering::SeqCst);
                if job >= jobs {
                    break;
                }
                if job == 0 {
                    let made = filmstrip(ffmpeg, &clip.path, &facts, dir);
                    *strip.lock().unwrap_or_else(|p| p.into_inner()) = made;
                } else {
                    let made = track_media(ffmpeg, &clip.path, &facts.tracks[job - 1], dir, count);
                    results.lock().unwrap_or_else(|p| p.into_inner())[job - 1] = Some(made);
                }
            });
        }
    });
    let tracks: Result<Vec<TrackMedia>> = results
        .into_inner()
        .unwrap_or_else(|p| p.into_inner())
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Err(AppError::Ffmpeg("track preparation did not run".into()))))
        .collect();
    let filmstrip = strip.into_inner().unwrap_or_else(|p| p.into_inner());
    let media = EditorMedia {
        clip_id: clip.id,
        duration_s: facts.duration_s,
        width: facts.width,
        height: facts.height,
        fps: facts.fps.as_f64(),
        video_path: clip.path.clone(),
        tracks: tracks?,
        filmstrip,
        project: None,
    };
    let manifest = dir.join(MANIFEST);
    let temp = dir.join(format!("{MANIFEST}.tmp"));
    std::fs::write(&temp, serde_json::to_vec(&media).map_err(|e| AppError::Io(std::io::Error::other(e)))?)?;
    std::fs::rename(&temp, &manifest)?;
    applog::info(&format!(
        "editor: prepared clip {} ({:.0} s, {} tracks) in {:.2} s",
        clip.id,
        facts.duration_s,
        media.tracks.len(),
        started.elapsed().as_secs_f64()
    ));
    Ok(media)
}

/// The track's FLAC file and its peaks, from one decode.
fn track_media(ffmpeg: &Path, clip: &Path, track: &SourceTrack, dir: &Path, count: usize) -> Result<TrackMedia> {
    let audio_path = dir.join(format!("track-{}.flac", track.index));
    let map = format!("0:a:{}", track.stream);
    let align = "aresample=async=1:first_pts=0";
    let args: Vec<String> = [
        "-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-i",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([clip.to_string_lossy().into_owned()])
    .chain(
        [
            "-vn", "-sn", "-dn", "-map", &map, "-af", align, "-c:a", "flac", "-compression_level",
            "0", "-sample_fmt", "s16",
        ]
        .iter()
        .map(|s| s.to_string()),
    )
    .chain([audio_path.to_string_lossy().into_owned()])
    .chain(
        [
            "-vn", "-sn", "-dn", "-map", &map, "-af", &format!("{align},aresample={PEAK_RATE}"),
            "-ac", "1", "-c:a", "pcm_s16le", "-f", "s16le", "pipe:1",
        ]
        .iter()
        .map(|s| s.to_string()),
    )
    .collect();
    let raw = run_capture(ffmpeg, &args)?;
    let samples: Vec<i16> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    Ok(TrackMedia {
        index: track.index,
        label: track.label.clone(),
        audio_path,
        peaks: peaks(&samples, count),
    })
}

/// The filmstrip sprite, or `None` if it could not be made (the editor works without).
fn filmstrip(ffmpeg: &Path, clip: &Path, facts: &MediaFacts, dir: &Path) -> Option<Filmstrip> {
    let plan = filmstrip_plan(facts.duration_s, facts.width, facts.height)?;
    let path = dir.join("filmstrip.jpg");
    // eof_action=pass: the fps filter would otherwise drop the last slot's key frame (its
    // end rounds into that same slot), leaving the last tile black.
    let vf = format!(
        "fps=1/{}:round=down:eof_action=pass,scale={}:{},tile={}x{}",
        plan.interval_s, plan.tile_width, plan.tile_height, plan.columns, plan.rows
    );
    let args: Vec<String> = ["-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-skip_frame", "nokey", "-i"]
        .iter()
        .map(|s| s.to_string())
        .chain([clip.to_string_lossy().into_owned()])
        .chain(
            ["-map", "0:v:0", "-an", "-vf", &vf, "-frames:v", "1", "-update", "1", "-q:v", "5"]
                .iter()
                .map(|s| s.to_string()),
        )
        .chain([path.to_string_lossy().into_owned()])
        .collect();
    match run_capture(ffmpeg, &args) {
        Ok(_) if path.is_file() => Some(Filmstrip {
            path,
            tile_width: plan.tile_width,
            tile_height: plan.tile_height,
            columns: plan.columns,
            rows: plan.rows,
            count: plan.count,
            interval_s: f64::from(plan.interval_s),
        }),
        Ok(_) => None,
        Err(e) => {
            applog::warn(&format!("editor: no filmstrip: {e}"));
            None
        }
    }
}

/// Runs ffmpeg (no window, in the app's job) and returns its stdout; an error with the
/// end of stderr if it fails or takes longer than `RUN_TIMEOUT`.
fn run_capture(ffmpeg: &Path, args: &[String]) -> Result<Vec<u8>> {
    // Below normal priority: a game may be running and recording.
    let mut child = child::spawn_piped(ffmpeg, args, BELOW_NORMAL_PRIORITY_CLASS.0)?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    });
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let deadline = Instant::now() + RUN_TIMEOUT;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::Ffmpeg("preparing the editor's media took too long".into()));
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let bytes = out.join().unwrap_or_default();
    let message = err.join().unwrap_or_default();
    if !status.success() {
        let tail: Vec<&str> = message.lines().rev().take(5).collect();
        return Err(AppError::Ffmpeg(format!(
            "preparing the editor's media failed: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
        )));
    }
    Ok(bytes)
}

/// Removes every cache folder of `clip_id` (e.g. when the editor closes or the clip is
/// deleted).
pub fn remove_clip(root: &Path, clip_id: i64) {
    remove_clip_except(root, clip_id, None);
}

fn remove_clip_except(root: &Path, clip_id: i64, keep: Option<&Path>) {
    let prefix = format!("{clip_id}-");
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = entry.file_name().to_string_lossy().starts_with(&prefix);
        if ours && Some(path.as_path()) != keep && path.is_dir() {
            if let Err(e) = std::fs::remove_dir_all(&path) {
                applog::warn(&format!("editor: could not remove {}: {e}", path.display()));
            }
        }
    }
}

/// Removes the whole cache (at startup: nothing in it is in use yet).
pub fn sweep(root: &Path) {
    if root.exists() {
        if let Err(e) = std::fs::remove_dir_all(root) {
            applog::warn(&format!("editor: could not clear the preview cache: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filmstrip_interval_is_the_smallest_that_fits() {
        let p = filmstrip_plan(40.0, 1920, 1080).unwrap();
        assert_eq!((p.interval_s, p.count, p.columns, p.rows), (1, 40, 10, 4));
        assert_eq!((p.tile_width, p.tile_height), (160, 90));
        let p = filmstrip_plan(120.0, 1920, 1080).unwrap();
        assert_eq!((p.interval_s, p.count), (1, 120));
        let p = filmstrip_plan(120.5, 1920, 1080).unwrap();
        assert_eq!((p.interval_s, p.count, p.rows), (2, 61, 7));
        let p = filmstrip_plan(300.0, 1280, 720).unwrap();
        assert_eq!((p.interval_s, p.count, p.rows), (3, 100, 10));
        let p = filmstrip_plan(2.5, 1280, 720).unwrap();
        assert_eq!((p.interval_s, p.count, p.columns, p.rows), (1, 3, 3, 1));
        // Ultra-wide and odd sizes: the tile height stays even.
        assert_eq!(filmstrip_plan(10.0, 3440, 1440).unwrap().tile_height, 66);
        assert_eq!(filmstrip_plan(10.0, 1281, 721).unwrap().tile_height, 90);
        // Very long clips never pass the tile cap.
        let p = filmstrip_plan(100_000.0, 1920, 1080).unwrap();
        assert!(p.count <= MAX_TILES, "{p:?}");
        assert!(filmstrip_plan(0.0, 1920, 1080).is_none());
        assert!(filmstrip_plan(10.0, 0, 0).is_none());
    }

    #[test]
    fn peaks_are_the_largest_magnitude_per_hundredth() {
        let mut s = vec![0i16; 8000];
        s[5] = 16384; // first 1/100 s
        s[80] = -32768; // second
        s[7999] = 3277; // last
        let p = peaks(&s, 100);
        assert_eq!(p.len(), 100);
        assert_eq!(p[0], 0.5);
        assert_eq!(p[1], 1.0);
        assert_eq!(p[2], 0.0);
        assert_eq!(p[99], 0.1);
        // Short audio pads with silence; long audio is cut to the count.
        assert_eq!(peaks(&s[..160], 5), vec![0.5, 1.0, 0.0, 0.0, 0.0]);
        assert_eq!(peaks(&s, 3).len(), 3);
        assert_eq!(peak_count(40.004), 4000);
        assert_eq!(peak_count(0.0), 0);
    }

    #[test]
    fn the_cache_key_follows_path_size_and_time() {
        let p = Path::new(r"C:\Clips\Game\a.mp4");
        let k = cache_key(7, p, 100, 5);
        assert!(k.starts_with("7-") && k.len() == 2 + 16, "{k}");
        assert_eq!(k, cache_key(7, Path::new(r"c:\clips\game\A.MP4"), 100, 5));
        assert_ne!(k, cache_key(7, p, 101, 5));
        assert_ne!(k, cache_key(7, p, 100, 6));
        assert_ne!(k, cache_key(7, Path::new(r"C:\Clips\Game\b.mp4"), 100, 5));
    }

    #[test]
    fn removing_a_clip_takes_only_its_folders() {
        let root = tempfile::tempdir().unwrap();
        for name in ["7-aaaa", "7-bbbb", "17-cccc", "70-dddd"] {
            std::fs::create_dir_all(root.path().join(name).join("x")).unwrap();
        }
        remove_clip_except(root.path(), 7, Some(&root.path().join("7-bbbb")));
        let mut left: Vec<String> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["17-cccc", "7-bbbb", "70-dddd"]);
        remove_clip(root.path(), 7);
        assert!(!root.path().join("7-bbbb").exists());
        sweep(root.path());
        assert!(!root.path().exists());
        sweep(root.path()); // nothing there: fine
    }

    #[test]
    fn the_manifest_keeps_no_project_and_needs_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("track-1.flac");
        let media = EditorMedia {
            clip_id: 3,
            duration_s: 1.5,
            width: 1280,
            height: 720,
            fps: 60.0,
            video_path: PathBuf::from(r"C:\Clips\a.mp4"),
            tracks: vec![TrackMedia { index: 1, label: "Game".into(), audio_path: audio.clone(), peaks: vec![0.25, 0.5] }],
            filmstrip: None,
            project: None,
        };
        let json = serde_json::to_value(&media).unwrap();
        assert_eq!(json["clipId"], 3);
        assert_eq!(json["durationS"], 1.5);
        assert_eq!(json["tracks"][0]["audioPath"], audio.to_string_lossy().as_ref());
        assert_eq!(json["tracks"][0]["peaks"][1], 0.5);
        assert!(json["filmstrip"].is_null() && json["project"].is_null());
        std::fs::write(dir.path().join(MANIFEST), json.to_string()).unwrap();
        assert!(load(dir.path()).is_none(), "the audio file is missing");
        std::fs::write(&audio, b"x").unwrap();
        assert_eq!(load(dir.path()), Some(media));
    }
}
