//! Clip loudness normalisation (design 2026-12-14, sections B and C).
//!
//! One constant gain per clip brings its mixed track (`a:0`) to [`TARGET_LUFS`] integrated:
//! a measuring pass (`ebur128` over exactly the mix that will be written), then the mix is
//! re-encoded once with `volume` (and a limiter only where the gain would push the true peak
//! over [`CEILING_DBTP`]). The video and the separate tracks are copied untouched.
//!
//! - [`plan`] is the rule; [`parse_summary`] reads the measurement; [`MixSource`] builds the
//!   FFmpeg arguments for the two kinds of clip (an Overworld clip, whose mix is rebuilt from
//!   its source tracks, and any other file, whose first audio track is re-encoded from itself).
//! - [`transform`] measures, writes and verifies one file; the background job (`job`), the
//!   audio-track switches (`recorder::remix_clip`) and the Editor export all use it.
//! - [`queue`] runs the background jobs, one at a time.

pub mod host;
pub mod job;
pub mod layout;
pub mod queue;
#[cfg(test)]
mod ffmpeg_tests;

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::editor::probe::Probed;
use crate::error::{AppError, Result};
use crate::recorder::child;
use crate::recorder::command::{mix_chain, remix_args_with};
use crate::types::ClipLoudness;

/// The loudness every normalised mix is brought to (the level of the Medal clips measured).
pub const TARGET_LUFS: f64 = -23.0;
/// The largest boost: a very quiet clip is lifted by this much and no more.
pub const MAX_BOOST_DB: f64 = 15.0;
/// Quieter than this is near silence: left as it is (a boost would only lift noise).
pub const SILENCE_LUFS: f64 = -45.0;
/// A clip this close to the target is left as it is.
pub const TOLERANCE_LU: f64 = 0.5;
/// The true-peak ceiling of a normalised mix.
pub const CEILING_DBTP: f64 = -1.0;
/// The limiter's (sample-peak) ceiling: 0.5 dB under [`CEILING_DBTP`] for the peaks between
/// samples and the AAC encoder's overshoot (measured: the output stays at or under −1 dBTP).
pub const LIMITER_DBFS: f64 = -1.5;
/// At most this much limiting: a boost that would push the true peak further over the
/// ceiling is reduced instead (so the limiter never squashes audibly).
pub const MAX_LIMITING_DB: f64 = 6.0;
/// The AAC bitrate of the re-encoded mix (as the recorder writes it).
pub const MIX_BITRATE: &str = "192k";
/// How far the written file's length may be from the original's (the re-encoded AAC track
/// may end one frame earlier or later).
const MAX_LENGTH_DRIFT_S: f64 = 0.25;
/// How far the written mix's measured loudness may be from the planned one before the result
/// is refused (catches a broken output, e.g. silence; the limiter costs at most a few LU).
const MAX_RESULT_DRIFT_LU: f64 = 6.0;
/// Upper bound for one FFmpeg run of a long clip at low priority while a game runs.
const RUN_TIMEOUT: Duration = Duration::from_secs(900);

/// The error message of a run that was cancelled (the job is abandoned, not failed).
pub const CANCELLED_MESSAGE: &str = "[normalise-cancelled] Normalising was stopped.";

/// What the measuring pass found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    /// Integrated loudness (EBU R128), LUFS; −70 for silence.
    pub integrated_lufs: f64,
    /// True peak, dBTP; −∞ for silence.
    pub true_peak_dbtp: f64,
}

/// Why a clip is left as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    NearSilence,
    OnTarget,
}

/// What normalising does to a mix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Plan {
    Keep(KeepReason),
    /// One constant gain; the limiter only when the peaks would pass the ceiling.
    Apply { gain_db: f64, limiter: bool },
}

