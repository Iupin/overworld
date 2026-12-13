//! The microphone test: plays the selected microphone back on the default output device,
//! after the same volume, noise suppression and gate as the recording, and reports its
//! level about 25 times a second.
//!
//! It opens its own shared-mode capture of the microphone, so a recording that is running
//! keeps its own stream untouched. It ends when told to, after [`MAX_DURATION`], or when
//! the microphone or the output fails; it is never restarted on its own.
//!
//! Latency by design (not measured): a WASAPI capture packet (about 10 ms, the engine
//! period), re-cutting into 10 ms blocks (up to 10 ms), RNNoise's own delay (10 ms, only
//! with suppression on), at most [`MAX_QUEUE_FRAMES`] waiting (20 ms, usually less) and at
//! most [`OUTPUT_TARGET_FRAMES`] in the output buffer (20 ms), plus the output engine's
//! period and the device: typically 40–70 ms, under 100 ms.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::dsp::{Blocks, Meter, MeterReading, BLOCK_FRAMES};
use super::micfx::{FxControl, FxSettings, MicChain};
use super::mixer::{gain, mix, RATE};
use crate::types::AudioSettings;

/// The test stops by itself after this long.
pub const MAX_DURATION: Duration = Duration::from_secs(120);
/// A level is reported every this many blocks (40 ms: 25 a second).
const LEVEL_EVERY_BLOCKS: usize = 4;
/// Most processed frames waiting for room in the output (20 ms); older ones are dropped.
pub const MAX_QUEUE_FRAMES: usize = 2 * BLOCK_FRAMES;
/// Most frames kept in the output device's buffer (20 ms).
pub const OUTPUT_TARGET_FRAMES: usize = 2 * BLOCK_FRAMES;
/// How often the run loop asks whether playback is allowed.
const PLAYBACK_CHECK: Duration = Duration::from_millis(250);
/// How long `start` waits for the devices to open.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// How long stopping waits for the thread before detaching it.
const JOIN_BUDGET: Duration = Duration::from_millis(500);

// ---- the processing (pure) ----

/// Microphone audio in, processed audio and levels out: volume (as the recorder applies
/// it), then suppression and gate ([`MicChain`]). The meter measures the level after
/// suppression and before the gate, which is what the gate compares with its threshold.
#[derive(Default)]
pub struct Monitor {
    blocks: Blocks,
    chain: MicChain,
    meter: Meter,
    scratch: Vec<f32>,
    queue: VecDeque<f32>,
    blocks_since_level: usize,
}

/// What [`Monitor::push`] reports every 40 ms of audio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    pub reading: MeterReading,
    pub gate_open: bool,
}

impl Monitor {
    /// Processes captured interleaved stereo audio at `volume` with `fx`, queues it for the
    /// output and calls `on_level` for every 40 ms processed.
    pub fn push(&mut self, captured: &[f32], volume: u8, fx: FxSettings, mut on_level: impl FnMut(Level)) {
        let Monitor { blocks, chain, meter, scratch, queue, blocks_since_level } = self;
        scratch.resize(BLOCK_FRAMES * 2, 0.0);
        let gain = gain(volume);
        blocks.push(captured, |block| {
            mix(&[(&*block, gain)], scratch);
            chain.process(scratch, fx, |pre_gate| meter.add(pre_gate));
            queue.extend(scratch.iter().copied());
            *blocks_since_level += 1;
            if *blocks_since_level == LEVEL_EVERY_BLOCKS {
                *blocks_since_level = 0;
                on_level(Level { reading: meter.reading(), gate_open: chain.gate_open() });
            }
        });
        let excess = self.queue.len().saturating_sub(MAX_QUEUE_FRAMES * 2);
        self.queue.drain(..excess);
    }

    /// Replaces `out` with up to `frames` processed frames, oldest first.
    pub fn pop(&mut self, frames: usize, out: &mut Vec<f32>) {
        out.clear();
        let n = self.queue.len().min(frames * 2);
        out.extend(self.queue.drain(..n));
    }

    /// Frames processed and waiting for the output.
    pub fn queued_frames(&self) -> usize {
        self.queue.len() / 2
    }

    /// After a device change: drops partial and queued audio and restarts the effects.
    pub fn reset(&mut self) {
        self.blocks.clear();
        self.chain.reset();
        self.queue.clear();
        self.blocks_since_level = 0;
    }
}

