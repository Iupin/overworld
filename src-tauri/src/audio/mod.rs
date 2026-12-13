//! WASAPI capture of the game, the microphone and allowed applications, each as its own
//! stereo slot, streamed sample-aligned through one named pipe as a single 2K-channel
//! 48 kHz f32le stream (research `docs/research/2026-12-ffmpeg-capture.md` section 4 and
//! Decisions (c)).
//!
//! Threads: one per source (see `sources.rs`), a supervisor that attaches and detaches
//! sources every 2 s and publishes [`SourceReport`]s, and a writer that owns the pipe and
//! writes one tick per 10 ms of real time, filling with silence wherever a source has
//! nothing, so sync survives silence and sources that come and go. No thread holds a lock
//! while it waits on WASAPI or the pipe.

pub mod devices;
pub mod mixer;
mod pipe;
pub mod sources;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub use devices::{list_audio_apps, list_microphones};

use crate::error::{AppError, Result};
use crate::types::{AudioMode, AudioSettings};
use mixer::{frames_due, gain, interleave_slots, mix, TICK_FRAMES};
use pipe::{Event, Pipe};
use sources::{lock_ring, pids_for_apps, stop_all, SharedRing, Source, SourceKind, SourceState};

/// Most allowed applications that get a slot.
pub const MAX_APPS: usize = 6;
/// How often running processes are matched against the allowed apps, and failed sources
/// retried.
const SCAN_INTERVAL: Duration = Duration::from_secs(2);
/// How often the supervisor checks source states for the report.
const SUPERVISOR_POLL_MS: u32 = 50;
/// Writer wake-up period: one tick.
const WRITER_POLL_MS: u32 = 10;
/// Most ticks written in one pipe write (1 s); a writer that fell behind catches up in
/// pieces of this size.
const MAX_TICKS_PER_WRITE: usize = 100;

/// The state of the sources, sent through `on_report` whenever it changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceReport {
    /// At least one source is capturing.
    pub any_audio: bool,
    /// The microphone is capturing.
    pub mic_live: bool,
    /// Labels (from [`slot_labels`]) of sources that failed to start or died; each is
    /// retried on the next 2 s scan.
    pub missing: Vec<String>,
}

/// A running capture: writer thread, supervisor (which owns the source threads) and the
/// shared stop flag. Stops when dropped.
pub struct AudioCapture {
    mode: AudioMode,
    labels: Vec<String>,
    shared: Arc<Shared>,
    writer: Option<JoinHandle<()>>,
    supervisor: Option<JoinHandle<()>>,
}

/// Process: `["Game", "Microphone"?, each allowed app exe (first 6, duplicates ignoring
/// case dropped)...]`;
/// System: `["System sound", "Microphone"?]` (allowed apps are not captured).
pub fn slot_labels(mode: AudioMode, settings: &AudioSettings) -> Vec<String> {
    let first = match mode {
        AudioMode::Process => "Game",
        AudioMode::System => "System sound",
    };
    let mut labels = vec![first.to_string()];
    if settings.microphone.is_some() {
        labels.push("Microphone".to_string());
    }
    if mode == AudioMode::Process {
        labels.extend(app_slots(&settings.allowed_apps));
    }
    labels
}

/// The allowed apps that get slots: de-duplicated ignoring case (the first spelling
/// wins), then the first [`MAX_APPS`].
fn app_slots(allowed: &[String]) -> Vec<String> {
    let mut apps: Vec<String> = Vec::new();
    for app in allowed {
        if !apps.iter().any(|a| a.to_lowercase() == app.to_lowercase()) {
            apps.push(app.clone());
        }
    }
    apps.truncate(MAX_APPS);
    apps
}

/// `\\.\pipe\overworld-audio-<session>`.
pub fn pipe_name(session: u64) -> String {
    format!(r"\\.\pipe\overworld-audio-{session}")
}

/// Creates the pipe server `pipe` (before returning, so ffmpeg can be started right
/// after), starts the sources, and streams `slot_labels(mode, &settings).len()` stereo
/// slots once a client connects, beginning with silence. `game_pid` is the game's process
/// (its process tree is captured in `Process` mode; unused in `System` mode).
///
/// `on_report` runs on the capture's supervisor thread, which also attaches and retries
/// sources: it must return quickly and must not block (hand the report to another thread
/// or an event loop instead).
pub fn start(
    mode: AudioMode,
    game_pid: u32,
    settings: AudioSettings,
    pipe: &str,
    on_report: impl Fn(SourceReport) + Send + 'static,
) -> Result<AudioCapture> {
    start_with(mode, game_pid, settings, pipe, on_report, Environment::real())
}

/// [`start`] with the way sources are created and processes are listed passed in.
fn start_with(
    mode: AudioMode,
    game_pid: u32,
    settings: AudioSettings,
    pipe: &str,
    on_report: impl Fn(SourceReport) + Send + 'static,
    env: Environment,
) -> Result<AudioCapture> {
    if !pipe.starts_with(r"\\.\pipe\") {
        return Err(AppError::InvalidInput(format!("not a local pipe name: {pipe}")));
    }
    let labels = slot_labels(mode.clone(), &settings);
    let layout = Layout::new(&labels, &settings, mode.clone());
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        stop_event: Event::new()?,
        mic_volume: AtomicU8::new(settings.mic_volume.min(100)),
        microphone: Mutex::new(settings.microphone.clone()),
        routes: Mutex::new(vec![Vec::new(); labels.len()]),
        failure: Mutex::new(None),
    });
    let server = Pipe::create(pipe)?;

    let writer = {
        let shared = shared.clone();
        let (slots, mic_slot) = (labels.len(), layout.mic_slot);
        std::thread::Builder::new()
            .name("overworld-audio-writer".into())
            .spawn(move || writer_thread(&server, &shared, slots, mic_slot))?
    };
    let supervisor = {
        let shared = shared.clone();
        let supervisor = Supervisor::new(mode.clone(), game_pid, layout, shared, env);
        std::thread::Builder::new()
            .name("overworld-audio-supervisor".into())
            .spawn(move || supervisor.run(on_report))
    };
    let supervisor = match supervisor {
        Ok(handle) => handle,
        Err(err) => {
            shared.request_stop();
            let _ = writer.join();
            return Err(err.into());
        }
    };
    Ok(AudioCapture { mode, labels, shared, writer: Some(writer), supervisor: Some(supervisor) })
}