impl Plan {
    /// The filters appended to the mix chain (`,volume=…[,alimiter=…]`); empty for `Keep`.
    pub fn filter(&self) -> String {
        match *self {
            Plan::Keep(_) => String::new(),
            Plan::Apply { gain_db, limiter } => {
                let mut f = format!(",volume={gain_db:.2}dB");
                if limiter {
                    let limit = 10f64.powf(LIMITER_DBFS / 20.0);
                    // latency=1: the limiter's look-ahead is compensated, so the mix stays in
                    // sync with the video.
                    f.push_str(&format!(",alimiter=limit={limit:.6}:level=0:attack=5:release=50:latency=1"));
                }
                f
            }
        }
    }

    /// The loudness the mix should have afterwards (before any limiting).
    pub fn expected_lufs(&self, before: f64) -> f64 {
        match *self {
            Plan::Keep(_) => before,
            Plan::Apply { gain_db, .. } => before + gain_db,
        }
    }
}

/// The rule (design B): near silence and clips within ±[`TOLERANCE_LU`] of the target are
/// left alone; otherwise one gain to the target, at most +[`MAX_BOOST_DB`] (cuts as needed),
/// reduced where it would need more than [`MAX_LIMITING_DB`] of limiting; the limiter is on
/// only when the true peak would pass [`CEILING_DBTP`].
pub fn plan(m: Measured) -> Plan {
    let i = m.integrated_lufs;
    if !i.is_finite() || i < SILENCE_LUFS {
        return Plan::Keep(KeepReason::NearSilence);
    }
    let mut gain = (TARGET_LUFS - i).min(MAX_BOOST_DB);
    if gain.abs() <= TOLERANCE_LU {
        return Plan::Keep(KeepReason::OnTarget);
    }
    let peak = m.true_peak_dbtp;
    if peak.is_finite() && gain > 0.0 && peak + gain > CEILING_DBTP + MAX_LIMITING_DB {
        gain = (CEILING_DBTP + MAX_LIMITING_DB - peak).max(0.0);
        if gain <= TOLERANCE_LU {
            return Plan::Keep(KeepReason::OnTarget);
        }
    }
    let limiter = peak.is_finite() && peak + gain > CEILING_DBTP;
    Plan::Apply { gain_db: gain, limiter }
}

/// The integrated loudness and true peak from the `ebur128` summary FFmpeg prints at the end
/// (`I: -23.0 LUFS` under "Integrated loudness", `Peak: -1.2 dBFS` under "True peak").
pub fn parse_summary(stderr: &str) -> Option<Measured> {
    let summary = &stderr[stderr.rfind("Summary:")?..];
    let value = |key: &str, unit: &str| {
        summary.lines().find_map(|line| {
            let rest = line.trim().strip_prefix(key)?;
            rest.trim().strip_suffix(unit)?.trim().parse::<f64>().ok()
        })
    };
    Some(Measured {
        integrated_lufs: value("I:", "LUFS")?,
        true_peak_dbtp: value("Peak:", "dBFS")?,
    })
}

/// Where a file's mix comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum MixSource {
    /// An Overworld clip: `a:0` is the mix of the source tracks `a:1..=count`; `mix` holds the
    /// 1-based tracks in it (as the library's `in_mix`). The mix is rebuilt from them with
    /// the recorder's recipe.
    Tracks { count: usize, mix: Vec<u32> },
    /// Any other file (an imported clip): `a:0` is re-encoded from itself, any further audio
    /// streams (`streams` in all) are copied. `title` is `a:0`'s title, kept.
    Single { streams: usize, title: String },
}

impl MixSource {
    /// The source of a clip with these library tracks, as `probed`: its tracks when the file
    /// has exactly the mix plus one stream per track, else its first audio stream. `None` for
    /// a file without audio.
    pub fn of(tracks: &[crate::types::ClipTrack], probed: &Probed) -> Option<MixSource> {
        let streams = probed.audio_titles.len();
        if streams == 0 {
            return None;
        }
        if !tracks.is_empty() && streams == tracks.len() + 1 {
            return Some(MixSource::Tracks {
                count: tracks.len(),
                mix: tracks.iter().filter(|t| t.in_mix).map(|t| t.index).collect(),
            });
        }
        Some(MixSource::Single { streams, title: probed.audio_titles[0].clone() })
    }