// ---- control ----

/// What a running test uses, changed live from settings.
pub struct MicTestControl {
    device: Mutex<String>,
    volume: AtomicU8,
    fx: FxControl,
    stop: AtomicBool,
}

impl MicTestControl {
    fn new(device: String, settings: &AudioSettings) -> MicTestControl {
        MicTestControl {
            device: Mutex::new(device),
            volume: AtomicU8::new(settings.mic_volume.min(100)),
            fx: FxControl::new(FxSettings::from_audio(settings)),
            stop: AtomicBool::new(false),
        }
    }

    /// Applies new settings: volume and effects at once; another microphone is opened on
    /// the next round of the loop. No microphone keeps the current one (the caller stops
    /// the test instead).
    pub fn update(&self, settings: &AudioSettings) {
        self.volume.store(settings.mic_volume.min(100), Ordering::SeqCst);
        self.fx.set(FxSettings::from_audio(settings));
        if let Some(device) = &settings.microphone {
            *self.device.lock().unwrap_or_else(|p| p.into_inner()) = device.clone();
        }
    }

    fn device(&self) -> String {
        self.device.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// Why a test ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicTestEnd {
    /// Asked to stop.
    Stopped,
    /// Ran for [`MAX_DURATION`].
    TimedOut,
    /// The microphone or the output failed; the message is for the user.
    Failed(String),
}

/// Level report of a running test.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelReport {
    pub level: Level,
    /// Whether the processed sound is being played (false while muted, see
    /// [`MicTest::start`]).
    pub playback: bool,
}

// ---- endpoints ----

/// The microphone and output the run loop talks to: WASAPI in the app, fakes in tests.
pub(crate) trait Endpoints {
    /// Opens the output (the default render device).
    fn open_output(&mut self) -> Result<(), String>;
    /// Opens the microphone `device`, closing one opened before.
    fn open_mic(&mut self, device: &str) -> Result<(), String>;
    /// Waits briefly (about 10–20 ms) for captured audio and appends what arrived
    /// (interleaved stereo at 48 kHz) to `out`.
    fn read_mic(&mut self, out: &mut Vec<f32>) -> Result<(), String>;
    /// Frames the output takes now without holding more than [`OUTPUT_TARGET_FRAMES`].
    fn output_room(&mut self) -> Result<usize, String>;
    /// Writes interleaved stereo frames to the output.
    fn write_output(&mut self, samples: &[f32]) -> Result<(), String>;
}

/// Runs a test until it is stopped, times out or fails. `ready` is called once, with the
/// result of opening the devices; on an error there the test ends at once.
pub(crate) fn run(
    control: &MicTestControl,
    io: &mut dyn Endpoints,
    max_duration: Duration,
    playback_allowed: &dyn Fn() -> bool,
    on_level: &mut dyn FnMut(LevelReport),
    ready: impl FnOnce(Result<(), String>),
) -> MicTestEnd {
    let mut device = control.device();
    if let Err(message) = io.open_output().and_then(|()| io.open_mic(&device)) {
        ready(Err(message.clone()));
        return MicTestEnd::Failed(message);
    }
    ready(Ok(()));
    let started = Instant::now();
    let mut monitor = Monitor::default();
    let mut captured = Vec::new();
    let mut out = Vec::new();
    let mut playback = playback_allowed();
    let mut checked = Instant::now();
    loop {
        if control.stopped() {
            return MicTestEnd::Stopped;
        }
        if started.elapsed() >= max_duration {
            return MicTestEnd::TimedOut;
        }
        if checked.elapsed() >= PLAYBACK_CHECK {
            playback = playback_allowed();
            checked = Instant::now();
        }
        let wanted = control.device();
        if wanted != device {
            device = wanted;
            monitor.reset();
            if let Err(message) = io.open_mic(&device) {
                return MicTestEnd::Failed(message);
            }
        }
        captured.clear();
        if let Err(message) = io.read_mic(&mut captured) {
            return MicTestEnd::Failed(message);
        }
        let volume = control.volume.load(Ordering::SeqCst);
        let fx = control.fx.get();
        monitor.push(&captured, volume, fx, |level| on_level(LevelReport { level, playback }));
        let room = match io.output_room() {
            Ok(room) => room,
            Err(message) => return MicTestEnd::Failed(message),
        };
        monitor.pop(room, &mut out);
        if !playback {
            out.fill(0.0);
        }
        if let Err(message) = io.write_output(&out) {
            return MicTestEnd::Failed(message);
        }
    }
}

