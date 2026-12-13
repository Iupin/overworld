//! Hardware encoder selection by test encode: NVENC, AMF, QSV, then CPU.
//!
//! An encoder is chosen only by a working probe encode through the bundled ffmpeg, never by
//! card name. The result is cached in a small JSON file keyed by the GPU driver version, so
//! the probes run again only after a driver change.

use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::recorder::command::{bitrate_kbps, codec_args, quality_level};
use crate::types::VideoEncoder::{Amf, Cpu, Nvenc, Qsv};
use crate::types::{BitratePreset, VideoEncoder};

/// Encoders in the order they are tried.
pub const CANDIDATES: [VideoEncoder; 4] = [Nvenc, Amf, Qsv, Cpu];

/// How long one probe encode may run before it is killed and counted as failed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_POLL: Duration = Duration::from_millis(20);

/// The ffmpeg encoder name. `Cpu` is `h264_mf`, which must always be run with
/// `-hw_encoding 0` (see `recorder::command::codec_args`); the bundled LGPL build has no libx264.
pub fn ffmpeg_name(e: VideoEncoder) -> &'static str {
    match e {
        Nvenc => "h264_nvenc",
        Amf => "h264_amf",
        Qsv => "h264_qsv",
        Cpu => "h264_mf",
    }
}

/// How a hardware encoder controls the bitrate (docs/decisions.md, "Recorded format").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RateControl {
    /// Constant quality, capped at the preset's bitrate: NVENC `-rc vbr -cq`, AMF `qvbr`.
    /// QSV and the CPU encoder have no such mode and use their constant-bitrate arguments.
    Quality,
    /// Constant bitrate at the preset's bitrate: the arguments of earlier versions, kept
    /// for an encoder (an older GPU or driver) that rejects its quality mode.
    Constant,
}

/// Whether `e` has a capped constant-quality mode (see [`RateControl::Quality`]).
pub fn has_quality_mode(e: &VideoEncoder) -> bool {
    matches!(e, Nvenc | Amf)
}

/// The modes `e` is tried in: its quality mode first, if it has one, then constant bitrate.
fn modes_to_try(e: &VideoEncoder) -> &'static [RateControl] {
    if has_quality_mode(e) {
        &[RateControl::Quality, RateControl::Constant]
    } else {
        &[RateControl::Constant]
    }
}

/// The outcome of one probe encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeResult {
    Works,
    /// The encoder refused the arguments (see [`is_encoder_rejection`]).
    Rejected,
    /// Anything else: a timeout, the session limit, a missing encoder or driver.
    Failed,
}

impl From<bool> for ProbeResult {
    /// `true` works; `false` counts as a rejection.
    fn from(works: bool) -> Self {
        if works {
            ProbeResult::Works
        } else {
            ProbeResult::Rejected
        }
    }
}

impl From<std::result::Result<(), String>> for ProbeResult {
    /// `Err` holds the failure reason (exit code and ffmpeg's last lines).
    fn from(result: std::result::Result<(), String>) -> Self {
        match result {
            Ok(()) => ProbeResult::Works,
            Err(reason) if is_encoder_rejection(&reason) => ProbeResult::Rejected,
            Err(_) => ProbeResult::Failed,
        }
    }
}

/// Whether ffmpeg's output (or a failure reason holding its last lines) says the encoder
/// refused its parameters when it was opened: NVENC `InitializeEncoder failed`, or ffmpeg's
/// generic "Error while opening encoder" (also AMF's
/// `Init() failed`). Not when the encoder session itself could not be opened
/// (`OpenEncodeSessionEx`, e.g. the session limit or no device), and not a timeout, a missing
/// encoder or a capture failure.
pub fn is_encoder_rejection(output: &str) -> bool {
    // Not "Could not open encoder": ffmpeg also prints "Could not open encoder before EOF" when
    // the input ends before a frame reaches the encoder (a capture that died).
    let opened = ["InitializeEncoder failed", "Error while opening encoder", "Init() failed"]
        .iter()
        .any(|marker| output.contains(marker));
    opened && !output.contains("OpenEncodeSessionEx") && !output.starts_with("no result within")
}

/// A selection: the encoder, its mode, and whether the result may be cached (not when the
/// quality mode failed for a reason other than a rejection: it is probed again next time).
struct Selection {
    encoder: VideoEncoder,
    mode: RateControl,
    cacheable: bool,
}

