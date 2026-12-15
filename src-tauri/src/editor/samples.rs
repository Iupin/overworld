//! Synthetic clips laid out exactly like the recorder saves them (H.264 video, a `Mix`
//! track built with the recorder's recipe, then each source track titled with its label),
//! for the editor's integration tests and for developers who need clips to edit without
//! recording a game. Test builds only.
//!
//! Developer helper (writes sample clips into a clips folder of your choice; the app's
//! rescan then adds them to its library with their tracks):
//!
//! ```text
//! set OVERWORLD_SAMPLE_CLIPS=D:\SomeTestFolder\Clips
//! cargo test --lib make_sample_clips -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::encoder::RateControl;
use crate::recorder::command::codec_args;
use crate::types::{Clip, ClipTrack, VideoEncoder};

/// One source track: its label, a tone and its amplitude (0..1), and whether the tone is
/// a 50 ms beep at every whole second instead of continuous.
#[derive(Debug, Clone)]
pub(crate) struct SampleTrack {
    pub label: &'static str,
    pub freq: f64,
    pub amplitude: f64,
    pub beeps: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SampleClip {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub seconds: f64,
    pub tracks: Vec<SampleTrack>,
    /// White frames starting at every whole second, this many (0 = none; pairs with
    /// beeping tracks for sync checks).
    pub flashes: u32,
}

pub(crate) fn ffmpeg() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe")
}

/// Writes `spec` to `out` with the CPU encoder (works on any machine).
pub(crate) fn make_clip(out: &Path, spec: &SampleClip) {
    let mut args: Vec<String> = ["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i"]
        .map(String::from)
        .to_vec();
    let mut video = format!(
        "testsrc2=s={}x{}:r={}:d={}",
        spec.width, spec.height, spec.fps, spec.seconds
    );
    if spec.flashes > 0 {
        video.push_str(&format!(
            ",drawbox=x=0:y=0:w=iw:h=ih:color=white:t=fill:enable='lt(mod(n,{}),{})'",
            spec.fps, spec.flashes
        ));
    }
    args.push(video);
    for t in &spec.tracks {
        let gate = if t.beeps { "*lt(mod(t,1),0.05)" } else { "" };
        let wave = format!("{}*sin(2*PI*{}*t){gate}", t.amplitude, t.freq);
        args.extend(["-f", "lavfi", "-i"].map(String::from));
        args.push(format!(
            "aevalsrc='{wave}|{wave}':s=48000:c=stereo:d={}",
            spec.seconds
        ));
    }
    let k = spec.tracks.len();
    if k > 0 {
        let mut graph: Vec<String> = (1..=k)
            .map(|i| format!("[{i}:a]asplit=2[m{i}][s{i}]"))
            .collect();
        let pads: String = (1..=k).map(|i| format!("[m{i}]")).collect();
        graph.push(if k == 1 {
            format!("{pads}anull[mix]")
        } else {
            format!(
                "{pads}amix=inputs={k}:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]"
            )
        });
        args.push("-filter_complex".into());
        args.push(graph.join(";"));
    }
    args.extend(["-map", "0:v", "-pix_fmt", "nv12"].map(String::from));
    let b = crate::recorder::command::bitrate_kbps(
        crate::types::BitratePreset::Medium,
        spec.width,
        spec.height,
        spec.fps,
    );
    args.extend(codec_args(&VideoEncoder::Cpu, spec.fps, b, 28, RateControl::Constant));
    if k > 0 {
        args.extend(["-map", "[mix]"].map(String::from));
        for i in 1..=k {
            args.push("-map".into());
            args.push(format!("[s{i}]"));
        }
        args.extend(
            [
                "-c:a",
                "aac",
                "-b:a",
                "160k",
                "-b:a:0",
                "192k",
                "-metadata:s:a:0",
                "handler_name=Mix",
                "-disposition:a:0",
                "default",
            ]
            .map(String::from),
        );
        for (i, t) in spec.tracks.iter().enumerate() {
            args.push(format!("-metadata:s:a:{}", i + 1));
            args.push(format!("handler_name={}", t.label));
            args.push(format!("-disposition:a:{}", i + 1));
            args.push("0".into());
        }
    }
    args.extend(["-movflags", "+faststart"].map(String::from));
    args.push(out.to_string_lossy().into_owned());
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let result = Command::new(ffmpeg()).args(&args).output().unwrap();
    assert!(
        result.status.success(),
        "making {}: {}",
        out.display(),
        String::from_utf8_lossy(&result.stderr)
    );
}

