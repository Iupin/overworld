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
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::types::VideoEncoder;
use crate::types::VideoEncoder::{Amf, Cpu, Nvenc, Qsv};

/// Encoders in the order they are tried.
pub const CANDIDATES: [VideoEncoder; 4] = [Nvenc, Amf, Qsv, Cpu];

/// How long one probe encode may run before it is killed and counted as failed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_POLL: Duration = Duration::from_millis(20);

/// The ffmpeg encoder name. `Cpu` is `h264_mf`, which must always be run with
/// `-hw_encoding 0` (see [`probe_args`]); the bundled LGPL build has no libx264.
pub fn ffmpeg_name(e: VideoEncoder) -> &'static str {
    match e {
        Nvenc => "h264_nvenc",
        Amf => "h264_amf",
        Qsv => "h264_qsv",
        Cpu => "h264_mf",
    }
}

/// The first candidate, in [`CANDIDATES`] order, for which `probe` returns true.
pub fn select(probe: impl Fn(VideoEncoder) -> bool) -> Option<VideoEncoder> {
    CANDIDATES.into_iter().find(|e| probe(e.clone()))
}

/// ffmpeg arguments (without the program) for a short test encode with `e`
/// (docs/research/2026-12-ffmpeg-capture.md, Decisions (g)). Exit code 0 means it works.
pub fn probe_args(e: VideoEncoder) -> Vec<String> {
    let cpu = e == Cpu;
    let mut args: Vec<&str> = vec![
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
        "-c:v",
        ffmpeg_name(e),
    ];
    if cpu {
        args.extend(["-hw_encoding", "0"]);
    }
    args.extend(["-f", "null", "-"]);
    args.into_iter().map(String::from).collect()
}

/// Runs the probe encode for `e` with `ffmpeg`, without a console window. True only if
/// ffmpeg exits with code 0 within 10 s; a probe that runs longer is killed.
pub fn probe_with_ffmpeg(ffmpeg: &Path, e: VideoEncoder) -> bool {
    succeeds_within(ffmpeg, &probe_args(e), PROBE_TIMEOUT)
}

/// [`probe_with_ffmpeg`] with the reason a probe failed: `Err` holds the exit code and the
/// last lines ffmpeg wrote to stderr, a timeout, or why ffmpeg could not be started. For
/// the log, so that a field report of an AMD or Intel machine can be diagnosed.
pub fn probe_with_reason(ffmpeg: &Path, e: VideoEncoder) -> Result<(), String> {
    run_probe(ffmpeg, &probe_args(e), PROBE_TIMEOUT)
}

/// How many trailing non-empty stderr lines a failure reason keeps.
const REASON_LINES: usize = 6;

/// `exit code <n>; <last stderr lines joined by " | ">` (`no exit code` when the process
/// ended without one, `no output` when stderr was empty).
pub fn failure_reason(code: Option<i32>, stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let tail = lines[lines.len().saturating_sub(REASON_LINES)..].join(" | ");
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
fn run_probe(program: &Path, args: &[String], timeout: Duration) -> Result<(), String> {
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
            Ok(None) if Instant::now() < deadline => thread::sleep(PROBE_POLL),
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
    run_probe(program, args, timeout).is_ok()
}

/// On-disk cache of the last selection.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EncoderCache {
    driver_version: String,
    encoder: VideoEncoder,
}

