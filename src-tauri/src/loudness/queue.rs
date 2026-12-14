//! The background normalisation queue: one job at a time on a thread of its own.
//!
//! - Saves and the "Normalise" action only add an entry under a short lock and return; no lock
//!   of the queue is held while a job runs, and a job holds none the recorder, the save path or
//!   the hotkey path needs (see `job`).
//! - A clip that is busy is not worked on: one a user change holds ([`Queue::hold_clip`]: trim,
//!   audio-track switches, rename, delete, export), every clip while a clips-folder move runs
//!   ([`Queue::pause`]), and the clip open in the player or Editor ([`Queue::set_open`]) unless
//!   the player let go of it for this job. Holding a clip (or pausing) stops its running job at
//!   once; the job is done again later.
//! - A job that cannot finish now ([`Outcome::Deferred`]: the clip is open in another program,
//!   changed meanwhile, FFmpeg is missing) is retried with a growing pause, never failed;
//!   [`Queue::nudge`] retries at once (the player closed, an export ended).
//! - [`Queue::shutdown`] (quitting, an update install) stops the running job and waits briefly
//!   for it: the clip stays as it was saved, its temporary file is removed (a crash leaves it
//!   to the start-up sweep).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::job::{Outcome, Request};
use crate::types::{ClipLoudnessEvent, LoudnessPhase};

/// The first retry pause of a deferred job; doubled per attempt up to [`MAX_RETRY`].
const FIRST_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(300);
/// How long a hold, a pause or a shutdown waits for the running job to stop.
const STOP_WAIT: Duration = Duration::from_secs(30);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

/// Runs one job and receives the queue's events (the app; fakes in the tests).
pub trait Runner: Send + Sync + 'static {
    fn run(&self, req: &Request, cancel: &AtomicBool) -> Outcome;
    fn event(&self, event: ClipLoudnessEvent);
}

#[derive(Debug)]
struct Waiting {
    req: Request,
    not_before: Instant,
    attempts: u32,
}

#[derive(Debug)]
struct Running {
    req: Request,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug, Default)]
struct State {
    waiting: Vec<Waiting>,
    running: Option<Running>,
    /// Clips a user change holds, with how many holds each.
    held: HashMap<i64, usize>,
    /// Clips-folder moves running.
    paused: usize,
    /// The clip open in the player or Editor.
    open: Option<i64>,
    closed: bool,
}

impl State {
    /// The next entry that may run now, if any.
    fn next(&self, now: Instant) -> Option<usize> {
        if self.paused > 0 {
            return None;
        }
        self.waiting.iter().position(|w| {
            w.not_before <= now
                && !self.held.contains_key(&w.req.clip_id)
                && (self.open != Some(w.req.clip_id) || w.req.released)
        })
    }

    fn holds(&self, clip_id: i64) -> bool {
        self.running.as_ref().is_some_and(|r| r.req.clip_id == clip_id)
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    runner: Arc<dyn Runner>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Waits (up to `limit`) until `done` holds.
    fn wait_until(&self, limit: Duration, done: impl Fn(&State) -> bool) {
        let state = self.lock();
        let _ = self
            .changed
            .wait_timeout_while(state, limit, |s| !done(s))
            .unwrap_or_else(|p| p.into_inner());
    }
}

/// The queue (managed by the app).
#[derive(Clone)]
pub struct Queue {
    shared: Arc<Shared>,
}

/// Keeps a clip from being normalised while a user change to it runs (see
/// [`Queue::hold_clip`]).
pub struct ClipHold {
    shared: Arc<Shared>,
    clip_id: i64,
}

impl Drop for ClipHold {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        if let Some(n) = state.held.get_mut(&self.clip_id) {
            *n -= 1;
            if *n == 0 {
                state.held.remove(&self.clip_id);
            }
        }
        retry_now(&mut state);
        self.shared.changed.notify_all();
    }
}

/// Keeps every job from running while a clips-folder move runs (see [`Queue::pause`]).
pub struct Pause {
    shared: Arc<Shared>,
}

impl Drop for Pause {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.paused = state.paused.saturating_sub(1);
        retry_now(&mut state);
        self.shared.changed.notify_all();
    }
}