    /// The filter chain that produces the mix (without an output label).
    fn chain(&self) -> String {
        match self {
            MixSource::Tracks { count, mix } => mix_chain(0, 1, &valid(mix, *count)),
            MixSource::Single { .. } => "[0:a:0]anull".into(),
        }
    }

    /// Measures the mix: `ebur128` over the chain, nothing written.
    pub fn measure_args(&self, file: &Path) -> Vec<String> {
        measure_chain_args(file, &self.chain())
    }

    /// Writes `file` to `out` with the mix rebuilt through `post` (see [`Plan::filter`]);
    /// everything else copied.
    pub fn write_args(&self, file: &Path, out: &Path, post: &str) -> Vec<String> {
        match self {
            MixSource::Tracks { count, mix } => remix_args_with(file, out, *count, mix, post),
            MixSource::Single { streams, title } => {
                let mut args = strings(&["-hide_banner", "-nostdin", "-v", "error", "-y", "-i"]);
                args.push(path_arg(file));
                args.push("-filter_complex".into());
                args.push(format!("[0:a:0]anull{post}[mix]"));
                args.extend(strings(&["-map", "0:v:0", "-map", "[mix]"]));
                for s in 1..*streams {
                    args.push("-map".into());
                    args.push(format!("0:a:{s}"));
                }
                args.extend(strings(&["-c:v", "copy", "-c:a", "copy", "-c:a:0", "aac", "-b:a:0", MIX_BITRATE]));
                if !title.is_empty() {
                    args.push("-metadata:s:a:0".into());
                    args.push(format!("handler_name={title}"));
                }
                args.extend(strings(&["-disposition:a:0", "default", "-map_metadata", "0", "-movflags", "+faststart"]));
                args.push(path_arg(out));
                args
            }
        }
    }
}

/// The entries of `mix` in `1..=count`, first occurrence of each, in order.
fn valid(mix: &[u32], count: usize) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for &t in mix {
        if t >= 1 && (t as usize) <= count && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// Measures the first audio track of a written file.
pub fn output_measure_args(file: &Path) -> Vec<String> {
    measure_chain_args(file, "[0:a:0]anull")
}

fn measure_chain_args(file: &Path, chain: &str) -> Vec<String> {
    // The summary is printed at the `info` level; -nostats keeps the progress lines out.
    let mut args = strings(&["-hide_banner", "-nostdin", "-nostats", "-i"]);
    args.push(path_arg(file));
    args.push("-filter_complex".into());
    args.push(format!("{chain},ebur128=peak=true:framelog=quiet[m]"));
    args.extend(strings(&["-map", "[m]", "-f", "null", "-"]));
    args
}

/// The least extra room reserved for a rewrite's index beyond the original's own index.
const INDEX_ROOM_MARGIN: u64 = 64 * 1024;
/// FFmpeg's error when the reserved room was too small (the write is then done again with
/// `+faststart`).
const INDEX_ROOM_TOO_SMALL: &str = "reserved_moov_size is too small";

/// The room to reserve at the front of a rewrite of `file` for its index (`moov`), so the
/// index is written there in the same pass instead of by `+faststart`'s second rewrite of the
/// whole file: the original's index plus a quarter (at least [`INDEX_ROOM_MARGIN`]). The
/// rewrite has the same streams and packets (only the mix is re-encoded, frame for frame), so
/// its index is about the same size. `None` when `file` has no readable index.
pub fn index_room(file: &Path) -> Option<u64> {
    let size = index_size(file)?;
    Some(size + (size / 4).max(INDEX_ROOM_MARGIN))
}

/// The size of the top-level `moov` box of the MP4 `file` (reads only the box headers).
fn index_size(file: &Path) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(file).ok()?;
    let len = f.metadata().ok()?.len();
    let mut pos = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut head = [0u8; 16];
        f.read_exact(&mut head[..8]).ok()?;
        let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        if size == 1 {
            f.read_exact(&mut head[8..16]).ok()?;
            size = u64::from_be_bytes(head[8..16].try_into().ok()?);
        } else if size == 0 {
            size = len - pos;
        }
        if size < 8 {
            return None;
        }
        if &head[4..8] == b"moov" {
            return Some(size);
        }
        pos = pos.checked_add(size)?;
    }
    None
}

