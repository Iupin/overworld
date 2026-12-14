//! Real-device checks of recording at full level (ignored: they play a quiet tone and
//! briefly change Windows volumes). Built on the research harness
//! (`.superpowers/sdd/2026-12-12-overworld-clipper/audio-loudness-harness`):
//!
//! - this test binary, started again as a child ([`tone_child`]), plays a steady 997 Hz
//!   sine at −56 dBFS (never above −50) through the default output device and sets its own
//!   session volume on command;
//! - the parent captures it with the app's own [`Source`] (process tree or endpoint) and,
//!   for comparison, with a plain capture without compensation (the calls Overworld used
//!   before), and compares the tone's level (single-bin DFT) between conditions;
//! - only the master volume and the child's own session volume are changed; the master
//!   volume and mute are read first and restored in a `Drop` guard, then verified.
//!
//! Captured audio is reduced to level numbers and discarded. Run one at a time:
//! `cargo test --lib audio::fulllevel_tests -- --ignored --test-threads=1 --nocapture`

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::ISimpleAudioVolume;
use windows::Win32::System::Com::CLSCTX_ALL;

use super::level::to_db;
use super::sources::{lock_ring, CaptureOptions, Source, SourceKind, SourceState};

const RATE: usize = 48_000;
const FREQ: f64 = 997.0;
const TONE_DB: f64 = -56.0;
const MAX_TONE_DB: f64 = -50.0;
const CHILD_ENV: &str = "OVERWORLD_TONE_CHILD";

// ---- the tone child ----

/// Not a test on its own: does nothing unless started by [`ToneChild::spawn`].
#[test]
#[ignore = "the tone child of the full-level tests; does nothing on its own"]
fn tone_child() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    play_tone().expect("tone child");
}

fn play_tone() -> Result<(), String> {
    use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
    const { assert!(TONE_DB <= MAX_TONE_DB, "the tone stays at or below the maximum") };
    let _ = wasapi::initialize_mta();
    let amp = 10f64.powf(TONE_DB / 20.0);
    let e = |e: wasapi::WasapiError| e.to_string();
    let device = DeviceEnumerator::new().and_then(|d| d.get_default_device(Direction::Render)).map_err(e)?;
    let mut client = device.get_iaudioclient().map_err(e)?;
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE, 2, None);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 1_000_000 };
    client.initialize_client(&format, Direction::Render, mode, None).map_err(e)?;
    let event = client.set_get_eventhandle().map_err(e)?;
    let render = client.get_audiorenderclient().map_err(e)?;
    // SAFETY: a service of the initialised client.
    let session: ISimpleAudioVolume =
        unsafe { client.as_iaudioclient().GetService() }.map_err(|e| e.to_string())?;

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
        let _ = tx.send("quit".into());
    });
    let mut phase: u64 = 0;
    let fill = |frames: usize, phase: &mut u64| -> Vec<u8> {
        let mut out = Vec::with_capacity(frames * 8);
        for _ in 0..frames {
            let t = *phase as f64 / RATE as f64;
            let s = (amp * (2.0 * std::f64::consts::PI * FREQ * t).sin()) as f32;
            out.extend_from_slice(&s.to_le_bytes());
            out.extend_from_slice(&s.to_le_bytes());
            *phase += 1;
        }
        out
    };
    let space = client.get_available_space_in_frames().map_err(e)? as usize;
    render.write_to_device(&fill(space, &mut phase), None).map_err(e)?;
    client.start_stream().map_err(e)?;
    println!("ready pid={}", std::process::id());
    let _ = std::io::stdout().flush();
    let null = std::ptr::null();
    loop {
        while let Ok(command) = rx.try_recv() {
            let mut words = command.split_whitespace();
            match (words.next(), words.next()) {
                (Some("vol"), Some(v)) => {
                    let v: f32 = v.parse().unwrap_or(1.0);
                    // SAFETY: the child's own session.
                    unsafe { session.SetMasterVolume(v.clamp(0.0, 1.0), null) }.map_err(|e| e.to_string())?;
                }
                (Some("quit"), _) => {
                    // SAFETY: the child's own session, left as found.
                    unsafe {
                        let _ = session.SetMute(false, null);
                        let _ = session.SetMasterVolume(1.0, null);
                    }
                    let _ = client.stop_stream();
                    println!("bye");
                    return Ok(());
                }
                _ => {}
            }
            // SAFETY: a getter on the child's own session.
            let v = unsafe { session.GetMasterVolume() }.unwrap_or(-1.0);
            println!("ok session_volume={v}");
            let _ = std::io::stdout().flush();
        }
        let _ = event.wait_for_event(50);
        let space = client.get_available_space_in_frames().map_err(e)? as usize;
        if space > 0 {
            render.write_to_device(&fill(space, &mut phase), None).map_err(e)?;
        }
    }
}

