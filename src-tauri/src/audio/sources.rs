//! Capture sources: one thread per source, each capturing 48 kHz stereo f32 into its own
//! ring buffer. Also the pure choice of which processes of the allowed apps to capture.
//!
//! A loopback source records at full level (`level.rs`, `volumes.rs`): it undoes the
//! volume mixer slider of what it captures (and, for the endpoint, the master volume) with
//! a ramped gain read on its own level thread, and, only with the experimental surround
//! setting, captures a surround output device's channels and mixes them down itself.
//! Samples without a gain or mix-down are pushed exactly as Windows delivered them. The
//! microphone is captured as before.
//!
//! Process audio is captured only through WASAPI process loopback: no process is opened,
//! attached to or injected into here.
//!
//! # Which processes are captured
//!
//! Windows process loopback has exactly two modes: a process *with its whole tree*
//! (include mode) or *all system audio except* that tree (exclude mode). There is no "this
//! process without its children". Overworld uses only the include mode, for the game and
//! for the allowed apps alike. (An earlier version used the exclude mode to capture "one
//! process without its children"; that captured every other program's sound instead.)
//!
//! - The game: its capture-target process with its tree.
//! - An allowed app: each of its *root* processes with its tree ([`app_roots`]). Among the
//!   running processes whose exe file name matches the app, a root is one with no
//!   ancestor (followed through processes of any name) that is itself a capturable process
//!   of the same app. A multi-process app (one parent, many children) is one capture; two
//!   independently started instances are two captures, mixed into the app's one slot.
//!   Children of a root are captured whatever their exe name.
//!
//! No sound is captured twice:
//! - a process inside the game's tree is never an app root (the game's capture has it);
//! - a process that is an ancestor of the game (an allowed launcher that started the game)
//!   is never an app root, since its tree contains the game; its other same-named
//!   processes outside the game's ancestry can still be roots, but sound played by the
//!   launcher process itself is not recorded;
//! - a root of one allowed app that lies inside the tree of another allowed app's root is
//!   dropped: its sound lands in the outer app's slot only.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::level::{self, CaptureLayout, ChannelLevels, ChannelMeter, DeviceInfo, LevelInfo, Ramp};
use super::mixer::{RATE, TICK_FRAMES};
use super::volumes::{self, GainLink, Target};

/// One running process as the process list reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcEntry {
    pub pid: u32,
    /// The parent pid Windows recorded at creation. The parent may have exited since and
    /// its pid may have been reused by an unrelated, younger process.
    pub parent: u32,
    /// Exe file name (any case).
    pub exe: String,
    /// Creation time (FILETIME, 100 ns units); 0 if unknown.
    pub started: u64,
}

/// Parent links of a process list, guarding against stale parent pids and cycles.
pub(crate) struct ProcTree<'a> {
    by_pid: HashMap<u32, &'a ProcEntry>,
}

impl<'a> ProcTree<'a> {
    pub(crate) fn new(procs: &'a [ProcEntry]) -> Self {
        ProcTree { by_pid: procs.iter().map(|p| (p.pid, p)).collect() }
    }

    /// The live parent of `entry`, if its recorded parent still runs and is not a younger
    /// process that reused the parent's pid.
    fn parent(&self, entry: &ProcEntry) -> Option<&'a ProcEntry> {
        if entry.parent == 0 || entry.parent == entry.pid {
            return None;
        }
        let parent = *self.by_pid.get(&entry.parent)?;
        let reused = parent.started != 0 && entry.started != 0 && parent.started > entry.started;
        (!reused).then_some(parent)
    }

    /// Strict ancestors of `pid`, nearest first; stops at a cycle.
    pub(crate) fn ancestors(&self, pid: u32) -> Vec<u32> {
        let mut seen = HashSet::from([pid]);
        let mut chain = Vec::new();
        let mut current = self.by_pid.get(&pid).copied();
        while let Some(entry) = current {
            let Some(parent) = self.parent(entry) else { break };
            if !seen.insert(parent.pid) {
                break;
            }
            chain.push(parent.pid);
            current = Some(parent);
        }
        chain
    }
}

