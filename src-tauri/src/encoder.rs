//! Hardware encoder selection by test encode: NVENC, AMF, QSV, then CPU.
//!
//! An encoder is chosen only by a working probe encode through the bundled ffmpeg, never by
//! card name. A hardware encoder is probed with the kind of frames the capture gives it
//! (D3D11 BGRA frames on the GPU), on each of its input paths in turn ([`InputPath`]). The
//! result (encoder, path, rate control) is cached in a small JSON file keyed by the GPU
//! driver version and app version, so the probes run again only after a change.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};

use crate::recorder::command::{bitrate_kbps, codec_args, quality_level, video_filters};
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

/// How the capture's frames reach a hardware encoder. The capture (`gfxcapture`,
/// `ddagrab`) hands out D3D11 BGRA frames on the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputPath {
    /// The D3D11 frames go to the encoder as they are (QSV: through its own `vpp_qsv`
    /// conversion). The fastest path, and the only one in 1.1.2 and earlier.
    Direct,
    /// AMF only: converted to NV12 on the GPU by `vpp_amf`, then encoded.
    GpuConvert,
    /// Downloaded to system memory and converted to NV12 by the CPU encoder's chain, then
    /// encoded by the hardware encoder: what the probes of 1.1.2 and earlier fed it. The CPU
    /// encoder always takes this path.
    Download,
}

impl InputPath {
    /// For the log: "direct", "GPU conversion", "download".
    pub fn label(self) -> &'static str {
        match self {
            InputPath::Direct => "direct",
            InputPath::GpuConvert => "GPU conversion",
            InputPath::Download => "download",
        }
    }
}

/// The paths `e` is tried in, fastest first.
pub fn paths_for(e: &VideoEncoder) -> &'static [InputPath] {
    use InputPath::{Direct, Download, GpuConvert};
    match e {
        Amf => &[Direct, GpuConvert, Download],
        Nvenc | Qsv => &[Direct, Download],
        Cpu => &[Download],
    }
}

/// What the recorder runs after `(e, path)` kept failing to encode anything while
/// recording: the next path of the same encoder, then the CPU encoder; `None` after the CPU
/// encoder.
pub fn next_step(e: &VideoEncoder, path: InputPath) -> Option<(VideoEncoder, InputPath)> {
    if *e == Cpu {
        return None;
    }
    let paths = paths_for(e);
    let next = paths.iter().position(|p| *p == path).and_then(|i| paths.get(i + 1));
    Some(match next {
        Some(p) => (e.clone(), *p),
        None => (Cpu, InputPath::Download),
    })
}

/// An encoder choice: the encoder, how frames reach it, and how it controls the bitrate.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub encoder: VideoEncoder,
    pub path: InputPath,
    pub mode: RateControl,
}

impl Choice {
    /// For the log: `h264_amf (download path, Quality rate control)`.
    pub fn describe(&self) -> String {
        format!(
            "{} ({} path, {:?} rate control)",
            ffmpeg_name(self.encoder.clone()),
            self.path.label(),
            self.mode
        )
    }
}

/// The outcome of one probe encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeResult {
    Works,
    /// The encoder refused the arguments (see [`is_encoder_rejection`]).
    Rejected,
    /// A failure that says nothing about the encoder or its path (see
    /// [`is_transient_failure`]), or a cancelled probe.
    Transient,
    /// No result within the probe's timeout.
    TimedOut,
    /// Anything else: a missing encoder or driver, a path the encoder cannot take.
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
            Err(reason) if reason.starts_with(TIMED_OUT) => ProbeResult::TimedOut,
            Err(reason)
                if reason == CANCELLED
                    || reason.starts_with(COULD_NOT_START)
                    || is_transient_failure(&reason) =>
            {
                ProbeResult::Transient
            }
            Err(reason) if is_encoder_rejection(&reason) => ProbeResult::Rejected,
            Err(_) => ProbeResult::Failed,
        }
    }
}

/// How a probe's failure reason begins when it ran into its timeout (see [`run_probe`]).
const TIMED_OUT: &str = "no result within";
/// A probe's failure reason when it was cancelled (see [`run_probe`]).
const CANCELLED: &str = "cancelled";
/// How a probe's failure reason begins when ffmpeg could not be started (see [`run_probe`]).
const COULD_NOT_START: &str = "could not start ffmpeg";

/// Lower-case markers of failures that are not the fault of the encoder or its input path:
/// the encoder session could not be opened (NVENC's `OpenEncodeSessionEx`, e.g. the session
/// limit, "incompatible client key"), the encoder or a lock was busy, memory ran out, or the
/// device was removed, hung, reset or lost.
///
/// Wording: NVENC's "out of memory", "incompatible client key", "encoder busy", "lock busy"
/// and QSV's "device lost" are in the pinned build's own error tables (checked in the
/// binary). The DXGI/HRESULT codes (`DXGI_ERROR_DEVICE_REMOVED` 887a0005, `_HUNG` 887a0006,
/// `_RESET` 887a0007, `E_OUTOFMEMORY` 8007000e) and the spelled-out device words are not
/// confirmed from ffmpeg's sources: matched if they appear, never relied on. AMF reports its
/// results as numbers (`… failed with error %d`), which are not matched: an AMF failure keeps
/// the safe default of the rest of the classification (see `supervisor::pipeline_failed`).
const TRANSIENT_MARKERS: [&str; 19] = [
    "openencodesessionex",
    "incompatible client key",
    "encoder busy",
    "lock busy",
    "out of memory",
    "out_of_memory",
    "cannot allocate memory",
    "8007000e",
    "887a0005",
    "887a0006",
    "887a0007",
    "device removed",
    "device_removed",
    "device hung",
    "device_hung",
    "device reset",
    "device_reset",
    "device lost",
    "device_lost",
];