/// `args` with `-movflags +faststart` replaced by `-moov_size <room>` (see [`index_room`]).
pub fn with_index_room(args: Vec<String>, room: u64) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        if a == "-movflags" && it.peek().is_some_and(|v| v == "+faststart") {
            it.next();
            out.push("-moov_size".into());
            out.push(room.to_string());
        } else {
            out.push(a);
        }
    }
    out
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

// ---- running ----

/// What [`transform`] needs done: FFmpeg runs and probes. [`FfmpegTools`] in the app; fakes
/// in the tests.
pub trait Tools {
    fn probe(&self, file: &Path) -> Result<Probed>;
    /// Runs `args`; `Err` with [`CANCELLED_MESSAGE`] when `cancel` was raised meanwhile.
    fn run(&self, args: &[String], cancel: &AtomicBool) -> Result<child::RunOutput>;
}

/// The real tools: the given FFmpeg, at low CPU and I/O priority when `background`.
pub struct FfmpegTools<'a> {
    pub ffmpeg: &'a Path,
    pub background: bool,
}

impl Tools for FfmpegTools<'_> {
    fn probe(&self, file: &Path) -> Result<Probed> {
        crate::editor::probe::probe(self.ffmpeg, file)
    }

    fn run(&self, args: &[String], cancel: &AtomicBool) -> Result<child::RunOutput> {
        match child::run_cancellable(self.ffmpeg, args, self.background, RUN_TIMEOUT, cancel)? {
            Some(out) => Ok(out),
            None => Err(AppError::InvalidInput(CANCELLED_MESSAGE.into())),
        }
    }
}

/// Whether `e` is a cancelled run.
pub fn is_cancelled(e: &AppError) -> bool {
    matches!(e, AppError::InvalidInput(m) if m == CANCELLED_MESSAGE)
}

/// What [`transform`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct Transformed {
    pub before: Measured,
    pub plan: Plan,
    /// The written mix's measured loudness (the measured one when nothing was written).
    pub after_lufs: f64,
    /// Whether `out` was written.
    pub written: bool,
}

impl Transformed {
    /// As the library stores it.
    pub fn loudness(&self) -> ClipLoudness {
        ClipLoudness {
            before_lufs: Some(round1(self.before.integrated_lufs)),
            after_lufs: Some(round1(self.after_lufs)),
        }
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// How much of [`transform`]'s work is done once the mix is measured, and once it is written
/// (for a progress bar; the check is the rest).
pub const MEASURED: f64 = 0.3;
pub const WRITTEN: f64 = 0.85;

/// The written mix of a clip at least twice this long is checked over a window of this length
/// in its middle, when its result is predictable (see [`transform`]).
const CHECK_WINDOW_S: f64 = 6.0;
/// How far the window's change in loudness may be from the gain applied (the AAC encoder moves
/// it by a few tenths at most; a broken result, e.g. silence, is far off).
const CHECK_TOLERANCE_LU: f64 = 1.0;

/// Measures `source`'s mix in `file`, and writes `file` with the mix normalised to `out`
/// (also when nothing needs to change if `always_write`, e.g. a remix that must write its new
/// mix anyway): [`measure_mix`], then [`write_checked`]. `progress` gets the fraction done
/// ([`MEASURED`], [`WRITTEN`]). `out` may be left behind after an error: the caller owns it.
#[allow(clippy::too_many_arguments)]
pub fn transform(
    tools: &dyn Tools,
    file: &Path,
    probed: &Probed,
    out: &Path,
    source: &MixSource,
    always_write: bool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f64),
) -> Result<Transformed> {
    let measured = measure_mix(tools, file, source, cancel)?;
    progress(MEASURED);
    if matches!(measured.plan, Plan::Keep(_)) && !always_write {
        return Ok(measured.unwritten());
    }
    write_checked(tools, file, probed, out, source, measured, cancel, progress)
}

/// What measuring a clip's mix found, and the plan for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measurement {
    pub before: Measured,
    pub plan: Plan,
}