/// `(allowed app, root pid)` for every process to capture with its tree for the allowed
/// apps, by the rules in the module documentation, in `allowed` order (duplicate spellings
/// after the first ignored) and by pid within an app. `game_pid` is the game's capture
/// target, whose tree is captured on its own.
pub fn app_roots(allowed: &[String], procs: &[ProcEntry], game_pid: u32) -> Vec<(String, u32)> {
    let tree = ProcTree::new(procs);
    let game_ancestors: HashSet<u32> = tree.ancestors(game_pid).into_iter().collect();
    let in_game_tree = |pid: u32| pid == game_pid || tree.ancestors(pid).contains(&game_pid);

    let mut apps: Vec<(&String, String)> = Vec::new();
    for app in allowed {
        let lower = app.to_lowercase();
        if !apps.iter().any(|(_, l)| *l == lower) {
            apps.push((app, lower));
        }
    }

    let mut roots: Vec<(String, u32)> = Vec::new();
    for (app, lower) in &apps {
        let capturable: HashSet<u32> = procs
            .iter()
            .filter(|p| p.exe.to_lowercase() == *lower)
            .map(|p| p.pid)
            .filter(|pid| !game_ancestors.contains(pid) && !in_game_tree(*pid))
            .collect();
        let mut own: Vec<u32> = capturable
            .iter()
            .copied()
            .filter(|pid| !tree.ancestors(*pid).iter().any(|a| capturable.contains(a)))
            .collect();
        own.sort_unstable();
        roots.extend(own.into_iter().map(|pid| ((*app).clone(), pid)));
    }

    let root_pids: HashSet<u32> = roots.iter().map(|(_, pid)| *pid).collect();
    roots.retain(|(_, pid)| !tree.ancestors(*pid).iter().any(|a| root_pids.contains(a)));
    roots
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
    /// The first this many samples may carry a gain or mix-down of Overworld's (pushed with
    /// `boosted`); the rest are exactly what Windows delivered.
    boosted: usize,
}

impl Ring {
    /// Appends interleaved stereo samples exactly as Windows delivered them, dropping the
    /// oldest beyond [`MAX_FRAMES`].
    pub fn push(&mut self, samples: &[f32]) {
        self.push_with(samples, false);
    }

    /// [`Ring::push`]; `boosted` marks samples that carry a compensation gain or a
    /// mix-down of Overworld's (and so may need the slot's limiter).
    pub fn push_with(&mut self, samples: &[f32], boosted: bool) {
        self.samples.extend(samples.iter().copied());
        if boosted {
            self.boosted = self.samples.len();
        }
        let excess = self.samples.len().saturating_sub(MAX_FRAMES * 2);
        self.drop_oldest(excess);
    }

    fn drop_oldest(&mut self, n: usize) {
        self.samples.drain(..n);
        self.boosted = self.boosted.saturating_sub(n);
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
            self.drop_oldest((held - keep) * 2);
        }
    }

    /// Replaces `out` with up to `frames` stereo frames. Returns fewer (possibly none)
    /// while unprimed or when the ring runs short (which unprimes it); the writer treats
    /// the rest as silence. Returns whether any sample taken was pushed `boosted`.
    pub fn take(&mut self, frames: usize, out: &mut Vec<f32>) -> bool {
        out.clear();
        if !self.primed {
            return false;
        }
        let n = self.samples.len().min(frames * 2) & !1;
        out.extend(self.samples.drain(..n));
        let boosted = n > 0 && self.boosted > 0;
        self.boosted = self.boosted.saturating_sub(n);
        if n < frames * 2 {
            self.primed = false;
        }
        boosted
    }
}