/// The running tone child; told to quit (or killed) when dropped.
struct ToneChild {
    child: Child,
    stdin: ChildStdin,
    /// The child's stdout, line by line (read on a thread, so a missing line cannot hang).
    lines: std::sync::mpsc::Receiver<String>,
}

/// How long the child gets to start playing, or to answer a command.
const CHILD_TIMEOUT: Duration = Duration::from_secs(10);

impl ToneChild {
    fn spawn() -> ToneChild {
        let exe = std::env::current_exe().expect("test exe");
        let mut child = Command::new(exe)
            .args(["--ignored", "--exact", "audio::fulllevel_tests::tone_child", "--nocapture"])
            .args(["--test-threads", "1"])
            .env(CHILD_ENV, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn tone child");
        let stdin = child.stdin.take().expect("stdin");
        let out: BufReader<ChildStdout> = BufReader::new(child.stdout.take().expect("stdout"));
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut tone = ToneChild { child, stdin, lines };
        // libtest prints "test … ... " without a line break before the test's own output,
        // so the marker can be in the middle of a line.
        tone.wait_for("ready pid=");
        tone
    }

    /// Waits for a line containing `marker`; panics (the guards then restore) after
    /// [`CHILD_TIMEOUT`] or if the child ends.
    fn wait_for(&mut self, marker: &str) {
        let deadline = Instant::now() + CHILD_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) if line.contains(marker) => return,
                Ok(_) => {}
                Err(e) => panic!("tone child: no {marker:?} ({e})"),
            }
        }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Sets the child's session volume (the volume mixer slider of this test's tone).
    fn session_volume(&mut self, volume: f32) {
        let _ = writeln!(self.stdin, "vol {volume}");
        let _ = self.stdin.flush();
        self.wait_for("ok session_volume=");
    }
}

impl Drop for ToneChild {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---- master volume, restored ----

/// The default output device's master volume; restores the volume and mute found at
/// creation when dropped, and checks the restore.
struct MasterGuard {
    control: IAudioEndpointVolume,
    scalar: f32,
    muted: bool,
}

impl MasterGuard {
    fn new() -> MasterGuard {
        let device = super::volumes::default_render().expect("default output device");
        // SAFETY: plain COM activation and getters.
        let control: IAudioEndpointVolume =
            unsafe { device.as_immdevice().Activate(CLSCTX_ALL, None) }.expect("endpoint volume");
        let (scalar, muted) = unsafe {
            (
                control.GetMasterVolumeLevelScalar().expect("scalar"),
                control.GetMute().expect("mute").as_bool(),
            )
        };
        println!("master before: scalar {scalar:.4} mute {muted}");
        MasterGuard { control, scalar, muted }
    }