impl Measurement {
    /// The result when nothing is written.
    pub fn unwritten(self) -> Transformed {
        Transformed { before: self.before, plan: self.plan, after_lufs: self.before.integrated_lufs, written: false }
    }
}

/// Measures `source`'s mix in `file` and plans the change ([`plan`]).
pub fn measure_mix(tools: &dyn Tools, file: &Path, source: &MixSource, cancel: &AtomicBool) -> Result<Measurement> {
    let before = measure(tools, &source.measure_args(file), cancel)?;
    Ok(Measurement { before, plan: plan(before) })
}

/// Writes `file` with its mix changed as `measured` plans to `out`, and checks the result
/// before anything may use it:
///
/// - its top-level layout and index ([`layout::check`]): an index written over the start of
///   the media is refused, whatever FFmpeg's exit status said;
/// - against `probed` (`file`'s own probe): it has video, the same audio tracks with the same
///   titles, and about the same length;
/// - the start and the end of every copied stream (the video and the separate tracks) are the
///   original's, packet for packet ([`check_media_ends`]);
/// - its loudness: with one gain and no limiter it is predictable (the measured loudness plus
///   the gain), so only a window of [`CHECK_WINDOW_S`] in the middle is measured, in the
///   original and in the result, and the difference must be the gain; otherwise (the limiter,
///   a short clip, a near-silent window) the whole written mix is measured again.
#[allow(clippy::too_many_arguments)]
pub fn write_checked(
    tools: &dyn Tools,
    file: &Path,
    probed: &Probed,
    out: &Path,
    source: &MixSource,
    measured: Measurement,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f64),
) -> Result<Transformed> {
    let Measurement { before, plan } = measured;
    write(tools, file, out, source, &plan, cancel)?;
    progress(WRITTEN);
    layout::check(out).map_err(|why| check_failed(&why))?;
    let written = tools.probe(out).map_err(|e| check_failed(&e.message()))?;
    check_written(&written, probed).map_err(|why| check_failed(&why))?;
    check_media_ends(tools, file, out, source, probed.duration_s, cancel)?;
    let expected = plan.expected_lufs(before.integrated_lufs);
    let gain = match plan {
        Plan::Apply { limiter: true, .. } => None,
        Plan::Apply { gain_db, limiter: false } => Some(gain_db),
        Plan::Keep(_) => Some(0.0),
    };
    let window = (probed.duration_s >= 2.0 * CHECK_WINDOW_S)
        .then(|| probed.duration_s / 2.0 - CHECK_WINDOW_S / 2.0);
    if let (Some(gain), Some(start)) = (gain, window) {
        let was = measure(tools, &window_args(file, &source.chain(), start), cancel)?;
        if was.integrated_lufs.is_finite() && was.integrated_lufs >= SILENCE_LUFS {
            let now = measure(tools, &window_args(out, "[0:a:0]anull", start), cancel)?;
            let change = now.integrated_lufs - was.integrated_lufs;
            if !change.is_finite() || (change - gain).abs() > CHECK_TOLERANCE_LU {
                return Err(check_failed(&format!(
                    "its mix changed by {change:.1} LU where {gain:.1} dB was applied"
                )));
            }
            return Ok(Transformed { before, plan, after_lufs: expected, written: true });
        }
    }
    let after = measure(tools, &output_measure_args(out), cancel)?;
    let silent_before = before.integrated_lufs < SILENCE_LUFS;
    if !silent_before && (!after.integrated_lufs.is_finite() || (after.integrated_lufs - expected).abs() > MAX_RESULT_DRIFT_LU) {
        return Err(check_failed(&format!(
            "its mix measures {:.1} LUFS instead of about {expected:.1}",
            after.integrated_lufs
        )));
    }
    Ok(Transformed { before, plan, after_lufs: after.integrated_lufs, written: true })
}