impl AudioCapture {
    /// Applies `settings` in place and returns `true` when the slot layout is unchanged
    /// (microphone volume, or another microphone device in the same slot); returns
    /// `false`, changing nothing, when `slot_labels` would change: the caller must
    /// restart recording.
    pub fn update(&self, settings: AudioSettings) -> bool {
        if slot_labels(self.mode.clone(), &settings) != self.labels {
            return false;
        }
        self.shared.mic_volume.store(settings.mic_volume.min(100), Ordering::SeqCst);
        *lock(&self.shared.microphone) = settings.microphone;
        true
    }

    /// Why the stream ended on its own (the client disconnected, or a pipe operation
    /// failed); `None` while it is streaming or waiting for the client. Once set, every
    /// thread has been told to stop; call [`AudioCapture::stop`] to finish.
    pub fn failure(&self) -> Option<String> {
        lock(&self.shared.failure).clone()
    }

    /// The slot labels this capture streams, in channel order.
    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    /// Stops every thread and closes the pipe. Returns promptly whether or not a client
    /// ever connected.
    pub fn stop(self) {}

    fn shutdown(&mut self) {
        self.shared.request_stop();
        if let Some(thread) = self.writer.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.supervisor.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// State shared by the handle, the writer and the supervisor.
struct Shared {
    stop: AtomicBool,
    /// Set together with `stop`, to wake waits on the pipe and the poll sleeps.
    stop_event: Event,
    mic_volume: AtomicU8,
    /// Device id of the microphone; changed in place by `update`.
    microphone: Mutex<Option<String>>,
    /// Per slot, the rings of the sources currently attached to it.
    routes: Mutex<Vec<Vec<SharedRing>>>,
    failure: Mutex<Option<String>>,
}

impl Shared {
    fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.stop_event.set();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Which slot each kind of source goes to.
struct Layout {
    labels: Vec<String>,
    mic_slot: Option<usize>,
    /// The allowed apps that have slots (`Process` mode only), in slot order.
    apps: Vec<String>,
    first_app_slot: usize,
}

impl Layout {
    fn new(labels: &[String], settings: &AudioSettings, mode: AudioMode) -> Layout {
        let mic_slot = settings.microphone.as_ref().map(|_| 1);
        let first_app_slot = 1 + usize::from(mic_slot.is_some());
        let apps = match mode {
            AudioMode::Process => app_slots(&settings.allowed_apps),
            AudioMode::System => Vec::new(),
        };
        Layout { labels: labels.to_vec(), mic_slot, apps, first_app_slot }
    }

    fn app_slot(&self, app: &str) -> Option<usize> {
        self.apps.iter().position(|a| a == app).map(|i| self.first_app_slot + i)
    }
}

// ---- supervisor ----

/// Running processes as `(pid, lowercase exe file name)`, and the game's process tree.
#[derive(Debug, Clone, Default)]
struct ProcessSnapshot {
    procs: Vec<(u32, String)>,
    game_tree: Vec<u32>,
}

/// How the supervisor creates sources and lists processes (a seam for tests).
struct Environment {
    spawn: Box<dyn Fn(SourceKind) -> Source + Send>,
    processes: Box<dyn Fn(u32) -> ProcessSnapshot + Send>,
}

impl Environment {
    /// WASAPI sources and the real process list.
    fn real() -> Environment {
        Environment {
            spawn: Box::new(Source::spawn),
            processes: Box::new(|game_pid| ProcessSnapshot {
                procs: crate::platform::list_processes_with_windows()
                    .into_iter()
                    .filter_map(|p| devices::exe_file_name(&p.exe).map(|exe| (p.pid, exe)))
                    .collect(),
                game_tree: crate::platform::process_tree(game_pid),
            }),
        }
    }
}

/// `(slot, source)` for everything that should be captured: the game (its whole process
/// tree in `Process` mode, the default render endpoint in `System` mode), the microphone
/// if the layout has its slot, and each process of each allowed app on its own (without
/// its children) except those in the game's tree. `snapshot` is only needed when the
/// layout has apps.
fn desired_sources(
    mode: &AudioMode,
    game_pid: u32,
    layout: &Layout,
    microphone: Option<String>,
    snapshot: Option<&ProcessSnapshot>,
) -> Vec<(usize, SourceKind)> {
    let game = match mode {
        AudioMode::Process => SourceKind::ProcessTree(game_pid),
        AudioMode::System => SourceKind::SystemLoopback,
    };
    let mut desired = vec![(0, game)];
    if let (Some(slot), Some(id)) = (layout.mic_slot, microphone) {
        desired.push((slot, SourceKind::Microphone(id)));
    }
    if let Some(snapshot) = snapshot {
        for (app, pid) in pids_for_apps(&layout.apps, &snapshot.procs, &snapshot.game_tree) {
            if let Some(slot) = layout.app_slot(&app) {
                desired.push((slot, SourceKind::AppProcess(pid)));
            }
        }
    }
    desired
}

struct Attached {
    slot: usize,
    source: Source,
}

struct Supervisor {
    mode: AudioMode,
    game_pid: u32,
    layout: Layout,
    shared: Arc<Shared>,
    env: Environment,
    attached: Vec<Attached>,
    /// Per slot: its latest source failed and none has started since.
    failed: Vec<bool>,
    /// The last report sent.
    last: Option<SourceReport>,
}

impl Supervisor {
    fn new(
        mode: AudioMode,
        game_pid: u32,
        layout: Layout,
        shared: Arc<Shared>,
        env: Environment,
    ) -> Supervisor {
        let failed = vec![false; layout.labels.len()];
        Supervisor { mode, game_pid, layout, shared, env, attached: Vec::new(), failed, last: None }
    }

    fn run(mut self, on_report: impl Fn(SourceReport)) {
        let mut next_scan = Instant::now();
        while !self.shared.stopped() {
            let scan = Instant::now() >= next_scan;
            if scan {
                next_scan = Instant::now() + SCAN_INTERVAL;
            }
            if let Some(report) = self.step(scan) {
                on_report(report);
            }
            self.shared.stop_event.wait(SUPERVISOR_POLL_MS);
        }
        lock(&self.shared.routes).iter_mut().for_each(Vec::clear);
        stop_all(self.attached.drain(..).map(|a| a.source), &|| false);
    }

    /// One supervisor round: notes started and failed sources, scans if `scan` (attach,
    /// detach, retry), republishes the routes if they changed, and returns the report if
    /// it differs from the last one returned.
    fn step(&mut self, scan: bool) -> Option<SourceReport> {
        let mut changed = self.reap();
        if scan {
            changed |= self.scan();
        }
        if changed {
            self.publish_routes();
        }
        let report = self.report();
        if self.last.as_ref() == Some(&report) {
            return None;
        }
        self.last = Some(report.clone());
        Some(report)
    }

    /// Notes sources that started, and drops those that failed or ended (marking their
    /// slot failed). Returns whether any was dropped.
    fn reap(&mut self) -> bool {
        let mut dropped = Vec::new();
        let mut kept = Vec::with_capacity(self.attached.len());
        for attached in self.attached.drain(..) {
            match attached.source.state() {
                SourceState::Starting => kept.push(attached),
                SourceState::Running => {
                    self.failed[attached.slot] = false;
                    kept.push(attached);
                }
                SourceState::Failed | SourceState::Stopped => {
                    self.failed[attached.slot] = true;
                    dropped.push(attached.source);
                }
            }
        }
        self.attached = kept;
        let any = !dropped.is_empty();
        let shared = self.shared.clone();
        stop_all(dropped, &|| shared.stopped());
        any
    }

    /// Detaches sources that are no longer wanted and starts the wanted ones that are
    /// missing (which retries failed ones). Returns whether anything changed.
    fn scan(&mut self) -> bool {
        let microphone = lock(&self.shared.microphone).clone();
        let snapshot = (!self.layout.apps.is_empty()).then(|| (self.env.processes)(self.game_pid));
        let desired =
            desired_sources(&self.mode, self.game_pid, &self.layout, microphone, snapshot.as_ref());
        let wanted = |a: &Attached| {
            desired.iter().any(|(slot, kind)| *slot == a.slot && *kind == a.source.kind)
        };
        let (kept, removed): (Vec<Attached>, Vec<Attached>) =
            self.attached.drain(..).partition(|a| wanted(a));
        self.attached = kept;
        let mut changed = !removed.is_empty();
        let shared = self.shared.clone();
        stop_all(removed.into_iter().map(|a| a.source), &|| shared.stopped());
        for (slot, kind) in &desired {
            if !self.attached.iter().any(|a| a.slot == *slot && a.source.kind == *kind) {
                let source = (self.env.spawn)(kind.clone());
                self.attached.push(Attached { slot: *slot, source });
                changed = true;
            }
        }
        // A slot with nothing to capture (an allowed app that is not running) is absent,
        // not missing.
        for (slot, failed) in self.failed.iter_mut().enumerate() {
            if !desired.iter().any(|(s, _)| *s == slot) {
                *failed = false;
            }
        }
        changed
    }

    fn publish_routes(&self) {
        let mut routes = vec![Vec::new(); self.layout.labels.len()];
        for attached in &self.attached {
            if let Some(slot) = routes.get_mut(attached.slot) {
                slot.push(attached.source.ring.clone());
            }
        }
        *lock(&self.shared.routes) = routes;
    }

    fn report(&self) -> SourceReport {
        let running = |slot: Option<usize>| {
            self.attached.iter().any(|a| {
                slot.is_none_or(|s| a.slot == s) && a.source.state() == SourceState::Running
            })
        };
        SourceReport {
            any_audio: running(None),
            mic_live: self.layout.mic_slot.is_some() && running(self.layout.mic_slot),
            missing: self
                .layout
                .labels
                .iter()
                .zip(&self.failed)
                .filter(|(_, failed)| **failed)
                .map(|(label, _)| label.clone())
                .collect(),
        }
    }
}

// ---- writer ----

fn writer_thread(pipe: &Pipe, shared: &Shared, slots: usize, mic_slot: Option<usize>) {
    if let Err(message) = stream(pipe, shared, slots, mic_slot) {
        *lock(&shared.failure) = Some(message);
        shared.request_stop();
    }
}

/// Waits for the client, then writes real-time ticks until stopped. `Err` when the
/// client disconnects or a pipe operation fails.
fn stream(
    pipe: &Pipe,
    shared: &Shared,
    slots: usize,
    mic_slot: Option<usize>,
) -> std::result::Result<(), String> {
    let connected =
        pipe.connect(&shared.stop_event).map_err(|e| format!("audio pipe connect failed: {e}"))?;
    if !connected {
        return Ok(());
    }
    let started = Instant::now();
    let mut written: u64 = 0;
    let mut ticker = TickMixer::new(slots, mic_slot);
    let mut frames: Vec<f32> = Vec::new();
    let mut bytes: Vec<u8> = Vec::new();
    while !shared.stopped() {
        let due_ticks = frames_due(started.elapsed(), written) / TICK_FRAMES as u64;
        let ticks = usize::try_from(due_ticks).unwrap_or(usize::MAX).min(MAX_TICKS_PER_WRITE);
        if ticks > 0 {
            let routes = lock(&shared.routes).clone();
            // Once per wake: everything due now is owed, not backlog (the writer may have
            // woken late), so the drift trim only drops what lies beyond it.
            let owed = usize::try_from(due_ticks).unwrap_or(usize::MAX).saturating_mul(TICK_FRAMES);
            ticker.trim(&routes, owed);
            let mic_gain = gain(shared.mic_volume.load(Ordering::SeqCst));
            frames.clear();
            for _ in 0..ticks {
                ticker.tick(&routes, mic_gain, &mut frames);
            }
            bytes.clear();
            bytes.extend(frames.iter().flat_map(|sample| sample.to_le_bytes()));
            let completed = pipe
                .write_all(&bytes, &shared.stop_event)
                .map_err(|e| format!("audio pipe write failed: {e}"))?;
            if !completed {
                return Ok(());
            }
            written += (ticks * TICK_FRAMES) as u64;
            if ticks == MAX_TICKS_PER_WRITE {
                continue;
            }
        }
        shared.stop_event.wait(WRITER_POLL_MS);
    }
    Ok(())
}

/// Builds one tick of interleaved frames from the slots' rings, reusing its buffers.
struct TickMixer {
    slots: usize,
    mic_slot: Option<usize>,
    /// Samples taken from each ring of the slot being mixed.
    taken: Vec<Vec<f32>>,
    /// One mixed stereo tick per slot.
    mixed: Vec<Vec<f32>>,
}

impl TickMixer {
    fn new(slots: usize, mic_slot: Option<usize>) -> TickMixer {
        TickMixer {
            slots,
            mic_slot,
            taken: Vec::new(),
            mixed: vec![vec![0.0; TICK_FRAMES * 2]; slots],
        }
    }

    /// Primes and trims every ring once per writer wake; `owed_frames` are the frames due
    /// in this wake (see [`sources::Ring::trim`]).
    fn trim(&self, routes: &[Vec<SharedRing>], owed_frames: usize) {
        for ring in routes.iter().flatten() {
            lock_ring(ring).trim(owed_frames);
        }
    }

    /// Appends one tick (`TICK_FRAMES` frames of `2 * slots` channels) to `out`. A slot
    /// without sources, or whose rings are short, is silent where data is missing.
    fn tick(&mut self, routes: &[Vec<SharedRing>], mic_gain: f32, out: &mut Vec<f32>) {
        for slot in 0..self.slots {
            let rings = routes.get(slot).map_or(&[][..], Vec::as_slice);
            if self.taken.len() < rings.len() {
                self.taken.resize_with(rings.len(), Vec::new);
            }
            for (ring, taken) in rings.iter().zip(self.taken.iter_mut()) {
                lock_ring(ring).take(TICK_FRAMES, taken);
            }
            let slot_gain = if Some(slot) == self.mic_slot { mic_gain } else { 1.0 };
            let inputs: Vec<(&[f32], f32)> =
                self.taken[..rings.len()].iter().map(|t| (t.as_slice(), slot_gain)).collect();
            mix(&inputs, &mut self.mixed[slot]);
        }
        let slots: Vec<&[f32]> = self.mixed.iter().map(Vec::as_slice).collect();
        interleave_slots(&slots, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};

    fn settings(mic: Option<&str>, apps: &[&str]) -> AudioSettings {
        AudioSettings {
            microphone: mic.map(str::to_string),
            mic_volume: 100,
            allowed_apps: apps.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn slot_labels_process_mode() {
        let with_mic = settings(Some("{mic}"), &["discord.exe"]);
        assert_eq!(
            slot_labels(AudioMode::Process, &with_mic),
            ["Game", "Microphone", "discord.exe"]
        );
        let no_mic = settings(None, &["discord.exe"]);
        assert_eq!(slot_labels(AudioMode::Process, &no_mic), ["Game", "discord.exe"]);
    }

    #[test]
    fn slot_labels_system_mode_ignores_allowed_apps() {
        let s = settings(Some("{mic}"), &["discord.exe"]);
        assert_eq!(slot_labels(AudioMode::System, &s), ["System sound", "Microphone"]);
        assert_eq!(slot_labels(AudioMode::System, &settings(None, &["a.exe"])), ["System sound"]);
    }

    #[test]
    fn slot_labels_give_slots_to_the_first_six_apps_only() {
        let apps = ["a.exe", "b.exe", "c.exe", "d.exe", "e.exe", "f.exe", "g.exe", "h.exe"];
        let labels = slot_labels(AudioMode::Process, &settings(None, &apps));
        assert_eq!(labels, ["Game", "a.exe", "b.exe", "c.exe", "d.exe", "e.exe", "f.exe"]);
    }

    #[test]
    fn slot_labels_give_one_slot_per_app_ignoring_case_first_spelling_wins() {
        let s =
            settings(Some("{mic}"), &["Discord.exe", "obs64.exe", "discord.exe", "DISCORD.EXE"]);
        assert_eq!(
            slot_labels(AudioMode::Process, &s),
            ["Game", "Microphone", "Discord.exe", "obs64.exe"]
        );
        let layout = Layout::new(&slot_labels(AudioMode::Process, &s), &s, AudioMode::Process);
        assert_eq!(layout.apps, ["Discord.exe", "obs64.exe"]);
        // Duplicates do not use up one of the six slots.
        let apps = ["a.exe", "A.exe", "b.exe", "c.exe", "d.exe", "e.exe", "f.exe", "g.exe"];
        let labels = slot_labels(AudioMode::Process, &settings(None, &apps));
        assert_eq!(labels, ["Game", "a.exe", "b.exe", "c.exe", "d.exe", "e.exe", "f.exe"]);
    }

    #[test]
    fn pipe_name_is_session_specific() {
        assert!(pipe_name(7).ends_with("overworld-audio-7"));
        assert_eq!(pipe_name(7), r"\\.\pipe\overworld-audio-7");
    }

    #[test]
    fn layout_puts_apps_after_the_microphone() {
        let s = settings(Some("{mic}"), &["a.exe", "b.exe"]);
        let layout = Layout::new(&slot_labels(AudioMode::Process, &s), &s, AudioMode::Process);
        assert_eq!(layout.mic_slot, Some(1));
        assert_eq!(layout.app_slot("b.exe"), Some(3));
        let s = settings(None, &["a.exe"]);
        let layout = Layout::new(&slot_labels(AudioMode::Process, &s), &s, AudioMode::Process);
        assert_eq!((layout.mic_slot, layout.app_slot("a.exe")), (None, Some(1)));
    }

    #[test]
    fn tick_mixer_fills_silence_and_applies_the_microphone_gain() {
        let mic: SharedRing = SharedRing::default();
        lock_ring(&mic).push(&vec![0.5; 2 * 2 * TICK_FRAMES * 3]);
        let routes = vec![Vec::new(), vec![mic]];
        let mut ticker = TickMixer::new(2, Some(1));
        let mut out = Vec::new();
        ticker.trim(&routes, TICK_FRAMES);
        ticker.tick(&routes, 0.5, &mut out);
        assert_eq!(out.len(), TICK_FRAMES * 4);
        assert_eq!(&out[..4], &[0.0, 0.0, 0.25, 0.25]);
    }

    // ---- source selection (pure) ----

    fn layout(mode: AudioMode, s: &AudioSettings) -> Layout {
        Layout::new(&slot_labels(mode.clone(), s), s, mode)
    }

    fn snapshot(procs: &[(u32, &str)], game_tree: &[u32]) -> ProcessSnapshot {
        ProcessSnapshot {
            procs: procs.iter().map(|(pid, exe)| (*pid, exe.to_string())).collect(),
            game_tree: game_tree.to_vec(),
        }
    }

    #[test]
    fn game_is_captured_with_its_tree_and_each_app_process_on_its_own() {
        let s = settings(Some("{mic}"), &["discord.exe", "steam.exe"]);
        let layout = layout(AudioMode::Process, &s);
        // Discord: parent 11 and its child 12 play through the same app; steam.exe (20) is
        // the game's launcher (an ancestor, so not in the game's tree); 13 is a Discord
        // process the game itself started.
        let procs = snapshot(
            &[
                (10, "game.exe"),
                (11, "discord.exe"),
                (12, "discord.exe"),
                (13, "discord.exe"),
                (20, "steam.exe"),
            ],
            &[10, 13],
        );
        let desired =
            desired_sources(&AudioMode::Process, 10, &layout, Some("{mic}".into()), Some(&procs));
        assert_eq!(
            desired,
            vec![
                (0, SourceKind::ProcessTree(10)),
                (1, SourceKind::Microphone("{mic}".into())),
                (2, SourceKind::AppProcess(11)),
                (2, SourceKind::AppProcess(12)),
                (3, SourceKind::AppProcess(20)),
            ]
        );
    }

    #[test]
    fn system_mode_captures_the_endpoint_and_no_apps() {
        let s = settings(None, &["discord.exe"]);
        let layout = layout(AudioMode::System, &s);
        let procs = snapshot(&[(11, "discord.exe")], &[]);
        let desired = desired_sources(&AudioMode::System, 0, &layout, None, Some(&procs));
        assert_eq!(desired, vec![(0, SourceKind::SystemLoopback)]);
    }

    // ---- supervisor with fake sources ----

    type Spawned = Arc<Mutex<Vec<(SourceKind, sources::FakeState)>>>;

    /// A supervisor whose sources are fakes (recorded in the returned list, newest last)
    /// and whose process list is the returned snapshot.
    fn fake_supervisor(
        mode: AudioMode,
        s: &AudioSettings,
    ) -> (Supervisor, Spawned, Arc<Mutex<ProcessSnapshot>>) {
        let spawned: Spawned = Arc::default();
        let processes = Arc::new(Mutex::new(ProcessSnapshot::default()));
        let env = {
            let (spawned, processes) = (spawned.clone(), processes.clone());
            Environment {
                spawn: Box::new(move |kind| {
                    let (source, state) = Source::fake(kind.clone());
                    lock(&spawned).push((kind, state));
                    source
                }),
                processes: Box::new(move |_| lock(&processes).clone()),
            }
        };
        let labels = slot_labels(mode.clone(), s);
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            stop_event: Event::new().unwrap(),
            mic_volume: AtomicU8::new(100),
            microphone: Mutex::new(s.microphone.clone()),
            routes: Mutex::new(vec![Vec::new(); labels.len()]),
            failure: Mutex::new(None),
        });
        let layout = Layout::new(&labels, s, mode.clone());
        (Supervisor::new(mode, 10, layout, shared, env), spawned, processes)
    }

    fn set_latest(spawned: &Spawned, kind: &SourceKind, state: SourceState) {
        let spawned = lock(spawned);
        let (_, fake) = spawned.iter().rev().find(|(k, _)| k == kind).expect("spawned");
        fake.set(state);
    }

    fn spawn_count(spawned: &Spawned, kind: &SourceKind) -> usize {
        lock(spawned).iter().filter(|(k, _)| k == kind).count()
    }

    fn report(any_audio: bool, mic_live: bool, missing: &[&str]) -> SourceReport {
        SourceReport {
            any_audio,
            mic_live,
            missing: missing.iter().map(|m| m.to_string()).collect(),
        }
    }

    #[test]
    fn failed_source_is_missing_until_a_retry_on_the_next_scan_starts() {
        let s = settings(Some("{mic}"), &[]);
        let (mut sup, spawned, _) = fake_supervisor(AudioMode::Process, &s);
        let game = SourceKind::ProcessTree(10);
        let mic = SourceKind::Microphone("{mic}".into());

        assert_eq!(sup.step(true), Some(report(false, false, &[])));
        set_latest(&spawned, &game, SourceState::Running);
        set_latest(&spawned, &mic, SourceState::Failed);
        assert_eq!(sup.step(false), Some(report(true, false, &["Microphone"])));
        assert_eq!(sup.step(false), None, "unchanged report must not be sent again");
        assert_eq!(spawn_count(&spawned, &mic), 1, "no retry before the next scan");

        assert_eq!(sup.step(true), None, "retry is starting: still missing");
        assert_eq!(spawn_count(&spawned, &mic), 2, "retried on the scan");
        assert_eq!(spawn_count(&spawned, &game), 1, "a running source is kept");
        set_latest(&spawned, &mic, SourceState::Running);
        assert_eq!(sup.step(false), Some(report(true, true, &[])));
        assert_eq!(sup.step(true), None);
    }

    #[test]
    fn allowed_app_not_running_is_absent_not_missing() {
        let s = settings(None, &["discord.exe"]);
        let (mut sup, spawned, processes) = fake_supervisor(AudioMode::Process, &s);
        let app = SourceKind::AppProcess(50);

        assert_eq!(sup.step(true), Some(report(false, false, &[])));
        assert_eq!(spawn_count(&spawned, &app), 0);

        *lock(&processes) = snapshot(&[(50, "discord.exe")], &[10]);
        assert_eq!(sup.step(true), None);
        assert_eq!(spawn_count(&spawned, &app), 1, "newcomer attached on the scan");
        set_latest(&spawned, &app, SourceState::Failed);
        assert_eq!(sup.step(false), Some(report(false, false, &["discord.exe"])));

        // The app quits: it is absent, so no longer missing.
        *lock(&processes) = ProcessSnapshot::default();
        assert_eq!(sup.step(true), Some(report(false, false, &[])));
        assert_eq!(spawn_count(&spawned, &app), 1);
    }

    #[test]
    fn detached_app_process_leaves_the_routes() {
        let s = settings(None, &["discord.exe"]);
        let (mut sup, _, processes) = fake_supervisor(AudioMode::Process, &s);
        *lock(&processes) = snapshot(&[(50, "discord.exe"), (51, "discord.exe")], &[]);
        sup.step(true);
        assert_eq!(lock(&sup.shared.routes).iter().map(Vec::len).collect::<Vec<_>>(), [1, 2]);
        *lock(&processes) = snapshot(&[(51, "discord.exe")], &[]);
        sup.step(true);
        assert_eq!(lock(&sup.shared.routes).iter().map(Vec::len).collect::<Vec<_>>(), [1, 1]);
    }

    /// Upper bound for stop in the default suite: only catches hangs, so a loaded machine
    /// cannot make it flaky. The tight bounds are in the `tight_*` tests (ignored).
    const HANG_GUARD: Duration = Duration::from_secs(5);

    /// An environment whose sources all hang in "activation" for 10 s, ignoring stop,
    /// and whose process list comes from `procs` (called once per scan).
    fn stuck_environment(procs: impl Fn() -> ProcessSnapshot + Send + 'static) -> Environment {
        Environment {
            spawn: Box::new(|kind| {
                Source::spawn_with(kind, |_, _| {
                    std::thread::sleep(Duration::from_secs(10));
                    Ok(())
                })
            }),
            processes: Box::new(move |_| procs()),
        }
    }

    /// Starts a Process-mode capture with stuck sources, waits `before_stop`, and returns
    /// how long `stop` took.
    fn stop_time_with_stuck_sources(
        n: u64,
        procs: impl Fn() -> ProcessSnapshot + Send + 'static,
        before_stop: Duration,
    ) -> Duration {
        let s = settings(Some("{mic}"), &["discord.exe"]);
        let env = stuck_environment(procs);
        let capture =
            start_with(AudioMode::Process, 10, s, &test_pipe(n), |_| {}, env).expect("start");
        std::thread::sleep(before_stop);
        let begun = Instant::now();
        capture.stop();
        begun.elapsed()
    }

    fn two_discord_processes() -> ProcessSnapshot {
        snapshot(&[(50, "discord.exe"), (51, "discord.exe")], &[])
    }

    /// Discord 50 runs at the first scan and has quit by the second (at 2 s).
    fn discord_that_quits() -> impl Fn() -> ProcessSnapshot + Send + 'static {
        let scans = std::sync::atomic::AtomicUsize::new(0);
        move || {
            if scans.fetch_add(1, Ordering::SeqCst) == 0 {
                snapshot(&[(50, "discord.exe")], &[])
            } else {
                ProcessSnapshot::default()
            }
        }
    }

    #[test]
    fn stop_does_not_hang_with_sources_stuck_in_activation() {
        let took =
            stop_time_with_stuck_sources(5, two_discord_processes, Duration::from_millis(200));
        assert!(took < HANG_GUARD, "stop took {took:?}");
    }

    #[test]
    #[ignore = "tight wall-clock bounds; run with --ignored on an idle machine"]
    fn tight_stop_with_sources_stuck_in_activation() {
        let took =
            stop_time_with_stuck_sources(6, two_discord_processes, Duration::from_millis(200));
        assert!(took < Duration::from_secs(1), "stop took {took:?}");
    }

    #[test]
    #[ignore = "tight wall-clock bounds and a 2 s scan wait; run with --ignored"]
    fn tight_stop_while_a_removed_source_is_stuck() {
        // The second scan (at 2 s) removes the stuck Discord source and starts waiting up
        // to 500 ms for it; stop arrives about 100 ms into that wait. The removal wait
        // must end at once instead of running before the shutdown budget.
        let took =
            stop_time_with_stuck_sources(7, discord_that_quits(), Duration::from_millis(2_100));
        assert!(took < Duration::from_millis(750), "stop took {took:?}");
    }

    /// Unique per test process and call, so parallel tests never share a pipe.
    fn test_pipe(n: u64) -> String {
        pipe_name(u64::from(std::process::id()) * 100 + n)
    }

    #[test]
    fn rejects_a_non_pipe_name() {
        let result = start(AudioMode::System, 0, settings(None, &[]), r"C:\x", |_| {});
        assert!(matches!(result, Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn a_second_server_with_the_same_name_fails() {
        let pipe = test_pipe(1);
        let first = start(AudioMode::System, 0, settings(None, &[]), &pipe, |_| {}).unwrap();
        assert!(start(AudioMode::System, 0, settings(None, &[]), &pipe, |_| {}).is_err());
        first.stop();
    }

    #[test]
    fn stop_returns_promptly_when_no_client_ever_connected() {
        let capture =
            start(AudioMode::System, 0, settings(None, &[]), &test_pipe(2), |_| {}).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(capture.failure(), None);
        let begun = Instant::now();
        capture.stop();
        assert!(begun.elapsed() < HANG_GUARD, "stop took {:?}", begun.elapsed());
    }

    #[test]
    #[ignore = "tight wall-clock bounds; run with --ignored on an idle machine"]
    fn tight_stop_when_no_client_ever_connected() {
        let capture =
            start(AudioMode::System, 0, settings(None, &[]), &test_pipe(8), |_| {}).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let begun = Instant::now();
        capture.stop();
        assert!(begun.elapsed() < Duration::from_secs(1), "stop took {:?}", begun.elapsed());
    }

    #[test]
    fn update_applies_volume_in_place_and_refuses_a_layout_change() {
        let capture =
            start(AudioMode::System, 0, settings(None, &[]), &test_pipe(3), |_| {}).unwrap();
        let mut quieter = settings(None, &["discord.exe"]);
        quieter.mic_volume = 40;
        assert!(capture.update(quieter), "allowed apps do not change System slots");
        assert_eq!(capture.shared.mic_volume.load(Ordering::SeqCst), 40);
        assert!(!capture.update(settings(Some("{mic}"), &[])));
        assert_eq!(capture.labels(), ["System sound"]);
        capture.stop();
    }

    #[test]
    fn streams_in_real_time_and_reports_the_client_leaving() {
        let pipe = test_pipe(4);
        let capture = start(AudioMode::System, 0, settings(None, &[]), &pipe, |_| {}).unwrap();
        let mut client = std::fs::OpenOptions::new().read(true).open(&pipe).unwrap();
        let begun = Instant::now();
        // 0.5 s of 2 channels of f32.
        let mut want = 24_000 * 2 * 4;
        let mut buffer = vec![0u8; 8192];
        while want > 0 {
            let n = client.read(&mut buffer[..want.min(8192)]).unwrap();
            assert!(n > 0, "pipe closed early");
            want -= n;
        }
        // The writer is paced from the moment the client connected, so the data cannot
        // arrive faster than real time; a loaded machine can only make it slower, so the
        // upper bound only guards against a hang.
        let took = begun.elapsed();
        assert!(took >= Duration::from_millis(400), "0.5 s of audio arrived in {took:?}");
        assert!(took < Duration::from_secs(10), "0.5 s of audio took {took:?}");

        drop(client);
        let deadline = Instant::now() + Duration::from_secs(2);
        while capture.failure().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(capture.failure().is_some(), "client disconnect was not reported");
        let begun = Instant::now();
        capture.stop();
        assert!(begun.elapsed() < HANG_GUARD);
    }

    // ---- integration with the bundled ffmpeg (#[ignore]) ----

    fn ffmpeg_exe() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe")
    }

    /// Kills and reaps the child if the test ends before it exits.
    struct ChildGuard(Option<Child>);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// Has ffmpeg read the pipe for 3 s of wall-clock time (wall-clock timestamps, as the
    /// recorder uses) into `wav`. Returns ffmpeg's stderr.
    fn record_three_seconds(pipe: &str, channels: usize, wav: &Path) -> String {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let child = Command::new(ffmpeg_exe())
            .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
            .args(["-use_wallclock_as_timestamps", "1"])
            .args(["-f", "f32le", "-ar", "48000", "-ac", &channels.to_string(), "-i", pipe])
            // Rebase the wall-clock timestamps to 0 (keeping their spacing) so that `-t 3`
            // cuts after 3 s of real time.
            .args(["-af", "asetpts=PTS-STARTPTS", "-t", "3", "-c:a", "pcm_f32le", "-y"])
            .arg(wav)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn bundled ffmpeg");
        let mut guard = ChildGuard(Some(child));
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            let child = guard.0.as_mut().expect("child");
            if let Some(status) = child.try_wait().expect("try_wait") {
                break status;
            }
            assert!(Instant::now() < deadline, "ffmpeg did not finish within 20 s");
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut stderr = String::new();
        if let Some(mut pipe) = guard.0.take().and_then(|mut c| c.stderr.take()) {
            let _ = pipe.read_to_string(&mut stderr);
        }
        assert!(status.success(), "ffmpeg failed: {stderr}");
        stderr
    }

    /// `(channels, seconds)` of a pcm_f32le WAV at 48 kHz.
    fn wav_info(path: &Path) -> (u16, f64) {
        let bytes = std::fs::read(path).expect("read wav");
        assert_eq!(&bytes[..4], b"RIFF");
        let (mut pos, mut channels, mut data_len) = (12usize, 0u16, 0usize);
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if id == b"fmt " {
                channels = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
            } else if id == b"data" {
                data_len = len.min(bytes.len() - pos - 8);
                break;
            }
            pos += 8 + len + (len & 1);
        }
        assert!(channels > 0, "no fmt chunk");
        (channels, data_len as f64 / (48_000.0 * f64::from(channels) * 4.0))
    }

    /// Whether any report sent during the (finished) capture matches.
    fn seen(reports: &Mutex<Vec<SourceReport>>, what: impl Fn(&SourceReport) -> bool) -> bool {
        lock(reports).iter().any(what)
    }

    /// Starts a capture, records 3 s through ffmpeg, checks channels, length and that the
    /// client leaving is reported, and returns the reports seen.
    fn capture_three_seconds(
        mode: AudioMode,
        game_pid: u32,
        audio: AudioSettings,
        n: u64,
        slots: usize,
    ) -> Arc<Mutex<Vec<SourceReport>>> {
        let reports = Arc::new(Mutex::new(Vec::new()));
        let sink = reports.clone();
        let pipe = test_pipe(n);
        let capture =
            start(mode, game_pid, audio, &pipe, move |r| lock(&sink).push(r)).expect("start");
        assert_eq!(capture.labels().len(), slots);
        let dir = tempfile::tempdir().expect("temp dir");
        let wav = dir.path().join("capture.wav");

        let stderr = record_three_seconds(&pipe, 2 * slots, &wav);
        let (channels, seconds) = wav_info(&wav);
        println!("{channels} channels, {seconds:.3} s; ffmpeg stderr: {stderr:?}");
        println!("reports: {:?}", lock(&reports));
        std::fs::remove_file(&wav).expect("delete wav");
        assert_eq!(usize::from(channels), 2 * slots);
        assert!((seconds - 3.0).abs() <= 0.1, "wav is {seconds:.3} s, want 3.0 ± 0.1");

        let deadline = Instant::now() + Duration::from_secs(2);
        while capture.failure().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("after ffmpeg exited: {:?}", capture.failure());
        assert!(capture.failure().is_some(), "ffmpeg leaving was not reported");
        capture.stop();
        reports
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg against WASAPI; run with --ignored"]
    fn system_capture_without_microphone_keeps_real_time_length() {
        let reports = capture_three_seconds(AudioMode::System, 0, settings(None, &[]), 10, 1);
        assert!(seen(&reports, |r| r.any_audio), "system loopback never started");
        assert!(lock(&reports).iter().all(|r| r.missing.is_empty()));
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg against WASAPI; run with --ignored"]
    fn missing_microphone_is_reported_and_its_slot_stays_silent() {
        let audio = settings(Some("no-such-device"), &[]);
        let reports = capture_three_seconds(AudioMode::System, 0, audio, 11, 2);
        assert!(
            seen(&reports, |r| r.missing == ["Microphone"] && !r.mic_live),
            "microphone not reported missing"
        );
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg against WASAPI process loopback; run with --ignored"]
    fn process_capture_of_own_process_keeps_real_time_length() {
        let build = crate::platform::windows_build();
        if build < 22_000 {
            println!("skipped: process loopback needs build 22000+, this is {build}");
            return;
        }
        // Target this test process itself: it plays no sound, so this checks silence
        // filling through a live process loopback stream without touching any other app.
        let reports = capture_three_seconds(
            AudioMode::Process,
            std::process::id(),
            settings(None, &[]),
            12,
            1,
        );
        assert!(seen(&reports, |r| r.any_audio), "process loopback never started");
        assert!(lock(&reports).iter().all(|r| r.missing.is_empty()));
    }
}