    fn set(&self, scalar: f32) {
        // SAFETY: setter on a live interface; restored in Drop.
        unsafe { self.control.SetMasterVolumeLevelScalar(scalar, std::ptr::null()) }.expect("set master");
        let db = unsafe { self.control.GetMasterVolumeLevel() }.unwrap_or(f32::NAN);
        println!("master set to {scalar:.2} ({db:.2} dB)");
    }
}

impl Drop for MasterGuard {
    fn drop(&mut self) {
        // SAFETY: setters and getters on a live interface.
        unsafe {
            let _ = self.control.SetMasterVolumeLevelScalar(self.scalar, std::ptr::null());
            let _ = self.control.SetMute(self.muted, std::ptr::null());
        }
        std::thread::sleep(Duration::from_millis(200));
        let (scalar, muted) = unsafe {
            (
                self.control.GetMasterVolumeLevelScalar().unwrap_or(-1.0),
                self.control.GetMute().map(|m| m.as_bool()).unwrap_or(!self.muted),
            )
        };
        let ok = (scalar - self.scalar).abs() < 1e-4 && muted == self.muted;
        println!("master after: scalar {scalar:.4} mute {muted}; restore verified: {ok}");
        assert!(ok, "master volume not restored: wanted {} / {}", self.scalar, self.muted);
    }
}

// ---- capturing and measuring ----

/// Collects a source's ring (which keeps only 200 ms) on a thread while asked to.
struct Collector {
    samples: Arc<Mutex<Vec<f32>>>,
    collect: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Collector {
    /// Drains the app's own source.
    fn source(source: &Source) -> Collector {
        let ring = source.ring.clone();
        Collector::run(move |out: &mut Vec<f32>| lock_ring(&ring).drain_for_test(out))
    }

    /// A plain capture of `kind` without any compensation: the calls Overworld made
    /// before (48 kHz stereo f32, Windows converting), for the "before" numbers.
    fn plain(kind: SourceKind) -> Collector {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        std::thread::spawn(move || {
            use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};
            let _ = wasapi::initialize_mta();
            let mut client = match kind {
                SourceKind::ProcessTree(pid) => AudioClient::new_application_loopback_client(pid, true),
                _ => AudioClient::new_default_device_client(Direction::Render),
            }
            .expect("plain client");
            let format = WaveFormat::new(32, 32, SampleType::Float, RATE, 2, None);
            let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 1_000_000 };
            client.initialize_client(&format, Direction::Capture, mode, None).expect("init");
            let event = client.set_get_eventhandle().expect("event");
            let capture = client.get_audiocaptureclient().expect("capture");
            client.start_stream().expect("start");
            let mut bytes = VecDeque::new();
            while !thread_stop.load(Ordering::SeqCst) {
                let _ = event.wait_for_event(20);
                while capture.get_next_packet_size().ok().flatten().unwrap_or(0) > 0 {
                    let _ = capture.read_from_device_to_deque(&mut bytes);
                }
                let (whole, _) = bytes.make_contiguous().as_chunks::<4>();
                let samples: Vec<f32> = whole.iter().map(|b| f32::from_le_bytes(*b)).collect();
                bytes.clear();
                if tx.send(samples).is_err() {
                    break;
                }
            }
            let _ = client.stop_stream();
        });
        let rx = Mutex::new(rx);
        let mut collector = Collector::run(move |out: &mut Vec<f32>| {
            while let Ok(piece) = rx.lock().unwrap().try_recv() {
                out.extend(piece);
            }
        });
        collector.stop_also(stop);
        collector
    }