/// Writes `out` (see [`MixSource::write_args`]) in one pass, with the index in room reserved at
/// the front ([`index_room`]); only if that room turns out too small, again with `+faststart`.
fn write(tools: &dyn Tools, file: &Path, out: &Path, source: &MixSource, plan: &Plan, cancel: &AtomicBool) -> Result<()> {
    write_in_room(tools, source.write_args(file, out, &plan.filter()), index_room(file), cancel)
}

/// Runs the write `args` (with `+faststart`) with its index in `room` bytes reserved at the
/// front when given. FFmpeg reports a room that was too small only after it has written the
/// index over the start of the media, and older versions exit with success all the same: its
/// message alone, whatever the exit status, makes the result void and the write is done again
/// with `+faststart`. (`-xerror` is not used: it would also fail a write over one damaged
/// audio frame in the clip, which FFmpeg otherwise skips.) The written file is checked in any
/// case ([`layout::check`]).
fn write_in_room(tools: &dyn Tools, args: Vec<String>, room: Option<u64>, cancel: &AtomicBool) -> Result<()> {
    let mut run = match room {
        Some(room) => tools.run(&with_index_room(args.clone(), room), cancel)?,
        None => tools.run(&args, cancel)?,
    };
    if room.is_some() && run.stderr.contains(INDEX_ROOM_TOO_SMALL) {
        crate::applog::warn(&format!(
            "normalising: the room reserved for the file's index was too small (FFmpeg exit status {:?}); \
             writing it again with +faststart",
            run.status.code()
        ));
        run = tools.run(&args, cancel)?;
    }
    if run.stderr.contains(INDEX_ROOM_TOO_SMALL) {
        return Err(AppError::Ffmpeg(format!(
            "writing the normalised mix failed: {}",
            crate::applog::last_lines(&run.stderr, 5)
        )));
    }
    if !run.status.success() {
        return Err(AppError::Ffmpeg(format!(
            "writing the normalised mix failed: {}",
            crate::applog::last_lines(&run.stderr, 5)
        )));
    }
    Ok(())
}

/// Measures `chain` over [`CHECK_WINDOW_S`] of `file` from `start` s.
fn window_args(file: &Path, chain: &str, start: f64) -> Vec<String> {
    let mut args = strings(&["-hide_banner", "-nostdin", "-nostats", "-ss"]);
    args.push(format!("{start:.3}"));
    args.push("-t".into());
    args.push(format!("{CHECK_WINDOW_S:.3}"));
    args.extend(measure_chain_args(file, chain).into_iter().skip(3));
    args
}

/// How many packets of each copied stream the check of the media's start compares: 5 s of
/// 60 fps video, 6.4 s of 48 kHz AAC (counted, so no timestamp decides where it stops).
pub const START_CHECK_PACKETS: u32 = 300;
/// How much of the end of the media the check compares, in seconds.
pub const END_CHECK_S: f64 = 5.0;

impl MixSource {
    /// The streams a write copies untouched: the video and every audio track after the mix.
    fn copied_streams(&self) -> Vec<String> {
        let audio = match self {
            MixSource::Tracks { count, .. } => *count,
            MixSource::Single { streams, .. } => streams.saturating_sub(1),
        };
        std::iter::once("0:v:0".to_string()).chain((1..=audio).map(|a| format!("0:a:{a}"))).collect()
    }
}

