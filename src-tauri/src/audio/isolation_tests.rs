//! Live isolation test of process-loopback capture (`#[ignore]`): two helper processes of
//! this test's own, each playing a quiet continuous tone at its own frequency, and checks
//! that capturing one (through the allowed-app path and through the game path) hears its
//! tone and not the other one. Capturing with the exclude mode, as an earlier version did,
//! hears the other tone and everything else on the machine instead.
//!
//! The helpers are copies of this test executable under two names, started with the
//! `tone_helper` filter and the tone in the environment, and killed by their process id.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::sources::{lock_ring, Source, SourceKind, SourceState};
use super::*;

const TONE_HZ_VAR: &str = "OVERWORLD_TEST_TONE_HZ";
const TONE_SECS_VAR: &str = "OVERWORLD_TEST_TONE_SECS";
/// Played amplitude: about -32 dBFS, quiet.
const AMPLITUDE: f64 = 0.025;
const TONE_A_HZ: f64 = 440.0;
const TONE_B_HZ: f64 = 1_250.0;

/// Not a test of its own: plays a sine at `OVERWORLD_TEST_TONE_HZ` on the default output
/// for `OVERWORLD_TEST_TONE_SECS` seconds when started by the isolation test, and returns
/// at once otherwise.
#[test]
#[ignore = "helper process of the isolation test; does nothing on its own"]
fn tone_helper() {
    let Some(hz) = std::env::var(TONE_HZ_VAR).ok().and_then(|v| v.parse::<f64>().ok()) else {
        return;
    };
    let secs = std::env::var(TONE_SECS_VAR).ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(10);
    play_sine(hz, Duration::from_secs(secs)).expect("play sine");
}

fn play_sine(hz: f64, length: Duration) -> std::result::Result<(), wasapi::WasapiError> {
    use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

    let _ = wasapi::initialize_mta();
    let device = DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
    let mut client = device.get_iaudioclient()?;
    let format = WaveFormat::new(32, 32, SampleType::Float, 48_000, 2, None);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 };
    client.initialize_client(&format, Direction::Render, mode, None)?;
    let event = client.set_get_eventhandle()?;
    let render = client.get_audiorenderclient()?;
    let step = 2.0 * std::f64::consts::PI * hz / 48_000.0;
    let mut phase = 0.0f64;
    let mut fill = |frames: usize| -> std::result::Result<(), wasapi::WasapiError> {
        let mut bytes = Vec::with_capacity(frames * 8);
        for _ in 0..frames {
            let sample = (phase.sin() * AMPLITUDE) as f32;
            phase = (phase + step) % (2.0 * std::f64::consts::PI);
            bytes.extend_from_slice(&sample.to_le_bytes());
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        render.write_to_device(&bytes, None)
    };
    fill(client.get_available_space_in_frames()? as usize)?;
    client.start_stream()?;
    let end = Instant::now() + length;
    while Instant::now() < end {
        let _ = event.wait_for_event(100);
        fill(client.get_available_space_in_frames()? as usize)?;
    }
    client.stop_stream()?;
    Ok(())
}

/// A helper process; killed and reaped on drop, its exe copy deleted.
struct Helper {
    child: Option<Child>,
    exe: PathBuf,
}

impl Helper {
    fn start(dir: &Path, name: &str, hz: f64) -> Helper {
        let exe = dir.join(name);
        std::fs::copy(std::env::current_exe().expect("current exe"), &exe).expect("copy test exe");
        let child = Command::new(&exe)
            .args(["--ignored", "--exact", "audio::isolation_tests::tone_helper", "--test-threads=1"])
            .env(TONE_HZ_VAR, hz.to_string())
            .env(TONE_SECS_VAR, "12")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start tone helper");
        Helper { child: Some(child), exe }
    }

    fn pid(&self) -> u32 {
        self.child.as_ref().map_or(0, Child::id)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&self.exe);
    }
}

/// Captures `kind` for `length` and returns its left channel.
fn capture_left(kind: SourceKind, length: Duration) -> Vec<f32> {
    let source = Source::spawn(kind.clone(), super::sources::CaptureOptions::default());
    let started = Instant::now();
    while source.state() == SourceState::Starting && started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(source.state(), SourceState::Running, "{kind:?} did not start");
    let (mut left, mut out) = (Vec::new(), Vec::new());
    let end = Instant::now() + length;
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        let mut ring = lock_ring(&source.ring);
        ring.trim(0);
        ring.take(48_000, &mut out);
        drop(ring);
        left.extend(out.iter().step_by(2));
    }
    left
}

/// Amplitude of the `hz` component of `samples` (48 kHz), by the Goertzel algorithm.
fn tone_amplitude(samples: &[f32], hz: f64) -> f64 {
    let coeff = 2.0 * (2.0 * std::f64::consts::PI * hz / 48_000.0).cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in samples {
        let s0 = f64::from(x) + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    2.0 * power.max(0.0).sqrt() / samples.len().max(1) as f64
}

fn assert_isolated(path: &str, samples: &[f32], wanted: f64, other: f64) {
    let (a, b) = (tone_amplitude(samples, wanted), tone_amplitude(samples, other));
    println!(
        "{path}: {} samples; {wanted} Hz amplitude {a:.5}, {other} Hz amplitude {b:.6}, ratio {:.1} dB",
        samples.len(),
        20.0 * (a / b.max(1e-9)).log10()
    );
    assert!(samples.len() > 48_000, "{path}: too little audio captured");
    // The captured level is below the played one (session volume and the output's
    // processing apply): only require it to stand clearly above silence.
    assert!(a > AMPLITUDE * 0.02, "{path}: its own tone is missing ({a:.5})");
    assert!(b < a / 30.0, "{path}: the other process's tone was captured ({b:.6} vs {a:.5})");
}

#[test]
#[ignore = "plays two quiet tones on the default output for a few seconds; run with --ignored --nocapture"]
fn capture_of_one_process_hears_it_and_not_another() {
    let build = crate::platform::windows_build();
    if build < 22_000 {
        println!("skipped: process loopback needs build 22000+, this is {build}");
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let me = std::process::id();
    let name_a = format!("owtone-a-{me}.exe");
    let a = Helper::start(dir.path(), &name_a, TONE_A_HZ);
    let b = Helper::start(dir.path(), &format!("owtone-b-{me}.exe"), TONE_B_HZ);
    std::thread::sleep(Duration::from_millis(1_500));

    // Allowed-app path: the root of the allowed app A, as the supervisor chooses it, while
    // the "game" is B.
    let s = AudioSettings { allowed_apps: vec![name_a], ..AudioSettings::default() };
    let layout = Layout::new(&slot_labels(AudioMode::Process, &s), &s, AudioMode::Process);
    let snapshot = ProcessSnapshot { procs: crate::platform::process_entries() };
    let desired = desired_sources(&AudioMode::Process, b.pid(), &layout, None, Some(&snapshot));
    assert_eq!(
        desired,
        vec![(0, SourceKind::ProcessTree(b.pid())), (1, SourceKind::ProcessTree(a.pid()))],
        "game slot B, app slot A's root"
    );
    let app = capture_left(desired[1].1.clone(), Duration::from_secs(2));
    assert_isolated("app path (A)", &app, TONE_A_HZ, TONE_B_HZ);

    // Game path: the game B's tree, with A playing outside it.
    let game = capture_left(desired[0].1.clone(), Duration::from_secs(2));
    assert_isolated("game path (B)", &game, TONE_B_HZ, TONE_A_HZ);

    drop((a, b));
}
