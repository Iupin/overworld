//! Capture sources: one thread per source, each capturing 48 kHz stereo f32 into its own
//! ring buffer. Also the pure matching of allowed apps to running processes.
//!
//! Process audio is captured only through WASAPI process loopback: no process is opened,
//! attached to or injected into here.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::mixer::{RATE, TICK_FRAMES};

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
/// Backlog a primed ring may hold beyond [`PRIME_FRAMES`] plus the frames the writer owes
/// in the current wake before the oldest samples are dropped back to that level. Keeps a
/// source whose clock runs slightly fast, or that delivered a burst, aligned with the
/// other slots. Three ticks (30 ms): one for the part of a tick that has elapsed but is
/// not yet due (the writer wakes about every 15.6 ms, the default timer, and counts whole
/// 10 ms ticks), one for a WASAPI packet that arrived before its time, and one to spare.
const DRIFT_MARGIN_FRAMES: usize = 3 * TICK_FRAMES;
/// Frames a ring holds at most (200 ms); older samples are dropped beyond that.
const MAX_FRAMES: usize = (RATE as usize) / 5;

/// A source's buffered interleaved stereo samples, filled by its capture thread and
/// drained by the writer.
#[derive(Debug, Default)]
pub struct Ring {
    samples: VecDeque<f32>,
    /// The writer takes samples only while primed. A ring becomes primed in [`Ring::trim`]
    /// once it holds [`PRIME_FRAMES`] and stops being primed when it runs short.
    primed: bool,
}

impl Ring {
    /// Appends interleaved stereo samples, dropping the oldest beyond [`MAX_FRAMES`].
    pub fn push(&mut self, samples: &[f32]) {
        self.samples.extend(samples.iter().copied());
        let excess = self.samples.len().saturating_sub(MAX_FRAMES * 2);
        self.samples.drain(..excess);
    }

    /// Called by the writer once per wake, before its takes, with `owed_frames`: the
    /// frames due in this wake, which it is about to take. Primes an unprimed ring that
    /// holds [`PRIME_FRAMES`]; then, if the ring holds more than [`PRIME_FRAMES`] +
    /// [`DRIFT_MARGIN_FRAMES`] + `owed_frames`, drops its oldest samples down to
    /// [`PRIME_FRAMES`] + `owed_frames`. Audio the writer owes because it woke late is
    /// never counted as backlog.
    pub fn trim(&mut self, owed_frames: usize) {
        let held = self.samples.len() / 2;
        let keep = PRIME_FRAMES + owed_frames;
        let limit = if self.primed {
            keep + DRIFT_MARGIN_FRAMES
        } else if held >= PRIME_FRAMES {
            self.primed = true;
            keep
        } else {
            return;
        };
        if held > limit {
            self.samples.drain(..(held - keep) * 2);
        }
    }