/// The MD5 of the packets of `maps` in `file` (written to FFmpeg's error output): the first
/// [`START_CHECK_PACKETS`] of each when `from` is `None`, else every packet from `from` s after
/// the file's own start to the end. Relative, not absolute: the write moves the copied streams
/// by minus the original's start time, so the same offset names the same packets in both.
/// Stream copy: nothing is decoded.
pub fn ends_args(file: &Path, maps: &[String], from: Option<f64>) -> Vec<String> {
    let mut args = strings(&["-hide_banner", "-nostdin", "-v", "error"]);
    if let Some(from) = from {
        args.push("-ss".into());
        args.push(format!("{from:.3}"));
    }
    args.push("-i".into());
    args.push(path_arg(file));
    for m in maps {
        args.push("-map".into());
        args.push(m.clone());
    }
    args.extend(strings(&["-c", "copy"]));
    if from.is_none() {
        let n = START_CHECK_PACKETS.to_string();
        args.extend(["-frames:v".to_string(), n.clone(), "-frames:a".to_string(), n]);
    }
    args.extend(strings(&["-f", "streamhash", "-hash", "md5", "pipe:2"]));
    args
}

/// One stream's MD5 from a line of a `streamhash` run, as `<index>,<hex>` (lower case), in
/// either known line shape: `<index>, <size>, <hex>` (FFmpeg n9.1, `#version: 2`) or
/// `<index>,<type>,MD5=<hex>` (earlier releases).
fn hash_line(line: &str) -> Option<String> {
    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
    let [index, middle, hash] = parts[..] else { return None };
    index.parse::<u32>().ok()?;
    let hex = match hash.split_once('=') {
        Some((algo, hex)) if algo.eq_ignore_ascii_case("md5") && !middle.is_empty() && middle.bytes().all(|b| b.is_ascii_alphabetic()) => hex,
        None if middle.parse::<u64>().is_ok() => hash,
        _ => return None,
    };
    (hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("{index},{}", hex.to_ascii_lowercase()))
}

/// The per-stream MD5s of a `streamhash` run's output, keyed on the stream ([`hash_line`]).
pub fn hash_lines(stderr: &str) -> Vec<String> {
    stderr.lines().map(str::trim).filter(|l| !l.starts_with('#')).filter_map(hash_line).collect()
}

/// The last lines of a hash run's error output that are not hashes or headers, with the paths
/// of the files it read replaced by `<original>` and `<result>` (the log names the clip by id).
fn hash_run_said(stderr: &str, file: &Path, out: &Path) -> String {
    let said: String = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && hash_line(l).is_none())
        .collect::<Vec<_>>()
        .join("\n");
    let tail = crate::applog::last_lines(&said, 3);
    // The longer path first, in case one contains the other.
    let mut paths = [(path_arg(file), "<original>"), (path_arg(out), "<result>")];
    paths.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
    paths.iter().filter(|(p, _)| !p.is_empty()).fold(tail, |t, (p, name)| t.replace(p.as_str(), name))
}