fn select_detailed<R: Into<ProbeResult>>(probe: impl Fn(VideoEncoder, RateControl) -> R) -> Option<Selection> {
    for e in CANDIDATES {
        let mut cacheable = true;
        for &mode in modes_to_try(&e) {
            match probe(e.clone(), mode).into() {
                ProbeResult::Works => return Some(Selection { encoder: e, mode, cacheable }),
                ProbeResult::Rejected => {}
                ProbeResult::Failed => cacheable &= mode != RateControl::Quality,
            }
        }
    }
    None
}

/// The first candidate, in [`CANDIDATES`] order, for which `probe` works in one of its
/// modes, with that mode. An encoder whose quality mode fails is tried with constant bitrate
/// before the next encoder is tried. `probe` returns a `bool` or the `Result` of
/// [`probe_with_reason`].
pub fn select<R: Into<ProbeResult>>(
    probe: impl Fn(VideoEncoder, RateControl) -> R,
) -> Option<(VideoEncoder, RateControl)> {
    select_detailed(probe).map(|s| (s.encoder, s.mode))
}

/// ffmpeg arguments (without the program) for a short test encode with `e` in `mode`
/// (docs/research/2026-12-ffmpeg-capture.md, Decisions (g)), using the recorder's own
/// encoder arguments (Medium at 1280x720, 60 fps), so a mode the encoder rejects fails
/// here. The capture filters are left out: the probe's frames come from memory. Exit
/// code 0 means it works.
pub fn probe_args(e: VideoEncoder, mode: RateControl) -> Vec<String> {
    let mut args: Vec<String> = [
        "-hide_banner",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=1280x720:r=60",
        "-frames:v",
        "30",
        "-pix_fmt",
        "nv12",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let preset = BitratePreset::Medium;
    let cap = bitrate_kbps(preset.clone(), 1280, 720, 60);
    args.extend(codec_args(&e, 60, cap, quality_level(preset), mode));
    args.extend(["-f", "null", "-"].map(String::from));
    args
}

/// Runs the probe encode for `e` with `ffmpeg`, without a console window. True only if
/// ffmpeg exits with code 0 within 10 s; a probe that runs longer is killed.
pub fn probe_with_ffmpeg(ffmpeg: &Path, e: VideoEncoder, mode: RateControl) -> bool {
    succeeds_within(ffmpeg, &probe_args(e, mode), PROBE_TIMEOUT)
}

/// [`probe_with_ffmpeg`] with the reason a probe failed: `Err` holds the exit code and the
/// last lines ffmpeg wrote to stderr, a timeout, or why ffmpeg could not be started. For
/// the log, so that a field report of an AMD or Intel machine can be diagnosed.
pub fn probe_with_reason(ffmpeg: &Path, e: VideoEncoder, mode: RateControl) -> Result<(), String> {
    run_probe(ffmpeg, &probe_args(e, mode), PROBE_TIMEOUT, None)
}

/// [`probe_with_reason`] that kills its ffmpeg and returns `Err("cancelled")` within one poll
/// (50 ms) once `cancel` is set.
pub fn probe_with_reason_cancellable(
    ffmpeg: &Path,
    e: VideoEncoder,
    mode: RateControl,
    cancel: &AtomicBool,
) -> Result<(), String> {
    run_probe(ffmpeg, &probe_args(e, mode), PROBE_TIMEOUT, Some(cancel))
}

/// How many trailing non-empty stderr lines a failure reason keeps.
const REASON_LINES: usize = 6;

/// `exit code <n>; <last stderr lines joined by " | ">` (`no exit code` when the process
/// ended without one, `no output` when stderr was empty).
pub fn failure_reason(code: Option<i32>, stderr: &str) -> String {
    let tail = crate::applog::last_lines(stderr, REASON_LINES);
    let code = code.map_or_else(|| "no exit code".to_string(), |c| format!("exit code {c}"));
    if tail.is_empty() {
        format!("{code}; no output")
    } else {
        format!("{code}; {tail}")
    }
}

/// The key the encoder cache is stored under: the GPU driver key plus the app version, so
/// an update (which may bundle another ffmpeg) probes again. Empty when the driver is
/// unknown, which makes [`cached_or_select`] skip the cache.
pub fn cache_key(driver_version: &str, app_version: &str) -> String {
    if driver_version.is_empty() {
        return String::new();
    }
    format!("{driver_version}|app {app_version}")
}

/// Runs `program args` hidden, stderr kept; `Ok` only on exit code 0 before `timeout`.
fn run_probe(
    program: &Path,
    args: &[String],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    let cancelled = || cancel.is_some_and(|c| c.load(Ordering::SeqCst));
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| format!("could not start ffmpeg: {e}"))?;
    let reader = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = std::io::Read::read_to_end(&mut pipe, &mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline && !cancelled() => thread::sleep(PROBE_POLL),
            // Timed out, or the status could not be read: stop our own child and fail.
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    // The pipe closes once the child has exited, so this join does not hang.
    let stderr = reader.and_then(|r| r.join().ok()).unwrap_or_default();
    if status.is_none() && cancelled() {
        return Err("cancelled".into());
    }
    match status {
        Some(status) if status.success() => Ok(()),
        Some(status) => Err(failure_reason(status.code(), &stderr)),
        None => Err(format!(
            "no result within {} s; {}",
            timeout.as_secs(),
            failure_reason(None, &stderr)
        )),
    }
}

/// Runs `program args` hidden; true only on exit code 0 before `timeout`.
fn succeeds_within(program: &Path, args: &[String], timeout: Duration) -> bool {
    run_probe(program, args, timeout, None).is_ok()
}

/// On-disk cache of the last selection.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EncoderCache {
    driver_version: String,
    encoder: VideoEncoder,
    /// Absent in caches of earlier versions, which probed constant bitrate only.
    #[serde(default = "constant_bitrate")]
    rate_control: RateControl,
}