/// The cached encoder if `cache_file` holds one for `driver_version`; otherwise runs
/// [`select`] and caches a found encoder. A corrupt or unreadable cache counts as absent.
/// "No encoder works" is not cached, so it is probed again next time. An empty
/// `driver_version` (driver unknown) never uses or writes the cache: it would match every
/// other machine state whose driver is also unknown. Pass [`cache_key`] as
/// `driver_version` so an app update probes again.
pub fn cached_or_select(
    cache_file: &Path,
    driver_version: &str,
    probe: impl Fn(VideoEncoder) -> bool,
) -> Option<VideoEncoder> {
    if driver_version.is_empty() {
        return select(probe);
    }
    if let Some(cache) = read_cache(cache_file) {
        if cache.driver_version == driver_version {
            return Some(cache.encoder);
        }
    }
    let chosen = select(probe)?;
    let cache = EncoderCache {
        driver_version: driver_version.to_owned(),
        encoder: chosen.clone(),
    };
    // A cache that cannot be written only costs a re-probe next start.
    let _ = write_cache(cache_file, &cache);
    Some(chosen)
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

    #[test]
    fn select_picks_first_working() {
        assert_eq!(select(|e| matches!(e, Amf | Qsv)), Some(Amf));
    }

    #[test]
    fn select_none_when_all_fail() {
        assert_eq!(select(|_| false), None);
    }

    #[test]
    fn select_order_is_nvenc_amf_qsv_cpu() {
        let calls = RefCell::new(Vec::new());
        let chosen = select(|e| {
            calls.borrow_mut().push(e);
            false
        });
        assert_eq!(chosen, None);
        assert_eq!(calls.into_inner(), vec![Nvenc, Amf, Qsv, Cpu]);
    }

    #[test]
    fn cache_reused_for_same_driver() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let calls = Cell::new(0);
        let probe = |e: VideoEncoder| {
            calls.set(calls.get() + 1);
            e == Qsv
        };
        assert_eq!(cached_or_select(&cache, "31.0.15.5222", probe), Some(Qsv));
        let after_first = calls.get();
        assert!(after_first > 0);
        assert_eq!(cached_or_select(&cache, "31.0.15.5222", probe), Some(Qsv));
        assert_eq!(
            calls.get(),
            after_first,
            "probe must not run again for the same driver"
        );
    }

    #[test]
    fn cache_invalidated_on_driver_change() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        assert_eq!(cached_or_select(&cache, "1.0", |e| e == Nvenc), Some(Nvenc));
        let calls = Cell::new(0);
        let chosen = cached_or_select(&cache, "2.0", |e| {
            calls.set(calls.get() + 1);
            e == Cpu
        });
        assert!(
            calls.get() > 0,
            "probe must run again after a driver change"
        );
        assert_eq!(chosen, Some(Cpu));
        // The new result replaces the old one.
        assert_eq!(cached_or_select(&cache, "2.0", |_| false), Some(Cpu));
    }

    #[test]
    fn cache_ignored_when_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        std::fs::write(&cache, b"{ not json \xff").unwrap();
        let calls = Cell::new(0);
        let chosen = cached_or_select(&cache, "1.0", |e| {
            calls.set(calls.get() + 1);
            e == Amf
        });
        assert!(calls.get() > 0);
        assert_eq!(chosen, Some(Amf));
        // The corrupt file was replaced by a valid cache.
        assert_eq!(cached_or_select(&cache, "1.0", |_| false), Some(Amf));
    }

    #[test]
    fn cache_unreadable_path_is_treated_as_absent() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the cache file should be: unreadable and unwritable.
        let cache = dir.path().join("encoder.json");
        std::fs::create_dir(&cache).unwrap();
        assert_eq!(cached_or_select(&cache, "1.0", |e| e == Nvenc), Some(Nvenc));
    }

    #[test]
    fn none_result_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        assert_eq!(cached_or_select(&cache, "1.0", |_| false), None);
        assert_eq!(cached_or_select(&cache, "1.0", |e| e == Cpu), Some(Cpu));
    }

    #[test]
    fn empty_driver_key_always_probes_and_writes_no_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        let calls = Cell::new(0);
        let probe = |e: VideoEncoder| {
            calls.set(calls.get() + 1);
            e == Nvenc
        };
        assert_eq!(cached_or_select(&cache, "", probe), Some(Nvenc));
        assert!(!cache.exists(), "no cache for an unknown driver");
        assert_eq!(cached_or_select(&cache, "", probe), Some(Nvenc));
        assert_eq!(calls.get(), 2, "probed both times");
    }

    #[test]
    fn empty_driver_key_ignores_an_existing_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("encoder.json");
        std::fs::write(&cache, br#"{"driverVersion":"","encoder":"amf"}"#).unwrap();
        assert_eq!(cached_or_select(&cache, "", |e| e == Cpu), Some(Cpu));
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
        let result = probe_with_reason(Path::new(r"C:\does\not\exist\ffmpeg.exe"), Nvenc);
        let reason = result.unwrap_err();
        assert!(reason.contains("could not start ffmpeg"), "{reason}");
    }

    #[test]
    #[ignore = "needs the bundled ffmpeg"]
    fn probe_reason_for_a_missing_encoder_names_it() {
        // An argument the bundled ffmpeg rejects stands in for an unusable encoder.
        let args: Vec<String> = probe_args(Nvenc)
            .into_iter()
            .map(|a| if a == "h264_nvenc" { "no_such_encoder".into() } else { a })
            .collect();
        let reason = run_probe(&bundled_ffmpeg(), &args, PROBE_TIMEOUT).unwrap_err();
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

    #[test]
    fn probe_args_match_research_decision_g() {
        let expected = "-hide_banner -v error -f lavfi -i color=c=black:s=1280x720:r=60 \
                        -frames:v 30 -pix_fmt nv12 -c:v h264_nvenc -f null -";
        assert_eq!(probe_args(Nvenc).join(" "), expected);
        assert!(probe_args(Amf)
            .join(" ")
            .contains("-c:v h264_amf -f null -"));
        assert!(probe_args(Qsv)
            .join(" ")
            .contains("-c:v h264_qsv -f null -"));
    }

    #[test]
    fn cpu_probe_adds_hw_encoding_0() {
        let expected = "-hide_banner -v error -f lavfi -i color=c=black:s=1280x720:r=60 \
                        -frames:v 30 -pix_fmt nv12 -c:v h264_mf -hw_encoding 0 -f null -";
        assert_eq!(probe_args(Cpu).join(" "), expected);
    }

    #[test]
    fn probe_with_missing_ffmpeg_is_false() {
        assert!(!probe_with_ffmpeg(
            Path::new(r"C:\does\not\exist\ffmpeg.exe"),
            Nvenc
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
        assert!(probe_with_ffmpeg(&ffmpeg, Nvenc), "h264_nvenc probe failed");
        assert!(probe_with_ffmpeg(&ffmpeg, Cpu), "h264_mf probe failed");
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