/// Whether the start and the end of every stream the write copied are the original's, packet
/// for packet ([`ends_args`]). An index written over the start of the media changes the first
/// packets; anything else that damaged either end does too. Cheap: stream copy of a few
/// seconds, four short FFmpeg runs. A refusal carries the last lines FFmpeg printed.
fn check_media_ends(tools: &dyn Tools, file: &Path, out: &Path, source: &MixSource, duration_s: f64, cancel: &AtomicBool) -> Result<()> {
    let maps = source.copied_streams();
    let end_from = (duration_s - END_CHECK_S).max(0.0);
    for (region, from) in [("start", None), ("end", Some(end_from))] {
        // The hashes (none when the run failed) and what FFmpeg said besides.
        let hashes = |f: &Path| -> Result<(Vec<String>, String)> {
            let run = tools.run(&ends_args(f, &maps, from), cancel)?;
            let found = if run.status.success() { hash_lines(&run.stderr) } else { Vec::new() };
            let mut said = hash_run_said(&run.stderr, file, out);
            if !run.status.success() {
                said = format!("exit status {:?}: {said}", run.status.code());
            }
            Ok((found, said))
        };
        let ((was, was_said), (now, now_said)) = (hashes(file)?, hashes(out)?);
        let ffmpeg_said = |runs: &[(&str, &str)]| -> String {
            let said: Vec<String> = runs.iter().filter(|(_, s)| !s.is_empty()).map(|(w, s)| format!("{w}: {s}")).collect();
            if said.is_empty() { String::new() } else { format!("; FFmpeg said: {}", said.join("; ")) }
        };
        if was.len() != maps.len() || now.len() != maps.len() {
            let failed: Vec<(&str, &str)> = [("the original", &was, was_said.as_str()), ("the result", &now, now_said.as_str())]
                .into_iter()
                .filter(|(_, h, _)| h.len() != maps.len())
                .map(|(w, _, s)| (w, if s.is_empty() { "no stream hashes" } else { s }))
                .collect();
            return Err(check_failed(&format!("the {region} of its streams could not be compared{}", ffmpeg_said(&failed))));
        }
        if was != now {
            return Err(check_failed(&format!(
                "the {region} of its video or tracks differs from the original's{}",
                ffmpeg_said(&[("the result", now_said.as_str())])
            )));
        }
    }
    Ok(())
}

/// The log line for a finished normalisation of `what` (e.g. "clip 12"; no file or game names).
pub fn finished_line(what: &str, t: &Transformed, took: std::time::Duration) -> String {
    let secs = took.as_secs_f64();
    let before = t.before.integrated_lufs;
    match t.plan {
        Plan::Keep(KeepReason::NearSilence) => {
            format!("{what}: loudness {before:.1} LUFS, nearly silent, left as it is ({secs:.2} s)")
        }
        Plan::Keep(KeepReason::OnTarget) => {
            format!("{what}: loudness {before:.1} LUFS, on target, left as it is ({secs:.2} s)")
        }
        Plan::Apply { gain_db, limiter } => format!(
            "{what}: loudness normalised from {before:.1} to {:.1} LUFS (gain {gain_db:+.1} dB, limiter {}) in {secs:.2} s",
            t.after_lufs,
            if limiter { "on" } else { "off" }
        ),
    }
}

fn measure(tools: &dyn Tools, args: &[String], cancel: &AtomicBool) -> Result<Measured> {
    let run = tools.run(args, cancel)?;
    let found = run.status.success().then(|| parse_summary(&run.stderr)).flatten();
    found.ok_or_else(|| {
        AppError::Ffmpeg(format!(
            "could not measure the clip's loudness: {}",
            crate::applog::last_lines(&run.stderr, 3)
        ))
    })
}

/// Whether the written file keeps what it must; why not if it does not.
fn check_written(written: &Probed, source: &Probed) -> std::result::Result<(), String> {
    if written.video.is_none() {
        return Err("it has no video".into());
    }
    if written.audio_titles != source.audio_titles {
        return Err(format!(
            "its audio tracks are {:?} instead of {:?}",
            written.audio_titles, source.audio_titles
        ));
    }
    if (written.duration_s - source.duration_s).abs() > MAX_LENGTH_DRIFT_S {
        return Err(format!(
            "it lasts {:.2} s instead of {:.2} s",
            written.duration_s, source.duration_s
        ));
    }
    Ok(())
}

fn check_failed(why: &str) -> AppError {
    AppError::Ffmpeg(format!(
        "[normalise-check] The normalised file did not check out ({why}); the clip was not changed."
    ))
}

#[cfg(test)]
mod tests;