fn constant_bitrate() -> RateControl {
    RateControl::Constant
}

/// The cached encoder if `cache_file` holds one for `driver_version`; otherwise runs
/// [`select`] and caches a found encoder. A corrupt or unreadable cache counts as absent.
/// "No encoder works" is not cached, so it is probed again next time. An empty
/// `driver_version` (driver unknown) never uses or writes the cache: it would match every
/// other machine state whose driver is also unknown. Pass [`cache_key`] as
/// `driver_version` so an app update probes again.
///
/// Constant bitrate chosen because the quality probe failed for another reason than a
/// rejection (a timeout, the session limit) is not cached, so the quality mode is probed
/// again next time.
pub fn cached_or_select<R: Into<ProbeResult>>(
    cache_file: &Path,
    driver_version: &str,
    probe: impl Fn(VideoEncoder, RateControl) -> R,
) -> Option<(VideoEncoder, RateControl)> {
    if driver_version.is_empty() {
        return select(probe);
    }
    if let Some(cache) = read_cache(cache_file) {
        if cache.driver_version == driver_version {
            return Some((cache.encoder, cache.rate_control));
        }
    }
    let chosen = select_detailed(probe)?;
    if chosen.cacheable {
        let cache = EncoderCache {
            driver_version: driver_version.to_owned(),
            encoder: chosen.encoder.clone(),
            rate_control: chosen.mode,
        };
        // A cache that cannot be written only costs a re-probe next start.
        let _ = write_cache(cache_file, &cache);
    }
    Some((chosen.encoder, chosen.mode))
}

/// Writes `encoder` in `mode` as the cached choice for `driver_version` (after a later
/// quality re-probe succeeded). Nothing for an unknown driver.
pub fn cache_choice(cache_file: &Path, driver_version: &str, encoder: VideoEncoder, mode: RateControl) {
    if driver_version.is_empty() {
        return;
    }
    let cache = EncoderCache {
        driver_version: driver_version.to_owned(),
        encoder,
        rate_control: mode,
    };
    let _ = write_cache(cache_file, &cache);
}