// ---- the running test ----

/// A running microphone test; stopped when dropped.
pub struct MicTest {
    id: u64,
    control: Arc<MicTestControl>,
    thread: Option<JoinHandle<()>>,
}

impl MicTest {
    /// Opens the microphone of `settings` and the default output and starts playing.
    /// Returns once both are open, or with a message for the user if they cannot be.
    ///
    /// `playback_allowed` is asked every 250 ms; while it says no, the output plays
    /// silence (the level is still reported). `on_level` runs on the test's thread every
    /// 40 ms and `on_end` once when it ends (also when stopped); neither may block.
    pub fn start(
        id: u64,
        settings: &AudioSettings,
        playback_allowed: impl Fn() -> bool + Send + 'static,
        on_level: impl FnMut(LevelReport) + Send + 'static,
        on_end: impl FnOnce(MicTestEnd) + Send + 'static,
    ) -> Result<MicTest, String> {
        MicTest::start_with(id, settings, MAX_DURATION, wasapi_io::open, playback_allowed, on_level, on_end)
    }

    /// [`MicTest::start`] with the endpoints and the time limit passed in. `endpoints`
    /// runs on the test's thread (after COM is initialised for the real ones).
    pub(crate) fn start_with<E: Endpoints + 'static>(
        id: u64,
        settings: &AudioSettings,
        max_duration: Duration,
        endpoints: impl FnOnce() -> Result<E, String> + Send + 'static,
        playback_allowed: impl Fn() -> bool + Send + 'static,
        mut on_level: impl FnMut(LevelReport) + Send + 'static,
        on_end: impl FnOnce(MicTestEnd) + Send + 'static,
    ) -> Result<MicTest, String> {
        let device = settings
            .microphone
            .clone()
            .ok_or_else(|| "Choose a microphone first.".to_string())?;
        let control = Arc::new(MicTestControl::new(device, settings));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_control = control.clone();
        let thread = std::thread::Builder::new()
            .name("overworld-mic-test".into())
            .spawn(move || {
                let ready = move |result: Result<(), String>| {
                    let _ = ready_tx.send(result);
                };
                let end = match endpoints() {
                    Ok(mut io) => run(
                        &thread_control,
                        &mut io,
                        max_duration,
                        &playback_allowed,
                        &mut on_level,
                        ready,
                    ),
                    Err(message) => {
                        ready(Err(message.clone()));
                        MicTestEnd::Failed(message)
                    }
                };
                on_end(end);
            })
            .map_err(|e| format!("The microphone test could not start: {e}"))?;
        let test = MicTest { id, control, thread: Some(thread) };
        match ready_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => Ok(test),
            Ok(Err(message)) => Err(message),
            Err(_) => Err("The microphone or the output device did not respond.".to_string()),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether the test is still running (it ends on its own on a failure or timeout).
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Applies changed settings live (device, volume, suppression, gate).
    pub fn update(&self, settings: &AudioSettings) {
        self.control.update(settings);
    }

    /// Stops the test, waiting up to half a second for its thread.
    pub fn stop(self) {}
}

impl Drop for MicTest {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let deadline = Instant::now() + JOIN_BUDGET;
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

// ---- WASAPI ----

mod wasapi_io {
    use super::{Endpoints, OUTPUT_TARGET_FRAMES, RATE};
    use std::collections::VecDeque;
    use wasapi::{
        AudioCaptureClient, AudioClient, AudioRenderClient, DeviceEnumerator, Direction, Handle,
        SampleType, StreamMode, WaveFormat,
    };

    /// WASAPI buffer requested for both streams (100 ms; the latency is kept low by how
    /// much is written, not by the buffer's size).
    const BUFFER_HNS: i64 = 1_000_000;
    /// One wait for a capture packet.
    const WAIT_MS: u32 = 20;

    struct Mic {
        client: AudioClient,
        capture: AudioCaptureClient,
        event: Handle,
    }

    struct Output {
        client: AudioClient,
        render: AudioRenderClient,
    }