    fn run(mut drain: impl FnMut(&mut Vec<f32>) + Send + 'static) -> Collector {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let collect = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, c, st) = (samples.clone(), collect.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut piece = Vec::new();
            while !st.load(Ordering::SeqCst) {
                piece.clear();
                drain(&mut piece);
                if c.load(Ordering::SeqCst) {
                    s.lock().unwrap().extend_from_slice(&piece);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Collector { samples, collect, stop, thread: Some(thread) }
    }

    fn stop_also(&mut self, other: Arc<AtomicBool>) {
        let mine = self.stop.clone();
        std::thread::spawn(move || {
            while !mine.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
            }
            other.store(true, Ordering::SeqCst);
        });
    }

    fn begin(&self) {
        self.samples.lock().unwrap().clear();
        self.collect.store(true, Ordering::SeqCst);
    }

    fn end(&self) -> Vec<f32> {
        self.collect.store(false, Ordering::SeqCst);
        std::mem::take(&mut *self.samples.lock().unwrap())
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The tone's level (dBFS peak, left channel) and the strongest neighbouring bin
/// (997 ± 3/7/13 Hz: other sound near the tone) of interleaved stereo samples.
fn tone_level(samples: &[f32]) -> (f64, f64) {
    let frames = samples.len() / 2;
    let bin = |f: f64| {
        let w = 2.0 * std::f64::consts::PI * f / RATE as f64;
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for n in 0..frames {
            let x = f64::from(samples[2 * n]);
            re += x * (w * n as f64).cos();
            im -= x * (w * n as f64).sin();
        }
        20.0 * (2.0 * (re * re + im * im).sqrt() / frames.max(1) as f64).max(1e-12).log10()
    };
    let near = [-13.0, -7.0, -3.0, 3.0, 7.0, 13.0].iter().map(|d| bin(FREQ + d)).fold(f64::MIN, f64::max);
    (bin(FREQ), near)
}

/// Median tone level over five 2 s windows of both captures: `(app source, plain)`.
/// Windows where the app capture's neighbouring bins are within 15 dB of the tone (other
/// sound playing: the endpoint loopback records everything) are reported and left out.
fn measure(app: &Collector, plain: &Collector, what: &str) -> (f64, f64) {
    std::thread::sleep(Duration::from_millis(700)); // poll (≤ 250 ms) + ramp (50 ms) + margin
    let (mut a, mut p) = (Vec::new(), Vec::new());
    for window in 0..5 {
        app.begin();
        plain.begin();
        std::thread::sleep(Duration::from_secs(2));
        let (app_db, app_near) = tone_level(&app.end());
        let (plain_db, plain_near) = tone_level(&plain.end());
        let clean = app_db - app_near >= 15.0;
        println!(
            "{what} #{window}: Overworld {app_db:.2} dBFS (near {app_near:.1}), before-compensation capture {plain_db:.2} dBFS (near {plain_near:.1}){}",
            if clean { "" } else { "  [interference: left out]" }
        );
        if clean {
            a.push(app_db);
            p.push(plain_db);
        }
    }
    assert!(!a.is_empty(), "{what}: every window had other sound near the tone");
    let median = |v: &mut Vec<f64>| {
        v.sort_by(|x, y| x.total_cmp(y));
        v[v.len() / 2]
    };
    (median(&mut a), median(&mut p))
}

fn wait_running(source: &Source) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while source.state() != SourceState::Running && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(source.state(), SourceState::Running);
}

fn print_levels(source: &Source, what: &str) {
    if let Some(info) = source.levels() {
        let endpoint = matches!(source.kind, SourceKind::SystemLoopback(_));
        println!("{what}: {}", super::level::describe("test", endpoint, &info));
    }
}

const TOLERANCE_DB: f64 = 0.5;

fn check(what: &str, reference: f64, got: f64) {
    let off = got - reference;
    println!("=> {what}: {got:.2} dBFS, {off:+.2} dB from the reference {reference:.2}");
    assert!(off.abs() <= TOLERANCE_DB, "{what}: {off:+.2} dB off the reference");
}

/// Session volume 100 / 50 / 25 % for `kind` (built from the child's pid). A process tree:
/// the app's capture stays within ±0.5 dB of the 100 % level, the plain capture loses the
/// slider. An endpoint records every program, so its slider is undone only by the
/// loudest playing session on the device (review I2): with other sound playing at 100 %
/// nothing is added; the check is that what was applied follows that rule and the level
/// is the plain capture's plus what was applied.
fn session_volume_is_undone(kind: impl Fn(u32) -> SourceKind, label: &str) {
    let _ = wasapi::initialize_mta();
    let master = MasterGuard::new();
    let mut child = ToneChild::spawn();
    let source = Source::spawn(kind(child.pid()), CaptureOptions::default());
    wait_running(&source);
    let app = Collector::source(&source);
    let plain = Collector::plain(source.kind.clone());
    let endpoint = matches!(source.kind, SourceKind::SystemLoopback(_));

    child.session_volume(1.0);
    let (reference, plain_reference) = measure(&app, &plain, &format!("{label} session 100 %"));
    print_levels(&source, "levels at 100 %");
    check(&format!("{label} session 100 %: unchanged against the plain capture"), plain_reference, reference);
    let gain = source.levels().expect("levels").session_gain;
    assert_eq!(gain, 1.0, "nothing turned down: no gain");

    for (volume, loss) in [(0.5f32, -6.02), (0.25, -12.04)] {
        child.session_volume(volume);
        let what = format!("{label} session {:.0} %", volume * 100.0);
        let (got, plain) = measure(&app, &plain, &what);
        print_levels(&source, &what);
        println!("   before (plain capture): {:+.2} dB (research: {loss})", plain - plain_reference);
        let info = source.levels().expect("levels");
        let applied = f64::from(to_db(info.session_gain));
        if endpoint {
            let rule = f64::from(to_db(super::level::session_gain(&info.sessions).gain));
            println!("   endpoint sessions {:?}: rule {rule:+.2} dB, applied {applied:+.2} dB", info.sessions);
            assert!((applied - rule).abs() < 0.01, "{what}: applied {applied:+.2}, rule {rule:+.2}");
            check(&format!("{what}: plain + applied"), plain + applied, got);
        } else {
            check(&what, reference, got);
            assert!((applied + loss).abs() < 0.1, "{what}: applied {applied:+.2} dB");
        }
    }
    child.session_volume(1.0);
    drop((app, plain, source, child));
    drop(master);
}

#[test]
#[ignore = "plays a −56 dBFS tone and changes its own session volume; run with --ignored --test-threads=1"]
fn full_level_process_tree_undoes_the_session_volume() {
    session_volume_is_undone(SourceKind::ProcessTree, "process tree");
}

#[test]
#[ignore = "plays a −56 dBFS tone and changes its own session volume; run with --ignored --test-threads=1"]
fn full_level_endpoint_undoes_the_session_volume() {
    session_volume_is_undone(SourceKind::SystemLoopback, "endpoint");
}

#[test]
#[ignore = "plays a −56 dBFS tone and changes the master volume (restored); run with --ignored --test-threads=1"]
fn full_level_endpoint_undoes_the_master_volume() {
    let _ = wasapi::initialize_mta();
    let master = MasterGuard::new();
    master.set(1.0);
    let child = ToneChild::spawn();
    // No game known: only the master volume is undone.
    let source = Source::spawn(SourceKind::SystemLoopback(0), CaptureOptions::default());
    wait_running(&source);
    let app = Collector::source(&source);
    let plain = Collector::plain(source.kind.clone());

    let (reference, plain_reference) = measure(&app, &plain, "endpoint master 100 %");
    print_levels(&source, "levels at master 100 %");
    check("endpoint master 100 %: unchanged against the plain capture", plain_reference, reference);

    for scalar in [0.5f32, 0.25] {
        master.set(scalar);
        let what = format!("endpoint master {:.0} %", scalar * 100.0);
        let (got, plain) = measure(&app, &plain, &what);
        print_levels(&source, &what);
        println!("   before (plain capture): {:+.2} dB", plain - plain_reference);
        check(&what, reference, got);
    }
    drop((app, plain, source, child));
    drop(master);
}

/// The capture layout on this PC's device, with the surround setting off and on: off is
/// always the 1.1.3 stereo request; on asks for the device's layout only on a surround
/// device (this PC's is stereo, so it must still be stereo). The level line is printed.
#[test]
#[ignore = "plays a −56 dBFS tone; run with --ignored --test-threads=1"]
fn full_level_process_tree_capture_layout_on_this_device() {
    let _ = wasapi::initialize_mta();
    let child = ToneChild::spawn();
    for surround in [false, true] {
        let source = Source::spawn(SourceKind::ProcessTree(child.pid()), CaptureOptions { surround });
        wait_running(&source);
        let deadline = Instant::now() + Duration::from_secs(5);
        while source.levels().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        print_levels(&source, &format!("levels (surround setting {surround})"));
        let info = source.levels().expect("levels");
        let device = info.device.expect("device read");
        assert_eq!(info.layout.surround_mode, surround);
        if surround && device.channels > 2 {
            assert_eq!(info.layout.requested, device.channels);
        } else {
            assert_eq!((info.layout.requested, info.layout.granted), (2, 2), "1.1.3's stereo request");
        }
        drop(source);
    }
    drop(child);
}

/// Process mode at a 100 % slider: the app's capture is sample for sample what the plain
/// (1.1.3) capture records, apart from where each started: the two are aligned on the
/// tone and compared bit for bit over 1 s.
#[test]
#[ignore = "plays a −56 dBFS tone; run with --ignored --test-threads=1"]
fn full_level_process_tree_at_full_slider_is_bit_identical_to_the_plain_capture() {
    let _ = wasapi::initialize_mta();
    let mut child = ToneChild::spawn();
    child.session_volume(1.0);
    let source = Source::spawn(SourceKind::ProcessTree(child.pid()), CaptureOptions::default());
    wait_running(&source);
    let app = Collector::source(&source);
    let plain = Collector::plain(source.kind.clone());
    std::thread::sleep(Duration::from_millis(700));
    app.begin();
    plain.begin();
    std::thread::sleep(Duration::from_secs(3));
    let (a, p) = (app.end(), plain.end());
    drop((app, plain, source, child));
    // Find the 1 s block of the app's capture (from 0.5 s in) inside the plain capture.
    let block = &a[RATE..RATE * 3];
    let found = p.windows(block.len()).step_by(2).any(|w| {
        w.iter().zip(block).all(|(x, y)| x.to_bits() == y.to_bits())
    });
    println!("app {} samples, plain {} samples; bit-identical block found: {found}", a.len(), p.len());
    assert!(found, "the app's capture differs from the plain capture at a 100 % slider");
}