fn read_cache(cache_file: &Path) -> Option<EncoderCache> {
    let bytes = fs::read(cache_file).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Writes the cache atomically: a temp file next to it, flushed, then renamed over it.
fn write_cache(cache_file: &Path, cache: &EncoderCache) -> std::io::Result<()> {
    if let Some(parent) = cache_file.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec(cache).map_err(std::io::Error::other)?;
    let tmp = temp_path(cache_file);
    let written = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, cache_file)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn temp_path(cache_file: &Path) -> PathBuf {
    let mut name = cache_file.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    cache_file.with_file_name(name)
}

/// A key for the installed GPU drivers, from DXGI: one `vendor:device=a.b.c.d` entry per
/// hardware adapter, joined by `;`. Changes when a driver is updated or a GPU is added or
/// removed. `""` if unknown.
pub fn gpu_driver_version() -> String {
    // SAFETY: plain DXGI factory/adapter queries on COM objects owned by this function.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(factory) => factory,
        Err(_) => return String::new(),
    };
    let mut entries = Vec::new();
    let mut index = 0;
    // SAFETY: as above; EnumAdapters1 fails (DXGI_ERROR_NOT_FOUND) past the last adapter.
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
        index += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        // The user-mode driver version, packed as four 16-bit parts.
        let Ok(umd) = (unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }) else {
            continue;
        };
        let umd = umd as u64;
        entries.push(format!(
            "{:04x}:{:04x}={}.{}.{}.{}",
            desc.VendorId,
            desc.DeviceId,
            umd >> 48,
            (umd >> 32) & 0xffff,
            (umd >> 16) & 0xffff,
            umd & 0xffff
        ));
    }
    // DXGI can list the same adapter more than once; sort so the key is order-stable.
    entries.sort();
    entries.dedup();
    entries.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;

    use RateControl::{Constant, Quality};

    /// A probe that accepts exactly the listed encoder/mode pairs.
    fn accepts(pairs: &[(VideoEncoder, RateControl)]) -> impl Fn(VideoEncoder, RateControl) -> bool + '_ {
        move |e, r| pairs.contains(&(e, r))
    }

    #[test]
    fn select_picks_first_working() {
        assert_eq!(select(accepts(&[(Amf, Quality), (Qsv, Constant)])), Some((Amf, Quality)));
    }

    #[test]
    fn select_none_when_all_fail() {
        assert_eq!(select(|_, _| false), None);
    }

    #[test]
    fn select_order_tries_the_quality_mode_then_constant_bitrate_per_encoder() {
        let calls = RefCell::new(Vec::new());
        let chosen = select(|e, r| {
            calls.borrow_mut().push((e, r));
            false
        });
        assert_eq!(chosen, None);
        assert_eq!(
            calls.into_inner(),
            vec![(Nvenc, Quality), (Nvenc, Constant), (Amf, Quality), (Amf, Constant), (Qsv, Constant), (Cpu, Constant)]
        );
    }

    #[test]
    fn an_encoder_that_rejects_the_quality_mode_keeps_constant_bitrate_before_any_other_encoder() {
        let calls = RefCell::new(Vec::new());
        let chosen = select(|e, r| {
            calls.borrow_mut().push((e.clone(), r));
            (e == Nvenc && r == Constant) || e == Amf
        });
        assert_eq!(chosen, Some((Nvenc, Constant)));
        assert_eq!(calls.into_inner(), vec![(Nvenc, Quality), (Nvenc, Constant)]);
    }

    /// stderr of the bundled ffmpeg when NVENC refuses its parameters (measured).
    const NVENC_REJECTS: &str = "[h264_nvenc @ 0000025ea6e90a00] InitializeEncoder failed: invalid param (8): Invalid Level.\n\
        [vost#0:0/h264_nvenc @ 0000025ea6e90780] [enc:h264_nvenc @ 0000025ea4cab1c0] Error while opening encoder - maybe incorrect parameters such as bit_rate, rate, width or height.\n\
        [vf#0:0 @ 0000025ea6f90940] Error sending frames to consumers: Invalid argument";

    #[test]
    fn encoder_rejections_are_told_apart_from_other_failures() {
        assert!(is_encoder_rejection(NVENC_REJECTS));
        assert!(is_encoder_rejection(&failure_reason(Some(-22), NVENC_REJECTS)));
        assert!(is_encoder_rejection(
            "[h264_amf @ 0] encoder->Init() failed with error 4 | [vost#0:0/h264_amf] Could not open encoder before EOF"
        ));
        // Not a rejection of the arguments: the session limit, a timeout, a missing encoder,
        // a capture that ended.
        assert!(!is_encoder_rejection(
            "[h264_nvenc @ 0] OpenEncodeSessionEx failed: out of memory (10) | Error while opening encoder"
        ));
        assert!(!is_encoder_rejection("no result within 10 s; no exit code; no output"));
        assert!(!is_encoder_rejection("Unknown encoder 'h264_nvenc' | Error selecting an encoder"));
        assert!(!is_encoder_rejection(
            "[gfxcapture @ 0] Window closed | Error during demuxing: I/O error"
        ));
        assert!(!is_encoder_rejection(""));
        // The input ended before a frame reached the encoder: a capture that died, not a
        // rejection.
        assert!(!is_encoder_rejection(
            "[vost#0:0/h264_nvenc] Could not open encoder before EOF | Nothing was written into output file"
        ));
    }

    #[test]
    fn a_transient_quality_probe_failure_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let flaky = |e: VideoEncoder, r: RateControl| -> std::result::Result<(), String> {
            match (e, r) {
                (Nvenc, Quality) => Err("no result within 10 s; no exit code; no output".into()),
                (Nvenc, Constant) => Ok(()),
                _ => Err(NVENC_REJECTS.into()),
            }
        };
        assert_eq!(cached_or_select(&cache, "1.0", flaky), Some((Nvenc, Constant)));
        assert!(!cache.exists(), "a timeout is no rejection: probe the quality mode again");
        // The next start probes again, and the quality mode works this time.
        assert_eq!(cached_or_select(&cache, "1.0", |_, _| true), Some((Nvenc, Quality)));
    }

    #[test]
    fn a_rejected_quality_mode_is_cached_as_constant_bitrate() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let old_gpu = |e: VideoEncoder, r: RateControl| -> std::result::Result<(), String> {
            match (e, r) {
                (Nvenc, Quality) => Err(NVENC_REJECTS.into()),
                (Nvenc, Constant) => Ok(()),
                _ => Err("not here".into()),
            }
        };
        assert_eq!(cached_or_select(&cache, "1.0", old_gpu), Some((Nvenc, Constant)));
        assert_eq!(cached_or_select(&cache, "1.0", |_, _| true), Some((Nvenc, Constant)));
    }

    #[test]
    fn only_nvenc_and_amf_have_a_quality_mode() {
        assert!(has_quality_mode(&Nvenc) && has_quality_mode(&Amf));
        assert!(!has_quality_mode(&Qsv) && !has_quality_mode(&Cpu));
    }

    #[test]
    fn cache_reused_for_same_driver() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let calls = Cell::new(0);
        let probe = |e: VideoEncoder, _: RateControl| {
            calls.set(calls.get() + 1);
            e == Qsv
        };
        assert_eq!(cached_or_select(&cache, "31.0.15.5222", probe), Some((Qsv, Constant)));
        let after_first = calls.get();
        assert!(after_first > 0);
        assert_eq!(cached_or_select(&cache, "31.0.15.5222", probe), Some((Qsv, Constant)));
        assert_eq!(
            calls.get(),
            after_first,
            "probe must not run again for the same driver"
        );
    }

    #[test]
    fn the_cache_keeps_the_rate_control_mode() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let pairs = [(Nvenc, Constant)];
        assert_eq!(cached_or_select(&cache, "1.0", accepts(&pairs)), Some((Nvenc, Constant)));
        assert_eq!(cached_or_select(&cache, "1.0", |_, _| true), Some((Nvenc, Constant)));
        let other = dir.path().join("other.json");
        assert_eq!(cached_or_select(&other, "1.0", |_, _| true), Some((Nvenc, Quality)));
        assert_eq!(cached_or_select(&other, "1.0", |_, _| false), Some((Nvenc, Quality)));
    }

    #[test]
    fn a_cache_without_a_mode_means_constant_bitrate() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        std::fs::write(&cache, br#"{"driverVersion":"1.0","encoder":"nvenc"}"#).unwrap();
        assert_eq!(cached_or_select(&cache, "1.0", |_, _| true), Some((Nvenc, Constant)));
    }

    #[test]
    fn cache_invalidated_on_driver_change() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        assert_eq!(cached_or_select(&cache, "1.0", |e, _| e == Nvenc), Some((Nvenc, Quality)));
        let calls = Cell::new(0);
        let chosen = cached_or_select(&cache, "2.0", |e, _| {
            calls.set(calls.get() + 1);
            e == Cpu
        });
        assert!(
            calls.get() > 0,
            "probe must run again after a driver change"
        );
        assert_eq!(chosen, Some((Cpu, Constant)));
        // The new result replaces the old one.
        assert_eq!(cached_or_select(&cache, "2.0", |_, _| false), Some((Cpu, Constant)));
    }

    #[test]
    fn cache_ignored_when_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        std::fs::write(&cache, b"{ not json \xff").unwrap();
        let calls = Cell::new(0);
        let chosen = cached_or_select(&cache, "1.0", |e, _| {
            calls.set(calls.get() + 1);
            e == Amf
        });
        assert!(calls.get() > 0);
        assert_eq!(chosen, Some((Amf, Quality)));
        // The corrupt file was replaced by a valid cache.
        assert_eq!(cached_or_select(&cache, "1.0", |_, _| false), Some((Amf, Quality)));
    }

    #[test]
    fn cache_unreadable_path_is_treated_as_absent() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the cache file should be: unreadable and unwritable.
        let cache = dir.path().join("encoder.json");
        std::fs::create_dir(&cache).unwrap();
        assert_eq!(cached_or_select(&cache, "1.0", |e, _| e == Nvenc), Some((Nvenc, Quality)));
    }

    #[test]
    fn none_result_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        assert_eq!(cached_or_select(&cache, "1.0", |_, _| false), None);
        assert_eq!(cached_or_select(&cache, "1.0", |e, _| e == Cpu), Some((Cpu, Constant)));
    }

    #[test]
    fn empty_driver_key_always_probes_and_writes_no_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let calls = Cell::new(0);
        let probe = |e: VideoEncoder, _: RateControl| {
            calls.set(calls.get() + 1);
            e == Nvenc
        };
        assert_eq!(cached_or_select(&cache, "", probe), Some((Nvenc, Quality)));
        assert!(!cache.exists(), "no cache for an unknown driver");
        assert_eq!(cached_or_select(&cache, "", probe), Some((Nvenc, Quality)));
        assert_eq!(calls.get(), 2, "probed both times");
    }

    #[test]
    fn empty_driver_key_ignores_an_existing_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        std::fs::write(&cache, br#"{"driverVersion":"","encoder":"amf"}"#).unwrap();
        assert_eq!(cached_or_select(&cache, "", |e, _| e == Cpu), Some((Cpu, Constant)));
    }

    #[test]
    fn cache_key_includes_the_app_version() {
        let a = cache_key("10de:2684=32.0.15.6094", "0.1.0");
        let b = cache_key("10de:2684=32.0.15.6094", "0.2.0");
        assert_ne!(a, b, "an update re-probes");
        assert!(a.contains("10de:2684=32.0.15.6094") && a.contains("0.1.0"), "{a}");
        assert_eq!(a, cache_key("10de:2684=32.0.15.6094", "0.1.0"));
    }

    #[test]
    fn cache_key_is_empty_when_the_driver_is_unknown() {
        assert_eq!(cache_key("", "0.1.0"), "");
    }

    #[test]
    fn failure_reason_has_exit_code_and_last_stderr_lines() {
        let stderr = "line 1\nline 2\n\nline 3\r\nline 4\nline 5\nline 6\nOpenEncodeSessionEx failed: unsupported device (2)\n";
        let reason = failure_reason(Some(-22), stderr);
        assert!(reason.starts_with("exit code -22"), "{reason}");
        assert!(reason.contains("OpenEncodeSessionEx failed"), "{reason}");
        assert!(!reason.contains("line 1"), "only the last lines: {reason}");
        assert!(reason.contains("line 3"), "{reason}");
        assert_eq!(failure_reason(None, ""), "no exit code; no output");
        assert_eq!(failure_reason(Some(1), "  \n"), "exit code 1; no output");
    }

    #[test]
    fn probe_reason_for_a_missing_ffmpeg_says_it_could_not_start() {
        let result = probe_with_reason(Path::new(r"C:\does\not\exist\ffmpeg.exe"), Nvenc, Quality);
        let reason = result.unwrap_err();
        assert!(reason.contains("could not start ffmpeg"), "{reason}");
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg"]
    fn probe_reason_for_a_missing_encoder_names_it() {
        // An argument the bundled ffmpeg rejects stands in for an unusable encoder.
        let args: Vec<String> = probe_args(Nvenc, Quality)
            .into_iter()
            .map(|a| if a == "h264_nvenc" { "no_such_encoder".into() } else { a })
            .collect();
        let reason = run_probe(&bundled_ffmpeg(), &args, PROBE_TIMEOUT, None).unwrap_err();
        assert!(reason.contains("no_such_encoder"), "{reason}");
        assert!(reason.starts_with("exit code"), "{reason}");
        println!("{reason}");
    }

    #[test]
    fn ffmpeg_names() {
        assert_eq!(ffmpeg_name(Nvenc), "h264_nvenc");
        assert_eq!(ffmpeg_name(Amf), "h264_amf");
        assert_eq!(ffmpeg_name(Qsv), "h264_qsv");
        assert_eq!(ffmpeg_name(Cpu), "h264_mf");
    }

    const PROBE_INPUT: &str =
        "-hide_banner -v error -f lavfi -i color=c=black:s=1280x720:r=60 -frames:v 30 -pix_fmt nv12";

    #[test]
    fn probes_run_the_real_encoder_arguments_of_each_mode() {
        // Medium at 1280x720@60: 8889 kbit/s.
        for (e, r, codec) in [
            (Nvenc, Quality, "-c:v h264_nvenc -preset p4 -tune hq -rc vbr -cq 28 -b:v 0 -maxrate 8889k -bufsize 17778k -g 60 -forced-idr 1"),
            (Nvenc, Constant, "-c:v h264_nvenc -preset p4 -tune hq -rc cbr -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -forced-idr 1"),
            (Amf, Quality, "-c:v h264_amf -usage transcoding -quality balanced -rc qvbr -qvbr_quality_level 28 -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -bf 0 -header_spacing 60"),
            (Amf, Constant, "-c:v h264_amf -usage transcoding -quality balanced -rc cbr -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -bf 0 -header_spacing 60"),
            (Qsv, Constant, "-c:v h264_qsv -preset medium -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -forced_idr 1 -look_ahead 0"),
        ] {
            assert_eq!(probe_args(e.clone(), r).join(" "), format!("{PROBE_INPUT} {codec} -f null -"), "{e:?} {r:?}");
        }
    }

    #[test]
    fn cpu_probe_adds_hw_encoding_0() {
        let expected = format!("{PROBE_INPUT} -c:v h264_mf -hw_encoding 0 -b:v 8889k -g 60 -f null -");
        assert_eq!(probe_args(Cpu, Constant).join(" "), expected);
    }

    #[test]
    fn probe_with_missing_ffmpeg_is_false() {
        assert!(!probe_with_ffmpeg(
            Path::new(r"C:\does\not\exist\ffmpeg.exe"),
            Nvenc,
            Quality
        ));
    }

    fn bundled_ffmpeg() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join("ffmpeg-x86_64-pc-windows-msvc.exe")
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg and an NVIDIA GPU"]
    fn bundled_ffmpeg_probes_nvenc_and_cpu() {
        let ffmpeg = bundled_ffmpeg();
        assert!(
            ffmpeg.is_file(),
            "bundled ffmpeg missing at {}",
            ffmpeg.display()
        );
        for r in [RateControl::Quality, RateControl::Constant] {
            assert!(probe_with_ffmpeg(&ffmpeg, Nvenc, r), "h264_nvenc {r:?} probe failed");
        }
        assert!(probe_with_ffmpeg(&ffmpeg, Cpu, RateControl::Constant), "h264_mf probe failed");
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg"]
    fn endless_ffmpeg_is_killed_at_timeout() {
        let ffmpeg = bundled_ffmpeg();
        // No frame limit: this encode would run forever.
        let args: Vec<String> = [
            "-hide_banner",
            "-v",
            "error",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "color",
            "-f",
            "null",
            "-",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let started = Instant::now();
        assert!(!succeeds_within(&ffmpeg, &args, Duration::from_secs(1)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    #[ignore = "needs a GPU driver"]
    fn gpu_driver_version_is_known_here() {
        let version = gpu_driver_version();
        assert!(!version.is_empty());
        println!("gpu_driver_version = {version}");
    }
}