/// Whether ffmpeg's output (or a probe's failure reason) shows a failure that may pass: see
/// [`TRANSIENT_MARKERS`]. Such a failure never makes the recorder step to a slower path or
/// the CPU encoder, and a choice made after one is not cached.
pub fn is_transient_failure(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    TRANSIENT_MARKERS.iter().any(|marker| lower.contains(marker))
}

/// Whether ffmpeg's output (or a failure reason holding its last lines) says the encoder
/// refused its parameters when it was opened: NVENC `InitializeEncoder failed`, or ffmpeg's
/// generic "Error while opening encoder" (also AMF's
/// `Init() failed`). Not when the failure may pass ([`is_transient_failure`]: the encoder
/// session could not be opened, memory ran out, the device was lost), and not a timeout, a
/// missing encoder or a capture failure.
pub fn is_encoder_rejection(output: &str) -> bool {
    // Not "Could not open encoder": ffmpeg also prints "Could not open encoder before EOF" when
    // the input ends before a frame reaches the encoder (a capture that died).
    let opened = ["InitializeEncoder failed", "Error while opening encoder", "Init() failed"]
        .iter()
        .any(|marker| output.contains(marker));
    opened && !is_transient_failure(output) && !output.starts_with(TIMED_OUT)
}

/// A selection and whether it may be cached. Not cached, so probed again next time, when:
/// - the quality mode of the chosen encoder and path failed for a reason other than a
///   rejection;
/// - a faster path of the chosen encoder failed for a reason that may pass
///   ([`ProbeResult::Transient`]);
/// - any probe timed out, or an encoder used up its probe time ([`ENCODER_PROBE_BUDGET`]).
struct Selection {
    choice: Choice,
    cacheable: bool,
}

/// How long the probes of one encoder may take in all, not counting its first probe that
/// timed out: a probe of an encoder starts only while its earlier probes took less. The
/// first timeout of an encoder (a cold start at login) leaves it its next probes; a second
/// timeout ends its probes.
///
/// Bound, with [`PROBE_TIMEOUT`] per probe: a hardware encoder takes under 30 s (its first
/// timeout, 10 s, plus probes that start while under 10 s have been used, the last of them
/// up to 10 s), the CPU encoder (one probe) at most 10 s: **under 100 s in all**. When every
/// probe hangs: two timeouts per hardware encoder and one for the CPU, **70 s**.
const ENCODER_PROBE_BUDGET: Duration = PROBE_TIMEOUT;

fn select_detailed<R: Into<ProbeResult>>(
    probe: impl Fn(VideoEncoder, InputPath, RateControl) -> R,
    budget: Duration,
) -> Option<Selection> {
    // A probe timed out or an encoder was cut short: what follows is no settled answer.
    let mut unsettled = false;
    for e in CANDIDATES {
        // Time `e`'s probes took, without its first timed-out probe.
        let mut spent = Duration::ZERO;
        let mut timeouts = 0;
        // A faster path of `e` failed for a reason that may pass.
        let mut faster_failed_transiently = false;
        'paths: for &path in paths_for(&e) {
            let mut cacheable = true;
            for &mode in modes_to_try(&e) {
                if spent >= budget {
                    unsettled = true;
                    break 'paths;
                }
                let started = Instant::now();
                let result = probe(e.clone(), path, mode).into();
                let took = started.elapsed();
                match result {
                    ProbeResult::TimedOut if timeouts == 0 => {}
                    _ => spent += took,
                }
                match result {
                    ProbeResult::Works => {
                        let cacheable = cacheable && !faster_failed_transiently && !unsettled;
                        let choice = Choice { encoder: e, path, mode };
                        return Some(Selection { choice, cacheable });
                    }
                    ProbeResult::Rejected => {}
                    ProbeResult::TimedOut => {
                        unsettled = true;
                        timeouts += 1;
                        if timeouts >= 2 {
                            // Hung twice: the next encoder.
                            break 'paths;
                        }
                    }
                    ProbeResult::Transient => {
                        cacheable = false;
                        faster_failed_transiently = true;
                    }
                    ProbeResult::Failed => cacheable &= mode != RateControl::Quality,
                }
            }
        }
    }
    None
}

/// The first candidate, in [`CANDIDATES`] order, for which `probe` works on one of its
/// paths ([`paths_for`], fastest first) in one of its modes. Per encoder each path is tried
/// in the quality mode, then with constant bitrate, before the next path; every path of an
/// encoder before the next encoder, so a hardware encoder on a slower path beats the CPU
/// encoder. An encoder's second probe that times out, or its probes having taken
/// [`ENCODER_PROBE_BUDGET`] (its first timeout not counted), ends that encoder's probes.
/// `probe` returns a `bool` or the `Result` of [`probe_with_reason`].
pub fn select<R: Into<ProbeResult>>(
    probe: impl Fn(VideoEncoder, InputPath, RateControl) -> R,
) -> Option<Choice> {
    select_detailed(probe, ENCODER_PROBE_BUDGET).map(|s| s.choice)
}

/// The filter chain that turns the probe's frames into what the capture hands the
/// recorder: D3D11 BGRA frames on the GPU.
const GPU_FRAMES: &str = "format=bgra,hwupload";

