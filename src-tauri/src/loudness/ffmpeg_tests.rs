//! Normalisation with the bundled FFmpeg on synthetic clips (`#[ignore]`: run with
//! `cargo test --lib loudness::ffmpeg_tests -- --ignored --nocapture`). Each result is
//! measured again with `ebur128` and checked against the design: about −23 LUFS, true peak
//! at most −1 dBTP, the video and the separate tracks bit-identical to the input (per-stream
//! MD5 of the packets), the titles, the length and the timing of the sound kept, the index
//! at the front of the file.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use super::job::{self, FfmpegJobTools, Outcome, Request};
use super::*;
use crate::editor::samples::{self, beep, tone, SampleClip};
use crate::library::{Library, NewClip};
use crate::types::{Clip, ClipTrack};

fn ffmpeg() -> PathBuf {
    samples::ffmpeg()
}

fn tools() -> FfmpegTools<'static> {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FfmpegTools { ffmpeg: PATH.get_or_init(ffmpeg), background: true }
}

/// `ebur128` of audio stream `a:<stream>`.
fn loudness_of(file: &Path, stream: usize) -> Measured {
    let out = Command::new(ffmpeg())
        .args(["-hide_banner", "-nostdin", "-nostats", "-i"])
        .arg(file)
        .args(["-map", &format!("0:a:{stream}"), "-af", "ebur128=peak=true:framelog=quiet", "-f", "null", "-"])
        .output()
        .unwrap();
    parse_summary(&String::from_utf8_lossy(&out.stderr)).expect("measured")
}

