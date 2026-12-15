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
//! with suppression on), the playout cushion (about 25 ms in the output device and the
//! queue together, kept between 20 and 40 ms, see [`super::playout`]), plus the output
//! engine's period and the device: typically 50–80 ms, under 100 ms.
//!
//! The test's thread runs as a "Pro Audio" thread (MMCSS) and does not allocate or take a
//! contended lock per packet.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::dsp::{Blocks, Meter, MeterReading, BLOCK_FRAMES};
use super::level::Limiter;
use super::micfx::{apply_volume, FxControl, FxSettings, MicChain};
use super::mixer::{gain, MAX_VOLUME, RATE};
use super::monitor_mute::MuteBoard;
use super::playout::Playout;
use crate::types::AudioSettings;

/// The test stops by itself after this long.
pub const MAX_DURATION: Duration = Duration::from_secs(120);
/// A level is reported every this many blocks (40 ms: 25 a second).
const LEVEL_EVERY_BLOCKS: usize = 4;
/// How long `start` waits for the devices to open.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// How long stopping waits for the thread before detaching it.
const JOIN_BUDGET: Duration = Duration::from_millis(500);
/// A failed output is reopened (it follows a new default device) at most this often;
/// failing again sooner ends the test.
const REOPEN_INTERVAL: Duration = Duration::from_secs(1);

// ---- the processing (pure) ----

/// Microphone audio in, processed audio and levels out: volume (as the recorder applies
/// it, [`apply_volume`]: above 100 boosted and limited), then suppression and gate
/// ([`MicChain`]), then the playout cushion. The meter measures the level after the volume
/// and suppression and before the gate, which is what the gate compares with its
/// threshold.
#[derive(Default)]
pub struct Monitor {
    blocks: Blocks,
    /// The volume's limiter (engaged only above 100).
    limiter: Limiter,
    chain: MicChain,
    meter: Meter,
    scratch: Vec<f32>,
    playout: Playout,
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
        let Monitor { blocks, limiter, chain, meter, scratch, playout, blocks_since_level } = self;
        scratch.resize(BLOCK_FRAMES * 2, 0.0);
        let gain = gain(volume);
        blocks.push(captured, |block| {
            apply_volume(&[(&*block, gain)], limiter, scratch);
            chain.process(scratch, fx, |pre_gate| meter.add(pre_gate));
            playout.push(scratch);
            *blocks_since_level += 1;
            if *blocks_since_level == LEVEL_EVERY_BLOCKS {
                *blocks_since_level = 0;
                on_level(Level { reading: meter.reading(), gate_open: chain.gate_open() });
            }
        });
    }

    /// Replaces `out` with what to write to the output, which holds `padding` frames.
    pub fn fill(&mut self, padding: usize, out: &mut Vec<f32>) {
        self.playout.fill(padding, out);
    }

    /// While muted, silence is written in place of the sound (the level is still measured).
    pub fn set_muted(&mut self, muted: bool) {
        self.playout.set_muted(muted);
    }

    /// Frames processed and waiting for the output.
    pub fn queued_frames(&self) -> usize {
        self.playout.queued_frames()
    }

    /// After a device change: drops partial and queued audio and restarts the effects.
    pub fn reset(&mut self) {
        self.blocks.clear();
        self.limiter = Limiter::default();
        self.chain.reset();
        self.playout.reset();
        self.blocks_since_level = 0;
    }

    /// After the output was emptied or reopened: starts the cushion again.
    pub fn reset_output(&mut self) {
        self.playout.reset();
    }
}

// ---- control ----

/// What a running test uses, changed live from settings.
pub struct MicTestControl {
    device: Mutex<String>,
    /// Bumped whenever `device` changes, so the loop only locks it then.
    device_gen: AtomicU64,
    volume: AtomicU8,
    fx: FxControl,
    stop: AtomicBool,
    /// Never play (a debug aid: `OVERWORLD_MIC_TEST_SILENT` in debug builds).
    silent: bool,
}

impl MicTestControl {
    fn new(device: String, settings: &AudioSettings, silent: bool) -> MicTestControl {
        MicTestControl {
            device: Mutex::new(device),
            device_gen: AtomicU64::new(0),
            volume: AtomicU8::new(settings.mic_volume.min(MAX_VOLUME)),
            fx: FxControl::new(FxSettings::from_audio(settings)),
            stop: AtomicBool::new(false),
            silent,
        }
    }

