//! Whether an `ffmpeg.exe` can do everything Overworld asks of it.
//!
//! Used for the downloaded build before it is put in place, for a file the user picks, and
//! at every start. It runs `-version`, `-encoders`, `-decoders`, `-muxers`, `-demuxers` and
//! `-filters` (each with a timeout) and compares the lists with what the code uses:
//! - the recorder (`recorder/command.rs`): capture sources, the video chain, the audio
//!   pipe, AAC, the segment/MPEG-TS buffer, the MP4 save and the Mix track;
//! - the encoder probe (`encoder.rs`): the `color` source and the `null` muxer;
//! - the editor (`editor/graph.rs`, `editor/media.rs`): its filter graph, FLAC preview audio,
//!   raw peaks, the filmstrip;
//! - thumbnails: JPEG through `image2`;
//! - clip loudness normalisation (`loudness/`): the per-stream hashes of `streamhash`.
//!
//! The hardware H.264 encoders (NVENC, AMF, Quick Sync) are optional, as the encoder probe
//! decides which one works; at least one H.264 encoder must be present (Windows' Media
//! Foundation encoder, `h264_mf`, is the CPU fallback). Quick Sync's own filters are only
//! needed with Quick Sync and are not required.

use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

/// Encoders that must be present.
pub const REQUIRED_ENCODERS: &[&str] = &["aac", "flac", "mjpeg", "pcm_s16le"];
/// At least one of these H.264 encoders must be present.
pub const H264_ENCODERS: &[&str] = &["h264_nvenc", "h264_amf", "h264_qsv", "h264_mf"];
/// Decoders that must be present: the recorder's audio pipe (32-bit float PCM) and every
/// clip's H.264 video and AAC audio.
pub const REQUIRED_DECODERS: &[&str] = &["h264", "aac", "pcm_f32le"];
/// Muxers that must be present (`streamhash`: the check of a normalised clip's ends,
/// `loudness::check_media_ends`).
pub const REQUIRED_MUXERS: &[&str] = &["segment", "mpegts", "mp4", "image2", "flac", "s16le", "null", "streamhash"];
/// Demuxers that must be present (`mov` reads MP4 clips).
pub const REQUIRED_DEMUXERS: &[&str] = &["lavfi", "f32le", "mov", "mpegts"];
/// Filters that must be present.
pub const REQUIRED_FILTERS: &[&str] = &[
    // capture sources and the encoder probe's source
    "gfxcapture", "ddagrab", "color",
    // recorder video chain
    "fps", "format", "hwdownload", "scale",
    // editor video
    "crop", "split", "trim", "setpts", "settb", "concat", "zoompan", "tile",
    // audio: recorder, mix track, editor
    "aresample", "asplit", "pan", "amix", "alimiter", "anull", "volume", "atrim", "asetpts",
    "atempo", "apad",
];

/// How long each listing may take. Generous: the first start of a freshly written exe is
/// often slowed by an antivirus scan.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(60);

/// What a working `ffmpeg.exe` reported.
#[derive(Debug, Clone, PartialEq)]
pub struct Capabilities {
    /// From `ffmpeg -version`, e.g. `n9.1-7-gb19b76de55-20261130`.
    pub version: String,
    /// The hardware H.264 encoders it has (whether they work on this PC is the probe's job).
    pub h264_encoders: Vec<String>,
}

/// Why an `ffmpeg.exe` cannot be used.
#[derive(Debug, Clone, PartialEq)]
pub enum CapabilityError {
    /// It did not run, or `-version` did not say "ffmpeg version".
    NotFfmpeg(String),
    /// It runs, but lacks these (e.g. `encoder aac`, `filter zoompan`).
    Missing(Vec<String>),
}

impl std::fmt::Display for CapabilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CapabilityError::NotFfmpeg(why) => write!(f, "this file is not a working ffmpeg.exe ({why})"),
            CapabilityError::Missing(what) => {
                write!(f, "this FFmpeg lacks what Overworld needs: {}", what.join(", "))
            }
        }
    }
}

/// The names of one listing (`-encoders`, `-filters`, ...): the lines after the dashed
/// separator; each line's first token that is not a flag column. Comma lists (`mov,mp4,...`)
/// give each name.
pub fn parse_listing(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut started = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !started {
            started = trimmed.len() >= 3 && trimmed.chars().all(|c| c == '-');
            continue;
        }
        let name = trimmed
            .split_whitespace()
            .find(|t| !t.chars().all(|c| c.is_ascii_uppercase() || c == '.' || c == 'd' || c == '|'));
        if let Some(name) = name {
            names.extend(name.split(',').filter(|n| !n.is_empty()).map(str::to_string));
        }
    }
    names
}