fn retry_now(state: &mut State) {
    let now = Instant::now();
    for w in &mut state.waiting {
        w.not_before = w.not_before.min(now);
    }
}

fn event(req: &Request, phase: LoudnessPhase, message: Option<String>) -> ClipLoudnessEvent {
    ClipLoudnessEvent { clip_id: req.clip_id, phase, message, asked: req.asked }
}

/// The pause before retry number `attempts` (1-based) of a deferred job.
pub(crate) fn retry_after(attempts: u32) -> Duration {
    FIRST_RETRY
        .checked_mul(1u32 << attempts.saturating_sub(1).min(16))
        .unwrap_or(MAX_RETRY)
        .min(MAX_RETRY)
}

impl Queue {
    /// Starts the queue's thread.
    pub fn start(runner: Arc<dyn Runner>) -> Queue {
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), changed: Condvar::new(), runner });
        let worker = shared.clone();
        let started = std::thread::Builder::new()
            .name("overworld-loudness".into())
            .spawn(move || work(&worker));
        if let Err(e) = started {
            crate::applog::error(&format!("clip loudness normalisation cannot run: {e}"));
        }
        Queue { shared }
    }

    /// Queues clip `req.clip_id` (once: asking again for a queued or running clip only adds
    /// that the user asked, or that the player let go of the file). Returns at once.
    pub fn enqueue(&self, req: Request) {
        let mut events = Vec::new();
        {
            let mut state = self.shared.lock();
            if state.closed {
                return;
            }
            if let Some(running) = state.running.as_mut().filter(|r| r.req.clip_id == req.clip_id) {
                running.req.asked |= req.asked;
                running.req.released |= req.released;
                return;
            }
            let now = Instant::now();
            match state.waiting.iter_mut().find(|w| w.req.clip_id == req.clip_id) {
                Some(w) => {
                    w.req.asked |= req.asked;
                    w.req.released |= req.released;
                    if req.asked {
                        w.not_before = now;
                    }
                    events.push(event(&w.req, LoudnessPhase::Queued, None));
                }
                None => {
                    state.waiting.push(Waiting { req, not_before: now, attempts: 0 });
                    events.push(event(&req, LoudnessPhase::Queued, None));
                }
            }
        }
        self.shared.changed.notify_all();
        for e in events {
            self.shared.runner.event(e);
        }
    }

    /// Clips queued or being normalised, the running one first.
    pub fn pending(&self) -> Vec<i64> {
        let state = self.shared.lock();
        state
            .running
            .iter()
            .map(|r| r.req.clip_id)
            .chain(state.waiting.iter().map(|w| w.req.clip_id))
            .collect()
    }

    /// Whether a job runs now (the update install waits for it).
    pub fn is_running(&self) -> bool {
        self.shared.lock().running.is_some()
    }

    /// For a user change to clip `clip_id` (its file is rewritten, renamed or removed): stops
    /// its running job (waiting until it has stopped or put its result in place) and keeps
    /// it from starting until the returned hold is dropped; it is done again afterwards.
    pub fn hold_clip(&self, clip_id: i64) -> ClipHold {
        {
            let mut state = self.shared.lock();
            *state.held.entry(clip_id).or_insert(0) += 1;
            if let Some(running) = state.running.as_ref().filter(|r| r.req.clip_id == clip_id) {
                running.cancel.store(true, Ordering::SeqCst);
            }
        }
        self.shared.wait_until(STOP_WAIT, |s| !s.holds(clip_id));
        ClipHold { shared: self.shared.clone(), clip_id }
    }

    /// For a clips-folder move: stops the running job (waiting for it) and keeps every job
    /// from starting until the returned pause is dropped.
    pub fn pause(&self) -> Pause {
        {
            let mut state = self.shared.lock();
            state.paused += 1;
            if let Some(running) = &state.running {
                running.cancel.store(true, Ordering::SeqCst);
            }
        }
        self.shared.wait_until(STOP_WAIT, |s| s.running.is_none());
        Pause { shared: self.shared.clone() }
    }

    /// The clip open in the player or the Editor (`None`: none). It is not normalised
    /// meanwhile unless the player let go of it for the job; it is once it closes.
    pub fn set_open(&self, clip_id: Option<i64>) {
        let mut state = self.shared.lock();
        if state.open != clip_id {
            state.open = clip_id;
            retry_now(&mut state);
            self.shared.changed.notify_all();
        }
    }

    /// Whether `clip_id` is open in the player or the Editor.
    pub fn is_open(&self, clip_id: i64) -> bool {
        self.shared.lock().open == Some(clip_id)
    }

    /// Retries deferred jobs now (something that kept them waiting has ended).
    pub fn nudge(&self) {
        let mut state = self.shared.lock();
        retry_now(&mut state);
        self.shared.changed.notify_all();
    }

    /// Stops the queue: the running job is cancelled and waited for briefly; nothing more
    /// starts.
    pub fn shutdown(&self) {
        {
            let mut state = self.shared.lock();
            state.closed = true;
            if let Some(running) = &state.running {
                running.cancel.store(true, Ordering::SeqCst);
            }
        }
        self.shared.changed.notify_all();
        self.shared.wait_until(SHUTDOWN_WAIT, |s| s.running.is_none());
    }
}