#[cfg(test)]
impl Ring {
    /// Moves everything the ring holds into `out` (the full-level tests read rings directly).
    pub fn drain_for_test(&mut self, out: &mut Vec<f32>) {
        out.extend(self.samples.drain(..));
        self.boosted = 0;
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
    /// Loopback of the default render endpoint (follows the default device). The pid is
    /// the game's (0 when none is known): its volume mixer slider is undone too.
    SystemLoopback(u32),
    /// Process loopback of a process and all its descendants (include mode): the game, or
    /// one root process of an allowed app (see [`app_roots`]).
    ProcessTree(u32),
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
    levels: SharedLevels,
    channels: SharedChannels,
}

impl SourceContext {
    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Marks the source as capturing.
    pub fn set_running(&self) {
        self.state.store(RUNNING, Ordering::SeqCst);
    }

    /// Hands a window of per-channel levels to the supervisor for the log, without ever
    /// waiting: if the supervisor holds the slot just now, this window is skipped.
    fn offer_channels(&self, levels: ChannelLevels) {
        if let Ok(mut slot) = self.channels.try_lock() {
            *slot = Some(levels);
        }
    }
}

/// Publishes a source's levels when they differ from the last ones published.
fn publish_levels(shared: &SharedLevels, info: &LevelInfo) {
    let mut levels = shared.lock().unwrap_or_else(|p| p.into_inner());
    if levels.as_ref() != Some(info) {
        *levels = Some(info.clone());
    }
}

/// A loopback source's latest levels, read by the supervisor (`None` for the microphone
/// and until the source has read them).
type SharedLevels = Arc<Mutex<Option<LevelInfo>>>;
/// A surround capture's latest per-channel levels not yet logged.
type SharedChannels = Arc<Mutex<Option<ChannelLevels>>>;

/// How sources capture, from the audio settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaptureOptions {
    /// "Record surround devices channel by channel (experimental)": a loopback on a
    /// surround output device asks for the device's layout and mixes down itself. Off: the
    /// stereo request of 1.1.3, Windows mixing down.
    pub surround: bool,
}

/// A capture thread and its ring.
pub struct Source {
    pub kind: SourceKind,
    pub ring: SharedRing,
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    levels: SharedLevels,
    channels: SharedChannels,
    thread: Option<JoinHandle<()>>,
}

impl Source {
    /// Starts capturing `kind` through WASAPI on a new thread. A failure to start shows
    /// as [`SourceState::Failed`], never as an error here.
    ///
    /// A source that could record Overworld's own sound holds a
    /// [`super::monitor_mute::CaptureGuard`] from before its loopback opens until it has
    /// closed, so a running microphone test plays silence meanwhile.
    pub fn spawn(kind: SourceKind, options: CaptureOptions) -> Source {
        use super::monitor_mute::{could_capture_overworld, MuteBoard};
        let guard = could_capture_overworld(&kind).then(|| MuteBoard::global().capture());
        Source::spawn_with(kind, move |kind, context| {
            let _guard = guard;
            capture_thread(kind, options, context)
        })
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
        let levels = SharedLevels::default();
        let channels = SharedChannels::default();
        let context = SourceContext {
            ring: ring.clone(),
            stop: stop.clone(),
            state: state.clone(),
            levels: levels.clone(),
            channels: channels.clone(),
        };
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
        Source { kind, ring, stop, state, levels, channels, thread }
    }

    /// A source without a thread whose state the test sets through the returned cell.
    #[cfg(test)]
    pub fn fake(kind: SourceKind) -> (Source, FakeState) {
        let state = Arc::new(AtomicU8::new(STARTING));
        let levels = SharedLevels::default();
        let source = Source {
            kind,
            ring: SharedRing::default(),
            stop: Arc::new(AtomicBool::new(false)),
            state: state.clone(),
            levels: levels.clone(),
            channels: SharedChannels::default(),
            thread: None,
        };
        (source, FakeState(state, levels))
    }