/// ffmpeg arguments (without the program) for a short test encode with `e` on `path` in
/// `mode` (docs/research/2026-12-ffmpeg-capture.md, Decisions (g)), using the recorder's
/// own filters and encoder arguments (Medium at 1280x720, 60 fps), so a path or mode that
/// fails while recording fails here. Exit code 0 means it works.
///
/// A hardware encoder gets what the capture gives it: D3D11 BGRA frames on a D3D11 device
/// of the default adapter (`-init_hw_device d3d11va`, `format=bgra,hwupload`), then the
/// recorder's filter chain for `path` ([`video_filters`]). No screen is captured. The CPU
/// encoder's probe is unchanged: NV12 frames from memory.
pub fn probe_args(e: VideoEncoder, path: InputPath, mode: RateControl) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-v", "error"].map(String::from).to_vec();
    if e != Cpu {
        args.extend(["-init_hw_device", "d3d11va=probe", "-filter_hw_device", "probe"].map(String::from));
    }
    args.extend(
        ["-f", "lavfi", "-i", "color=c=black:s=1280x720:r=60", "-frames:v", "30"].map(String::from),
    );
    if e == Cpu {
        args.extend(["-pix_fmt", "nv12"].map(String::from));
    } else {
        args.push("-vf".into());
        args.push(format!("{GPU_FRAMES},{}", video_filters(&e, path, 60)));
    }
    let preset = BitratePreset::Medium;
    let cap = bitrate_kbps(preset.clone(), 1280, 720, 60);
    args.extend(codec_args(&e, 60, cap, quality_level(preset), mode));
    args.extend(["-f", "null", "-"].map(String::from));
    args
}

/// Runs the probe encode for `e` on `path` with `ffmpeg`, without a console window. True
/// only if ffmpeg exits with code 0 within 10 s; a probe that runs longer is killed.
pub fn probe_with_ffmpeg(ffmpeg: &Path, e: VideoEncoder, path: InputPath, mode: RateControl) -> bool {
    succeeds_within(ffmpeg, &probe_args(e, path, mode), PROBE_TIMEOUT)
}

/// [`probe_with_ffmpeg`] with the reason a probe failed: `Err` holds the exit code and the
/// last lines ffmpeg wrote to stderr, a timeout, or why ffmpeg could not be started. For
/// the log, so that a field report of an AMD or Intel machine can be diagnosed.
pub fn probe_with_reason(
    ffmpeg: &Path,
    e: VideoEncoder,
    path: InputPath,
    mode: RateControl,
) -> Result<(), String> {
    run_probe(ffmpeg, &probe_args(e, path, mode), PROBE_TIMEOUT, None)
}

/// [`probe_with_reason`] that kills its ffmpeg and returns `Err("cancelled")` within one poll
/// (50 ms) once `cancel` is set.
pub fn probe_with_reason_cancellable(
    ffmpeg: &Path,
    e: VideoEncoder,
    path: InputPath,
    mode: RateControl,
    cancel: &AtomicBool,
) -> Result<(), String> {
    run_probe(ffmpeg, &probe_args(e, path, mode), PROBE_TIMEOUT, Some(cancel))
}

/// How many trailing non-empty stderr lines a failure reason keeps.
const REASON_LINES: usize = 6;