    /// Shared-mode WASAPI streams at 48 kHz stereo f32 with Windows' own format conversion
    /// (as the recorder captures), so any microphone works whatever its own rate and
    /// channels.
    pub(super) struct Wasapi {
        mic: Option<Mic>,
        output: Option<Output>,
        bytes: VecDeque<u8>,
        com: bool,
    }

    /// Initialises COM for the calling (test) thread; released when the endpoints drop.
    pub(super) fn open() -> Result<Wasapi, String> {
        if wasapi::initialize_mta().is_err() {
            return Err("Windows audio could not be initialised.".into());
        }
        Ok(Wasapi { mic: None, output: None, bytes: VecDeque::new(), com: true })
    }

    fn format() -> WaveFormat {
        WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None)
    }

    /// A message for the user from a WASAPI error when opening `what`.
    fn open_error(what: &str, err: &wasapi::WasapiError) -> String {
        const DEVICE_IN_USE: i32 = 0x8889_000A_u32 as i32;
        const NOT_FOUND: i32 = 0x8007_0490_u32 as i32;
        const DEVICE_INVALIDATED: i32 = 0x8889_0004_u32 as i32;
        match err {
            wasapi::WasapiError::Windows(e) if e.code().0 == DEVICE_IN_USE => {
                format!("The {what} is in use by another program in exclusive mode.")
            }
            wasapi::WasapiError::Windows(e)
                if e.code().0 == NOT_FOUND || e.code().0 == DEVICE_INVALIDATED =>
            {
                format!("The {what} is not connected.")
            }
            _ => format!("The {what} could not be opened ({err})."),
        }
    }

    impl Endpoints for Wasapi {
        fn open_output(&mut self) -> Result<(), String> {
            let opened = (|| -> Result<Output, wasapi::WasapiError> {
                let mut client = AudioClient::new_default_device_client(Direction::Render)?;
                let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
                client.initialize_client(&format(), Direction::Render, mode, None)?;
                let render = client.get_audiorenderclient()?;
                client.start_stream()?;
                Ok(Output { client, render })
            })();
            match opened {
                Ok(output) => {
                    self.output = Some(output);
                    Ok(())
                }
                Err(e) => Err(match e {
                    wasapi::WasapiError::Windows(ref w) if w.code().0 == 0x8007_0490_u32 as i32 => {
                        "There is no output device to play the microphone on.".to_string()
                    }
                    _ => open_error("output device", &e),
                }),
            }
        }

        fn open_mic(&mut self, device: &str) -> Result<(), String> {
            if let Some(old) = self.mic.take() {
                let _ = old.client.stop_stream();
            }
            self.bytes.clear();
            let opened = (|| -> Result<Mic, wasapi::WasapiError> {
                let mut client = DeviceEnumerator::new()?.get_device(device)?.get_iaudioclient()?;
                let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
                client.initialize_client(&format(), Direction::Capture, mode, None)?;
                let event = client.set_get_eventhandle()?;
                let capture = client.get_audiocaptureclient()?;
                client.start_stream()?;
                Ok(Mic { client, capture, event })
            })();
            let mic = opened.map_err(|e| open_error("microphone", &e))?;
            self.mic = Some(mic);
            Ok(())
        }

        fn read_mic(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
            let Some(mic) = &self.mic else { return Ok(()) };
            // A timeout only means no packet yet.
            let _ = mic.event.wait_for_event(WAIT_MS);
            let lost = |_| "The microphone was disconnected or stopped working.".to_string();
            while mic.capture.get_next_packet_size().map_err(lost)?.unwrap_or(0) > 0 {
                mic.capture.read_from_device_to_deque(&mut self.bytes).map_err(lost)?;
            }
            let whole = self.bytes.len() / 8 * 8;
            let (samples, _) = self.bytes.make_contiguous()[..whole].as_chunks::<4>();
            out.extend(samples.iter().map(|b| f32::from_le_bytes(*b)));
            self.bytes.drain(..whole);
            Ok(())
        }

        fn output_room(&mut self) -> Result<usize, String> {
            let Some(output) = &self.output else { return Ok(0) };
            let padding = output
                .client
                .get_current_padding()
                .map_err(|_| "The output device was disconnected.".to_string())?;
            Ok(OUTPUT_TARGET_FRAMES.saturating_sub(padding as usize))
        }