    /// The source's latest levels, as its level thread last published them.
    pub fn levels(&self) -> Option<LevelInfo> {
        self.levels.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// A window of per-channel levels of a surround capture not yet logged, if any.
    pub fn take_channels(&self) -> Option<ChannelLevels> {
        self.channels.lock().unwrap_or_else(|p| p.into_inner()).take()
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
pub struct FakeState(Arc<AtomicU8>, SharedLevels);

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

    pub fn set_levels(&self, info: Option<LevelInfo>) {
        *self.1.lock().unwrap() = info;
    }
}

/// Initialises COM for this thread, captures until `stop`, and closes COM again after
/// every COM object is dropped.
fn capture_thread(
    kind: &SourceKind,
    options: CaptureOptions,
    context: &SourceContext,
) -> Result<(), String> {
    let init = wasapi::initialize_mta();
    if init.is_err() {
        return Err(format!("COM initialisation failed: {init:?}"));
    }
    let result = capture(kind, options, context).map_err(|e| e.to_string());
    // SAFETY: balances the successful initialisation above; `capture` has returned, so
    // every COM object it created is dropped.
    unsafe { wasapi::deinitialize() };
    result
}

/// How long one wait for a WASAPI packet lasts before `stop` is checked again.
const WAIT_MS: u32 = 50;
/// WASAPI buffer length requested, in 100 ns units (100 ms).
const BUFFER_HNS: i64 = 1_000_000;

/// Creates the WASAPI client for `kind` (activation can take long: it has no timeout).
fn open_client(kind: &SourceKind) -> Result<wasapi::AudioClient, wasapi::WasapiError> {
    use wasapi::{AudioClient, DeviceEnumerator, Direction};
    match kind {
        SourceKind::SystemLoopback(_) => AudioClient::new_default_device_client(Direction::Render),
        // Include mode only: `false` would capture everything *except* this tree.
        SourceKind::ProcessTree(pid) => AudioClient::new_application_loopback_client(*pid, true),
        SourceKind::Microphone(id) => DeviceEnumerator::new()?.get_device(id)?.get_iaudioclient(),
    }
}

/// Initialises `client` for event-driven shared capture of 48 kHz f32 in `channels`
/// channels (`mask` for more than two), Windows converting whatever it has to that.
fn initialize(
    client: &mut wasapi::AudioClient,
    channels: usize,
    mask: u32,
) -> Result<(), wasapi::WasapiError> {
    use wasapi::{Direction, SampleType, StreamMode, WaveFormat};
    let mask = (channels > 2).then_some(mask);
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, channels, mask);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
    client.initialize_client(&format, Direction::Capture, mode, None)
}

/// Stops a source's level thread when the capture ends, however it ends.
struct StopLevels(Arc<GainLink>);

impl Drop for StopLevels {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// `(channels, mask)` to ask a surround output device for, when the surround setting is
/// on and `device` has more than two channels; `None` means the stereo request of 1.1.3.
fn surround_request(options: CaptureOptions, device: Option<&DeviceInfo>) -> Option<(usize, u32)> {
    let device = device.filter(|d| options.surround && d.channels > 2)?;
    let channels = usize::from(device.channels);
    Some((channels, level::channel_mask(channels, device.mask)))
}

/// Captures until stopped. The real-time loop only waits for packets, converts, mixes down,
/// applies the ramped gain and pushes to the ring: the volumes are read on the source's
/// level thread (`volumes::spawn`) and arrive through an atomic.
fn capture(
    kind: &SourceKind,
    options: CaptureOptions,
    context: &SourceContext,
) -> Result<(), wasapi::WasapiError> {
    let target = match kind {
        SourceKind::SystemLoopback(game) => Some(Target::Endpoint { game: *game }),
        SourceKind::ProcessTree(pid) => Some(Target::Tree(*pid)),
        SourceKind::Microphone(_) => None,
    };
    // Only with the experimental setting: a loopback on a surround device asks for that
    // layout and mixes down here (research §2). The device is read before the stream starts.
    let device = (target.is_some() && options.surround)
        .then(volumes::default_render)
        .flatten()
        .and_then(|d| volumes::device_info(&d));
    let surround = surround_request(options, device.as_ref());

    let mut client = open_client(kind)?;
    // A source stopped during activation was detached and should not start streaming.
    if context.stop_requested() {
        return Ok(());
    }
    let mut channels = 2;
    let mut mask = 0;
    match surround {
        Some((n, m)) => match initialize(&mut client, n, m) {
            Ok(()) => (channels, mask) = (n, m),
            Err(err) => {
                crate::applog::warn(&format!(
                    "audio: capturing {n} channels failed ({err}); capturing stereo (Windows mixes down)"
                ));
                client = open_client(kind)?;
                if context.stop_requested() {
                    return Ok(());
                }
                initialize(&mut client, 2, 0)?;
            }
        },
        None => initialize(&mut client, 2, 0)?,
    }
    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;

    let (requested, requested_mask) = surround.unwrap_or((2, 0x3));
    let layout = CaptureLayout {
        surround_mode: options.surround,
        requested: requested as u16,
        requested_mask,
        granted: channels as u16,
    };
    let link = GainLink::new();
    let _stop_levels = StopLevels(link.clone());
    if let Some(target) = target {
        let levels = context.levels.clone();
        let publish = move |info: &LevelInfo| publish_levels(&levels, info);
        if !volumes::spawn(target, device, layout, link.clone(), publish) {
            crate::applog::warn("audio: the volume reader could not start; recording at the volume Windows delivers");
        }
    }

    let downmix = (channels > 2).then(|| level::downmix_gains(channels, mask));
    let mut meter = (channels > 2).then(|| ChannelMeter::new(channels));
    // Until the level thread's first reading the gain is 1; the first reading applies from
    // the first sample if it comes before any, and is ramped otherwise.
    let mut ramp = Ramp::default();
    let mut pushed = false;

    client.start_stream()?;
    context.set_running();

    let mut bytes: VecDeque<u8> = VecDeque::new();
    let mut samples: Vec<f32> = Vec::new();
    let mut stereo: Vec<f32> = Vec::new();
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
        if let Some(gain) = link.gain() {
            if pushed {
                ramp.set_target(gain);
            } else {
                ramp = Ramp::new(gain);
            }
        }
        if bytes.is_empty() {
            continue;
        }
        samples.clear();
        let (whole_samples, _) = bytes.make_contiguous().as_chunks::<4>();
        samples.extend(whole_samples.iter().map(|b| f32::from_le_bytes(*b)));
        bytes.clear();
        if let Some(levels) = meter.as_mut().and_then(|m| m.feed(&samples)) {
            context.offer_channels(levels);
        }
        let out = match &downmix {
            Some(gains) => {
                stereo.clear();
                level::downmix(&samples, gains, &mut stereo);
                &mut stereo
            }
            None => &mut samples,
        };
        // Exactly what Windows delivered (as in 1.1.3) unless a gain or mix-down applies.
        let boosted = downmix.is_some() || !ramp.is_unity();
        ramp.apply(out);
        lock_ring(&context.ring).push_with(out, boosted);
        pushed = true;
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

    // ---- app_roots (pure) ----

    /// `(pid, parent, exe)`; creation times unknown.
    fn plist(entries: &[(u32, u32, &str)]) -> Vec<ProcEntry> {
        entries
            .iter()
            .map(|&(pid, parent, exe)| ProcEntry { pid, parent, exe: exe.into(), started: 0 })
            .collect()
    }

    fn roots(allowed: &[&str], procs: &[ProcEntry], game: u32) -> Vec<(String, u32)> {
        let allowed: Vec<String> = allowed.iter().map(|a| a.to_string()).collect();
        app_roots(&allowed, procs, game)
    }

    fn r(app: &str, pid: u32) -> (String, u32) {
        (app.to_string(), pid)
    }

    /// 4 is explorer, 100 the game.
    const GAME: u32 = 100;

    #[test]
    fn a_single_process_is_its_own_root_case_insensitively() {
        let procs = plist(&[(4, 0, "explorer.exe"), (10, 4, "Player.EXE"), (GAME, 4, "game.exe")]);
        assert_eq!(roots(&["player.exe"], &procs, GAME), [r("player.exe", 10)]);
    }

    #[test]
    fn a_parent_with_children_is_one_root() {
        let procs = plist(&[
            (4, 0, "explorer.exe"),
            (10, 4, "chat.exe"),
            (11, 10, "chat.exe"),
            (12, 10, "chat.exe"),
            (13, 11, "chat.exe"),
        ]);
        assert_eq!(roots(&["chat.exe"], &procs, GAME), [r("chat.exe", 10)]);
    }

    #[test]
    fn grandchildren_through_a_differently_named_helper_are_not_roots() {
        let procs = plist(&[
            (4, 0, "explorer.exe"),
            (10, 4, "chat.exe"),
            (11, 10, "helper.exe"),
            (12, 11, "chat.exe"),
        ]);
        assert_eq!(roots(&["chat.exe"], &procs, GAME), [r("chat.exe", 10)]);
    }

    #[test]
    fn two_separately_started_instances_are_two_roots() {
        let procs = plist(&[
            (4, 0, "explorer.exe"),
            (20, 4, "player.exe"),
            (10, 4, "player.exe"),
            (11, 10, "player.exe"),
        ]);
        assert_eq!(roots(&["player.exe"], &procs, GAME), [r("player.exe", 10), r("player.exe", 20)]);
    }

    #[test]
    fn an_app_inside_the_games_tree_is_not_captured_again() {
        let procs = plist(&[
            (4, 0, "explorer.exe"),
            (GAME, 4, "game.exe"),
            (101, GAME, "helper.exe"),
            (102, 101, "chat.exe"),
            (10, 4, "chat.exe"),
        ]);
        assert_eq!(roots(&["chat.exe"], &procs, GAME), [r("chat.exe", 10)]);
        // The game's own exe allowed as an app is never captured twice either.
        assert!(roots(&["game.exe"], &procs, GAME).is_empty());
    }

    #[test]
    fn a_launcher_that_started_the_game_is_not_captured() {
        // launcher 10 -> launcher 11 -> game; launcher 12 is another child of 10, outside
        // the game's ancestry, and is the launcher's only capturable root.
        let procs = plist(&[
            (4, 0, "explorer.exe"),
            (10, 4, "launcher.exe"),
            (11, 10, "launcher.exe"),
            (GAME, 11, "game.exe"),
            (12, 10, "launcher.exe"),
            (13, 12, "launcher.exe"),
        ]);
        assert_eq!(roots(&["launcher.exe"], &procs, GAME), [r("launcher.exe", 12)]);
    }

    #[test]
    fn an_allowed_app_started_by_another_allowed_app_lands_in_the_outer_slot_only() {
        let procs = plist(&[
            (4, 0, "explorer.exe"),
            (10, 4, "chat.exe"),
            (11, 10, "helper.exe"),
            (12, 11, "player.exe"),
            (13, 12, "player.exe"),
            (20, 4, "player.exe"),
        ]);
        // Whatever the order of the allowed list, 12 (inside chat's tree) is dropped and 20
        // stays; the sound of 12 is in chat's capture.
        assert_eq!(
            roots(&["player.exe", "chat.exe"], &procs, GAME),
            [r("player.exe", 20), r("chat.exe", 10)]
        );
        assert_eq!(
            roots(&["chat.exe", "player.exe"], &procs, GAME),
            [r("chat.exe", 10), r("player.exe", 20)]
        );
    }

    #[test]
    fn a_process_whose_parent_has_exited_is_a_root() {
        // 11's parent 10 is gone: 11 is a root again; 12 is still its child.
        let procs = plist(&[(11, 10, "chat.exe"), (12, 11, "chat.exe")]);
        assert_eq!(roots(&["chat.exe"], &procs, GAME), [r("chat.exe", 11)]);
    }

    #[test]
    fn a_reused_parent_pid_is_not_a_parent() {
        // 11 was started by a process with pid 10 that exited; a younger chat.exe now has
        // pid 10. 11 is not its child, so both are roots.
        let procs = vec![
            ProcEntry { pid: 11, parent: 10, exe: "chat.exe".into(), started: 1_000 },
            ProcEntry { pid: 10, parent: 4, exe: "chat.exe".into(), started: 2_000 },
            ProcEntry { pid: 4, parent: 0, exe: "explorer.exe".into(), started: 1 },
        ];
        assert_eq!(roots(&["chat.exe"], &procs, GAME), [r("chat.exe", 10), r("chat.exe", 11)]);
    }

    #[test]
    fn a_pid_cycle_does_not_loop_and_yields_no_double_capture() {
        let procs = plist(&[(10, 11, "chat.exe"), (11, 10, "chat.exe"), (12, 12, "chat.exe")]);
        let found = roots(&["chat.exe"], &procs, GAME);
        // 12 is its own parent: a root. 10 and 11 are each other's ancestor: neither is a
        // root by the ancestor rule, and they are never both captured.
        assert!(found.contains(&r("chat.exe", 12)), "{found:?}");
        assert!(found.iter().filter(|(_, p)| *p == 10 || *p == 11).count() <= 1, "{found:?}");
    }

    #[test]
    fn apps_that_are_not_running_and_duplicate_spellings_yield_nothing_extra() {
        let procs = plist(&[(4, 0, "explorer.exe"), (10, 4, "chat.exe")]);
        assert!(roots(&["obs64.exe"], &procs, GAME).is_empty());
        assert_eq!(roots(&["Chat.exe", "chat.EXE"], &procs, GAME), [r("Chat.exe", 10)]);
    }

    /// How long a fake stuck activation ignores the stop flag; longer than any hang
    /// guard below, so an unbounded join always fails them.
    const STUCK_FOR: Duration = Duration::from_secs(10);
    /// Upper bound for the default suite: only catches hangs, so a loaded machine cannot
    /// make these tests flaky. The tight bounds are in `tight_stop_timings` (ignored).
    const HANG_GUARD: Duration = Duration::from_secs(5);

    /// A source whose "activation" ignores the stop flag for [`STUCK_FOR`].
    fn stuck_source() -> Source {
        Source::spawn_with(SourceKind::ProcessTree(1), |_, _| {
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
        let source = Source::spawn_with(SourceKind::SystemLoopback(0), |_, _| Err("no".into()));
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
    fn ring_tells_which_takes_carry_boosted_samples() {
        let mut ring = Ring::default();
        let mut out = Vec::new();
        ring.push(&frames(PRIME_FRAMES, 0.1));
        ring.trim(0);
        assert!(!ring.take(480, &mut out), "pushed plain");
        ring.push_with(&frames(480, 0.2), true);
        ring.push(&frames(480, 0.3));
        // Conservative: everything up to the last boosted sample counts as boosted.
        assert!(ring.take(PRIME_FRAMES - 480, &mut out));
        assert_eq!(out, frames(PRIME_FRAMES - 480, 0.1));
        assert!(ring.take(480, &mut out));
        assert_eq!(out, frames(480, 0.2));
        assert!(!ring.take(480, &mut out), "pushed plain");
        assert_eq!(out, frames(480, 0.3));
        // Dropping the oldest moves the mark with them.
        let mut ring = Ring::default();
        ring.push_with(&frames(MAX_FRAMES, 0.1), true);
        ring.push(&frames(MAX_FRAMES, 0.2));
        ring.trim(0);
        assert!(!ring.take(TICK_FRAMES, &mut out), "the boosted samples were dropped");
    }

    fn device(channels: u16, mask: u32) -> DeviceInfo {
        DeviceInfo { name: "d".into(), channels, rate: 48_000, mask, spatial: Some(false) }
    }

    #[test]
    fn surround_devices_are_asked_for_stereo_unless_the_setting_is_on() {
        let off = CaptureOptions::default();
        let on = CaptureOptions { surround: true };
        let d71 = device(8, 0x63F);
        assert_eq!(surround_request(off, Some(&d71)), None, "1.1.3's stereo request");
        assert_eq!(surround_request(on, Some(&d71)), Some((8, 0x63F)));
        assert_eq!(surround_request(on, Some(&device(6, 0))), Some((6, 0x3F)), "usual mask");
        assert_eq!(surround_request(on, Some(&device(2, 0x3))), None, "stereo device");
        assert_eq!(surround_request(on, None), None, "device unknown");
        assert!(!CaptureOptions::default().surround, "off by default");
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