pub(crate) fn tone(label: &'static str, freq: f64, amplitude: f64) -> SampleTrack {
    SampleTrack { label, freq, amplitude, beeps: false }
}

pub(crate) fn beep(label: &'static str, freq: f64, amplitude: f64) -> SampleTrack {
    SampleTrack { label, freq, amplitude, beeps: true }
}

/// A synthetic clip in its own temp folder, as a library `Clip`.
pub(crate) struct Source {
    pub dir: tempfile::TempDir,
    pub clip: Clip,
}

pub(crate) fn source(spec: &SampleClip) -> Source {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("Ember Run 2026-12-14 10-00-00.mp4");
    make_clip(&path, spec);
    Source {
        clip: Clip {
            id: 1,
            path,
            game_id: "steam:1".into(),
            game_name: "Ember Run".into(),
            name: "Ember Run 2026-12-14 10-00-00".into(),
            created_at: 0,
            duration_ms: (spec.seconds * 1000.0) as i64,
            size_bytes: 0,
            thumbnail_path: None,
            tags: vec![],
            tracks: spec
                .tracks
                .iter()
                .zip(1u32..)
                .map(|(t, index)| ClipTrack { index, label: t.label.into(), in_mix: true })
                .collect(),
            origin: None,
            loudness: None,
            favourite: false,
        },
        dir,
    }
}

pub(crate) fn spec(w: u32, h: u32, fps: u32, seconds: f64, tracks: Vec<SampleTrack>, flashes: u32) -> SampleClip {
    SampleClip { width: w, height: h, fps, seconds, tracks, flashes }
}


/// The developer helper: writes five sample clips (two 1080p60 of 25-40 s, a 720p30 of 60 s
/// with two or three labelled tracks each; a 5-minute 1080p30 with five tracks; a 720p30
/// without audio) under `%OVERWORLD_SAMPLE_CLIPS%`, in game folders as the
/// recorder names them. Point the app's clips folder there (or use its own), then rescan.
#[test]
#[ignore = "developer helper: set OVERWORLD_SAMPLE_CLIPS to a clips folder"]
fn make_sample_clips() {
    let Some(dir) = std::env::var_os("OVERWORLD_SAMPLE_CLIPS").map(PathBuf::from) else {
        println!("set OVERWORLD_SAMPLE_CLIPS to the clips folder to write sample clips into");
        return;
    };
    let clips = [
        (
            "Sample Arena/Sample Arena 2026-12-14 10-00-00.mp4",
            SampleClip {
                width: 1920,
                height: 1080,
                fps: 60,
                seconds: 40.0,
                tracks: vec![
                    tone("Game", 220.0, 0.25),
                    beep("Microphone", 1000.0, 0.5),
                    tone("Voice chat", 660.0, 0.12),
                ],
                flashes: 1,
            },
        ),
        (
            "Sample Arena/Sample Arena 2026-12-14 10-05-00.mp4",
            SampleClip {
                width: 1920,
                height: 1080,
                fps: 60,
                seconds: 25.0,
                tracks: vec![tone("Game", 330.0, 0.3), beep("Microphone", 880.0, 0.4)],
                flashes: 1,
            },
        ),
        (
            "Pixel Racer/Pixel Racer 2026-12-14 11-00-00.mp4",
            SampleClip {
                width: 1280,
                height: 720,
                fps: 30,
                seconds: 60.0,
                tracks: vec![tone("Game", 440.0, 0.25), tone("System sound", 550.0, 0.1)],
                flashes: 0,
            },
        ),
        (
            // Long, with five tracks: timeline performance and long exports.
            "Sample Arena/Sample Arena 2026-12-14 12-00-00.mp4",
            SampleClip {
                width: 1920,
                height: 1080,
                fps: 30,
                seconds: 300.0,
                tracks: vec![
                    tone("Game", 220.0, 0.25),
                    beep("Microphone", 1000.0, 0.5),
                    tone("Voice chat", 660.0, 0.12),
                    tone("Music", 330.0, 0.15),
                    tone("Browser", 880.0, 0.08),
                ],
                flashes: 1,
            },
        ),
        (
            // No audio at all.
            "Quiet Room/Quiet Room 2026-12-14 13-00-00.mp4",
            SampleClip { width: 1280, height: 720, fps: 30, seconds: 20.0, tracks: vec![], flashes: 0 },
        ),
    ];
    for (name, spec) in clips {
        let out = dir.join(name);
        make_clip(&out, &spec);
        println!("wrote {}", out.display());
    }
}