/// The queue's thread: takes the next entry that may run, runs it without holding the lock,
/// then records how it ended.
fn work(shared: &Shared) {
    loop {
        let (req, cancel) = {
            let mut state = shared.lock();
            loop {
                if state.closed {
                    return;
                }
                let now = Instant::now();
                if let Some(i) = state.next(now) {
                    let w = state.waiting.remove(i);
                    let cancel = Arc::new(AtomicBool::new(false));
                    state.running = Some(Running { req: w.req, cancel: cancel.clone() });
                    break (Waiting { not_before: now, ..w }, cancel);
                }
                let wait = state
                    .waiting
                    .iter()
                    .map(|w| w.not_before.saturating_duration_since(now))
                    .min()
                    .unwrap_or(MAX_RETRY)
                    .max(Duration::from_millis(10));
                state = shared.changed.wait_timeout(state, wait).unwrap_or_else(|p| p.into_inner()).0;
            }
        };
        shared.runner.event(event(&req.req, LoudnessPhase::Running, None));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.runner.run(&req.req, &cancel)))
            .unwrap_or_else(|_| Outcome::Failed(crate::error::AppError::Io(std::io::Error::other("the normalisation crashed"))));
        let ended = {
            let mut state = shared.lock();
            // The request as it is now (asking again while it ran may have added to it).
            let current = state.running.take().map_or(req.req, |r| r.req);
            let again = |state: &mut State, attempts: u32| {
                let not_before = Instant::now() + retry_after(attempts.max(1));
                state.waiting.push(Waiting { req: current, not_before, attempts });
            };
            let ended = match outcome {
                Outcome::Done(_) => event(&current, LoudnessPhase::Done, None),
                Outcome::Gone => event(&current, LoudnessPhase::Dropped, None),
                Outcome::Failed(e) => {
                    crate::applog::warn(&format!("clip {}: normalising its loudness failed: {e}", current.clip_id));
                    event(&current, LoudnessPhase::Failed, Some(e.message()))
                }
                Outcome::Cancelled if state.closed => event(&current, LoudnessPhase::Dropped, None),
                Outcome::Cancelled => {
                    // Stopped for a change to the clip or a move: again once that is over.
                    again(&mut state, 0);
                    event(&current, LoudnessPhase::Queued, None)
                }
                Outcome::Deferred(why) => {
                    let attempts = req.attempts + 1;
                    if attempts == 1 || attempts % 5 == 0 {
                        crate::applog::info(&format!(
                            "clip {}: loudness normalisation waits ({why}); attempt {attempts}",
                            current.clip_id
                        ));
                    }
                    if state.closed {
                        event(&current, LoudnessPhase::Dropped, None)
                    } else {
                        again(&mut state, attempts);
                        event(&current, LoudnessPhase::Queued, None)
                    }
                }
            };
            ended
        };
        shared.changed.notify_all();
        shared.runner.event(ended);
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