    /// Replaces `out` with up to `frames` stereo frames. Returns fewer (possibly none)
    /// while unprimed or when the ring runs short (which unprimes it); the writer treats
    /// the rest as silence.
    pub fn take(&mut self, frames: usize, out: &mut Vec<f32>) {
        out.clear();
        if !self.primed {
            return;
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
    /// Process loopback of a process and all its descendants: the game.
    ProcessTree(u32),
    /// Process loopback of one process only, without its children: one process of an
    /// allowed app. Every process of an app is captured on its own, so including the tree
    /// would capture a child twice, and an allowed launcher that started the game would
    /// capture the game's audio into its own slot.
    AppProcess(u32),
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

/// How long stopping a source waits for its thread before detaching it. A thread still
/// inside WASAPI activation (which has no timeout) finishes and cleans up on its own: it
/// sees the stop flag as soon as activation returns.
pub const JOIN_BUDGET: Duration = Duration::from_millis(500);

/// What a source thread's body gets: its ring, its stop flag and its state.
pub struct SourceContext {
    pub ring: SharedRing,
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
}

impl SourceContext {
    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Marks the source as capturing.
    pub fn set_running(&self) {
        self.state.store(RUNNING, Ordering::SeqCst);
    }
}

/// A capture thread and its ring.
pub struct Source {
    pub kind: SourceKind,
    pub ring: SharedRing,
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl Source {
    /// Starts capturing `kind` through WASAPI on a new thread. A failure to start shows
    /// as [`SourceState::Failed`], never as an error here.
    pub fn spawn(kind: SourceKind) -> Source {
        Source::spawn_with(kind, capture_thread)
    }

    /// Runs `body` on a new source thread: `Ok` ends as [`SourceState::Stopped`], `Err` as
    /// [`SourceState::Failed`]. The body calls [`SourceContext::set_running`] once it
    /// captures and returns soon after [`SourceContext::stop_requested`].
    pub fn spawn_with(
        kind: SourceKind,
        body: impl FnOnce(&SourceKind, &SourceContext) -> Result<(), String> + Send + 'static,
    ) -> Source {
        let ring = SharedRing::default();
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(AtomicU8::new(STARTING));
        let context =
            SourceContext { ring: ring.clone(), stop: stop.clone(), state: state.clone() };
        let thread_kind = kind.clone();
        let thread =
            std::thread::Builder::new().name("overworld-audio-source".into()).spawn(move || {
                let ended = match body(&thread_kind, &context) {
                    Ok(()) => STOPPED,
                    Err(_) => FAILED,
                };
                context.state.store(ended, Ordering::SeqCst);
            });
        let thread = match thread {
            Ok(handle) => Some(handle),
            Err(_) => {
                state.store(FAILED, Ordering::SeqCst);
                None
            }
        };
        Source { kind, ring, stop, state, thread }
    }

    /// A source without a thread whose state the test sets through the returned cell.
    #[cfg(test)]
    pub fn fake(kind: SourceKind) -> (Source, FakeState) {
        let state = Arc::new(AtomicU8::new(STARTING));
        let source = Source {
            kind,
            ring: SharedRing::default(),
            stop: Arc::new(AtomicBool::new(false)),
            state: state.clone(),
            thread: None,
        };
        (source, FakeState(state))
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

    /// Waits for the thread until `deadline` (or until `abort` returns true), then joins
    /// it if it has ended or detaches it if not.
    fn finish(&mut self, deadline: Instant, abort: &dyn Fn() -> bool) {
        let Some(thread) = self.thread.take() else { return };
        while !thread.is_finished() && Instant::now() < deadline && !abort() {
            std::thread::sleep(Duration::from_millis(5));
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
        // Otherwise dropping the handle detaches the thread.
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.request_stop();
        self.finish(Instant::now() + JOIN_BUDGET, &|| false);
    }
}

/// Stops every source, waiting at most [`JOIN_BUDGET`] in total: all are asked to stop
/// first, then joined while time remains; any thread still running then is detached.
/// The wait also ends as soon as `abort` returns true (the whole capture is stopping and
/// will spend its own budget at shutdown), so two budgets are never spent back to back.
pub fn stop_all(sources: impl IntoIterator<Item = Source>, abort: &dyn Fn() -> bool) {
    let mut sources: Vec<Source> = sources.into_iter().collect();
    sources.iter().for_each(Source::request_stop);
    let deadline = Instant::now() + JOIN_BUDGET;
    for source in &mut sources {
        source.finish(deadline, abort);
    }
}

/// Sets a fake source's state.
#[cfg(test)]
pub struct FakeState(Arc<AtomicU8>);

#[cfg(test)]
impl FakeState {
    pub fn set(&self, state: SourceState) {
        let value = match state {
            SourceState::Starting => STARTING,
            SourceState::Running => RUNNING,
            SourceState::Failed => FAILED,
            SourceState::Stopped => STOPPED,
        };
        self.0.store(value, Ordering::SeqCst);
    }
}

/// Initialises COM for this thread, captures until `stop`, and closes COM again after
/// every COM object is dropped.
fn capture_thread(kind: &SourceKind, context: &SourceContext) -> Result<(), String> {
    let init = wasapi::initialize_mta();
    if init.is_err() {
        return Err(format!("COM initialisation failed: {init:?}"));
    }
    let result = capture(kind, context).map_err(|e| e.to_string());
    // SAFETY: balances the successful initialisation above; `capture` has returned, so
    // every COM object it created is dropped.
    unsafe { wasapi::deinitialize() };
    result
}

/// How long one wait for a WASAPI packet lasts before `stop` is checked again.
const WAIT_MS: u32 = 50;
/// WASAPI buffer length requested, in 100 ns units (100 ms).
const BUFFER_HNS: i64 = 1_000_000;

fn capture(kind: &SourceKind, context: &SourceContext) -> Result<(), wasapi::WasapiError> {
    use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

    let mut client = match kind {
        SourceKind::SystemLoopback => AudioClient::new_default_device_client(Direction::Render)?,
        SourceKind::ProcessTree(pid) => AudioClient::new_application_loopback_client(*pid, true)?,
        SourceKind::AppProcess(pid) => AudioClient::new_application_loopback_client(*pid, false)?,
        SourceKind::Microphone(id) => {
            DeviceEnumerator::new()?.get_device(id)?.get_iaudioclient()?
        }
    };
    // Activation can take long (it has no timeout); a source stopped meanwhile was
    // detached and should not start streaming.
    if context.stop_requested() {
        return Ok(());
    }
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;
    client.start_stream()?;
    context.set_running();

    let mut bytes: VecDeque<u8> = VecDeque::new();
    let mut samples: Vec<f32> = Vec::new();
    let result = loop {
        if context.stop_requested() {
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
        lock_ring(&context.ring).push(&samples);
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

    /// How long a fake stuck activation ignores the stop flag; longer than any hang
    /// guard below, so an unbounded join always fails them.
    const STUCK_FOR: Duration = Duration::from_secs(10);
    /// Upper bound for the default suite: only catches hangs, so a loaded machine cannot
    /// make these tests flaky. The tight bounds are in `tight_stop_timings` (ignored).
    const HANG_GUARD: Duration = Duration::from_secs(5);

    /// A source whose "activation" ignores the stop flag for [`STUCK_FOR`].
    fn stuck_source() -> Source {
        Source::spawn_with(SourceKind::AppProcess(1), |_, _| {
            std::thread::sleep(STUCK_FOR);
            Ok(())
        })
    }

    fn honouring_source() -> Source {
        let source = Source::spawn_with(SourceKind::Microphone("x".into()), |_, context| {
            context.set_running();
            while !context.stop_requested() {
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        });
        while source.state() == SourceState::Starting {
            std::thread::sleep(Duration::from_millis(1));
        }
        source
    }

    #[test]
    fn stop_all_detaches_stuck_sources_after_the_budget() {
        let begun = Instant::now();
        stop_all([stuck_source(), stuck_source(), stuck_source()], &|| false);
        let took = begun.elapsed();
        assert!(took >= JOIN_BUDGET, "gave up before the budget: {took:?}");
        assert!(took < HANG_GUARD, "{took:?}");
    }

    #[test]
    fn dropping_a_stuck_source_does_not_hang() {
        let begun = Instant::now();
        drop(stuck_source());
        assert!(begun.elapsed() < HANG_GUARD);
    }

    #[test]
    fn stop_all_ends_its_wait_when_aborted() {
        let begun = Instant::now();
        stop_all([stuck_source(), stuck_source()], &|| true);
        assert!(begun.elapsed() < HANG_GUARD);
    }

    #[test]
    fn a_source_that_honours_stop_is_joined_and_ends_stopped() {
        let source = honouring_source();
        assert_eq!(source.state(), SourceState::Running);
        let state = source.state.clone();
        let begun = Instant::now();
        stop_all([source], &|| false);
        assert!(begun.elapsed() < HANG_GUARD);
        assert_eq!(state.load(Ordering::SeqCst), STOPPED, "joined, not detached");
    }

    #[test]
    #[ignore = "tight wall-clock bounds; run with --ignored on an idle machine"]
    fn tight_stop_timings() {
        let begun = Instant::now();
        stop_all([stuck_source(), stuck_source(), stuck_source()], &|| false);
        let took = begun.elapsed();
        assert!(took >= JOIN_BUDGET && took < JOIN_BUDGET + Duration::from_millis(300), "{took:?}");

        let begun = Instant::now();
        drop(stuck_source());
        let took = begun.elapsed();
        assert!(took < JOIN_BUDGET + Duration::from_millis(300), "drop: {took:?}");

        let begun = Instant::now();
        stop_all([stuck_source(), stuck_source()], &|| true);
        let took = begun.elapsed();
        assert!(took < Duration::from_millis(100), "aborted: {took:?}");

        let source = honouring_source();
        let begun = Instant::now();
        stop_all([source], &|| false);
        let took = begun.elapsed();
        assert!(took < Duration::from_millis(200), "honouring: {took:?}");
    }

    #[test]
    fn a_failing_body_ends_failed() {
        let source = Source::spawn_with(SourceKind::SystemLoopback, |_, _| Err("no".into()));
        let deadline = Instant::now() + Duration::from_secs(2);
        while source.state() != SourceState::Failed && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(source.state(), SourceState::Failed);
    }

    fn frames(n: usize, value: f32) -> Vec<f32> {
        vec![value; n * 2]
    }

    #[test]
    fn ring_gives_nothing_until_primed_then_keeps_prime_plus_what_is_owed() {
        let mut ring = Ring::default();
        let mut out = Vec::new();
        ring.push(&frames(PRIME_FRAMES - 1, 0.1));
        ring.trim(480);
        ring.take(480, &mut out);
        assert!(out.is_empty());

        ring.push(&frames(PRIME_FRAMES, 0.2));
        ring.trim(480);
        assert_eq!(ring.samples.len(), (PRIME_FRAMES + 480) * 2, "newest prime + owed kept");
        ring.take(480, &mut out);
        assert_eq!(out, frames(480, 0.1));
        ring.take(480, &mut out);
        assert_eq!(out, frames(480, 0.2));
    }

    #[test]
    fn ring_that_runs_short_gives_what_it_has_and_primes_again() {
        let mut ring = Ring::default();
        let mut out = Vec::new();
        ring.push(&frames(PRIME_FRAMES, 0.3));
        ring.trim(0);
        ring.take(PRIME_FRAMES - 100, &mut out);
        ring.take(480, &mut out);
        assert_eq!(out.len(), 200);
        ring.push(&frames(480, 0.4));
        ring.trim(480);
        ring.take(480, &mut out);
        assert!(out.is_empty(), "must prime again after running short");
    }

    /// One writer wake, as `stream` does it: trim with the frames owed in this wake, then
    /// one take per due tick. Returns the frames written, with silence where a take came
    /// up short.
    fn wake(ring: &mut Ring, ticks: usize) -> Vec<f32> {
        ring.trim(ticks * TICK_FRAMES);
        let (mut written, mut out) = (Vec::new(), Vec::new());
        for _ in 0..ticks {
            ring.take(TICK_FRAMES, &mut out);
            written.extend_from_slice(&out);
            written.resize(written.len() + TICK_FRAMES * 2 - out.len(), 0.0);
        }
        written
    }

    /// Frames `start..start + n`, frame `i` holding the value `i + 1` in both channels.
    fn ramp(start: usize, n: usize) -> Vec<f32> {
        (start..start + n).flat_map(|i| [(i + 1) as f32; 2]).collect()
    }

    #[test]
    fn late_wakes_with_a_real_time_source_lose_nothing() {
        let mut ring = Ring::default();
        ring.push(&ramp(0, PRIME_FRAMES));
        let mut delivered = PRIME_FRAMES;
        let mut written = wake(&mut ring, 1);
        // Mostly on-time wakes (1–2 ticks apart, as with the 15.6 ms timer) and wakes late
        // by 3, 5 and 10 ticks; the source delivered exactly real time meanwhile.
        for ticks in [1, 2, 1, 3, 1, 2, 5, 1, 1, 10, 2, 1, 10, 3, 5, 1, 2] {
            ring.push(&ramp(delivered, ticks * TICK_FRAMES));
            delivered += ticks * TICK_FRAMES;
            written.extend(wake(&mut ring, ticks));
        }
        assert_eq!(written.len() / 2 + PRIME_FRAMES - TICK_FRAMES, delivered);
        let first_gap = written.iter().zip(ramp(0, written.len() / 2)).position(|(a, b)| *a != b);
        assert_eq!(first_gap, None, "output must be the contiguous input: no drops, no silence");
    }

    #[test]
    fn ring_backlog_stays_bounded_when_the_source_runs_fast() {
        let mut ring = Ring::default();
        ring.push(&frames(PRIME_FRAMES, 0.1));
        // The source delivers 10 frames per tick more than the writer takes: 2 s of
        // drift over 2000 ticks would reach the 200 ms cap without trimming.
        for tick in 0..2000 {
            ring.push(&frames(TICK_FRAMES + 10, 0.2));
            let written = wake(&mut ring, 1);
            assert!(!written.contains(&0.0), "tick {tick} ran short");
            let backlog = ring.samples.len() / 2;
            assert!(
                backlog <= PRIME_FRAMES + DRIFT_MARGIN_FRAMES,
                "tick {tick}: backlog {backlog}"
            );
        }
    }

    #[test]
    fn late_wakes_with_a_fast_source_still_converge() {
        let mut ring = Ring::default();
        ring.push(&frames(PRIME_FRAMES, 0.1));
        wake(&mut ring, 1);
        let pattern = [1, 2, 1, 10, 1, 2, 5, 1, 3, 2];
        for round in 0..300 {
            let ticks = pattern[round % pattern.len()];
            // 2 % fast, plus a 20 ms burst every 7th round.
            let extra = ticks * TICK_FRAMES / 50 + if round % 7 == 0 { 960 } else { 0 };
            ring.push(&frames(ticks * TICK_FRAMES + extra, 0.2));
            let written = wake(&mut ring, ticks);
            assert!(!written.contains(&0.0), "round {round} ran short");
            let backlog = ring.samples.len() / 2;
            assert!(
                backlog <= PRIME_FRAMES + DRIFT_MARGIN_FRAMES,
                "round {round}: backlog {backlog}"
            );
        }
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