        fn write_output(&mut self, samples: &[f32]) -> Result<(), String> {
            let Some(output) = &self.output else { return Ok(()) };
            if samples.is_empty() {
                return Ok(());
            }
            let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            output
                .render
                .write_to_device(&bytes, None)
                .map_err(|_| "The output device was disconnected.".to_string())
        }
    }

    impl Drop for Wasapi {
        fn drop(&mut self) {
            if let Some(mic) = self.mic.take() {
                let _ = mic.client.stop_stream();
            }
            if let Some(output) = self.output.take() {
                let _ = output.client.stop_stream();
            }
            if self.com {
                // SAFETY: balances the successful initialisation in `open`; every COM
                // object of these endpoints was dropped above (the remaining fields hold
                // none).
                unsafe { wasapi::deinitialize() };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::tests::{noise, sine};
    use crate::audio::dsp::SILENCE_DB;
    use crate::types::{MicNoiseGate, MicNoiseSuppression};

    const OFF: FxSettings = FxSettings { suppression: false, gate: false, threshold_db: -45.0 };

    fn ms(n: usize) -> usize {
        RATE as usize / 1000 * n
    }

    // ---- monitor ----

    #[test]
    fn monitor_applies_the_volume_like_the_recorder_and_reports_levels_every_40_ms() {
        let mut monitor = Monitor::default();
        let input = sine(1000.0, 0.5, ms(80) + 100, 0);
        let mut levels = Vec::new();
        monitor.push(&input, 50, OFF, |l| levels.push(l));
        assert_eq!(levels.len(), 2, "80 ms is two 40 ms reports");
        // Volume 50: amplitude 0.25, RMS -15.05 dB.
        assert!((levels[0].reading.db + 15.05).abs() < 0.5, "{levels:?}");
        assert!(levels[0].gate_open);
        let mut out = Vec::new();
        monitor.pop(ms(10), &mut out);
        // Only the newest 20 ms (60..80 ms) are still queued.
        let mut expected = vec![0.0; ms(10) * 2];
        mix(&[(&input[ms(60) * 2..ms(70) * 2], 0.5)], &mut expected);
        assert_eq!(out, expected, "same arithmetic as the recorder's mix");
    }

    #[test]
    fn monitor_keeps_at_most_20_ms_waiting() {
        let mut monitor = Monitor::default();
        monitor.push(&sine(500.0, 0.1, ms(200), 0), 100, OFF, |_| {});
        assert_eq!(monitor.queued_frames(), MAX_QUEUE_FRAMES);
        // The newest audio is the one kept.
        let mut out = Vec::new();
        monitor.pop(MAX_QUEUE_FRAMES, &mut out);
        let input = sine(500.0, 0.1, ms(200), 0);
        assert_eq!(out, input[input.len() - MAX_QUEUE_FRAMES * 2..]);
    }

    #[test]
    fn monitor_meters_before_the_gate_so_a_closed_gate_still_shows_the_level() {
        let mut monitor = Monitor::default();
        let gate = FxSettings { suppression: false, gate: true, threshold_db: -30.0 };
        let mut last = None;
        monitor.push(&noise(0.01, ms(800), 3), 100, gate, |l| last = Some(l));
        let last = last.unwrap();
        assert!(!last.gate_open);
        assert!(last.reading.db > -50.0 && last.reading.db < -35.0, "{last:?}");
        let mut out = Vec::new();
        monitor.pop(ms(10), &mut out);
        assert!(out.iter().all(|s| *s == 0.0), "but nothing is played");
    }

    #[test]
    fn monitor_reset_drops_partial_and_queued_audio() {
        let mut monitor = Monitor::default();
        monitor.push(&sine(500.0, 0.1, ms(15), 0), 100, OFF, |_| {});
        assert_eq!(monitor.queued_frames(), ms(10));
        monitor.reset();
        assert_eq!(monitor.queued_frames(), 0);
        monitor.push(&sine(500.0, 0.1, ms(5), 0), 100, OFF, |_| {});
        assert_eq!(monitor.queued_frames(), 0, "the 5 ms left before the reset were dropped");
    }

    // ---- run loop with fake endpoints ----

    #[derive(Default)]
    struct Script {
        opened_mics: Vec<String>,
        written: Vec<f32>,
        reads: usize,
        fail_output: Option<String>,
        fail_mic: Option<String>,
        /// The read at which the microphone fails.
        fail_read_at: Option<usize>,
    }

    /// Delivers 10 ms of a 0.25 tone per read and always has room for it.
    struct Fake(Arc<Mutex<Script>>);

    impl Endpoints for Fake {
        fn open_output(&mut self) -> Result<(), String> {
            self.0.lock().unwrap().fail_output.clone().map_or(Ok(()), Err)
        }
        fn open_mic(&mut self, device: &str) -> Result<(), String> {
            let mut script = self.0.lock().unwrap();
            script.opened_mics.push(device.to_string());
            script.fail_mic.clone().map_or(Ok(()), Err)
        }
        fn read_mic(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
            std::thread::sleep(Duration::from_millis(2));
            let mut script = self.0.lock().unwrap();
            script.reads += 1;
            if script.fail_read_at == Some(script.reads) {
                return Err("The microphone was disconnected or stopped working.".into());
            }
            out.extend(sine(440.0, 0.25, ms(10), 0));
            Ok(())
        }
        fn output_room(&mut self) -> Result<usize, String> {
            Ok(OUTPUT_TARGET_FRAMES)
        }
        fn write_output(&mut self, samples: &[f32]) -> Result<(), String> {
            self.0.lock().unwrap().written.extend_from_slice(samples);
            Ok(())
        }
    }

    fn audio(mic: Option<&str>) -> AudioSettings {
        AudioSettings { microphone: mic.map(str::to_string), ..AudioSettings::default() }
    }

    type Ends = Arc<Mutex<Vec<MicTestEnd>>>;

    fn start_fake(
        script: &Arc<Mutex<Script>>,
        settings: &AudioSettings,
        max: Duration,
        playback: Arc<AtomicBool>,
    ) -> (Result<MicTest, String>, Ends, Arc<Mutex<Vec<LevelReport>>>) {
        let ends: Ends = Arc::default();
        let levels: Arc<Mutex<Vec<LevelReport>>> = Arc::default();
        let (s, e, l) = (script.clone(), ends.clone(), levels.clone());
        let test = MicTest::start_with(
            7,
            settings,
            max,
            move || Ok(Fake(s)),
            move || playback.load(Ordering::SeqCst),
            move |r| l.lock().unwrap().push(r),
            move |end| e.lock().unwrap().push(end),
        );
        (test, ends, levels)
    }

    fn wait_until(what: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !what() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(what(), "timed out waiting");
    }

    #[test]
    fn a_test_without_a_microphone_is_refused() {
        let script = Arc::new(Mutex::new(Script::default()));
        let (test, _, _) = start_fake(&script, &audio(None), MAX_DURATION, Arc::new(AtomicBool::new(true)));
        assert_eq!(test.err().as_deref(), Some("Choose a microphone first."));
    }

    #[test]
    fn opening_errors_are_returned_by_start_and_end_the_test() {
        for (output, mic) in [(Some("There is no output device."), None), (None, Some("The microphone is not connected."))] {
            let script = Arc::new(Mutex::new(Script {
                fail_output: output.map(str::to_string),
                fail_mic: mic.map(str::to_string),
                ..Script::default()
            }));
            let (test, ends, _) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, Arc::new(AtomicBool::new(true)));
            let expected = output.or(mic).unwrap().to_string();
            assert_eq!(test.err(), Some(expected.clone()));
            wait_until(|| !ends.lock().unwrap().is_empty());
            assert_eq!(*ends.lock().unwrap(), [MicTestEnd::Failed(expected)]);
        }
    }

    #[test]
    fn a_running_test_plays_reports_levels_and_stops_once_when_stopped() {
        let script = Arc::new(Mutex::new(Script::default()));
        let (test, ends, levels) =
            start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, Arc::new(AtomicBool::new(true)));
        let test = test.unwrap();
        assert_eq!(test.id(), 7);
        wait_until(|| levels.lock().unwrap().len() >= 3);
        assert!(test.is_running());
        let level = levels.lock().unwrap()[1];
        assert!(level.playback);
        // A 0.25 tone at volume 100: about -15 dB RMS.
        assert!((level.level.reading.db + 15.05).abs() < 0.5, "{level:?}");
        test.stop();
        assert_eq!(*ends.lock().unwrap(), [MicTestEnd::Stopped]);
        let script = script.lock().unwrap();
        assert!(script.written.iter().any(|s| *s != 0.0), "the tone was played");
        assert_eq!(script.opened_mics, ["{mic}"]);
    }