/// MD5 of the packets of each of `maps` (e.g. `0:v:0`), in order.
fn stream_hashes(file: &Path, maps: &[String]) -> Vec<String> {
    let mut cmd = Command::new(ffmpeg());
    cmd.args(["-hide_banner", "-v", "error", "-i"]).arg(file);
    for m in maps {
        cmd.args(["-map", m]);
    }
    let out = cmd.args(["-c", "copy", "-f", "streamhash", "-hash", "md5", "-"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn probe(file: &Path) -> crate::editor::probe::Probed {
    crate::editor::probe::probe(&ffmpeg(), file).unwrap()
}

/// Where the clip's beeps start, from `silencedetect` on audio stream `a:<stream>` (seconds).
fn onsets(file: &Path, stream: usize) -> Vec<f64> {
    let out = Command::new(ffmpeg())
        .args(["-hide_banner", "-nostdin", "-nostats", "-i"])
        .arg(file)
        .args(["-map", &format!("0:a:{stream}"), "-af", "silencedetect=n=-45dB:d=0.3", "-f", "null", "-"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|l| l.split("silence_end: ").nth(1)?.split_whitespace().next()?.parse().ok())
        .collect()
}

/// Whether the index (`moov`) comes before the media (`mdat`): `+faststart`.
fn fast_start(file: &Path) -> bool {
    let bytes = std::fs::read(file).unwrap();
    let find = |tag: &[u8]| bytes.windows(4).position(|w| w == tag);
    matches!((find(b"moov"), find(b"mdat")), (Some(m), Some(d)) if m < d)
}

/// A clip as the recorder writes it (mix of all tracks, then the tracks), small and short.
fn clip_spec(seconds: f64, tracks: Vec<samples::SampleTrack>) -> SampleClip {
    samples::spec(320, 180, 30, seconds, tracks, 0)
}

/// Writes a clip whose source tracks are the lavfi expressions `waves` (stereo, both
/// channels alike), laid out as the recorder writes them; `mix` lists the 1-based tracks in
/// the mix (the others are recorded but not mixed, as after a switch was turned off).
fn custom_clip(out: &Path, seconds: f64, waves: &[(&str, &str)], mix: &[usize]) {
    let mut args: Vec<String> = ["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i"].map(String::from).to_vec();
    args.push(format!("testsrc2=s=320x180:r=30:d={seconds}"));
    for (_, wave) in waves {
        args.extend(["-f", "lavfi", "-i"].map(String::from));
        args.push(format!("aevalsrc='{wave}|{wave}':s=48000:c=stereo:d={seconds}"));
    }
    let mut graph: Vec<String> = Vec::new();
    for i in 1..=waves.len() {
        graph.push(format!("[{i}:a]asplit=2[m{i}][s{i}]"));
    }
    let used: String = mix.iter().map(|i| format!("[m{i}]")).collect();
    for i in (1..=waves.len()).filter(|i| !mix.contains(i)) {
        graph.push(format!("[m{i}]anullsink"));
    }
    graph.push(if mix.len() == 1 {
        format!("{used}anull[mix]")
    } else {
        format!("{used}amix=inputs={}:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]", mix.len())
    });
    args.push("-filter_complex".into());
    args.push(graph.join(";"));
    args.extend(["-map", "0:v", "-pix_fmt", "nv12"].map(String::from));
    args.extend(crate::recorder::command::codec_args(&crate::types::VideoEncoder::Cpu, 30, 1000, 28, crate::encoder::RateControl::Constant));
    args.extend(["-map", "[mix]"].map(String::from));
    for i in 1..=waves.len() {
        args.push("-map".into());
        args.push(format!("[s{i}]"));
    }
    args.extend(["-c:a", "aac", "-b:a", "160k", "-b:a:0", "192k", "-metadata:s:a:0", "handler_name=Mix", "-disposition:a:0", "default"].map(String::from));
    for (i, (label, _)) in waves.iter().enumerate() {
        args.push(format!("-metadata:s:a:{}", i + 1));
        args.push(format!("handler_name={label}"));
    }
    args.extend(["-movflags", "+faststart"].map(String::from));
    args.push(out.to_string_lossy().into_owned());
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let result = Command::new(ffmpeg()).args(&args).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

/// A clip as another app writes it: video and one audio track titled "All Audio".
fn single_track_clip(out: &Path, seconds: f64, amplitude: f64) {
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let wave = format!("{amplitude}*sin(2*PI*330*t)");
    let mut args: Vec<String> = ["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i"].map(String::from).to_vec();
    args.push(format!("testsrc2=s=320x180:r=30:d={seconds}"));
    args.extend(["-f", "lavfi", "-i"].map(String::from));
    args.push(format!("aevalsrc='{wave}|{wave}':s=48000:c=stereo:d={seconds}"));
    args.extend(["-map", "0:v", "-map", "1:a", "-pix_fmt", "nv12"].map(String::from));
    args.extend(crate::recorder::command::codec_args(&crate::types::VideoEncoder::Cpu, 30, 1000, 28, crate::encoder::RateControl::Constant));
    args.extend(["-c:a", "aac", "-b:a", "192k", "-metadata:s:a:0", "handler_name=All Audio", "-metadata", "comment=from another app", "-movflags", "+faststart"].map(String::from));
    args.push(out.to_string_lossy().into_owned());
    let result = Command::new(ffmpeg()).args(&args).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

// ---- the job on a real library ----

struct TestHost {
    library: Library,
    gate: Mutex<()>,
    /// FFmpeg at low priority (as while a game is recorded).
    background: bool,
}

impl job::Host for TestHost {
    fn library(&self) -> &Library {
        &self.library
    }
    fn busy(&self, _clip: &Clip, _released: bool) -> Option<String> {
        None
    }
    fn setting_on(&self) -> bool {
        true
    }
    fn free_space(&self, dir: &Path) -> Option<u64> {
        crate::ffmpeg::store::free_space(dir)
    }
    fn tools(&self) -> Result<Box<dyn job::JobTools + '_>> {
        Ok(Box::new(Timed(FfmpegJobTools { tools: FfmpegTools { background: self.background, ..tools() } })))
    }
    fn gate(&self) -> Option<MutexGuard<'_, ()>> {
        self.gate.lock().ok()
    }
}

/// Adds `path` to a fresh library with `tracks` (1-based in-mix flags as given).
fn host_with(path: &Path, tracks: &[(&str, bool)]) -> (TestHost, Clip) {
    let library = Library::open_in_memory().unwrap();
    let clip = library
        .add_clip(NewClip {
            path: path.to_path_buf(),
            game_id: "steam:1".into(),
            game_name: "Ember Run".into(),
            name: "clip".into(),
            created_at: 1_765_700_000,
            duration_ms: 1,
            size_bytes: 1,
            thumbnail_path: None,
            tracks: tracks
                .iter()
                .zip(1u32..)
                .map(|((label, in_mix), index)| ClipTrack { index, label: label.to_string(), in_mix: *in_mix })
                .collect(),
        })
        .unwrap();
    (TestHost { library, gate: Mutex::new(()), background: true }, clip)
}

/// Runs the job and checks the result against the input (kept as `<clip>.orig.mp4`).
fn normalise(host: &TestHost, clip: &Clip) -> (Clip, PathBuf, f64) {
    let orig = clip.path.with_extension("orig.mp4");
    std::fs::copy(&clip.path, &orig).unwrap();
    let begun = Instant::now();
    let outcome = job::run(host, &Request { clip_id: clip.id, asked: false, released: false }, None, &AtomicBool::new(false));
    let took = begun.elapsed().as_secs_f64();
    let Outcome::Done(done) = outcome else { panic!("{outcome:?}") };
    (done, orig, took)
}

/// The design's checks on a written result: video and source tracks identical, titles,
/// length and start kept, index at the front.
fn assert_only_the_mix_changed(orig: &Path, out: &Path, tracks: usize) {
    let mut maps = vec!["0:v:0".to_string()];
    maps.extend((1..=tracks).map(|t| format!("0:a:{t}")));
    assert_eq!(stream_hashes(orig, &maps), stream_hashes(out, &maps), "video or a source track changed");
    assert_ne!(stream_hashes(orig, &["0:a:0".into()]), stream_hashes(out, &["0:a:0".into()]), "the mix did not change");
    let (a, b) = (probe(orig), probe(out));
    assert_eq!(a.audio_titles, b.audio_titles);
    assert!((a.duration_s - b.duration_s).abs() < 0.05, "{} vs {}", a.duration_s, b.duration_s);
    assert!(fast_start(out), "the index is not at the front");
}

fn assert_on_target(m: Measured) {
    assert!((m.integrated_lufs - TARGET_LUFS).abs() <= 1.0, "{m:?}");
    assert!(m.true_peak_dbtp <= CEILING_DBTP, "{m:?}");
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_quiet_multi_track_clip_reaches_the_target_and_only_its_mix_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("quiet.mp4");
    // Game a quiet tone, microphone beeps (in sync with whole seconds), voice chat not mixed.
    samples::make_clip(
        &path,
        &clip_spec(12.0, vec![tone("Game", 440.0, 0.02), beep("Microphone", 1000.0, 0.05), tone("Voice chat", 660.0, 0.3)]),
    );
    // As after turning Voice chat off: the mix is Game + Microphone (written by the remix).
    crate::recorder::remix_clip(&ffmpeg(), &path, &["Game".into(), "Microphone".into(), "Voice chat".into()], &[1, 2], false).unwrap();
    let (host, clip) = host_with(&path, &[("Game", true), ("Microphone", true), ("Voice chat", false)]);
    let before = loudness_of(&path, 0);
    let created = std::fs::metadata(&path).unwrap().created().unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let (done, orig, took) = normalise(&host, &clip);
    let after = loudness_of(&path, 0);
    println!("quiet multi-track: {before:?} -> {after:?} in {took:.2} s; stored {:?}", done.loudness);
    assert_on_target(after);
    assert_only_the_mix_changed(&orig, &path, 3);
    // The library: normalised with both values; its time and length kept; the file's
    // creation time kept, its modified time new.
    let l = done.loudness.unwrap();
    assert!((l.before_lufs.unwrap() - before.integrated_lufs).abs() <= 0.2, "{l:?} vs {before:?}");
    assert!((l.after_lufs.unwrap() - after.integrated_lufs).abs() <= 0.2, "{l:?} vs {after:?}");
    assert_eq!((done.created_at, done.duration_ms), (clip.created_at, clip.duration_ms));
    assert_eq!(done.size_bytes, std::fs::metadata(&path).unwrap().len() as i64);
    assert_eq!(std::fs::metadata(&path).unwrap().created().unwrap(), created);
    assert!(std::fs::metadata(&path).unwrap().modified().unwrap() > modified);
    // Only the clip and the copy are left in the folder.
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn the_normalised_mix_stays_in_sync_with_the_video_and_its_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("sync.mp4");
    // Beeps at every whole second (a white frame with each) are the mix; Game is not mixed.
    let mut spec = clip_spec(10.0, vec![beep("Microphone", 1000.0, 0.05), tone("Game", 440.0, 0.3)]);
    spec.flashes = 1;
    samples::make_clip(&path, &spec);
    crate::recorder::remix_clip(&ffmpeg(), &path, &["Microphone".into(), "Game".into()], &[1], false).unwrap();
    let (host, clip) = host_with(&path, &[("Microphone", true), ("Game", false)]);
    let (_, orig, _) = normalise(&host, &clip);
    assert_on_target(loudness_of(&path, 0));
    let (track, mix_before, mix_after) = (onsets(&orig, 1), onsets(&orig, 0), onsets(&path, 0));
    println!("beep onsets: track {track:?}\n  mix before {mix_before:?}\n  mix after  {mix_after:?}");
    assert!(track.len() >= 8 && track.len() == mix_after.len(), "{track:?} vs {mix_after:?}");
    for ((t, b), a) in track.iter().zip(&mix_before).zip(&mix_after) {
        assert!((t - a).abs() < 0.005 && (b - a).abs() < 0.005, "a beep moved: track {t}, mix {b} -> {a}");
    }
    assert_only_the_mix_changed(&orig, &path, 2);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_loud_clip_is_turned_down_to_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("loud.mp4");
    samples::make_clip(&path, &clip_spec(10.0, vec![tone("Game", 1000.0, 0.7), tone("Microphone", 300.0, 0.3)]));
    let (host, clip) = host_with(&path, &[("Game", true), ("Microphone", true)]);
    let before = loudness_of(&path, 0);
    let (done, orig, took) = normalise(&host, &clip);
    let after = loudness_of(&path, 0);
    println!("loud: {before:?} -> {after:?} in {took:.2} s; stored {:?}", done.loudness);
    assert!(before.integrated_lufs > -10.0);
    assert_on_target(after);
    assert_only_the_mix_changed(&orig, &path, 2);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn near_silence_and_a_clip_on_target_are_left_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    for (name, amplitude) in [("silent.mp4", 0.0005), ("on-target.mp4", 0.0765)] {
        let path = dir.path().join("Ember Run").join(name);
        samples::make_clip(&path, &clip_spec(8.0, vec![tone("Game", 440.0, amplitude)]));
        let (host, clip) = host_with(&path, &[("Game", true)]);
        let (done, orig, took) = normalise(&host, &clip);
        let l = done.loudness.unwrap();
        println!("{name}: stored {l:?} in {took:.2} s");
        assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&orig).unwrap(), "{name} was rewritten");
        assert_eq!(l.before_lufs, l.after_lufs);
        if name == "silent.mp4" {
            assert!(l.before_lufs.unwrap() < SILENCE_LUFS, "{l:?}");
        } else {
            assert!((l.before_lufs.unwrap() - TARGET_LUFS).abs() <= TOLERANCE_LU, "{l:?}");
        }
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_clipping_prone_clip_is_limited_under_the_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("peaky.mp4");
    // Quiet noise with short loud clicks: the gain to the target would push the clicks over
    // full scale.
    let wave = "0.03*(random(0)-0.5)+0.6*sin(2*PI*3000*t)*lt(mod(t,2),0.004)";
    custom_clip(&path, 12.0, &[("Game", wave)], &[1]);
    let (host, clip) = host_with(&path, &[("Game", true)]);
    let before = loudness_of(&path, 0);
    assert!(matches!(plan(before), Plan::Apply { limiter: true, .. }), "{before:?} {:?}", plan(before));
    let (done, orig, took) = normalise(&host, &clip);
    let after = loudness_of(&path, 0);
    println!("clipping-prone: {before:?} -> {after:?} in {took:.2} s; stored {:?}", done.loudness);
    assert!(after.true_peak_dbtp <= CEILING_DBTP, "{after:?}");
    // The limiter takes the clicks down, so the loudness may end a little under the target.
    assert!(after.integrated_lufs > before.integrated_lufs && after.integrated_lufs <= TARGET_LUFS + 1.0, "{after:?}");
    assert_only_the_mix_changed(&orig, &path, 1);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn an_imported_single_track_clip_has_its_track_normalised_and_keeps_its_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("imported.mp4");
    single_track_clip(&path, 10.0, 0.02);
    let (host, clip) = host_with(&path, &[]);
    let before = loudness_of(&path, 0);
    let (done, orig, took) = normalise(&host, &clip);
    let after = loudness_of(&path, 0);
    println!("single track: {before:?} -> {after:?} in {took:.2} s; stored {:?}", done.loudness);
    assert_on_target(after);
    assert_eq!(stream_hashes(&orig, &["0:v:0".into()]), stream_hashes(&path, &["0:v:0".into()]));
    assert_eq!(probe(&path).audio_titles, ["All Audio"]);
    let tags = Command::new(ffmpeg()).args(["-hide_banner", "-i"]).arg(&path).output().unwrap();
    assert!(String::from_utf8_lossy(&tags.stderr).contains("from another app"), "the file's own metadata was lost");
    assert!(fast_start(&path));
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_remix_with_normalisation_writes_the_new_mix_at_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("remix.mp4");
    samples::make_clip(&path, &clip_spec(8.0, vec![tone("Game", 440.0, 0.02), tone("Microphone", 880.0, 0.5)]));
    let orig = path.with_extension("orig.mp4");
    std::fs::copy(&path, &orig).unwrap();
    let labels = ["Game".to_string(), "Microphone".to_string()];
    let l = crate::recorder::remix_clip(&ffmpeg(), &path, &labels, &[1], true).unwrap().unwrap();
    let after = loudness_of(&path, 0);
    println!("remix (Game only): stored {l:?}, measured {after:?}");
    assert_on_target(after);
    assert!((l.after_lufs.unwrap() - after.integrated_lufs).abs() <= 0.2);
    assert_only_the_mix_changed(&orig, &path, 2);
    // Off: the mix as recorded (Game alone stays at its own level).
    crate::recorder::remix_clip(&ffmpeg(), &path, &labels, &[1], false).unwrap();
    assert!(loudness_of(&path, 0).integrated_lufs < -30.0);
}

/// The 120 s 1080p60 three-track clip of the cost tests, fresh in `dir`. Made once in
/// `OVERWORLD_LONG_CLIP` (a file path, kept between runs) and copied when that is set.
fn long_clip(dir: &Path) -> PathBuf {
    let make = |path: &Path| {
        let spec = samples::spec(
            1920,
            1080,
            60,
            120.0,
            vec![tone("Game", 220.0, 0.03), beep("Microphone", 1000.0, 0.1), tone("discord.exe", 660.0, 0.02)],
            0,
        );
        samples::make_clip(path, &spec);
    };
    let path = dir.join("Ember Run").join("long.mp4");
    match std::env::var_os("OVERWORLD_LONG_CLIP").map(PathBuf::from) {
        Some(kept) => {
            if !kept.exists() {
                make(&kept);
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(&kept, &path).unwrap();
        }
        None => make(&path),
    }
    path
}

/// Where a job's time goes on the 120 s clip, one FFmpeg run at a time (each output written
/// fresh beside the clip), at background and at normal priority.
#[test]
#[ignore = "runs the bundled ffmpeg (slow; ~1 min to make the clip unless OVERWORLD_LONG_CLIP is kept)"]
fn where_a_two_minute_job_spends_its_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = long_clip(dir.path());
    let out = path.with_extension("phase.mp4");
    let source = MixSource::Tracks { count: 3, mix: vec![1, 2, 3] };
    let post = Plan::Apply { gain_db: 5.0, limiter: false }.filter();
    let cancel = AtomicBool::new(false);
    let time = |background: bool, args: &[String]| {
        let begun = Instant::now();
        let run = child::run_cancellable(&ffmpeg(), args, background, RUN_TIMEOUT, &cancel).unwrap().unwrap();
        assert!(run.status.success(), "{}", run.stderr);
        begun.elapsed().as_secs_f64()
    };
    let begun = Instant::now();
    let _ = probe(&path);
    println!("{:<44} {:>6.2} s", "probe", begun.elapsed().as_secs_f64());
    let with_faststart = source.write_args(&path, &out, &post);
    let at_end: Vec<String> = with_faststart.iter().filter(|a| *a != "-movflags" && *a != "+faststart").cloned().collect();
    let room = index_room(&path).expect("the clip's index");
    let reserved = with_index_room(with_faststart.clone(), room);
    // Each step three times, interleaved (the disk's other work varies); the best and the worst.
    for background in [true, false] {
        let p = if background { "low priority" } else { "normal priority" };
        let steps: [(&str, &[String]); 5] = [
            ("measure the mix", &source.measure_args(&path)),
            ("write, +faststart", &with_faststart),
            ("write, index at the end", &at_end),
            ("write, index in reserved room", &reserved),
            ("measure the written mix", &output_measure_args(&out)),
        ];
        let mut times = vec![Vec::new(); steps.len()];
        for _ in 0..3 {
            for (i, (_, args)) in steps.iter().enumerate() {
                times[i].push(time(background, args));
            }
        }
        for ((label, _), t) in steps.iter().zip(&times) {
            let best = t.iter().cloned().fold(f64::MAX, f64::min);
            let worst = t.iter().cloned().fold(0.0, f64::max);
            println!("{:<44} {best:>6.2} .. {worst:>6.2} s", format!("{label} ({p})"));
        }
    }
    let begun = Instant::now();
    let _ = probe(&out);
    println!("{:<44} {:>6.2} s", "probe the written file", begun.elapsed().as_secs_f64());
    let begun = Instant::now();
    layout::check(&out).unwrap();
    println!("{:<44} {:>6.3} s", "check the layout", begun.elapsed().as_secs_f64());
    for background in [true, false] {
        let begun = Instant::now();
        check_media_ends(&FfmpegTools { ffmpeg: &ffmpeg(), background }, &path, &out, &source, 120.0, &cancel).unwrap();
        let p = if background { "low priority" } else { "normal priority" };
        println!("{:<44} {:>6.2} s", format!("compare both ends, 4 runs ({p})"), begun.elapsed().as_secs_f64());
    }
    let begun = Instant::now();
    crate::trim::replace_file(&out, &path.with_extension("swap.mp4")).unwrap();
    println!("{:<44} {:>6.2} s", "flush and rename", begun.elapsed().as_secs_f64());
    let _ = std::fs::remove_file(path.with_extension("swap.mp4"));
}

/// The cost measured for the report: a 120 s 1080p60 clip with three tracks, just written (as
/// after a save), at low priority (while a game is recorded) and at normal priority.
#[test]
#[ignore = "runs the bundled ffmpeg (slow; ~1 min to make the clip unless OVERWORLD_LONG_CLIP is kept)"]
fn a_two_minute_clip_takes_about_this_long() {
    for background in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = long_clip(dir.path());
        let (mut host, clip) = host_with(&path, &[("Game", true), ("Microphone", true), ("discord.exe", true)]);
        host.background = background;
        let size = std::fs::metadata(&path).unwrap().len();
        println!("{} priority:", if background { "low" } else { "normal" });
        let (done, orig, took) = normalise(&host, &clip);
        let after = loudness_of(&path, 0);
        println!("120 s 1080p60, 3 tracks, {} MB: {:?} in {took:.2} s", size / 1_000_000, done.loudness);
        assert_on_target(after);
        assert!((done.loudness.unwrap().after_lufs.unwrap() - after.integrated_lufs).abs() <= 0.2, "stored {:?}, measured {after:?}", done.loudness);
        assert_only_the_mix_changed(&orig, &path, 3);
    }
}

// ---- N1: the index room, the layout check and the check of the media's ends ----

/// The top-level boxes of `file` (type and size), for the report.
fn box_list(file: &Path) -> String {
    let bytes = std::fs::read(file).unwrap();
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos + 8 <= bytes.len() {
        let mut size = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as u64;
        if size == 1 {
            size = u64::from_be_bytes(bytes[pos + 8..pos + 16].try_into().unwrap());
        }
        out.push(format!("{} {size}", String::from_utf8_lossy(&bytes[pos + 4..pos + 8])));
        if size < 8 {
            break;
        }
        pos += size as usize;
    }
    format!("[{}] (file {} bytes)", out.join(", "), bytes.len())
}

/// Records every run (and passes it on).
struct Recorded<T>(T, std::cell::RefCell<Vec<String>>);

impl<T: Tools> Tools for Recorded<T> {
    fn probe(&self, file: &Path) -> Result<crate::editor::probe::Probed> {
        self.0.probe(file)
    }
    fn run(&self, args: &[String], cancel: &AtomicBool) -> Result<crate::recorder::child::RunOutput> {
        self.1.borrow_mut().push(args.join(" "));
        self.0.run(args, cancel)
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn the_bundled_ffmpeg_fails_a_too_small_index_room_and_the_fallback_is_valid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("room.mp4");
    samples::make_clip(&path, &clip_spec(20.0, vec![tone("Game", 440.0, 0.02), tone("Microphone", 880.0, 0.05)]));
    let source = MixSource::Tracks { count: 2, mix: vec![1, 2] };
    let post = Plan::Apply { gain_db: 6.0, limiter: false }.filter();
    // What the bundled FFmpeg does with a room far too small for the index.
    let damaged = dir.path().join("Ember Run").join("damaged.mp4");
    let args = with_index_room(source.write_args(&path, &damaged, &post), 2000);
    let run = Command::new(ffmpeg()).args(&args).output().unwrap();
    let stderr = String::from_utf8_lossy(&run.stderr);
    println!("bundled FFmpeg, -moov_size 2000: exit status {:?}\n{}", run.status.code(), stderr.trim());
    println!("its file: {}", box_list(&damaged));
    assert!(!run.status.success(), "n9.1 reports the failure in its exit status");
    assert!(stderr.contains(INDEX_ROOM_TOO_SMALL));
    let refused = layout::check(&damaged).unwrap_err();
    println!("the layout check: {refused}");
    let maps = source.copied_streams();
    let hash = |f: &Path| {
        let out = Command::new(ffmpeg()).args(ends_args(f, &maps, None)).output().unwrap();
        hash_lines(&String::from_utf8_lossy(&out.stderr))
    };
    assert_ne!(hash(&path), hash(&damaged), "the damaged file's first packets are the original's");
    // The job's write with that room: written again with +faststart, and the result is valid.
    let out = dir.path().join("Ember Run").join("fallback.mp4");
    let tools = Recorded(tools(), Default::default());
    let cancel = AtomicBool::new(false);
    write_in_room(&tools, source.write_args(&path, &out, &post), Some(2000), &cancel).unwrap();
    let runs = tools.1.borrow().clone();
    assert_eq!(runs.len(), 2, "{runs:#?}");
    assert!(runs[0].contains("-moov_size 2000") && runs[1].contains("-movflags +faststart"), "{runs:#?}");
    println!("fallback file: {}", box_list(&out));
    layout::check(&out).unwrap();
    check_media_ends(&tools, &path, &out, &source, probe(&path).duration_s, &cancel).unwrap();
    assert_only_the_mix_changed(&path, &out, 2);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_result_whose_media_start_was_overwritten_is_caught() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("start.mp4");
    samples::make_clip(&path, &clip_spec(12.0, vec![tone("Game", 440.0, 0.02), beep("Microphone", 1000.0, 0.05)]));
    let probed = probe(&path);
    let source = MixSource::Tracks { count: 2, mix: vec![1, 2] };
    let out = dir.path().join("Ember Run").join("out.mp4");
    let cancel = AtomicBool::new(false);
    let done = transform(&tools(), &path, &probed, &out, &source, true, &cancel, &mut |_| {}).unwrap();
    assert!(done.written);
    println!("written: {}", box_list(&out));
    // Overwrite the first 4 KiB of the media (as an index that ran over its room does), keeping
    // every box header: the layout and the index still check out, the start does not.
    let written = std::fs::read(&out).unwrap();
    check_media_ends(&tools(), &path, &out, &source, probed.duration_s, &cancel).unwrap();
    let mut bytes = written.clone();
    let mdat = bytes.windows(4).position(|w| w == b"mdat").unwrap() + 4;
    for b in &mut bytes[mdat..mdat + 4096] {
        *b = 0xA5;
    }
    std::fs::write(&out, &bytes).unwrap();
    layout::check(&out).unwrap();
    check_written(&probe(&out), &probed).unwrap();
    let e = check_media_ends(&tools(), &path, &out, &source, probed.duration_s, &cancel).unwrap_err();
    println!("refused: {e}");
    assert!(e.message().contains("the start of its video or tracks differs"), "{e}");
    // Likewise its last bytes (the end of the media).
    let mut bytes = written;
    let len = bytes.len();
    for b in &mut bytes[len - 4096..] {
        *b = 0x5A;
    }
    std::fs::write(&out, &bytes).unwrap();
    let e = check_media_ends(&tools(), &path, &out, &source, probed.duration_s, &cancel).unwrap_err();
    println!("refused: {e}");
    assert!(e.message().contains("the end of its video or tracks differs"), "{e}");
}

/// `src` copied to `dst` with every stream's timestamps moved by `offset_s` (as a file from
/// another muxer whose container start time is not 0).
fn with_start_offset(src: &Path, dst: &Path, offset_s: f64) {
    let run = Command::new(ffmpeg())
        .args(["-hide_banner", "-v", "error", "-y", "-i"])
        .arg(src)
        .args(["-map", "0", "-c", "copy", "-output_ts_offset", &format!("{offset_s}")])
        .arg(dst)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

/// The container start time `ffmpeg -i` reports for `file`.
fn start_time(file: &Path) -> f64 {
    let out = Command::new(ffmpeg()).args(["-hide_banner", "-i"]).arg(file).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let at = text.find(", start: ").expect("a start time") + ", start: ".len();
    text[at..].split(',').next().unwrap().trim().parse().unwrap()
}

/// Files whose container start time is not 0 (shifted by more than a GOP of 1 s, so an
/// absolute seek in the original and the result would land on different key frames): a clip
/// laid out as the recorder writes it and a single-track clip as another app writes it. A good
/// result passes the check of its ends; one with a damaged end still fails it.
#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_clip_whose_start_time_is_not_zero_is_compared_from_its_own_start() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Ember Run");
    let recorded = folder.join("recorded.mp4");
    custom_clip(&recorded, 12.0, &[("Game", "0.02*sin(2*PI*440*t)"), ("Microphone", "0.05*sin(2*PI*880*t)")], &[1, 2]);
    let imported = folder.join("imported.mp4");
    single_track_clip(&imported, 12.0, 0.02);
    let tracks = |labels: &[&str]| -> Vec<ClipTrack> {
        labels.iter().zip(1u32..).map(|(l, index)| ClipTrack { index, label: l.to_string(), in_mix: true }).collect()
    };
    for (name, made, labels) in [("recorded", &recorded, vec!["Game", "Microphone"]), ("imported", &imported, vec![])] {
        let path = folder.join(format!("{name}.shifted.mp4"));
        with_start_offset(made, &path, 2.5);
        let start = start_time(&path);
        assert!(start > 2.0, "{name}: start {start}");
        let probed = probe(&path);
        let source = MixSource::of(&tracks(&labels), &probed).expect("it has sound");
        let out = folder.join(format!("{name}.out.mp4"));
        let cancel = AtomicBool::new(false);
        let done = transform(&tools(), &path, &probed, &out, &source, true, &cancel, &mut |_| {})
            .unwrap_or_else(|e| panic!("{name} (start {start} s): {e}"));
        assert!(done.written);
        println!("{name}: start {start} s -> {} s; normalised {:?}", start_time(&out), done.loudness());
        check_media_ends(&tools(), &path, &out, &source, probed.duration_s, &cancel).unwrap();
        // Its last bytes (the end of the media) damaged: refused.
        let mut bytes = std::fs::read(&out).unwrap();
        let len = bytes.len();
        for b in &mut bytes[len - 4096..] {
            *b = 0x5A;
        }
        std::fs::write(&out, &bytes).unwrap();
        let e = check_media_ends(&tools(), &path, &out, &source, probed.duration_s, &cancel).unwrap_err();
        println!("{name}, damaged end: {e}");
        assert!(e.message().contains("the end of its video or tracks differs"), "{e}");
    }
    // Through the job, as an import is normalised in the library.
    let path = folder.join("imported.shifted.mp4");
    with_start_offset(&imported, &path, 2.5);
    let (host, clip) = host_with(&path, &[]);
    let (_, orig, _) = normalise(&host, &clip);
    assert_on_target(loudness_of(&path, 0));
    assert_eq!(stream_hashes(&orig, &["0:v:0".into()]), stream_hashes(&path, &["0:v:0".into()]));
}

/// A 10-minute clip (320×180, three tracks): the index room sized from the original's index
/// holds the rewrite's index (one write, no fallback); the cost of the check of the ends.
#[test]
#[ignore = "runs the bundled ffmpeg (slow; about a minute to make the clip)"]
fn a_ten_minute_clip_keeps_its_index_in_the_reserved_room() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ember Run").join("ten.mp4");
    let begun = Instant::now();
    samples::make_clip(
        &path,
        &samples::spec(320, 180, 30, 600.0, vec![tone("Game", 220.0, 0.03), beep("Microphone", 1000.0, 0.1), tone("discord.exe", 660.0, 0.02)], 0),
    );
    println!("made the 600 s clip in {:.1} s: {}", begun.elapsed().as_secs_f64(), box_list(&path));
    let probed = probe(&path);
    let source = MixSource::Tracks { count: 3, mix: vec![1, 2, 3] };
    let out = dir.path().join("Ember Run").join("ten.out.mp4");
    let tools = Recorded(tools(), Default::default());
    let cancel = AtomicBool::new(false);
    let begun = Instant::now();
    let done = transform(&tools, &path, &probed, &out, &source, true, &cancel, &mut |_| {}).unwrap();
    println!("normalised in {:.2} s: {:?}", begun.elapsed().as_secs_f64(), done.loudness());
    let runs = tools.1.borrow().clone();
    let writes: Vec<&String> = runs.iter().filter(|r| !r.contains("ebur128") && !r.contains("streamhash")).collect();
    println!(
        "index: original {} bytes, room {} bytes, rewrite {} bytes; writes: {}",
        index_size(&path).unwrap(),
        index_room(&path).unwrap(),
        index_size(&out).unwrap(),
        writes.len()
    );
    println!("result: {}", box_list(&out));
    assert_eq!(writes.len(), 1, "the room was too small: {writes:#?}");
    assert!(writes[0].contains("-moov_size"));
    layout::check(&out).unwrap();
    assert_only_the_mix_changed(&path, &out, 3);
    // What the check of the ends costs here (four stream-copy runs).
    let begun = Instant::now();
    check_media_ends(&super::FfmpegTools { ffmpeg: &ffmpeg(), background: false }, &path, &out, &source, probed.duration_s, &cancel).unwrap();
    println!("check of the ends (normal priority): {:.3} s", begun.elapsed().as_secs_f64());
    let begun = Instant::now();
    layout::check(&out).unwrap();
    println!("layout check: {:.4} s", begun.elapsed().as_secs_f64());
}

/// Prints how long each of the job's steps takes.
struct Timed<T>(T);

impl<T: Tools> Tools for Timed<T> {
    fn probe(&self, file: &Path) -> Result<crate::editor::probe::Probed> {
        let begun = Instant::now();
        let probed = self.0.probe(file);
        println!("  probe {:.2} s", begun.elapsed().as_secs_f64());
        probed
    }
    fn run(&self, args: &[String], cancel: &AtomicBool) -> Result<crate::recorder::child::RunOutput> {
        let begun = Instant::now();
        let run = self.0.run(args, cancel);
        let what = match (args.iter().any(|a| a.contains("ebur128")), args.iter().any(|a| a == "-ss")) {
            (true, true) => "measure a window",
            (true, false) => "measure",
            _ => "write",
        };
        println!("  {what} {:.2} s", begun.elapsed().as_secs_f64());
        run
    }
}

impl<T: job::JobTools> job::JobTools for Timed<T> {
    fn replaceable(&self, clip: &Path) -> std::io::Result<()> {
        let begun = Instant::now();
        let r = self.0.replaceable(clip);
        println!("  replace check {:.3} s", begun.elapsed().as_secs_f64());
        r
    }
    fn flush(&self, temp: &Path) -> std::io::Result<()> {
        let begun = Instant::now();
        let r = self.0.flush(temp);
        println!("  flush {:.2} s", begun.elapsed().as_secs_f64());
        r
    }
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        let begun = Instant::now();
        let r = self.0.replace(temp, clip);
        println!("  replace {:.2} s", begun.elapsed().as_secs_f64());
        r
    }
}