/// `exit code <n>; <stderr>` (`no exit code` when the process ended without one, `no
/// output` when stderr was empty), where `<stderr>` is the last lines joined by ` | `,
/// preceded by the first error lines and lines naming an encoder when those come earlier
/// (an encoder's own error, such as AMF's missing runtime, is often not among the last).
pub fn failure_reason(code: Option<i32>, stderr: &str) -> String {
    let mut log = crate::recorder::child::StderrLog::default();
    for line in stderr.lines() {
        log.push(line.trim_end().to_string());
    }
    let tail = log.summary(REASON_LINES);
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
    // In the app's kill-on-close job: a probe never outlives the app.
    let mut child = crate::recorder::child::spawn_probe(program, args)
        .map_err(|e| format!("{COULD_NOT_START}: {e}"))?;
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
        return Err(CANCELLED.into());
    }
    match status {
        Some(status) if status.success() => Ok(()),
        Some(status) => Err(failure_reason(status.code(), &stderr)),
        None => Err(format!(
            "{TIMED_OUT} {} s; {}",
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
    /// Absent in caches of 1.1.2 and earlier, whose probe fed frames from memory: such a
    /// cache is not trusted and the encoders are probed again (see [`cached_or_select`]).
    #[serde(default)]
    path: Option<InputPath>,
}

fn constant_bitrate() -> RateControl {
    RateControl::Constant
}

/// The cached choice if `cache_file` holds one with a path for `driver_version`; otherwise
/// runs [`select`] and caches a found choice. A corrupt or unreadable cache, and one
/// written before paths existed, count as absent. "No encoder works" is not cached, so it
/// is probed again next time. An empty `driver_version` (driver unknown) never uses or
/// writes the cache: it would match every other machine state whose driver is also
/// unknown. Pass [`cache_key`] as `driver_version` so an app update probes again.
///
/// A choice made after a failure that may pass is not cached (see [`Selection`]), so it is
/// probed again next time: constant bitrate chosen because the quality probe of the same
/// encoder and path failed for another reason than a rejection, a slower path chosen because
/// a faster one could not open an encoder session, and any choice after a probe timed out.
pub fn cached_or_select<R: Into<ProbeResult>>(
    cache_file: &Path,
    driver_version: &str,
    probe: impl Fn(VideoEncoder, InputPath, RateControl) -> R,
) -> Option<Choice> {
    if driver_version.is_empty() {
        return select(probe);
    }
    if let Some(cache) = read_cache(cache_file) {
        if let (true, Some(path)) = (cache.driver_version == driver_version, cache.path) {
            return Some(Choice { encoder: cache.encoder, path, mode: cache.rate_control });
        }
    }
    let chosen = select_detailed(probe, ENCODER_PROBE_BUDGET)?;
    if chosen.cacheable {
        // A cache that cannot be written only costs a re-probe next start.
        let _ = write_cache(cache_file, &cache_of(driver_version, &chosen.choice));
    }
    Some(chosen.choice)
}

/// Writes `choice` as the cached choice for `driver_version`: after a later quality
/// re-probe succeeded, or after a slower path (or the CPU encoder) proved itself while
/// recording where the chosen path encoded nothing. Nothing for an unknown driver.
pub fn cache_choice(cache_file: &Path, driver_version: &str, choice: &Choice) {
    if driver_version.is_empty() {
        return;
    }
    let _ = write_cache(cache_file, &cache_of(driver_version, choice));
}

/// [`cache_choice`] under `key` (the key when the choice was made), only if `key` is still
/// the key of the moment (`now`: the same graphics driver, app and FFmpeg) and known. True
/// if it was written (or a write was attempted).
pub fn cache_choice_if_current(cache_file: &Path, key: &str, now: &str, choice: &Choice) -> bool {
    if key.is_empty() || key != now {
        return false;
    }
    cache_choice(cache_file, key, choice);
    true
}

fn cache_of(driver_version: &str, choice: &Choice) -> EncoderCache {
    EncoderCache {
        driver_version: driver_version.to_owned(),
        encoder: choice.encoder.clone(),
        rate_control: choice.mode,
        path: Some(choice.path),
    }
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

    use InputPath::{Direct, Download, GpuConvert};
    use RateControl::{Constant, Quality};

    fn choice(encoder: VideoEncoder, path: InputPath, mode: RateControl) -> Choice {
        Choice { encoder, path, mode }
    }

    /// A probe that accepts exactly the listed encoder/path/mode triples.
    fn accepts(
        triples: &[(VideoEncoder, InputPath, RateControl)],
    ) -> impl Fn(VideoEncoder, InputPath, RateControl) -> bool + '_ {
        move |e, p, r| triples.contains(&(e, p, r))
    }

    #[test]
    fn select_picks_first_working() {
        assert_eq!(
            select(accepts(&[(Amf, Direct, Quality), (Qsv, Direct, Constant)])),
            Some(choice(Amf, Direct, Quality))
        );
    }

    #[test]
    fn select_none_when_all_fail() {
        assert_eq!(select(|_, _, _| false), None);
    }

    #[test]
    fn each_encoder_has_its_input_paths_in_order() {
        assert_eq!(paths_for(&Nvenc), [Direct, Download]);
        assert_eq!(paths_for(&Amf), [Direct, GpuConvert, Download]);
        assert_eq!(paths_for(&Qsv), [Direct, Download]);
        assert_eq!(paths_for(&Cpu), [Download]);
    }

    #[test]
    fn select_order_is_encoder_then_path_then_mode() {
        let calls = RefCell::new(Vec::new());
        let chosen = select(|e, p, r| {
            calls.borrow_mut().push((e, p, r));
            false
        });
        assert_eq!(chosen, None);
        assert_eq!(
            calls.into_inner(),
            vec![
                (Nvenc, Direct, Quality),
                (Nvenc, Direct, Constant),
                (Nvenc, Download, Quality),
                (Nvenc, Download, Constant),
                (Amf, Direct, Quality),
                (Amf, Direct, Constant),
                (Amf, GpuConvert, Quality),
                (Amf, GpuConvert, Constant),
                (Amf, Download, Quality),
                (Amf, Download, Constant),
                (Qsv, Direct, Constant),
                (Qsv, Download, Constant),
                (Cpu, Download, Constant),
            ]
        );
    }

    #[test]
    fn a_hardware_encoder_on_a_slower_path_beats_the_cpu_encoder() {
        // The field report: AMF fails with capture frames and works with frames in memory.
        let chosen = select(|e, p, _| (e == Amf && p == Download) || e == Cpu);
        assert_eq!(chosen, Some(choice(Amf, Download, Quality)));
    }

    #[test]
    fn an_encoder_that_rejects_the_quality_mode_keeps_constant_bitrate_before_any_other_path() {
        let calls = RefCell::new(Vec::new());
        let chosen = select(|e, p, r| {
            calls.borrow_mut().push((e.clone(), p, r));
            (e == Nvenc && r == Constant) || e == Amf
        });
        assert_eq!(chosen, Some(choice(Nvenc, Direct, Constant)));
        assert_eq!(calls.into_inner(), vec![(Nvenc, Direct, Quality), (Nvenc, Direct, Constant)]);
    }

    #[test]
    fn the_runtime_steps_go_through_the_remaining_paths_then_the_cpu_encoder() {
        assert_eq!(next_step(&Amf, Direct), Some((Amf, GpuConvert)));
        assert_eq!(next_step(&Amf, GpuConvert), Some((Amf, Download)));
        assert_eq!(next_step(&Amf, Download), Some((Cpu, Download)));
        assert_eq!(next_step(&Nvenc, Direct), Some((Nvenc, Download)));
        assert_eq!(next_step(&Nvenc, Download), Some((Cpu, Download)));
        assert_eq!(next_step(&Qsv, Direct), Some((Qsv, Download)));
        assert_eq!(next_step(&Qsv, Download), Some((Cpu, Download)));
        assert_eq!(next_step(&Cpu, Download), None);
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
        let flaky = |e: VideoEncoder, p: InputPath, r: RateControl| -> std::result::Result<(), String> {
            match (e, p, r) {
                (Nvenc, Direct, Quality) => {
                    Err("exit code -22; OpenEncodeSessionEx failed: incompatible client key (21)".into())
                }
                (Nvenc, Direct, Constant) => Ok(()),
                _ => Err(NVENC_REJECTS.into()),
            }
        };
        assert_eq!(cached_or_select(&cache, "1.0", flaky), Some(choice(Nvenc, Direct, Constant)));
        assert!(!cache.exists(), "the session limit is no rejection: probe the quality mode again");
        // The next start probes again, and the quality mode works this time.
        assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| true), Some(choice(Nvenc, Direct, Quality)));
    }

    /// Failures that say nothing about the encoder or its path: the session could not be
    /// opened (the session limit, a busy GPU), memory ran out, the device was removed or
    /// reset, the probe was cancelled, ffmpeg could not be started. The NVENC texts ("out of
    /// memory", "incompatible client key", "encoder busy", "lock busy") and QSV's "device
    /// lost" are in the pinned build's error tables; the HRESULT lines are assumed wording.
    const TRANSIENT: [&str; 9] = [
        "exit code -22; [h264_nvenc @ 0] OpenEncodeSessionEx failed: incompatible client key (21): (no details) | Error while opening encoder",
        "exit code -22; [h264_nvenc @ 0] OpenEncodeSessionEx failed: out of memory (10): (no details)",
        "exit code -11; [h264_nvenc @ 0] EncodePicture failed!: encoder busy (19): (no details)",
        "exit code -11; [h264_nvenc @ 0] Failed locking bitstream buffer: lock busy (20): (no details)",
        "exit code -5; [h264_qsv @ 0] Error during encoding: device lost (-17)",
        "exit code -5; [d3d11va @ 0] Device removed: 0x887A0005 | Error while opening encoder",
        "exit code -12; [AVHWDeviceContext @ 0] Could not create the texture (8007000e)",
        "cancelled",
        "could not start ffmpeg: The system cannot find the file specified. (os error 2)",
    ];

    #[test]
    fn transient_failures_are_told_apart_from_failures_of_the_encoder_or_path() {
        for reason in TRANSIENT {
            let not_run = reason == CANCELLED || reason.starts_with(COULD_NOT_START);
            assert!(not_run || is_transient_failure(reason), "{reason}");
            assert!(!is_encoder_rejection(reason), "a passing failure is no rejection: {reason}");
            assert_eq!(ProbeResult::from(Err::<(), _>(reason.to_string())), ProbeResult::Transient, "{reason}");
        }
        for reason in [
            NVENC_REJECTS,
            "exit code -1; [vost#0:0/h264_amf] Task finished with error: Unknown error occurred",
            "exit code -40; Unknown encoder 'h264_nvenc' | Error selecting an encoder",
            "exit code -1; [AMF @ 0] DLL amfrt64.dll failed to open",
        ] {
            assert!(!is_transient_failure(reason), "{reason}");
        }
        let timeout = "no result within 10 s; no exit code; no output";
        assert_eq!(ProbeResult::from(Err::<(), _>(timeout.to_string())), ProbeResult::TimedOut);
    }

    #[test]
    fn a_passing_failure_on_a_faster_path_of_the_chosen_encoder_is_not_cached() {
        for reason in TRANSIENT {
            let dir = tempfile::tempdir().unwrap();
            let cache = dir.path().join("encoder.json");
            let busy = |e: VideoEncoder, p: InputPath, _: RateControl| -> std::result::Result<(), String> {
                match (e, p) {
                    (Nvenc, Direct) => Err(reason.into()),
                    (Nvenc, Download) => Ok(()),
                    _ => Err("not here".into()),
                }
            };
            assert_eq!(cached_or_select(&cache, "1.0", busy), Some(choice(Nvenc, Download, Quality)));
            assert!(!cache.exists(), "the direct path may work next start: {reason}");
            assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| true), Some(choice(Nvenc, Direct, Quality)));
        }
    }

    const HUNG: &str = "no result within 10 s; no exit code; no output";

    #[test]
    fn one_hung_probe_leaves_the_encoder_one_more_probe_and_nothing_is_cached() {
        // A cold first probe at Windows login: the next one of the same encoder is warm.
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let cold = |e: VideoEncoder, p: InputPath, r: RateControl| -> std::result::Result<(), String> {
            match (e, p, r) {
                (Nvenc, Direct, Quality) => Err(HUNG.into()),
                (Nvenc, Direct, Constant) => Ok(()),
                _ => Err("not here".into()),
            }
        };
        assert_eq!(cached_or_select(&cache, "1.0", cold), Some(choice(Nvenc, Direct, Constant)));
        assert!(!cache.exists(), "a hang proves nothing: probe again next start");
    }

    #[test]
    fn after_one_hang_the_encoders_other_paths_are_still_probed() {
        let calls = RefCell::new(Vec::new());
        let chosen = select(|e: VideoEncoder, p: InputPath, r: RateControl| -> std::result::Result<(), String> {
            calls.borrow_mut().push((e.clone(), p, r));
            match (e, p, r) {
                (Nvenc, Direct, Quality) => Err(HUNG.into()),
                (Nvenc, Download, Quality) => Ok(()),
                _ => Err("exit code -1; this path fails".into()),
            }
        });
        assert_eq!(chosen, Some(choice(Nvenc, Download, Quality)));
        assert_eq!(calls.into_inner().len(), 3);
    }

    #[test]
    fn the_first_hang_does_not_use_up_the_encoders_probe_time() {
        // The hang takes longer than the budget (as a real timeout takes the whole 10 s).
        let probe = |e: VideoEncoder, p: InputPath, r: RateControl| -> std::result::Result<(), String> {
            match (e, p, r) {
                (Nvenc, Direct, Quality) => {
                    thread::sleep(Duration::from_millis(80));
                    Err(HUNG.into())
                }
                (Nvenc, Direct, Constant) => Ok(()),
                _ => Err("not here".into()),
            }
        };
        let chosen = select_detailed(probe, Duration::from_millis(60)).unwrap();
        assert_eq!(chosen.choice, choice(Nvenc, Direct, Constant));
        assert!(!chosen.cacheable);
    }

    #[test]
    fn a_second_hang_ends_that_encoders_probes_and_nothing_is_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let calls = RefCell::new(Vec::new());
        let hangs = |e: VideoEncoder, p: InputPath, r: RateControl| -> std::result::Result<(), String> {
            calls.borrow_mut().push((e.clone(), p, r));
            match e {
                Nvenc => Err(HUNG.into()),
                Cpu => Ok(()),
                _ => Err("exit code -40; Unknown encoder".into()),
            }
        };
        assert_eq!(cached_or_select(&cache, "1.0", hangs), Some(choice(Cpu, Download, Constant)));
        let nvenc: Vec<_> = calls.into_inner().into_iter().filter(|(e, _, _)| *e == Nvenc).collect();
        assert_eq!(nvenc, [(Nvenc, Direct, Quality), (Nvenc, Direct, Constant)]);
        assert!(!cache.exists());
    }

    #[test]
    fn an_encoder_that_used_up_its_probe_time_is_skipped_and_nothing_is_cached() {
        let calls = RefCell::new(Vec::new());
        let slow = |e: VideoEncoder, p: InputPath, r: RateControl| -> std::result::Result<(), String> {
            calls.borrow_mut().push((e.clone(), p, r));
            if e == Nvenc {
                thread::sleep(Duration::from_millis(40));
            }
            if e == Cpu { Ok(()) } else { Err("exit code -1; slow failure".into()) }
        };
        let chosen = select_detailed(slow, Duration::from_millis(60)).unwrap();
        assert_eq!(chosen.choice, choice(Cpu, Download, Constant));
        assert!(!chosen.cacheable);
        let nvenc: Vec<_> = calls.into_inner().into_iter().filter(|(e, _, _)| *e == Nvenc).collect();
        assert_eq!(nvenc, [(Nvenc, Direct, Quality), (Nvenc, Direct, Constant)]);
    }

    #[test]
    fn a_failed_path_is_cached_with_the_path_that_works() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let amd = |e: VideoEncoder, p: InputPath, _: RateControl| -> std::result::Result<(), String> {
            match (e, p) {
                (Amf, Download) => Ok(()),
                (Amf, _) => Err("exit code -1; [vost#0:0/h264_amf] Task finished with error: Unknown error occurred".into()),
                _ => Err("exit code -40; Unknown encoder".into()),
            }
        };
        assert_eq!(cached_or_select(&cache, "1.0", amd), Some(choice(Amf, Download, Quality)));
        assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| true), Some(choice(Amf, Download, Quality)));
    }

    #[test]
    fn a_rejected_quality_mode_is_cached_as_constant_bitrate() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let old_gpu = |e: VideoEncoder, p: InputPath, r: RateControl| -> std::result::Result<(), String> {
            match (e, p, r) {
                (Nvenc, Direct, Quality) => Err(NVENC_REJECTS.into()),
                (Nvenc, Direct, Constant) => Ok(()),
                _ => Err("not here".into()),
            }
        };
        assert_eq!(cached_or_select(&cache, "1.0", old_gpu), Some(choice(Nvenc, Direct, Constant)));
        assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| true), Some(choice(Nvenc, Direct, Constant)));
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
        let probe = |e: VideoEncoder, _: InputPath, _: RateControl| {
            calls.set(calls.get() + 1);
            e == Qsv
        };
        assert_eq!(cached_or_select(&cache, "31.0.15.5222", probe), Some(choice(Qsv, Direct, Constant)));
        let after_first = calls.get();
        assert!(after_first > 0);
        assert_eq!(cached_or_select(&cache, "31.0.15.5222", probe), Some(choice(Qsv, Direct, Constant)));
        assert_eq!(calls.get(), after_first, "probe must not run again for the same driver");
    }

    #[test]
    fn the_cache_keeps_the_rate_control_mode_and_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let triples = [(Nvenc, Download, Constant)];
        assert_eq!(cached_or_select(&cache, "1.0", accepts(&triples)), Some(choice(Nvenc, Download, Constant)));
        assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| true), Some(choice(Nvenc, Download, Constant)));
        let other = dir.path().join("other.json");
        assert_eq!(cached_or_select(&other, "1.0", |_, _, _| true), Some(choice(Nvenc, Direct, Quality)));
        assert_eq!(cached_or_select(&other, "1.0", |_, _, _| false), Some(choice(Nvenc, Direct, Quality)));
        let json = std::fs::read_to_string(&cache).unwrap();
        assert!(json.contains(r#""path":"download""#), "{json}");
    }

    #[test]
    fn a_cache_without_a_path_is_probed_again() {
        // Every cache of 1.1.2 and earlier: written by a probe that fed frames from memory,
        // so it says nothing about the capture frames the recorder feeds.
        for old in [
            r#"{"driverVersion":"1.0","encoder":"amf","rateControl":"quality"}"#,
            r#"{"driverVersion":"1.0","encoder":"nvenc"}"#,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let cache = dir.path().join("encoder.json");
            std::fs::write(&cache, old).unwrap();
            let calls = Cell::new(0);
            let chosen = cached_or_select(&cache, "1.0", |e, p, _| {
                calls.set(calls.get() + 1);
                e == Amf && p == Download
            });
            assert!(calls.get() > 0, "an old cache is not trusted: {old}");
            assert_eq!(chosen, Some(choice(Amf, Download, Quality)));
            // Replaced by a cache with the path.
            assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| false), Some(choice(Amf, Download, Quality)));
        }
    }

    #[test]
    fn cache_choice_writes_the_path_and_mode() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        cache_choice(&cache, "1.0", &choice(Amf, GpuConvert, Constant));
        assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| true), Some(choice(Amf, GpuConvert, Constant)));
        // Another driver ignores it; an unknown driver writes nothing.
        let other = dir.path().join("none.json");
        cache_choice(&other, "", &choice(Cpu, Download, Constant));
        assert!(!other.exists());
    }

    #[test]
    fn a_step_is_cached_only_under_the_key_of_the_moment() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let step = choice(Nvenc, Download, Quality);
        // The driver changed since the step began: nothing is written.
        assert!(!cache_choice_if_current(&cache, "1.0|app 1", "2.0|app 1", &step));
        assert!(!cache.exists());
        assert!(!cache_choice_if_current(&cache, "", "", &step));
        assert!(!cache.exists());
        assert!(cache_choice_if_current(&cache, "1.0|app 1", "1.0|app 1", &step));
        assert_eq!(cached_or_select(&cache, "1.0|app 1", |_, _, _| true), Some(step));
    }

    #[test]
    fn cache_invalidated_on_driver_change() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        assert_eq!(cached_or_select(&cache, "1.0", |e, _, _| e == Nvenc), Some(choice(Nvenc, Direct, Quality)));
        let calls = Cell::new(0);
        let chosen = cached_or_select(&cache, "2.0", |e, _, _| {
            calls.set(calls.get() + 1);
            e == Cpu
        });
        assert!(calls.get() > 0, "probe must run again after a driver change");
        assert_eq!(chosen, Some(choice(Cpu, Download, Constant)));
        // The new result replaces the old one.
        assert_eq!(cached_or_select(&cache, "2.0", |_, _, _| false), Some(choice(Cpu, Download, Constant)));
    }

    #[test]
    fn cache_ignored_when_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        std::fs::write(&cache, b"{ not json \xff").unwrap();
        let calls = Cell::new(0);
        let chosen = cached_or_select(&cache, "1.0", |e, _, _| {
            calls.set(calls.get() + 1);
            e == Amf
        });
        assert!(calls.get() > 0);
        assert_eq!(chosen, Some(choice(Amf, Direct, Quality)));
        // The corrupt file was replaced by a valid cache.
        assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| false), Some(choice(Amf, Direct, Quality)));
    }

    #[test]
    fn cache_unreadable_path_is_treated_as_absent() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the cache file should be: unreadable and unwritable.
        let cache = dir.path().join("encoder.json");
        std::fs::create_dir(&cache).unwrap();
        assert_eq!(cached_or_select(&cache, "1.0", |e, _, _| e == Nvenc), Some(choice(Nvenc, Direct, Quality)));
    }

    #[test]
    fn none_result_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        assert_eq!(cached_or_select(&cache, "1.0", |_, _, _| false), None);
        assert_eq!(cached_or_select(&cache, "1.0", |e, _, _| e == Cpu), Some(choice(Cpu, Download, Constant)));
    }

    #[test]
    fn empty_driver_key_always_probes_and_writes_no_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let calls = Cell::new(0);
        let probe = |e: VideoEncoder, _: InputPath, _: RateControl| {
            calls.set(calls.get() + 1);
            e == Nvenc
        };
        assert_eq!(cached_or_select(&cache, "", probe), Some(choice(Nvenc, Direct, Quality)));
        assert!(!cache.exists(), "no cache for an unknown driver");
        assert_eq!(cached_or_select(&cache, "", probe), Some(choice(Nvenc, Direct, Quality)));
        assert_eq!(calls.get(), 2, "probed both times");
    }

    #[test]
    fn empty_driver_key_ignores_an_existing_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        std::fs::write(&cache, br#"{"driverVersion":"","encoder":"amf","path":"direct"}"#).unwrap();
        assert_eq!(cached_or_select(&cache, "", |e, _, _| e == Cpu), Some(choice(Cpu, Download, Constant)));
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
    fn failure_reason_keeps_an_early_error_line() {
        let mut stderr = String::from("[AMF @ 0] DLL amfrt64.dll failed to open\n");
        for i in 0..10 {
            stderr.push_str(&format!("info {i}\n"));
        }
        let reason = failure_reason(Some(-1), &stderr);
        assert!(reason.contains("amfrt64.dll") && reason.contains("info 9") && !reason.contains("info 3"), "{reason}");
    }

    #[test]
    fn probe_reason_for_a_missing_ffmpeg_says_it_could_not_start() {
        let result = probe_with_reason(Path::new(r"C:\does\not\exist\ffmpeg.exe"), Nvenc, Direct, Quality);
        let reason = result.unwrap_err();
        assert!(reason.contains("could not start ffmpeg"), "{reason}");
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg"]
    fn probe_reason_for_a_missing_encoder_names_it() {
        // An argument the bundled ffmpeg rejects stands in for an unusable encoder.
        let args: Vec<String> = probe_args(Nvenc, Direct, Quality)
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

    /// The probe's input for a hardware encoder: D3D11 BGRA frames on the GPU, like the
    /// capture's (`gfxcapture` and `ddagrab` hand the encoder D3D11 BGRA frames).
    const GPU_INPUT: &str = "-hide_banner -v error -init_hw_device d3d11va=probe -filter_hw_device probe \
        -f lavfi -i color=c=black:s=1280x720:r=60 -frames:v 30";
    /// The CPU encoder's probe input: NV12 frames in memory (unchanged).
    const CPU_INPUT: &str =
        "-hide_banner -v error -f lavfi -i color=c=black:s=1280x720:r=60 -frames:v 30 -pix_fmt nv12";
    const DOWNLOAD: &str = "hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=nv12";

    #[test]
    fn probes_feed_gpu_frames_through_the_recorders_filters_and_codec_arguments() {
        // Medium at 1280x720@60: 8889 kbit/s.
        let nvenc_q = "-c:v h264_nvenc -preset p4 -tune hq -rc vbr -cq 28 -b:v 0 -maxrate 8889k -bufsize 17778k -g 60 -forced-idr 1";
        let nvenc_c = "-c:v h264_nvenc -preset p4 -tune hq -rc cbr -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -forced-idr 1";
        let amf_q = "-c:v h264_amf -usage transcoding -quality balanced -rc qvbr -qvbr_quality_level 28 -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -bf 0 -header_spacing 60";
        let amf_c = "-c:v h264_amf -usage transcoding -quality balanced -rc cbr -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -bf 0 -header_spacing 60";
        let qsv = "-c:v h264_qsv -preset medium -b:v 8889k -maxrate 8889k -bufsize 17778k -g 60 -forced_idr 1 -look_ahead 0";
        let gpu_convert = "vpp_amf=format=nv12:color_profile=bt709:out_color_range=studio";
        let qsv_chain = "hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12";
        for (e, p, r, filters, codec) in [
            (Nvenc, Direct, Quality, "fps=60".to_string(), nvenc_q),
            (Nvenc, Direct, Constant, "fps=60".to_string(), nvenc_c),
            (Nvenc, Download, Quality, format!("fps=60,{DOWNLOAD}"), nvenc_q),
            (Amf, Direct, Quality, "fps=60".to_string(), amf_q),
            (Amf, Direct, Constant, "fps=60".to_string(), amf_c),
            (Amf, GpuConvert, Quality, format!("fps=60,{gpu_convert}"), amf_q),
            (Amf, GpuConvert, Constant, format!("fps=60,{gpu_convert}"), amf_c),
            (Amf, Download, Quality, format!("fps=60,{DOWNLOAD}"), amf_q),
            (Amf, Download, Constant, format!("fps=60,{DOWNLOAD}"), amf_c),
            (Qsv, Direct, Constant, format!("fps=60,{qsv_chain}"), qsv),
            (Qsv, Download, Constant, format!("fps=60,{DOWNLOAD}"), qsv),
        ] {
            assert_eq!(
                probe_args(e.clone(), p, r).join(" "),
                format!("{GPU_INPUT} -vf format=bgra,hwupload,{filters} {codec} -f null -"),
                "{e:?} {p:?} {r:?}"
            );
        }
    }

    #[test]
    fn cpu_probe_is_unchanged_and_adds_hw_encoding_0() {
        let expected = format!("{CPU_INPUT} -c:v h264_mf -hw_encoding 0 -b:v 8889k -g 60 -f null -");
        assert_eq!(probe_args(Cpu, Download, Constant).join(" "), expected);
    }

    #[test]
    fn probe_with_missing_ffmpeg_is_false() {
        assert!(!probe_with_ffmpeg(Path::new(r"C:\does\not\exist\ffmpeg.exe"), Nvenc, Direct, Quality));
    }

    fn bundled_ffmpeg() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join("ffmpeg-x86_64-pc-windows-msvc.exe")
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg and an NVIDIA GPU"]
    fn bundled_ffmpeg_probes_nvenc_on_both_paths_and_cpu() {
        let ffmpeg = bundled_ffmpeg();
        assert!(ffmpeg.is_file(), "bundled ffmpeg missing at {}", ffmpeg.display());
        for p in [Direct, Download] {
            for r in [Quality, Constant] {
                let result = probe_with_reason(&ffmpeg, Nvenc, p, r);
                assert!(result.is_ok(), "h264_nvenc {p:?} {r:?}: {result:?}");
            }
        }
        assert!(probe_with_ffmpeg(&ffmpeg, Cpu, Download, Constant), "h264_mf probe failed");
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg"]
    fn a_broken_filter_chain_fails_the_probe() {
        // GPU frames handed to a software filter without a download: the graph cannot be
        // built, so the probe must fail (proves a path's chain is really exercised).
        let args: Vec<String> = probe_args(Nvenc, Direct, Quality)
            .into_iter()
            .map(|a| if a.starts_with("format=bgra,hwupload,") { format!("{a},format=nv12") } else { a })
            .collect();
        let reason = run_probe(&bundled_ffmpeg(), &args, PROBE_TIMEOUT, None).unwrap_err();
        assert!(reason.contains("Impossible to convert"), "{reason}");
        println!("{reason}");
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg on a machine without AMD graphics"]
    fn amf_probes_fail_cleanly_without_amd_graphics() {
        for p in paths_for(&Amf) {
            let reason = probe_with_reason(&bundled_ffmpeg(), Amf, *p, Quality).unwrap_err();
            assert!(reason.starts_with("exit code"), "{p:?}: {reason}");
            if *p != Download {
                // The root cause, well before the last lines, is kept.
                assert!(reason.contains("amfrt64.dll"), "{p:?}: {reason}");
            }
            println!("{p:?}: {reason}");
        }
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg"]
    fn endless_ffmpeg_is_killed_at_timeout() {
        let ffmpeg = bundled_ffmpeg();
        // No frame limit: this encode would run forever.
        let args: Vec<String> = ["-hide_banner", "-v", "error", "-re", "-f", "lavfi", "-i", "color", "-f", "null", "-"]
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