/// `n9.1-...` from `ffmpeg -version`'s first line `ffmpeg version <v> Copyright ...`.
pub fn parse_version(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .next()?
        .strip_prefix("ffmpeg version ")?
        .split_whitespace()
        .next()
        .map(str::to_string)
}

/// The listings of one binary.
#[derive(Debug, Default, Clone)]
pub struct Listings {
    pub encoders: Vec<String>,
    pub decoders: Vec<String>,
    pub muxers: Vec<String>,
    pub demuxers: Vec<String>,
    pub filters: Vec<String>,
}

/// What is missing from `l`, in a fixed order, each as `<kind> <name>`.
pub fn missing(l: &Listings) -> Vec<String> {
    let has = |list: &[String], name: &str| list.iter().any(|n| n == name);
    let mut out = Vec::new();
    let mut need = |kind: &str, list: &[String], names: &[&str]| {
        for name in names {
            if !has(list, name) {
                out.push(format!("{kind} {name}"));
            }
        }
    };
    need("encoder", &l.encoders, REQUIRED_ENCODERS);
    need("decoder", &l.decoders, REQUIRED_DECODERS);
    need("muxer", &l.muxers, REQUIRED_MUXERS);
    need("demuxer", &l.demuxers, REQUIRED_DEMUXERS);
    need("filter", &l.filters, REQUIRED_FILTERS);
    if !H264_ENCODERS.iter().any(|e| has(&l.encoders, e)) {
        out.push(format!("an H.264 encoder (one of {})", H264_ENCODERS.join(", ")));
    }
    out
}

