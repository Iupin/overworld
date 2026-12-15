//! Integration tests of the export: the bundled ffmpeg renders edits of synthetic clips
//! laid out like recorded ones, and the results are measured by decoding them. Ignored by
//! default (they take a few minutes): `cargo test --lib editor::export_tests -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use super::export::{render, RenderJob, Rendered, CANCELLED_MESSAGE};
use super::graph::EncoderChoice;
use super::model::tests::{key, seg, track};
use super::model::{EditProject, EditSegment, ZoomKeyframe};
use super::probe;
use super::samples::{beep, ffmpeg, source, spec, tone, SampleTrack, Source};
use crate::encoder::RateControl;
use crate::types::{BitratePreset, Clip, VideoEncoder};

fn cpu() -> EncoderChoice {
    EncoderChoice {
        encoder: VideoEncoder::Cpu,
        rate_control: RateControl::Constant,
        bitrate: BitratePreset::High,
    }
}

fn nvenc() -> EncoderChoice {
    EncoderChoice {
        encoder: VideoEncoder::Nvenc,
        rate_control: RateControl::Quality,
        bitrate: BitratePreset::Medium,
    }
}

fn project(src: &Source, segments: Vec<EditSegment>, zoom: Vec<ZoomKeyframe>) -> EditProject {
    EditProject {
        version: 1,
        clip_id: 1,
        segments,
        zoom,
        audio: src.clip.tracks.iter().map(|t| track(t.index, true, 0.0)).collect(),
    }
}

fn export(src: &Source, p: &EditProject, encoder: EncoderChoice) -> Rendered {
    try_export(src, p, encoder).unwrap()
}

fn try_export(src: &Source, p: &EditProject, encoder: EncoderChoice) -> crate::error::Result<Rendered> {
    let cancel = AtomicBool::new(false);
    let mut last = 0.0;
    let r = render(
        RenderJob {
            ffmpeg: &ffmpeg(),
            clip: &src.clip,
            project: p,
            encoder,
            work_dir: &src.dir.path().join("work"),
            cancel: &cancel,
        },
        &mut |f, _| {
            assert!(f >= last - 1e-9, "progress went back: {last} -> {f}");
            last = f;
        },
    );
    if r.is_ok() {
        assert_eq!(last, 1.0, "the last progress is 1");
    }
    r
}

// ---- measuring with ffmpeg ----

