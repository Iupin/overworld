//! Capture sources: one thread per source, each capturing 48 kHz stereo f32 into its own
//! ring buffer. Also the pure matching of allowed apps to running processes.
//!
//! Process audio is captured only through WASAPI process loopback: no process is opened,
//! attached to or injected into here.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use super::mixer::RATE;

/// `(allowed exe, pid)` for every process in `procs` whose exe file name matches an
/// allowed app (case-insensitive), in `allowed` order, leaving out pids in `game_pids` so
/// that the game (whose process tree is already captured) is never captured twice.
pub fn pids_for_apps(
    allowed: &[String],
    procs: &[(u32, String /*exe file name*/)],
    game_pids: &[u32],
) -> Vec<(String, u32)> {
    allowed
        .iter()
        .flat_map(|app| {
            let app_lower = app.to_lowercase();
            procs
                .iter()
                .filter(move |(pid, exe)| {
                    exe.to_lowercase() == app_lower && !game_pids.contains(pid)
                })
                .map(move |(pid, _)| (app.clone(), *pid))
        })
        .collect()
}

/// Frames a ring must hold before the writer starts taking from it (30 ms). Absorbs the
/// jitter between WASAPI packets and writer ticks.
const PRIME_FRAMES: usize = 1_440;
/// Frames a ring holds at most (200 ms); older samples are dropped beyond that.
const MAX_FRAMES: usize = (RATE as usize) / 5;

/// A source's buffered interleaved stereo samples, filled by its capture thread and
/// drained by the writer.
#[derive(Debug, Default)]
pub struct Ring {
    samples: VecDeque<f32>,
    /// The writer takes samples only while primed. A ring becomes primed once it holds
    /// [`PRIME_FRAMES`] (keeping only the newest that many, so latency stays bounded) and
    /// stops being primed when it runs short.
    primed: bool,
}

impl Ring {
    /// Appends interleaved stereo samples, dropping the oldest beyond [`MAX_FRAMES`].
    pub fn push(&mut self, samples: &[f32]) {
        self.samples.extend(samples.iter().copied());
        let excess = self.samples.len().saturating_sub(MAX_FRAMES * 2);
        self.samples.drain(..excess);
    }

    /// Replaces `out` with up to `frames` stereo frames. Returns fewer (possibly none)
    /// while priming or when the ring runs short; the writer treats the rest as silence.
    pub fn take(&mut self, frames: usize, out: &mut Vec<f32>) {
        out.clear();
        if !self.primed {
            if self.samples.len() < PRIME_FRAMES * 2 {
                return;
            }
            let excess = self.samples.len() - PRIME_FRAMES * 2;
            self.samples.drain(..excess);
            self.primed = true;
        }
        let n = self.samples.len().min(frames * 2) & !1;
        out.extend(self.samples.drain(..n));
        if n < frames * 2 {
            self.primed = false;
        }
    }
}

/// A ring shared between a capture thread and the writer.
pub type SharedRing = Arc<Mutex<Ring>>;

/// Locks a ring, recovering from a poisoned lock (a ring holds no invariant a panic can
/// break).
pub fn lock_ring(ring: &SharedRing) -> MutexGuard<'_, Ring> {
    ring.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What a source captures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// Loopback of the default render endpoint (follows the default device).
    SystemLoopback,
    /// Process loopback of a process and its children.
    Process(u32),
    /// A capture endpoint by WASAPI device id.
    Microphone(String),
}

/// Life cycle of a source thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceState {
    Starting,
    Running,
    /// Failed to start, or died; the thread has ended.
    Failed,
    /// Ended because it was asked to stop.
    Stopped,
}

const STARTING: u8 = 0;
const RUNNING: u8 = 1;
const FAILED: u8 = 2;
const STOPPED: u8 = 3;