/// Runs `ffmpeg args` hidden (in the app's job), returning stdout; killed after `timeout`.
fn run_stdout(ffmpeg: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut child = crate::recorder::child::spawn_piped(ffmpeg, &args, 0).map_err(|e| e.to_string())?;
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(out) = out.as_mut() {
            let _ = out.read_to_end(&mut bytes);
        }
        bytes
    });
    let mut err = child.stderr.take();
    let err_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(err) = err.as_mut() {
            let _ = err.read_to_end(&mut bytes);
        }
        bytes
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it did not answer within {} s", timeout.as_secs()));
            }
        }
    };
    let stdout = reader.join().unwrap_or_default();
    let _ = err_reader.join();
    if !status.success() {
        return Err(format!("it exited with {status}"));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Checks `ffmpeg` as described in the module comment.
pub fn check(ffmpeg: &Path) -> Result<Capabilities, CapabilityError> {
    check_with(ffmpeg, RUN_TIMEOUT)
}

pub fn check_with(ffmpeg: &Path, timeout: Duration) -> Result<Capabilities, CapabilityError> {
    // A bare name would be looked up on PATH by the process spawn.
    if !ffmpeg.is_absolute() {
        return Err(CapabilityError::NotFfmpeg(format!("{:?} is not a full path", ffmpeg.display().to_string())));
    }
    if !ffmpeg.is_file() {
        return Err(CapabilityError::NotFfmpeg(format!("{} does not exist", ffmpeg.display())));
    }
    let run = |flag: &str| run_stdout(ffmpeg, &["-hide_banner", flag], timeout);
    let version_text = run_stdout(ffmpeg, &["-version"], timeout).map_err(CapabilityError::NotFfmpeg)?;
    let version = parse_version(&version_text)
        .ok_or_else(|| CapabilityError::NotFfmpeg("it does not report an ffmpeg version".into()))?;
    let list = |flag: &str| run(flag).map(|t| parse_listing(&t)).map_err(CapabilityError::NotFfmpeg);
    let listings = Listings {
        encoders: list("-encoders")?,
        decoders: list("-decoders")?,
        muxers: list("-muxers")?,
        demuxers: list("-demuxers")?,
        filters: list("-filters")?,
    };
    let lacking = missing(&listings);
    if !lacking.is_empty() {
        return Err(CapabilityError::Missing(lacking));
    }
    Ok(Capabilities {
        version,
        h264_encoders: H264_ENCODERS
            .iter()
            .filter(|e| listings.encoders.iter().any(|n| n == *e))
            .map(|e| e.to_string())
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENCODERS: &str = "Encoders:\n V..... = Video\n ------\n V....D h264_mf              H264 via MediaFoundation\n A....D aac                  AAC\n A....D flac  FLAC\n V....D mjpeg x\n A....D pcm_s16le x\n";
    const FILTERS: &str = "Filters:\n  T.. = Timeline support\n  | = Source or sink filter\n  ------\n TS aap               AA->A      x\n .. zoompan           V->V       Apply Zoom & Pan effect.\n .. gfxcapture        |->V       Capture\n";
    const FORMATS: &str = "Formats:\n D.. = Demuxing supported\n ---\n  E  mp4             MP4\n D d lavfi           Libavfilter\n D   mov,mp4,m4a,3gp,3g2,mj2 QuickTime / MOV\n DE  mpegts          MPEG-TS\n  E  stream_segment,ssegment streaming\n";

    /// Only an absolute path is ever run: a bare name would be looked up on PATH.
    #[test]
    fn a_relative_or_empty_path_is_refused_without_running_anything() {
        for path in ["", "ffmpeg.exe", r"bin\ffmpeg.exe"] {
            match check_with(Path::new(path), Duration::from_secs(1)) {
                Err(CapabilityError::NotFfmpeg(why)) => assert!(why.contains("not a full path"), "{why}"),
                other => panic!("{path:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn listings_parse_names_after_the_separator() {
        assert_eq!(parse_listing(ENCODERS), ["h264_mf", "aac", "flac", "mjpeg", "pcm_s16le"]);
        assert_eq!(parse_listing(FILTERS), ["aap", "zoompan", "gfxcapture"]);
        assert_eq!(
            parse_listing(FORMATS),
            ["mp4", "lavfi", "mov", "mp4", "m4a", "3gp", "3g2", "mj2", "mpegts", "stream_segment", "ssegment"]
        );
        assert!(parse_listing("garbage\nno separator").is_empty());
    }

    fn complete() -> Listings {
        let s = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        Listings {
            encoders: s(&[REQUIRED_ENCODERS, &["h264_mf"]].concat()),
            decoders: s(REQUIRED_DECODERS),
            muxers: s(REQUIRED_MUXERS),
            demuxers: s(REQUIRED_DEMUXERS),
            filters: s(REQUIRED_FILTERS),
        }
    }

    #[test]
    fn a_complete_listing_lacks_nothing() {
        assert!(missing(&complete()).is_empty());
    }

    #[test]
    fn a_missing_encoder_filter_or_muxer_is_named() {
        let mut l = complete();
        l.encoders.retain(|e| e != "aac");
        l.filters.retain(|f| f != "zoompan" && f != "gfxcapture");
        l.muxers.retain(|m| m != "segment");
        assert_eq!(
            missing(&l),
            ["encoder aac", "muxer segment", "filter gfxcapture", "filter zoompan"]
        );
    }

    #[test]
    fn an_ffmpeg_without_streamhash_is_refused() {
        // The check of a normalised clip's ends compares per-stream hashes from `streamhash`.
        let mut l = complete();
        l.muxers.retain(|m| m != "streamhash");
        assert_eq!(missing(&l), ["muxer streamhash"]);
    }

    #[test]
    fn hardware_encoders_are_optional_but_one_h264_encoder_is_needed() {
        let mut l = complete();
        l.encoders.retain(|e| e != "h264_mf");
        l.encoders.push("h264_nvenc".into());
        assert!(missing(&l).is_empty(), "NVENC alone is enough");
        l.encoders.retain(|e| !e.starts_with("h264"));
        let lacking = missing(&l);
        assert_eq!(lacking.len(), 1);
        assert!(lacking[0].starts_with("an H.264 encoder"), "{lacking:?}");
    }

    #[test]
    fn version_line() {
        let out = "ffmpeg version n9.1-7-gb19b76de55-20261130 Copyright (c) 2000-2026 the FFmpeg developers\n";
        assert_eq!(parse_version(out).as_deref(), Some("n9.1-7-gb19b76de55-20261130"));
        assert_eq!(parse_version("ffprobe version 1"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn the_dev_build_passes_the_check() {
        let caps = check(&crate::recorder::child::ffmpeg_exe()).unwrap();
        assert_eq!(caps.version, super::super::source::PINNED_VERSION);
        assert!(caps.h264_encoders.contains(&"h264_mf".to_string()));
    }

    #[test]
    fn a_file_that_is_not_ffmpeg_fails_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("ffmpeg.exe");
        std::fs::write(&fake, b"MZ not really").unwrap();
        assert!(matches!(check(&fake), Err(CapabilityError::NotFfmpeg(_))));
        assert!(matches!(check(&dir.path().join("none.exe")), Err(CapabilityError::NotFfmpeg(_))));
        // A real program that is not ffmpeg (prints no ffmpeg version).
        let where_exe = std::path::PathBuf::from(std::env::var("WINDIR").unwrap()).join(r"System32\where.exe");
        assert!(matches!(check(&where_exe), Err(CapabilityError::NotFfmpeg(_))));
    }
}
