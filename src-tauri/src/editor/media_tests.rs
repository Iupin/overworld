//! Integration tests of the preview media with the bundled ffmpeg on synthetic clips
//! (ignored by default: slow). Run with
//! `cargo test --lib editor::media_tests -- --ignored --nocapture`.

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use super::media::{prepare, EditorMedia, MAX_TILES};
use super::samples::{beep, ffmpeg, source, spec, tone};

fn run(args: &[&str]) -> Vec<u8> {
    let out = Command::new(ffmpeg()).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// Duration (s) and first timestamp (s) of a file's first audio stream, decoded.
fn audio_span(file: &Path) -> (f64, usize) {
    let f = file.to_string_lossy();
    let raw = run(&["-v", "error", "-i", &f, "-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"]);
    (raw.len() as f64 / 2.0 / 48_000.0, raw.len() / 2)
}

/// Width and height of an image.
fn image_size(file: &Path) -> (u32, u32) {
    let f = file.to_string_lossy();
    let out = Command::new(ffmpeg()).args(["-hide_banner", "-i", &f]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let line = text.lines().find(|l| l.contains("Video:")).unwrap();
    let size = line
        .split([',', ' '])
        .find(|w| w.split_once('x').is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok()))
        .unwrap();
    let (w, h) = size.split_once('x').unwrap();
    (w.parse().unwrap(), h.parse().unwrap())
}

/// Mean brightness (0..255) of each filmstrip tile, in tile order.
fn tile_brightness(strip: &super::media::Filmstrip) -> Vec<u8> {
    let f = strip.path.to_string_lossy();
    let vf = format!(
        "scale={}:{}:flags=area,format=gray",
        strip.columns, strip.rows
    );
    let raw = run(&["-v", "error", "-i", &f, "-vf", &vf, "-f", "rawvideo", "-"]);
    raw[..strip.count as usize].to_vec()
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn prepares_tracks_peaks_and_filmstrip_once() {
    let src = source(&spec(
        1920,
        1080,
        60,
        40.0,
        vec![tone("Game", 300.0, 0.2), beep("Microphone", 1000.0, 0.5), tone("Voice chat", 500.0, 0.05)],
        0,
    ));
    let root = src.dir.path().join("cache");
    let t = Instant::now();
    let media = prepare(&ffmpeg(), &src.clip, &root).unwrap();
    let first = t.elapsed();
    println!("40 s 1080p60, 3 tracks: prepared in {:.2} s", first.as_secs_f64());

    assert_eq!((media.clip_id, media.width, media.height, media.fps), (1, 1920, 1080, 60.0));
    assert!((media.duration_s - 40.0).abs() < 0.05, "{}", media.duration_s);
    assert_eq!(media.video_path, src.clip.path);
    let labels: Vec<_> = media.tracks.iter().map(|t| (t.index, t.label.as_str())).collect();
    assert_eq!(labels, [(1, "Game"), (2, "Microphone"), (3, "Voice chat")]);
    for t in &media.tracks {
        assert_eq!(t.peaks.len(), 4000, "{}", t.label);
        let (secs, _) = audio_span(&t.audio_path);
        assert!((secs - 40.0).abs() < 0.05, "{}: {secs} s", t.label);
        assert!(t.audio_path.extension().is_some_and(|e| e == "flac"));
        assert!(t.audio_path.starts_with(&root));
    }
    // Levels: a steady 0.2 tone; beeps of 0.5 at each whole second, silence between.
    let game = &media.tracks[0].peaks;
    assert!(game[100..3900].iter().all(|&p| (p - 0.2).abs() < 0.03), "{:?}", &game[100..110]);
    let mic = &media.tracks[1].peaks;
    for s in 1..39 {
        let at = s * 100;
        assert!(mic[at] > 0.4 && mic[at] < 0.6, "beep at {s} s: {}", mic[at]);
        assert!(mic[at + 30] < 0.01, "quiet after the beep at {s} s: {}", mic[at + 30]);
    }
    let voice = &media.tracks[2].peaks;
    assert!(voice[2000] > 0.03 && voice[2000] < 0.07);

    let strip = media.filmstrip.as_ref().unwrap();
    assert_eq!((strip.tile_width, strip.tile_height, strip.columns, strip.rows, strip.count), (160, 90, 10, 4, 40));
    assert_eq!(strip.interval_s, 1.0);
    assert_eq!(image_size(&strip.path), (1600, 360));
    // Every tile holds a frame, the last one too (an empty tile is black; the test pattern
    // never is).
    let lit = tile_brightness(strip);
    assert!(lit.iter().all(|&b| b > 40), "tile brightness: {lit:?}");

    // Cached: the same media, quickly, without running ffmpeg again.
    let t = Instant::now();
    let again = prepare(&ffmpeg(), &src.clip, &root).unwrap();
    assert_eq!(again, media);
    assert!(t.elapsed().as_millis() < 200, "{:?}", t.elapsed());

    // The file changes: new media in a new folder, the old folder removed.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let f = std::fs::OpenOptions::new().append(true).open(&src.clip.path).unwrap();
    f.set_modified(std::time::SystemTime::now()).unwrap();
    drop(f);
    let fresh = prepare(&ffmpeg(), &src.clip, &root).unwrap();
    let folder = |m: &EditorMedia| m.tracks[0].audio_path.parent().unwrap().to_path_buf();
    assert_ne!(folder(&fresh), folder(&media));
    assert!(!folder(&media).exists());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_clip_without_audio_has_no_tracks() {
    let src = source(&spec(1280, 720, 30, 5.0, vec![], 0));
    let media = prepare(&ffmpeg(), &src.clip, &src.dir.path().join("cache")).unwrap();
    assert!(media.tracks.is_empty());
    assert_eq!((media.width, media.height, media.fps), (1280, 720, 30.0));
    let strip = media.filmstrip.unwrap();
    assert_eq!(strip.count, 5);
    let lit = tile_brightness(&strip);
    assert!(lit.iter().all(|&b| b > 40), "tile brightness: {lit:?}");
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn a_single_audio_stream_is_one_track() {
    // Not the recorder's layout (e.g. an imported clip): its one stream is the track.
    let src = source(&spec(1280, 720, 30, 3.0, vec![tone("Game", 440.0, 0.3)], 0));
    let mut clip = src.clip.clone();
    clip.tracks.clear();
    let media = prepare(&ffmpeg(), &clip, &src.dir.path().join("cache")).unwrap();
    // The sample has Mix + Game: the Overworld layout, so its one source track.
    assert_eq!(media.tracks.len(), 1);
    assert_eq!(media.tracks[0].peaks.len(), 300);
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow; makes a 5-minute clip)"]
fn bench_preparation() {
    for (seconds, label) in [(60.0, "60 s"), (300.0, "5 min")] {
        let src = source(&spec(
            1920,
            1080,
            60,
            seconds,
            vec![tone("Game", 300.0, 0.2), beep("Microphone", 1000.0, 0.5)],
            0,
        ));
        let t = Instant::now();
        let media = prepare(&ffmpeg(), &src.clip, &src.dir.path().join("cache")).unwrap();
        println!(
            "{label} 1080p60, 2 tracks: prepared in {:.2} s ({} tiles every {} s)",
            t.elapsed().as_secs_f64(),
            media.filmstrip.as_ref().map_or(0, |f| f.count),
            media.filmstrip.as_ref().map_or(0.0, |f| f.interval_s)
        );
        assert!(media.filmstrip.unwrap().count <= MAX_TILES);
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn open_returns_a_fitting_draft_and_drops_one_that_no_longer_fits() {
    use super::model::tests::{seg, track};
    use super::Editor;
    let src = source(&spec(1280, 720, 30, 6.0, vec![tone("Game", 440.0, 0.2), tone("Microphone", 220.0, 0.2)], 0));
    let data = src.dir.path().join("data");
    let editor = Editor::new(&data);
    let mut draft = super::model::tests::project(vec![seg(1.0, 4.0, 2.0)]);
    draft.clip_id = 1;
    draft.audio = vec![track(1, true, -3.0), track(2, false, 0.0)];
    editor.save_draft(&draft).unwrap();
    let media = editor.open(&ffmpeg(), &src.clip).unwrap();
    assert_eq!(media.project.as_ref().map(|p| &p.segments), Some(&draft.segments));
    assert!(media.tracks[0].audio_path.starts_with(editor.cache_root()));

    // Past the clip's end: dropped, and its file removed.
    draft.segments = vec![seg(1.0, 9.0, 1.0)];
    editor.save_draft(&draft).unwrap();
    assert_eq!(editor.open(&ffmpeg(), &src.clip).unwrap().project, None);
    assert!(!data.join("editor-drafts").join("1.json").exists());

    // Close removes the clip's preview media.
    editor.close(1);
    assert!(!media.tracks[0].audio_path.exists());
}

#[test]
#[ignore = "runs the bundled ffmpeg (slow)"]
fn concurrent_opens_prepare_once() {
    use super::Editor;
    let src = source(&spec(1280, 720, 30, 10.0, vec![tone("Game", 440.0, 0.2)], 0));
    let editor = Editor::new(&src.dir.path().join("data"));
    let results: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..4).map(|_| s.spawn(|| editor.open(&ffmpeg(), &src.clip).unwrap())).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(results.windows(2).all(|w| w[0] == w[1]));
    // One folder, one build: every result points at the same files.
    assert_eq!(std::fs::read_dir(editor.cache_root()).unwrap().count(), 1);
}