/// A running capture thread and its ring.
pub struct Source {
    pub kind: SourceKind,
    pub ring: SharedRing,
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl Source {
    /// Starts capturing `kind` on a new thread. A failure to start shows as
    /// [`SourceState::Failed`], never as an error here.
    pub fn spawn(kind: SourceKind) -> Source {
        let ring = SharedRing::default();
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(AtomicU8::new(STARTING));
        let thread = {
            let (kind, ring, stop, state) =
                (kind.clone(), ring.clone(), stop.clone(), state.clone());
            std::thread::Builder::new().name("overworld-audio-source".into()).spawn(move || {
                let ended = match capture_thread(&kind, &ring, &stop, &state) {
                    Ok(()) => STOPPED,
                    Err(_) => FAILED,
                };
                state.store(ended, Ordering::SeqCst);
            })
        };
        let thread = match thread {
            Ok(handle) => Some(handle),
            Err(_) => {
                state.store(FAILED, Ordering::SeqCst);
                None
            }
        };
        Source { kind, ring, stop, state, thread }
    }

    pub fn state(&self) -> SourceState {
        match self.state.load(Ordering::SeqCst) {
            STARTING => SourceState::Starting,
            RUNNING => SourceState::Running,
            FAILED => SourceState::Failed,
            _ => SourceState::Stopped,
        }
    }

    /// Asks the thread to stop without waiting for it.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Stops the thread and waits for it (at most one capture wait, about 50 ms, once
    /// the stream has started).
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.request_stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Initialises COM for this thread, captures until `stop`, and closes COM again after
/// every COM object is dropped.
fn capture_thread(
    kind: &SourceKind,
    ring: &SharedRing,
    stop: &AtomicBool,
    state: &AtomicU8,
) -> Result<(), String> {
    let init = wasapi::initialize_mta();
    if init.is_err() {
        return Err(format!("COM initialisation failed: {init:?}"));
    }
    let result = capture(kind, ring, stop, state).map_err(|e| e.to_string());
    // SAFETY: balances the successful initialisation above; `capture` has returned, so
    // every COM object it created is dropped.
    unsafe { wasapi::deinitialize() };
    result
}

/// How long one wait for a WASAPI packet lasts before `stop` is checked again.
const WAIT_MS: u32 = 50;
/// WASAPI buffer length requested, in 100 ns units (100 ms).
const BUFFER_HNS: i64 = 1_000_000;

fn capture(
    kind: &SourceKind,
    ring: &SharedRing,
    stop: &AtomicBool,
    state: &AtomicU8,
) -> Result<(), wasapi::WasapiError> {
    use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

    let mut client = match kind {
        SourceKind::SystemLoopback => AudioClient::new_default_device_client(Direction::Render)?,
        SourceKind::Process(pid) => AudioClient::new_application_loopback_client(*pid, true)?,
        SourceKind::Microphone(id) => {
            DeviceEnumerator::new()?.get_device(id)?.get_iaudioclient()?
        }
    };
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;
    client.start_stream()?;
    state.store(RUNNING, Ordering::SeqCst);

    let mut bytes: VecDeque<u8> = VecDeque::new();
    let mut samples: Vec<f32> = Vec::new();
    let result = loop {
        if stop.load(Ordering::SeqCst) {
            break Ok(());
        }
        // A timeout only means no packet yet (silence on a loopback): drain anyway.
        let _ = event.wait_for_event(WAIT_MS);
        let drained = drain_packets(&capture, &mut bytes);
        if let Err(err) = drained {
            break Err(err);
        }
        if bytes.is_empty() {
            continue;
        }
        samples.clear();
        let (whole_samples, _) = bytes.make_contiguous().as_chunks::<4>();
        samples.extend(whole_samples.iter().map(|b| f32::from_le_bytes(*b)));
        bytes.clear();
        lock_ring(ring).push(&samples);
    };
    let _ = client.stop_stream();
    result
}

/// Reads every packet WASAPI has ready into `bytes`.
fn drain_packets(
    capture: &wasapi::AudioCaptureClient,
    bytes: &mut VecDeque<u8>,
) -> Result<(), wasapi::WasapiError> {
    while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
        capture.read_from_device_to_deque(bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn procs() -> Vec<(u32, String)> {
        vec![(1, "Discord.exe".into()), (2, "Discord.exe".into()), (3, "game.exe".into())]
    }

    #[test]
    fn pids_for_apps_matches_every_process_of_an_app_case_insensitively() {
        let found = pids_for_apps(&["discord.exe".into()], &procs(), &[3]);
        assert_eq!(found, vec![("discord.exe".into(), 1), ("discord.exe".into(), 2)]);
    }

    #[test]
    fn pids_for_apps_excludes_the_games_pids() {
        let found = pids_for_apps(&["game.exe".into(), "discord.exe".into()], &procs(), &[3, 2]);
        assert_eq!(found, vec![("discord.exe".into(), 1)]);
    }

    #[test]
    fn pids_for_apps_ignores_apps_that_are_not_running() {
        assert!(pids_for_apps(&["obs64.exe".into()], &procs(), &[]).is_empty());
    }

    fn frames(n: usize, value: f32) -> Vec<f32> {
        vec![value; n * 2]
    }

    #[test]
    fn ring_gives_nothing_until_primed_then_keeps_only_the_newest_prime() {
        let mut ring = Ring::default();
        let mut out = Vec::new();
        ring.push(&frames(PRIME_FRAMES - 1, 0.1));
        ring.take(480, &mut out);
        assert!(out.is_empty());

        ring.push(&frames(PRIME_FRAMES, 0.2));
        ring.take(480, &mut out);
        assert_eq!(out, frames(480, 0.2));
        assert_eq!(ring.samples.len(), (PRIME_FRAMES - 480) * 2);
    }

    #[test]
    fn ring_that_runs_short_gives_what_it_has_and_primes_again() {
        let mut ring = Ring::default();
        let mut out = Vec::new();
        ring.push(&frames(PRIME_FRAMES, 0.3));
        ring.take(PRIME_FRAMES - 100, &mut out);
        ring.take(480, &mut out);
        assert_eq!(out.len(), 200);
        ring.push(&frames(480, 0.4));
        ring.take(480, &mut out);
        assert!(out.is_empty(), "must prime again after running short");
    }

    #[test]
    fn ring_drops_the_oldest_beyond_its_cap() {
        let mut ring = Ring::default();
        ring.push(&frames(MAX_FRAMES, 0.1));
        ring.push(&frames(10, 0.9));
        assert_eq!(ring.samples.len(), MAX_FRAMES * 2);
        assert_eq!(ring.samples.back(), Some(&0.9));
        assert_eq!(ring.samples.front(), Some(&0.1));
    }
}