    #[test]
    fn a_test_times_out() {
        let script = Arc::new(Mutex::new(Script::default()));
        let (test, ends, _) =
            start_fake(&script, &audio(Some("{mic}")), Duration::from_millis(100), Arc::new(AtomicBool::new(true)));
        let test = test.unwrap();
        wait_until(|| !ends.lock().unwrap().is_empty());
        assert_eq!(*ends.lock().unwrap(), [MicTestEnd::TimedOut]);
        assert!(!test.is_running());
    }

    #[test]
    fn a_microphone_that_disappears_ends_the_test_with_a_message() {
        let script = Arc::new(Mutex::new(Script { fail_read_at: Some(5), ..Script::default() }));
        let (test, ends, _) =
            start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, Arc::new(AtomicBool::new(true)));
        let _test = test.unwrap();
        wait_until(|| !ends.lock().unwrap().is_empty());
        assert_eq!(
            *ends.lock().unwrap(),
            [MicTestEnd::Failed("The microphone was disconnected or stopped working.".into())]
        );
    }

    #[test]
    fn settings_apply_live_and_another_microphone_is_opened() {
        let script = Arc::new(Mutex::new(Script::default()));
        let (test, _, levels) =
            start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, Arc::new(AtomicBool::new(true)));
        let test = test.unwrap();
        wait_until(|| levels.lock().unwrap().len() >= 2);
        let changed = AudioSettings {
            microphone: Some("{other}".into()),
            mic_volume: 10,
            mic_noise_suppression: MicNoiseSuppression::Off,
            mic_noise_gate: MicNoiseGate { enabled: true, threshold_db: -10.0 },
            ..AudioSettings::default()
        };
        test.update(&changed);
        wait_until(|| script.lock().unwrap().opened_mics.len() == 2);
        let seen = levels.lock().unwrap().len();
        wait_until(|| levels.lock().unwrap().len() >= seen + 25);
        let last = *levels.lock().unwrap().last().unwrap();
        // Volume 10: about -35 dB, below the -10 dB threshold: the gate has closed.
        assert!((last.level.reading.db + 35.05).abs() < 0.5, "{last:?}");
        assert!(!last.level.gate_open);
        assert_eq!(script.lock().unwrap().opened_mics, ["{mic}", "{other}"]);
        test.stop();
    }

    #[test]
    fn playback_that_is_not_allowed_writes_silence_but_still_reports_levels() {
        let script = Arc::new(Mutex::new(Script::default()));
        let (test, _, levels) =
            start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, Arc::new(AtomicBool::new(false)));
        let test = test.unwrap();
        wait_until(|| levels.lock().unwrap().len() >= 3);
        test.stop();
        let levels = levels.lock().unwrap();
        assert!(levels.iter().all(|l| !l.playback && l.level.reading.db > SILENCE_DB));
        assert!(script.lock().unwrap().written.iter().all(|s| *s == 0.0));
    }

    /// Opens the real default microphone and output and checks that the test runs and
    /// stops. Plays silence only (playback not allowed), keeps nothing, logs no samples.
    #[test]
    #[ignore = "opens the real microphone and output device; run with --ignored"]
    fn real_devices_open_and_stop_with_silent_playback() {
        let mics = crate::audio::list_microphones().expect("list microphones");
        let Some(mic) = mics.iter().find(|m| m.is_default).or(mics.first()) else {
            println!("skipped: no microphone");
            return;
        };
        let reports = Arc::new(Mutex::new(0usize));
        let counter = reports.clone();
        let ends: Ends = Arc::default();
        let e = ends.clone();
        let test = MicTest::start(
            1,
            &audio(Some(&mic.id)),
            || false,
            move |_| *counter.lock().unwrap() += 1,
            move |end| e.lock().unwrap().push(end),
        )
        .expect("start");
        std::thread::sleep(Duration::from_millis(600));
        let begun = Instant::now();
        test.stop();
        println!("reports in 0.6 s: {}; stop took {:?}", reports.lock().unwrap(), begun.elapsed());
        assert!(*reports.lock().unwrap() >= 5);
        assert_eq!(*ends.lock().unwrap(), [MicTestEnd::Stopped]);
    }
}