fn run(args: &[&str]) -> Vec<u8> {
    let out = Command::new(ffmpeg()).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// Audio stream `a` (0 = Mix) as mono 48 kHz samples.
fn samples(file: &Path, a: usize) -> Vec<f32> {
    let f = file.to_string_lossy();
    let map = format!("0:a:{a}");
    let raw = run(&["-v", "error", "-i", &f, "-map", &map, "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]);
    raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

/// Mean brightness of every frame (from a 64x36 grey decode).
fn frame_means(file: &Path) -> Vec<f64> {
    let f = file.to_string_lossy();
    // passthrough: every decoded frame once (the rawvideo muxer would otherwise fill or
    // drop frames to a constant rate from time 0).
    let raw = run(&["-v", "error", "-i", &f, "-map", "0:v:0", "-vf", "scale=64:36", "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo", "-"]);
    raw.as_chunks::<{ 64 * 36 }>()
        .0
        .iter()
        .map(|fr| fr.iter().map(|&b| f64::from(b)).sum::<f64>() / (64.0 * 36.0))
        .collect()
}

/// Indices of the frames where a white flash starts.
fn flashes(file: &Path) -> Vec<usize> {
    let means = frame_means(file);
    (0..means.len())
        .filter(|&i| means[i] > 200.0 && (i == 0 || means[i - 1] <= 200.0))
        .collect()
}

/// Frame `n` as grey bytes, after the optional `filter`.
fn frame(file: &Path, n: usize, filter: &str) -> Vec<u8> {
    let f = file.to_string_lossy();
    let mut vf = format!("select=eq(n\\,{n})");
    if !filter.is_empty() {
        vf.push(',');
        vf.push_str(filter);
    }
    run(&["-v", "error", "-i", &f, "-map", "0:v:0", "-vf", &vf, "-frames:v", "1", "-pix_fmt", "gray", "-f", "rawvideo", "-"])
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let mse: f64 = a.iter().zip(b).map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2)).sum::<f64>() / a.len() as f64;
    10.0 * (255.0f64 * 255.0 / mse.max(1e-9)).log10()
}

/// Onset times (s) of beeps: where the level rises above 0.05 after 20 ms of quiet.
fn onsets(x: &[f32]) -> Vec<f64> {
    let mut out = Vec::new();
    let mut quiet = 48_000;
    for (i, &v) in x.iter().enumerate() {
        if v.abs() > 0.05 {
            if quiet >= 960 {
                out.push(i as f64 / 48_000.0);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    out
}

/// Energy centre (s) of the beep that starts at `onset`, over the next `len` s.
fn centre(x: &[f32], onset: f64, len: f64) -> f64 {
    let a = (onset * 48_000.0) as usize;
    let b = (a + (len * 48_000.0) as usize).min(x.len());
    let (mut w, mut sum) = (0.0, 0.0);
    for (i, &v) in x[a..b].iter().enumerate() {
        let e = f64::from(v) * f64::from(v);
        w += e;
        sum += e * (a + i) as f64;
    }
    sum / w / 48_000.0
}

/// Frequency of the tone starting at `at` s, by zero crossings over `len` s.
fn frequency(x: &[f32], at: f64, len: f64) -> f64 {
    let a = (at * 48_000.0) as usize + 48;
    let b = a + (len * 48_000.0) as usize;
    let crossings = x[a..b].windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
    crossings as f64 / 2.0 / len
}

fn facts(file: &Path) -> probe::Probed {
    probe::probe(&ffmpeg(), file).unwrap()
}

fn beeping() -> Vec<SampleTrack> {
    vec![beep("Microphone", 1000.0, 0.5), tone("Game", 300.0, 0.1)]
}

// ---- tests ----

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn lengths_follow_cuts_and_speeds() {
    let src = source(&spec(1280, 720, 60, 12.0, beeping(), 1));
    let cases: Vec<(&str, Vec<EditSegment>)> = vec![
        ("cuts", vec![seg(0.0, 2.0, 1.0), seg(4.0, 6.5, 1.0)]),
        ("0.25x", vec![seg(1.0, 2.0, 0.25)]),
        ("0.5x", vec![seg(1.0, 3.0, 0.5)]),
        ("2x", vec![seg(0.0, 4.0, 2.0)]),
        ("4x", vec![seg(0.0, 8.0, 4.0)]),
        ("mixed", vec![seg(0.0, 1.0, 1.0), seg(2.0, 4.0, 2.0), seg(5.0, 6.0, 0.5), seg(7.0, 11.0, 4.0)]),
    ];
    for (name, segments) in cases {
        let p = project(&src, segments, vec![]);
        let expected = super::model::total_length(&p.segments);
        let r = export(&src, &p, cpu());
        let frames = frame_means(r.path()).len();
        let want = (expected * 60.0).round() as usize;
        assert!(frames.abs_diff(want) <= 1, "{name}: {frames} frames, want {want}");
        for a in 0..3 {
            let secs = samples(r.path(), a).len() as f64 / 48_000.0;
            assert!((secs - expected).abs() < 1.0 / 60.0 + 0.025, "{name}: audio {a} {secs} s, want {expected}");
        }
        let p = facts(r.path());
        assert_eq!(p.video, Some((1280, 720, probe::Fps { num: 60, den: 1 })), "{name}");
        println!("{name}: {frames} frames, expected {expected} s");
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn cuts_are_frame_accurate() {
    let src = source(&spec(1280, 720, 60, 6.0, beeping(), 1));
    // Flashes are source frames 0, 60, 120, ...
    assert_eq!(flashes(&src.clip.path)[..4], [0, 60, 120, 180]);
    let r = export(&src, &project(&src, vec![seg(1.0, 1.5, 1.0), seg(3.0, 3.5, 1.0)], vec![]), cpu());
    assert_eq!(frame_means(r.path()).len(), 60);
    assert_eq!(flashes(r.path()), vec![0, 30]);
    // A cut one frame later misses the flash; one frame earlier keeps one frame before it.
    let r = export(&src, &project(&src, vec![seg(1.0 + 1.0 / 60.0, 1.5, 1.0)], vec![]), cpu());
    assert_eq!(flashes(r.path()), Vec::<usize>::new());
    let r = export(&src, &project(&src, vec![seg(2.0 - 1.0 / 60.0, 2.5, 1.0)], vec![]), cpu());
    let means = frame_means(r.path());
    let fl: Vec<usize> = (0..means.len()).filter(|&i| means[i] > 200.0).collect();
    assert_eq!(flashes(r.path()), vec![1], "{} frames, white {fl:?}, src {:?}", means.len(), flashes(&src.clip.path));
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_late_first_cut_is_frame_accurate_with_the_input_seeked() {
    // The input is opened 3 s before the first cut (between key frames: they are 1 s apart).
    let src = source(&spec(1280, 720, 60, 14.0, beeping(), 1));
    assert_eq!(flashes(&src.clip.path)[9..13], [540, 600, 660, 720]);
    let p = project(&src, vec![seg(9.25, 10.25, 1.0), seg(11.5, 12.25, 1.0)], vec![]);
    assert!(super::graph::build(&p, &probe::media_facts(&facts(&src.clip.path), &src.clip.tracks).unwrap(), &cpu(), Path::new("a"), Path::new("g"), Path::new("o")).seek_s > 6.2);
    let r = export(&src, &p, cpu());
    assert_eq!(frame_means(r.path()).len(), 105);
    // Source frame 600 is output frame 45; source 720 is 60 + 30.
    assert_eq!(flashes(r.path()), vec![45, 90]);
    // The beeps (at each whole source second) are where their flashes are.
    let mic = samples(r.path(), 1);
    let beeps = onsets(&mic);
    assert_eq!(beeps.len(), 2, "{beeps:?}");
    for (b, frame) in beeps.iter().zip([45.0, 90.0]) {
        assert!((b - frame / 60.0).abs() < 0.01, "beep at {b}, flash at {}", frame / 60.0);
    }
    // One frame later misses the flash; one frame earlier keeps one frame before it.
    let r = export(&src, &project(&src, vec![seg(10.0 + 1.0 / 60.0, 10.5, 1.0)], vec![]), cpu());
    assert_eq!(flashes(r.path()), Vec::<usize>::new());
    let r = export(&src, &project(&src, vec![seg(10.0 - 1.0 / 60.0, 10.5, 1.0)], vec![]), cpu());
    assert_eq!(flashes(r.path()), vec![1]);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn audio_follows_speed_in_sync_with_pitch_kept() {
    let src = source(&spec(1280, 720, 60, 10.0, beeping(), 5));
    for (speed, segment, beep_len) in [(2.0, seg(2.0, 6.0, 2.0), 0.02), (0.5, seg(2.0, 4.0, 0.5), 0.08), (0.25, seg(2.0, 3.0, 0.25), 0.15), (4.0, seg(0.0, 8.0, 4.0), 0.0)] {
        let r = export(&src, &project(&src, vec![segment], vec![]), cpu());
        let mic = samples(r.path(), 1);
        let beeps = onsets(&mic);
        let flash_times: Vec<f64> = flashes(r.path()).iter().map(|&n| n as f64 / 60.0).collect();
        println!("{speed}x: beeps {beeps:?} flashes {flash_times:?}");
        assert_eq!(beeps.len(), flash_times.len(), "{speed}x: beeps {beeps:?} flashes {flash_times:?}");
        // A beep lasts 50 ms of source time: its centre is 25 ms / speed after its flash.
        // (atempo smears onsets, so the centre is the fair measure of sync.)
        for (b, f) in beeps.iter().zip(&flash_times) {
            let c = centre(&mic, (b - 0.01).max(0.0), 0.05 / speed + 0.04);
            let want = f + 0.025 / speed;
            assert!((c - want).abs() < 0.02, "{speed}x: beep centre at {c}, want {want}");
        }
        if beep_len > 0.0 {
            let hz = frequency(&mic, beeps[0], beep_len);
            assert!((hz - 1000.0).abs() < 60.0, "{speed}x: pitch {hz} Hz");
        }
        println!("{speed}x: beeps {beeps:?}");
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn tracks_gains_mix_titles_and_layout() {
    let tracks = vec![tone("Game", 300.0, 0.1), tone("Microphone", 500.0, 0.2), tone("Voice chat", 700.0, 0.1)];
    let src = source(&spec(1920, 1080, 60, 4.0, tracks, 0));
    let mut p = project(&src, vec![seg(0.0, 4.0, 1.0)], vec![]);
    p.audio = vec![track(1, true, 6.0), track(2, false, 0.0), track(3, true, -12.0)];
    let r = export(&src, &p, cpu());
    let probed = facts(r.path());
    assert_eq!(probed.audio_titles, ["Mix", "Game", "Voice chat"]);
    assert_eq!(probed.video, Some((1920, 1080, probe::Fps { num: 60, den: 1 })));
    let inner = |x: Vec<f32>| x[4800..x.len() - 4800].to_vec();
    let src_game = inner(samples(&src.clip.path, 1));
    let src_voice = inner(samples(&src.clip.path, 3));
    let (mix, game, voice) = (inner(samples(r.path(), 0)), inner(samples(r.path(), 1)), inner(samples(r.path(), 2)));
    let g = rms_db(&game) - rms_db(&src_game);
    let v = rms_db(&voice) - rms_db(&src_voice);
    assert!((g - 6.0).abs() < 0.5, "+6 dB measured {g}");
    assert!((v + 12.0).abs() < 0.5, "-12 dB measured {v}");
    let n = mix.len().min(game.len()).min(voice.len());
    let residual: Vec<f32> = (0..n).map(|i| mix[i] - game[i] - voice[i]).collect();
    let rel = rms_db(&residual) - rms_db(&mix[..n]);
    assert!(rel < -25.0, "mix differs from the sum of its tracks by {rel} dB");
    println!("gains {g:.2} / {v:.2} dB, mix residual {rel:.1} dB");
}

/// With "Normalise clip loudness" on, the export's mix is brought to the target before the
/// render is finished: the mix is still the sum of the edit's tracks (with one gain), and the
/// video and the separate tracks are the render's own.
#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn the_export_mix_is_normalised_and_still_the_sum_of_its_tracks() {
    let tracks = vec![tone("Game", 300.0, 0.03), tone("Microphone", 500.0, 0.02), tone("Voice chat", 700.0, 0.2)];
    let src = source(&spec(1280, 720, 30, 4.0, tracks, 0));
    let mut p = project(&src, vec![seg(0.0, 4.0, 1.0)], vec![]);
    p.audio = vec![track(1, true, 0.0), track(2, true, 3.0), track(3, false, 0.0)];
    let mut r = export(&src, &p, cpu());
    let first = r.path().to_path_buf();
    let hashes = |f: &Path| run(&["-v", "error", "-i", &f.to_string_lossy(), "-map", "0:v:0", "-map", "0:a:1", "-map", "0:a:2", "-c", "copy", "-f", "streamhash", "-hash", "md5", "-"]);
    let before = hashes(&first);
    let begun = Instant::now();
    r.normalise_mix(&ffmpeg(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    let took = begun.elapsed();
    let l = r.loudness.expect("normalised");
    assert!(!first.exists(), "the first render was left behind");
    assert_eq!(hashes(r.path()), before, "the video or a separate track changed");
    assert_eq!(facts(r.path()).audio_titles, ["Mix", "Game", "Microphone"]);
    let measured = Command::new(ffmpeg())
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(r.path())
        .args(["-map", "0:a:0", "-af", "ebur128=peak=true:framelog=quiet", "-f", "null", "-"])
        .output()
        .unwrap();
    let m = crate::loudness::parse_summary(&String::from_utf8_lossy(&measured.stderr)).unwrap();
    println!("export mix {l:?}, measured {m:?}, in {took:?}");
    assert!((m.integrated_lufs + 23.0).abs() <= 1.0 && m.true_peak_dbtp <= -1.0, "{m:?}");
    // The mix is the sum of the two tracks times one gain.
    let inner = |x: Vec<f32>| x[4800..x.len() - 4800].to_vec();
    let (mix, game, mic) = (inner(samples(r.path(), 0)), inner(samples(r.path(), 1)), inner(samples(r.path(), 2)));
    let n = mix.len().min(game.len()).min(mic.len());
    let gain = 10f64.powf((l.after_lufs.unwrap() - l.before_lufs.unwrap()) / 20.0) as f32;
    let residual: Vec<f32> = (0..n).map(|i| mix[i] - gain * (game[i] + mic[i])).collect();
    let rel = rms_db(&residual) - rms_db(&mix[..n]);
    assert!(rel < -20.0, "the mix is not the tracks' sum with one gain ({rel:.1} dB)");
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_720p30_clip_keeps_its_size_and_rate() {
    let src = source(&spec(1280, 720, 30, 5.0, vec![tone("Game", 440.0, 0.2)], 1));
    let r = export(&src, &project(&src, vec![seg(1.0, 4.0, 2.0)], vec![]), cpu());
    let probed = facts(r.path());
    assert_eq!(probed.video, Some((1280, 720, probe::Fps { num: 30, den: 1 })));
    assert_eq!(frame_means(r.path()).len(), 45);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_static_zoom_crops_the_middle() {
    let src = source(&spec(1280, 720, 60, 3.0, vec![], 0));
    let r = export(&src, &project(&src, vec![seg(0.0, 2.0, 1.0)], vec![key(0.0, 2.0, 0.5, 0.5)]), cpu());
    let out = frame(r.path(), 60, "");
    let centre = frame(&src.clip.path, 60, "crop=640:360:320:180,scale=1280:720");
    let corner = frame(&src.clip.path, 60, "crop=640:360:0:0,scale=1280:720");
    let (good, bad) = (psnr(&out, &centre), psnr(&out, &corner));
    println!("static zoom PSNR: centre {good:.1} dB, corner {bad:.1} dB");
    assert!(good > 25.0 && good > bad + 8.0);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_keyframed_zoom_after_a_speed_change_interpolates_in_source_time() {
    let src = source(&spec(1280, 720, 60, 5.0, vec![], 0));
    // Source 1 s: 1x; 3 s: 3x at (0.25, 0.75). At source 2 s: 2x at (0.375, 0.625), i.e. a
    // 640x360 crop at (160, 270). Source 2 s plays at timeline 1 + 1/2 = 1.5 s (frame 90).
    let p = project(
        &src,
        vec![seg(0.0, 1.0, 1.0), seg(1.0, 4.0, 2.0)],
        vec![key(1.0, 1.0, 0.5, 0.5), key(3.0, 3.0, 0.25, 0.75)],
    );
    let r = export(&src, &p, cpu());
    let out = frame(r.path(), 90, "");
    // The same source frame zoomed statically to the view the model gives at source 2 s,
    // and at the source time a timeline-time mistake would use (1.5 s).
    let view = |t: f64| {
        let v = super::model::zoom_at(&p.zoom, t);
        format!(
            "zoompan=z='{}':x='({})*iw-iw/zoom/2':y='({})*ih-ih/zoom/2':d=1:s=1280x720:fps=60",
            v.scale, v.cx, v.cy
        )
    };
    let right = frame(&src.clip.path, 120, &view(2.0));
    let timeline = frame(&src.clip.path, 120, &view(1.5));
    let near = frame(&src.clip.path, 120, &view(2.0 + 1.0 / 60.0));
    let (good, bad, close) = (psnr(&out, &right), psnr(&out, &timeline), psnr(&out, &near));
    println!("keyframed zoom PSNR: source-time {good:.1} dB, one frame later {close:.1} dB, timeline-time {bad:.1} dB");
    assert!(good > 35.0 && good > close && good > bad + 10.0);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_clip_without_audio_exports_video_only() {
    let src = source(&spec(1280, 720, 60, 4.0, vec![], 1));
    let r = export(&src, &project(&src, vec![seg(1.0, 3.0, 1.0)], vec![]), cpu());
    assert!(facts(r.path()).audio_titles.is_empty());
    assert_eq!(frame_means(r.path()).len(), 120);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn very_short_results() {
    let src = source(&spec(1280, 720, 60, 3.0, beeping(), 1));
    let r = export(&src, &project(&src, vec![seg(1.0, 1.2, 1.0)], vec![]), cpu());
    assert_eq!(frame_means(r.path()).len(), 12);
    let r = export(&src, &project(&src, vec![seg(1.0, 1.4, 4.0)], vec![]), cpu());
    assert_eq!(frame_means(r.path()).len(), 6);
    let err = try_export(&src, &project(&src, vec![seg(1.0, 1.1, 4.0)], vec![]), cpu()).unwrap_err();
    assert!(err.to_string().contains("shorter than"), "{err}");
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn odd_sizes_become_even() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Odd").join("odd.mp4");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    run(&["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=1281x721:r=30:d=3", "-c:v", "mpeg4", "-q:v", "3", &path.to_string_lossy()]);
    let src = Source {
        clip: Clip { path, tracks: vec![], ..source_stub() },
        dir,
    };
    let r = export(&src, &project(&src, vec![seg(0.5, 2.5, 1.0)], vec![]), cpu());
    assert_eq!(facts(r.path()).video.map(|v| (v.0, v.1)), Some((1280, 720)));
}

fn source_stub() -> Clip {
    Clip {
        id: 1,
        path: PathBuf::new(),
        game_id: "folder:odd".into(),
        game_name: "Odd".into(),
        name: "odd".into(),
        created_at: 0,
        duration_ms: 3000,
        size_bytes: 0,
        thumbnail_path: None,
        tags: vec![],
        tracks: vec![],
        origin: None,
        loudness: None,
        favourite: false,
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn an_encoder_that_does_not_open_falls_back_to_the_cpu() {
    // On a machine without Intel graphics QSV fails to open; elsewhere it simply works.
    let src = source(&spec(1280, 720, 60, 3.0, beeping(), 1));
    let qsv = EncoderChoice { encoder: VideoEncoder::Qsv, ..cpu() };
    let r = export(&src, &project(&src, vec![seg(0.0, 2.0, 2.0)], vec![]), qsv);
    assert_eq!(frame_means(r.path()).len(), 60);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn cancel_stops_ffmpeg_and_removes_the_temp_file() {
    let src = source(&spec(1920, 1080, 60, 30.0, beeping(), 0));
    let p = project(&src, vec![seg(0.0, 30.0, 0.25)], vec![]);
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let folder = src.clip.path.parent().unwrap().to_path_buf();
    let result = std::thread::scope(|s| {
        let job = s.spawn(|| {
            render(
                RenderJob { ffmpeg: &ffmpeg(), clip: &src.clip, project: &p, encoder: cpu(), work_dir: &src.dir.path().join("work"), cancel: &cancel },
                &mut |_, _| {},
            )
        });
        std::thread::sleep(std::time::Duration::from_secs(2));
        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        job.join().unwrap()
    });
    assert!(started.elapsed().as_secs() < 10);
    assert_eq!(result.unwrap_err().to_string(), format!("invalid input: {CANCELLED_MESSAGE}"));
    let left: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "only the clip is left: {left:?}");
}

/// 100 short segments alternating 0.25x and 4x: source i*0.6 .. i*0.6+0.5 (on the frame
/// grid). Every whole source second inside a kept segment flashes (4 frames, so 4x shows it)
/// and beeps.
fn many_segments() -> Vec<EditSegment> {
    (0..100)
        .map(|i| {
            let start = f64::from(i) * 0.6;
            seg(start, start + 0.5, if i % 2 == 0 { 0.25 } else { 4.0 })
        })
        .collect()
}

/// Where each kept whole source second should appear on the timeline: (time, speed).
fn expected_flashes(segments: &[EditSegment]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for k in 0..60 {
        let k = f64::from(k);
        if let Some(s) = segments.iter().find(|s| s.start <= k && k < s.end) {
            out.push((super::model::source_to_timeline(segments, k), s.speed));
        }
    }
    out
}

/// Checks total length, frame count and that every flash sits where the model puts it.
fn check_many_segments(src: &Source, p: &EditProject, with_audio: bool) {
    let expected = super::model::total_length(&p.segments);
    let r = export(src, p, cpu());
    let frames = frame_means(r.path()).len();
    let want = (expected * 60.0).round() as usize;
    println!("{} segments: {frames} frames, want {want} ({expected} s)", p.segments.len());
    assert!(frames.abs_diff(want) <= 1, "{frames} frames, want {want}");
    let got: Vec<f64> = flashes(r.path()).iter().map(|&n| n as f64 / 60.0).collect();
    let want_flashes = expected_flashes(&p.segments);
    assert_eq!(got.len(), want_flashes.len(), "flashes {got:?}");
    for (g, (w, _)) in got.iter().zip(&want_flashes) {
        assert!((g - w).abs() <= 1.0 / 60.0 + 1e-6, "flash at {g}, want {w}");
    }
    if with_audio {
        let streams = facts(r.path()).audio_titles.len();
        assert_eq!(streams, 3);
        for a in 0..3 {
            let secs = samples(r.path(), a).len() as f64 / 48_000.0;
            assert!((secs - expected).abs() < 0.03, "audio {a}: {secs} s, want {expected}");
        }
        // A/V sync at the end: the last beeps against their flashes.
        let mic = samples(r.path(), 2);
        for (w, speed) in want_flashes.iter().rev().take(4) {
            let c = centre(&mic, (w - 0.01).max(0.0), 0.05 / speed + 0.04);
            let want_c = w + 0.025 / speed;
            assert!((c - want_c).abs() < 0.02, "beep centre {c}, want {want_c} ({speed}x)");
        }
    } else {
        assert!(facts(r.path()).audio_titles.is_empty());
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn many_short_segments_do_not_drift() {
    let src = source(&spec(1280, 720, 60, 60.0, vec![tone("Game", 300.0, 0.1), beep("Microphone", 1000.0, 0.5)], 4));
    let p = project(&src, many_segments(), vec![]);
    check_many_segments(&src, &p, true);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn many_short_segments_without_audio_do_not_drift() {
    let src = source(&spec(1280, 720, 60, 60.0, vec![tone("Game", 300.0, 0.1)], 4));
    let mut p = project(&src, many_segments(), vec![]);
    p.audio = vec![track(1, false, 0.0)];
    check_many_segments(&src, &p, false);
}

/// Consecutive-frame changes of a slow zoom on a still picture: (repeated frames, mean
/// change, coefficient of variation of the change).
fn zoom_steps(file: &Path) -> (usize, f64, f64) {
    let f = file.to_string_lossy();
    let raw = run(&["-v", "error", "-i", &f, "-map", "0:v:0", "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo", "-"]);
    let n = 1280 * 720;
    let frames: Vec<&[u8]> = raw.chunks_exact(n).collect();
    let d: Vec<f64> = frames
        .windows(2)
        .map(|w| w[0].iter().zip(w[1]).step_by(7).map(|(&a, &b)| f64::from(a.abs_diff(b))).sum::<f64>() / (n / 7) as f64)
        .collect();
    let mean = d.iter().sum::<f64>() / d.len() as f64;
    let var = d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / d.len() as f64;
    (d.iter().filter(|&&x| x < 0.05).count(), mean, var.sqrt() / mean)
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_slow_zoom_is_smooth() {
    // A still picture (so every change between frames is the zoom), zoomed 1 -> 1.1 over 3 s.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("Still.mp4");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let out = path.to_string_lossy().into_owned();
    run(&[
        "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=60:d=1,trim=end_frame=1,loop=299:1:0,setpts=N/60/TB",
        "-c:v", "h264_mf", "-hw_encoding", "0", "-b:v", "20000k", "-g", "60", "-pix_fmt", "nv12", &out,
    ]);
    let src = Source {
        clip: Clip {
            id: 1,
            path,
            game_id: "steam:1".into(),
            game_name: "Ember Run".into(),
            name: "Still".into(),
            created_at: 0,
            duration_ms: 5000,
            size_bytes: 0,
            thumbnail_path: None,
            tags: vec![],
            tracks: vec![],
            origin: None,
            loudness: None,
            favourite: false,
        },
        dir,
    };
    let p = project(&src, vec![seg(0.5, 3.5, 1.0)], vec![key(0.5, 1.0, 0.5, 0.5), key(3.5, 1.1, 0.4, 0.5)]);
    let r = export(&src, &p, cpu());
    let (repeats, mean, cv) = zoom_steps(r.path());
    println!("slow zoom: {repeats} repeated frames, mean change {mean:.3}, variation {cv:.2}");
    assert_eq!(repeats, 0, "the zoom stands still between steps");
    assert!(cv < 0.45, "uneven steps: variation {cv:.2}");
}

/// Export speed (x real time) at 1080p60 with NVENC and with the CPU encoder. Prints only.
#[test]
#[ignore = "benchmark: runs the bundled ffmpeg with NVENC and the CPU encoder"]
fn bench_export_speed() {
    let src = source(&spec(1920, 1080, 60, 60.0, vec![tone("Game", 300.0, 0.2), beep("Microphone", 1000.0, 0.4)], 0));
    let mut p = project(&src, vec![seg(0.0, 30.0, 1.0), seg(32.0, 60.0, 1.0)], vec![]);
    p.audio[0].gain_db = -3.0;
    for (name, enc) in [("nvenc", nvenc()), ("cpu", cpu())] {
        let started = Instant::now();
        let r = export(&src, &p, enc.clone());
        let secs = started.elapsed().as_secs_f64();
        println!("{name}: 58 s of 1080p60 in {secs:.1} s = {:.1}x real time", 58.0 / secs);
        drop(r);
        let mut z = p.clone();
        z.zoom = vec![key(0.0, 1.0, 0.5, 0.5), key(60.0, 2.0, 0.3, 0.4)];
        let started = Instant::now();
        let _r = export(&src, &z, enc);
        let secs = started.elapsed().as_secs_f64();
        println!("{name} with zoom: {secs:.1} s = {:.1}x real time", 58.0 / secs);
    }
}

// ---- cancelling by ticket (the editor's export, as the app runs it) ----

/// Files left beside the source clip.
fn left_beside(src: &Source) -> Vec<std::ffi::OsString> {
    let folder = src.clip.path.parent().unwrap();
    std::fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name()).collect()
}

fn slow_project(src: &Source) -> EditProject {
    project(src, vec![seg(0.0, 30.0, 0.25)], vec![])
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_cancel_during_the_render_stops_that_export() {
    let src = source(&spec(1920, 1080, 60, 30.0, beeping(), 0));
    let data = tempfile::tempdir().unwrap();
    let editor = super::Editor::new(data.path());
    let p = slow_project(&src);
    let started = Instant::now();
    let result = std::thread::scope(|s| {
        let job = s.spawn(|| editor.export(11, &ffmpeg(), &src.clip, &p, cpu(), &|_| {}, |_| unreachable!()));
        std::thread::sleep(std::time::Duration::from_secs(2));
        editor.cancel_export(11);
        job.join().unwrap()
    });
    assert!(started.elapsed().as_secs() < 10);
    assert_eq!(result.unwrap_err().message(), CANCELLED_MESSAGE);
    assert_eq!(left_beside(&src).len(), 1, "only the clip is left");
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_cancel_for_an_old_ticket_does_not_stop_the_running_export() {
    let src = source(&spec(1280, 720, 60, 3.0, beeping(), 1));
    let data = tempfile::tempdir().unwrap();
    let editor = super::Editor::new(data.path());
    let p = project(&src, vec![seg(0.0, 2.0, 1.0)], vec![]);
    let stale = AtomicBool::new(true);
    let result = std::thread::scope(|s| {
        // The previous export's cancel keeps arriving while export 21 runs.
        s.spawn(|| {
            while stale.load(std::sync::atomic::Ordering::SeqCst) {
                editor.cancel_export(20);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let r = editor.export(21, &ffmpeg(), &src.clip, &p, cpu(), &|_| {}, |rendered| {
            Ok(Clip { duration_ms: rendered.duration_ms, ..rendered.original.clone() })
        });
        stale.store(false, std::sync::atomic::Ordering::SeqCst);
        r
    });
    assert_eq!(result.unwrap().duration_ms, 2000);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_cancel_just_before_finishing_still_stops_a_replace() {
    // The render is verified; the cancel arrives while finishing has not yet touched the
    // library (as while the thumbnail is made or a folder move is waited for).
    let src = source(&spec(1280, 720, 60, 3.0, beeping(), 1));
    let data = tempfile::tempdir().unwrap();
    let editor = super::Editor::new(data.path());
    let library = crate::library::Library::open_in_memory().unwrap();
    let p = project(&src, vec![seg(0.0, 2.0, 1.0)], vec![]);
    let thumbs = data.path().join("thumbs");
    let err = editor
        .export(31, &ffmpeg(), &src.clip, &p, cpu(), &|_| {}, |rendered| {
            editor.cancel_export(31);
            let context = super::export::FinishContext {
                library: &library,
                ffmpeg: &ffmpeg(),
                thumbs_dir: &thumbs,
                recycle: &|_| panic!("must not recycle"),
                cancelled: &|| editor.cancel_requested(),
            };
            super::export::finish(rendered, &src.clip.name, true, &context)
        })
        .unwrap_err();
    assert_eq!(err.message(), CANCELLED_MESSAGE);
    assert_eq!(left_beside(&src).len(), 1, "only the original is left");
    assert!(library.list_clips().unwrap().is_empty());
}