    /// Applies new settings: volume and effects at once; another microphone is opened on
    /// the next round of the loop. No microphone keeps the current one (the caller stops
    /// the test instead).
    pub fn update(&self, settings: &AudioSettings) {
        self.volume.store(settings.mic_volume.min(MAX_VOLUME), Ordering::SeqCst);
        self.fx.set(FxSettings::from_audio(settings));
        if let Some(device) = &settings.microphone {
            let mut current = self.device.lock().unwrap_or_else(|p| p.into_inner());
            if *current != *device {
                current.clone_from(device);
                self.device_gen.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    /// A gate threshold to try, not saved (while the slider is dragged).
    pub fn preview_threshold(&self, threshold_db: f32) {
        self.fx.set_threshold(threshold_db);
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
    /// [`super::monitor_mute`]).
    pub playback: bool,
}

// ---- endpoints ----

/// The microphone and output the run loop talks to: WASAPI in the app, fakes in tests.
pub(crate) trait Endpoints {
    /// Opens the output (the default render device), replacing one opened before.
    fn open_output(&mut self) -> Result<(), String>;
    /// Opens the microphone `device`, closing one opened before.
    fn open_mic(&mut self, device: &str) -> Result<(), String>;
    /// Waits briefly (about 10–20 ms) for captured audio and appends what arrived
    /// (interleaved stereo at 48 kHz) to `out`.
    fn read_mic(&mut self, out: &mut Vec<f32>) -> Result<(), String>;
    /// Frames in the output's buffer not yet played.
    fn output_padding(&mut self) -> Result<usize, String>;
    /// Writes interleaved stereo frames to the output.
    fn write_output(&mut self, samples: &[f32]) -> Result<(), String>;
    /// Throws away everything written and not yet played.
    fn flush_output(&mut self) -> Result<(), String>;
}

/// Runs a test until it is stopped, times out or fails. `ready` is called once, with the
/// result of opening the devices; on an error there the test ends at once.
///
/// Before every write the loop asks `board` whether a capture could record Overworld's
/// sound; when a new capture appears it empties the output and acknowledges, and writes
/// silence while any is open.
pub(crate) fn run(
    control: &MicTestControl,
    io: &mut dyn Endpoints,
    max_duration: Duration,
    board: &Arc<MuteBoard>,
    on_level: &mut dyn FnMut(LevelReport),
    ready: impl FnOnce(Result<(), String>),
) -> MicTestEnd {
    let mut device_gen = control.device_gen.load(Ordering::SeqCst);
    let mut device = control.device();
    if let Err(message) = io.open_output().and_then(|()| io.open_mic(&device)) {
        ready(Err(message.clone()));
        return MicTestEnd::Failed(message);
    }
    ready(Ok(()));
    // Registered only now: nothing has been written yet, and a device open that hangs must
    // not make every guarded capture wait the full acknowledgement timeout. A capture that
    // opened meanwhile is seen as open by the first `state` below, so the test stays silent.
    let _monitoring = board.monitor();
    let mut seen_epoch = board.state().1;
    // A capture that registered between `monitor` and `state` must not wait for an
    // acknowledgement that would never come: nothing has been written yet, and the first
    // `state` in the loop sees it open, so the test starts muted.
    board.acknowledge(seen_epoch);
    let started = Instant::now();
    let mut monitor = Monitor::default();
    let mut captured = Vec::with_capacity(BLOCK_FRAMES * 8);
    let mut out = Vec::with_capacity(BLOCK_FRAMES * 8);
    let mut playback = !control.silent && !board.state().0;
    let mut last_reopen: Option<Instant> = None;
    loop {
        if control.stopped() {
            return MicTestEnd::Stopped;
        }
        if started.elapsed() >= max_duration {
            return MicTestEnd::TimedOut;
        }
        let wanted_gen = control.device_gen.load(Ordering::SeqCst);
        if wanted_gen != device_gen {
            device_gen = wanted_gen;
            device = control.device();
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

        let (capture_open, epoch) = board.state();
        let written = (|| -> Result<(), String> {
            if epoch != seen_epoch {
                if capture_open {
                    io.flush_output()?;
                    monitor.reset_output();
                }
                board.acknowledge(epoch);
                seen_epoch = epoch;
            }
            playback = !control.silent && !capture_open;
            monitor.set_muted(!playback);
            let padding = io.output_padding()?;
            monitor.fill(padding, &mut out);
            io.write_output(&out)
        })();
        if let Err(message) = written {
            // The output failed (unplugged, or the default device changed under a stream
            // that could not follow): open the default output again, once a second at most.
            if last_reopen.is_some_and(|t| t.elapsed() < REOPEN_INTERVAL) || io.open_output().is_err() {
                return MicTestEnd::Failed(message);
            }
            last_reopen = Some(Instant::now());
            monitor.reset_output();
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
    /// The output plays silence while a capture could record it (see
    /// [`super::monitor_mute`]) or when `silent`; the level is still reported. `on_level`
    /// runs on the test's thread every 40 ms and `on_end` once when it ends (also when
    /// stopped); neither may block.
    pub fn start(
        id: u64,
        settings: &AudioSettings,
        silent: bool,
        on_level: impl FnMut(LevelReport) + Send + 'static,
        on_end: impl FnOnce(MicTestEnd) + Send + 'static,
    ) -> Result<MicTest, String> {
        MicTest::start_with(id, settings, silent, MAX_DURATION, wasapi_io::open, MuteBoard::global(), on_level, on_end)
    }

    /// [`MicTest::start`] with the endpoints, the time limit and the mute board passed in.
    /// `endpoints` runs on the test's thread (after COM is initialised for the real ones).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_with<E: Endpoints + 'static>(
        id: u64,
        settings: &AudioSettings,
        silent: bool,
        max_duration: Duration,
        endpoints: impl FnOnce() -> Result<E, String> + Send + 'static,
        board: Arc<MuteBoard>,
        mut on_level: impl FnMut(LevelReport) + Send + 'static,
        on_end: impl FnOnce(MicTestEnd) + Send + 'static,
    ) -> Result<MicTest, String> {
        let device = settings
            .microphone
            .clone()
            .ok_or_else(|| "Choose a microphone first.".to_string())?;
        let control = Arc::new(MicTestControl::new(device, settings, silent));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_control = control.clone();
        let thread = std::thread::Builder::new()
            .name("overworld-mic-test".into())
            .spawn(move || {
                let ready = move |result: Result<(), String>| {
                    let _ = ready_tx.send(result);
                };
                let end = match endpoints() {
                    Ok(mut io) => run(&thread_control, &mut io, max_duration, &board, &mut on_level, ready),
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

    /// Tries a gate threshold live without saving it.
    pub fn preview_threshold(&self, threshold_db: f32) {
        self.control.preview_threshold(threshold_db);
    }

    /// Stops the test, waiting up to half a second for its thread.
    pub fn stop(self) {}

    #[cfg(test)]
    pub(crate) fn volume(&self) -> u8 {
        self.control.volume.load(Ordering::SeqCst)
    }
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

/// A test running on fake devices that deliver a tone and take anything (for tests of
/// the code around it).
#[cfg(test)]
pub(crate) fn fake_test(id: u64, settings: &AudioSettings) -> MicTest {
    let script = Arc::new(Mutex::new(tests::Script::default()));
    MicTest::start_with(id, settings, true, MAX_DURATION, move || Ok(tests::Fake(script)), Arc::new(MuteBoard::default()), |_| {}, |_| {})
        .expect("fake devices open")
}

// ---- WASAPI ----

mod wasapi_io {
    use super::{Endpoints, RATE};
    use std::collections::VecDeque;
    use wasapi::{
        AudioCaptureClient, AudioClient, AudioRenderClient, DeviceEnumerator, Direction, Handle,
        SampleType, StreamMode, WaveFormat,
    };
    use windows::core::w;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};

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
    /// channels. The output is opened through the default render device's interface, so
    /// Windows moves it to a new default device by itself.
    pub(super) struct Wasapi {
        mic: Option<Mic>,
        output: Option<Output>,
        bytes: VecDeque<u8>,
        out_bytes: Vec<u8>,
        com: bool,
        mmcss: Option<HANDLE>,
    }

    /// Initialises COM for the calling (test) thread and registers it with the multimedia
    /// scheduler as a "Pro Audio" thread; both are undone when the endpoints drop.
    pub(super) fn open() -> Result<Wasapi, String> {
        if wasapi::initialize_mta().is_err() {
            return Err("Windows audio could not be initialised.".into());
        }
        let mut task = 0u32;
        // SAFETY: a static wide string and a valid out pointer; the handle is reverted on
        // this same thread in `Drop`.
        let mmcss = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok();
        if mmcss.is_none() {
            crate::applog::warn("microphone test: could not raise the thread's audio priority");
        }
        Ok(Wasapi {
            mic: None,
            output: None,
            bytes: VecDeque::with_capacity(64 * 1024),
            out_bytes: Vec::with_capacity(64 * 1024),
            com: true,
            mmcss,
        })
    }

    fn format() -> WaveFormat {
        WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None)
    }

    const OUTPUT_LOST: &str = "The output device was disconnected.";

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
            if let Some(old) = self.output.take() {
                let _ = old.client.stop_stream();
            }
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

        fn output_padding(&mut self) -> Result<usize, String> {
            let Some(output) = &self.output else { return Ok(usize::MAX / 2) };
            let padding = output.client.get_current_padding().map_err(|_| OUTPUT_LOST.to_string())?;
            Ok(padding as usize)
        }

        fn write_output(&mut self, samples: &[f32]) -> Result<(), String> {
            let Some(output) = &self.output else { return Ok(()) };
            if samples.is_empty() {
                return Ok(());
            }
            self.out_bytes.clear();
            self.out_bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
            output.render.write_to_device(&self.out_bytes, None).map_err(|_| OUTPUT_LOST.to_string())
        }

        fn flush_output(&mut self) -> Result<(), String> {
            let Some(output) = &self.output else { return Ok(()) };
            let lost = |_| OUTPUT_LOST.to_string();
            output.client.stop_stream().map_err(lost)?;
            output.client.reset_stream().map_err(lost)?;
            output.client.start_stream().map_err(lost)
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
            if let Some(handle) = self.mmcss.take() {
                // SAFETY: the handle came from AvSetMmThreadCharacteristicsW on this thread.
                let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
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
pub(crate) mod tests {
    use super::*;
    use crate::audio::dsp::tests::{noise, sine};
    use crate::audio::dsp::SILENCE_DB;
    use crate::audio::mixer::mix;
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

        let mut monitor = Monitor::default();
        monitor.push(&input[..ms(20) * 2], 50, OFF, |_| {});
        let mut out = Vec::new();
        // An output already holding 15 ms takes the first 10 ms block as it is.
        monitor.fill(ms(15), &mut out);
        let mut expected = vec![0.0; ms(10) * 2];
        mix(&[(&input[..ms(10) * 2], 0.5)], &mut expected);
        assert_eq!(out, expected, "same arithmetic as the recorder's mix");
    }

    #[test]
    fn monitor_meters_and_plays_the_boosted_level_above_100() {
        let mut monitor = Monitor::default();
        let input = sine(1000.0, 0.25, ms(80), 0);
        let mut levels = Vec::new();
        monitor.push(&input, 200, OFF, |l| levels.push(l));
        // Volume 200: amplitude 0.5, RMS -9.03 dB (6 dB above the -15.05 dB at 100).
        assert!((levels[0].reading.db + 9.03).abs() < 0.5, "{levels:?}");
        let mut monitor = Monitor::default();
        monitor.push(&input[..ms(20) * 2], 200, OFF, |_| {});
        let mut out = Vec::new();
        monitor.fill(ms(15), &mut out);
        assert!(!out.is_empty() && out.iter().zip(&input).all(|(o, i)| *o == i * 2.0), "played twice as loud");

        // A full-scale microphone at 200 is limited, never clipped.
        let mut monitor = Monitor::default();
        monitor.push(&sine(300.0, 1.0, ms(200), 0), 200, OFF, |_| {});
        let mut out = Vec::new();
        monitor.fill(ms(15), &mut out);
        assert!(!out.is_empty() && out.iter().all(|s| s.abs() <= crate::audio::level::LIMIT));
    }

    #[test]
    fn a_boosted_volume_is_kept_by_the_control() {
        let settings = AudioSettings { microphone: Some("{mic}".into()), mic_volume: 200, ..AudioSettings::default() };
        let test = fake_test(1, &settings);
        assert_eq!(test.volume(), 200);
        test.update(&AudioSettings { mic_volume: 150, ..settings });
        assert_eq!(test.volume(), 150);
        test.stop();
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
        monitor.fill(ms(15), &mut out);
        // (The first 2 ms fade out of the oldest audio, from before the gate closed: the
        // queue was cut back to its newest 40 ms.)
        let after_splice = &out[crate::audio::micfx::SPLICE_FRAMES * 2..];
        assert!(!after_splice.is_empty() && after_splice.iter().all(|s| *s == 0.0), "but nothing is played");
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

    #[derive(Debug, Clone, PartialEq)]
    enum Event {
        /// A write, and whether it was all silence.
        Write { silent: bool },
        Flush,
        OpenOutput,
    }

    #[derive(Default)]
    pub(crate) struct Script {
        opened_mics: Vec<String>,
        written: Vec<f32>,
        events: Vec<Event>,
        reads: usize,
        fail_output: Option<String>,
        fail_mic: Option<String>,
        /// The read at which the microphone fails.
        fail_read_at: Option<usize>,
        /// Writes from this one on fail (the output went away).
        fail_write_from: Option<usize>,
        /// Whether the output can be opened again after `fail_write_from`.
        reopen_fails: bool,
        /// How long opening the output takes (a device that is slow to answer).
        open_delay: Duration,
    }

    /// Delivers 10 ms of a 0.25 tone per read; the output always holds 15 ms.
    pub(crate) struct Fake(pub(crate) Arc<Mutex<Script>>);

    impl Endpoints for Fake {
        fn open_output(&mut self) -> Result<(), String> {
            let delay = self.0.lock().unwrap().open_delay;
            std::thread::sleep(delay);
            let mut script = self.0.lock().unwrap();
            let reopening = script.events.contains(&Event::OpenOutput);
            script.events.push(Event::OpenOutput);
            if reopening && script.fail_write_from.is_some() {
                if script.reopen_fails {
                    return Err("gone".into());
                }
                script.fail_write_from = None;
            }
            script.fail_output.clone().map_or(Ok(()), Err)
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
        fn output_padding(&mut self) -> Result<usize, String> {
            Ok(ms(15))
        }
        fn write_output(&mut self, samples: &[f32]) -> Result<(), String> {
            let mut script = self.0.lock().unwrap();
            let writes = script.events.iter().filter(|e| matches!(e, Event::Write { .. })).count();
            if script.fail_write_from.is_some_and(|n| writes >= n) {
                return Err("The output device was disconnected.".into());
            }
            script.events.push(Event::Write { silent: samples.iter().all(|s| *s == 0.0) });
            script.written.extend_from_slice(samples);
            Ok(())
        }
        fn flush_output(&mut self) -> Result<(), String> {
            self.0.lock().unwrap().events.push(Event::Flush);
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
        board: Arc<MuteBoard>,
    ) -> (Result<MicTest, String>, Ends, Arc<Mutex<Vec<LevelReport>>>) {
        let ends: Ends = Arc::default();
        let levels: Arc<Mutex<Vec<LevelReport>>> = Arc::default();
        let (s, e, l) = (script.clone(), ends.clone(), levels.clone());
        let test = MicTest::start_with(
            7,
            settings,
            false,
            max,
            move || Ok(Fake(s)),
            board,
            move |r| l.lock().unwrap().push(r),
            move |end| e.lock().unwrap().push(end),
        );
        (test, ends, levels)
    }

    fn board() -> Arc<MuteBoard> {
        Arc::new(MuteBoard::default())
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
        let (test, _, _) = start_fake(&script, &audio(None), MAX_DURATION, board());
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
            let (test, ends, _) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board());
            let expected = output.or(mic).unwrap().to_string();
            assert_eq!(test.err(), Some(expected.clone()));
            wait_until(|| !ends.lock().unwrap().is_empty());
            assert_eq!(*ends.lock().unwrap(), [MicTestEnd::Failed(expected)]);
        }
    }

    #[test]
    fn a_running_test_plays_reports_levels_and_stops_once_when_stopped() {
        let script = Arc::new(Mutex::new(Script::default()));
        let (test, ends, levels) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board());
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
        let (test, ends, _) = start_fake(&script, &audio(Some("{mic}")), Duration::from_millis(100), board());
        let test = test.unwrap();
        wait_until(|| !ends.lock().unwrap().is_empty());
        assert_eq!(*ends.lock().unwrap(), [MicTestEnd::TimedOut]);
        assert!(!test.is_running());
    }

    #[test]
    fn a_microphone_that_disappears_ends_the_test_with_a_message() {
        let script = Arc::new(Mutex::new(Script { fail_read_at: Some(5), ..Script::default() }));
        let (test, ends, _) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board());
        let _test = test.unwrap();
        wait_until(|| !ends.lock().unwrap().is_empty());
        assert_eq!(
            *ends.lock().unwrap(),
            [MicTestEnd::Failed("The microphone was disconnected or stopped working.".into())]
        );
    }

    #[test]
    fn a_failed_output_is_reopened_once_and_ends_the_test_if_it_stays_gone() {
        let script = Arc::new(Mutex::new(Script { fail_write_from: Some(5), ..Script::default() }));
        let (test, ends, levels) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board());
        let test = test.unwrap();
        wait_until(|| levels.lock().unwrap().len() >= 6);
        assert!(test.is_running(), "a new default output was opened");
        let opens = script.lock().unwrap().events.iter().filter(|e| **e == Event::OpenOutput).count();
        assert_eq!(opens, 2);
        test.stop();
        assert_eq!(*ends.lock().unwrap(), [MicTestEnd::Stopped]);

        let script = Arc::new(Mutex::new(Script { fail_write_from: Some(5), reopen_fails: true, ..Script::default() }));
        let (test, ends, _) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board());
        let _test = test.unwrap();
        wait_until(|| !ends.lock().unwrap().is_empty());
        assert_eq!(*ends.lock().unwrap(), [MicTestEnd::Failed("The output device was disconnected.".into())]);
    }

    #[test]
    fn settings_apply_live_and_another_microphone_is_opened() {
        let script = Arc::new(Mutex::new(Script::default()));
        let (test, _, levels) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board());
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
        // A previewed threshold below the level opens it again, without new settings.
        test.preview_threshold(-50.0);
        let seen = levels.lock().unwrap().len();
        wait_until(|| levels.lock().unwrap().len() >= seen + 3);
        assert!(levels.lock().unwrap().last().unwrap().level.gate_open);
        test.update(&changed);
        assert_eq!(script.lock().unwrap().opened_mics, ["{mic}", "{other}"], "same device: not reopened");
        test.stop();
    }

    #[test]
    fn while_a_capture_could_record_it_the_test_writes_silence_but_still_reports_levels() {
        let script = Arc::new(Mutex::new(Script::default()));
        let board = board();
        let guard = board.capture();
        let (test, _, levels) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board.clone());
        let test = test.unwrap();
        wait_until(|| levels.lock().unwrap().len() >= 3);
        test.stop();
        drop(guard);
        let levels = levels.lock().unwrap();
        assert!(levels.iter().all(|l| !l.playback && l.level.reading.db > SILENCE_DB));
        assert!(script.lock().unwrap().written.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn a_capture_that_starts_during_the_test_empties_the_output_before_it_opens() {
        let script = Arc::new(Mutex::new(Script::default()));
        let board = board();
        let (test, _, levels) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board.clone());
        let test = test.unwrap();
        wait_until(|| script.lock().unwrap().written.iter().any(|s| *s != 0.0));
        let guard = board.capture();
        // The capture may open now: the output was emptied, and only silence follows.
        let at_open = script.lock().unwrap().events.clone();
        let flush = at_open.iter().rposition(|e| *e == Event::Flush).expect("emptied before the capture opened");
        assert!(at_open[flush..].iter().all(|e| !matches!(e, Event::Write { silent: false })));
        let seen = levels.lock().unwrap().len();
        wait_until(|| levels.lock().unwrap().len() >= seen + 3);
        assert!(!levels.lock().unwrap().last().unwrap().playback);
        let events = script.lock().unwrap().events.clone();
        assert!(events[flush..].iter().all(|e| !matches!(e, Event::Write { silent: false })));
        // Closed again: playback resumes.
        drop(guard);
        wait_until(|| script.lock().unwrap().events.last() == Some(&Event::Write { silent: false }));
        test.stop();
    }

    #[test]
    fn a_test_whose_devices_are_still_opening_never_holds_up_a_capture() {
        let script = Arc::new(Mutex::new(Script { open_delay: Duration::from_millis(600), ..Script::default() }));
        let board = board();
        let starting = {
            let (script, board) = (script.clone(), board.clone());
            std::thread::spawn(move || {
                let (test, _, levels) = start_fake(&script, &audio(Some("{mic}")), MAX_DURATION, board);
                (test, levels)
            })
        };
        // The output is still opening: nothing plays yet, so a capture need not wait.
        std::thread::sleep(Duration::from_millis(150));
        let asked = Instant::now();
        let guard = board.capture();
        let waited = asked.elapsed();
        assert!(waited < Duration::from_millis(100), "a capture waited {waited:?} for a test still opening");
        let (test, levels) = starting.join().unwrap();
        let test = test.unwrap();
        // Opened while the capture was open: the test plays nothing.
        wait_until(|| levels.lock().unwrap().len() >= 3);
        assert!(levels.lock().unwrap().iter().all(|l| !l.playback));
        test.stop();
        drop(guard);
    }

    /// Opens the real default microphone and output and checks that the test runs and
    /// stops. Plays silence only (`silent`), keeps nothing, logs no samples.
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
            true,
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
