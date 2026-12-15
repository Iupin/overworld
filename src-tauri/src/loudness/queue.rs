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
//! - A job that cannot finish now ([`Outcome::Deferred`]) waits:
//!   - for something in the app ([`WaitKind::Busy`]: a move, its export, the player), with a
//!     growing pause; [`Queue::nudge`] retries at once (the player closed, an export ended).
//!     These checks cost nothing and are not counted.
//!   - for anything else (another program has the clip open, too little free space, the clip
//!     changed meanwhile, FFmpeg missing): at most [`MAX_ATTEMPTS`] tries over about an hour
//!     ([`RETRY_PAUSES`]), then the job is dropped and logged once; the clip stays "not
//!     normalised" and the action stays offered. A verified result kept for a refused replace
//!     goes with the entry and is removed when it is dropped.
//!   - The `queued` event after a wait carries what the user is told, and a player that let go
//!     of the file takes it back (the job then waits until the player closes).
//! - Events are handed to the runner under the queue's lock, so a clip's events arrive in the
//!   order its state changed (never `running` before `queued`). The runner only posts them.
//! - The player saying again that it has a clip open ([`Queue::set_open`]) takes back a
//!   release it gave, also for a running job (the app's `busy` check reads
//!   [`Queue::is_released`]).
//! - A clips-folder move ([`Queue::pause`]) removes kept results: they are beside the clips it
//!   moves.
//! - [`Queue::shutdown`] (quitting, an update install) stops the running job and waits briefly
//!   for it: the clip stays as it was saved, its temporary file is removed (a crash leaves it
//!   to the start-up sweep).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::job::{Kept, Outcome, Request, WaitKind};
use crate::types::{ClipLoudnessEvent, LoudnessPhase};

/// The first retry pause of a job waiting for something in the app; doubled per try up to
/// [`MAX_RETRY`].
const FIRST_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(300);
/// The most tries of a job that waits for anything else ([`WaitKind`] other than `Busy`).
pub const MAX_ATTEMPTS: u32 = 6;
/// The pauses between those tries: about an hour from the first to the last.
pub const RETRY_PAUSES: [Duration; MAX_ATTEMPTS as usize - 1] = [
    Duration::from_secs(30),
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(40 * 60),
];
/// How long a hold, a pause or a shutdown waits for the running job to stop.
const STOP_WAIT: Duration = Duration::from_secs(30);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

/// Runs one job and receives the queue's events (the app; fakes in the tests).
pub trait Runner: Send + Sync + 'static {
    /// Runs `req`; `kept` is the result a previous try kept for a retry of only the replace.
    fn run(&self, req: &Request, kept: Option<Kept>, cancel: &AtomicBool) -> Outcome;
    fn event(&self, event: ClipLoudnessEvent);
}

#[derive(Debug)]
struct Waiting {
    req: Request,
    not_before: Instant,
    /// Tries that ended waiting for something other than the app (see [`MAX_ATTEMPTS`]).
    attempts: u32,
    /// Tries that ended waiting for the app.
    busy_tries: u32,
    kept: Option<Kept>,
}

impl Waiting {
    fn new(req: Request) -> Waiting {
        Waiting { req, not_before: Instant::now(), attempts: 0, busy_tries: 0, kept: None }
    }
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
    pauses: [Duration; MAX_ATTEMPTS as usize - 1],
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

/// Something in the app that kept jobs waiting has ended: they are tried now. Jobs waiting
/// for anything else keep their pauses (that is what bounds their tries in time).
fn retry_now(state: &mut State) {
    let now = Instant::now();
    for w in state.waiting.iter_mut().filter(|w| w.attempts == 0) {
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
        Queue::start_with_pauses(runner, RETRY_PAUSES)
    }

    /// [`Queue::start`] with other pauses between counted tries (the tests).
    pub(crate) fn start_with_pauses(runner: Arc<dyn Runner>, pauses: [Duration; MAX_ATTEMPTS as usize - 1]) -> Queue {
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), changed: Condvar::new(), runner, pauses });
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
            let queued = match state.waiting.iter_mut().find(|w| w.req.clip_id == req.clip_id) {
                Some(w) => {
                    w.req.asked |= req.asked;
                    w.req.released |= req.released;
                    if req.asked {
                        w.not_before = now;
                    }
                    event(&w.req, LoudnessPhase::Queued, None)
                }
                None => {
                    state.waiting.push(Waiting::new(req));
                    event(&req, LoudnessPhase::Queued, None)
                }
            };
            // Handed over under the lock, so the worker cannot report the job running before
            // it is reported queued (see `work`).
            self.shared.runner.event(queued);
        }
        self.shared.changed.notify_all();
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

    /// The clip being normalised now, if any (a batch delete skips it).
    pub fn running_clip(&self) -> Option<i64> {
        self.shared.lock().running.as_ref().map(|r| r.req.clip_id)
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
        // Kept results go now: they are beside the clips the move takes away (and would keep
        // an old game folder from being removed as empty), and the moved clips make them
        // stale anyway.
        let kept: Vec<Kept> = self.shared.lock().waiting.iter_mut().filter_map(|w| w.kept.take()).collect();
        drop(kept);
        Pause { shared: self.shared.clone() }
    }

    /// The clip open in the player or the Editor (`None`: none). It is not normalised
    /// meanwhile unless the player let go of it for the job; it is once it closes.
    pub fn set_open(&self, clip_id: Option<i64>) {
        let mut state = self.shared.lock();
        if let Some(id) = clip_id {
            // The player has the file (again): a release it gave for a job is over, also when
            // it was already open (it took the file back after its wait timed out).
            if let Some(running) = state.running.as_mut().filter(|r| r.req.clip_id == id) {
                running.req.released = false;
            }
            for w in state.waiting.iter_mut().filter(|w| w.req.clip_id == id) {
                w.req.released = false;
            }
        }
        if state.open != clip_id {
            state.open = clip_id;
            retry_now(&mut state);
            self.shared.changed.notify_all();
        }
    }

    /// Whether the player let go of clip `clip_id`'s file for its queued or running job (and
    /// has not taken it back).
    pub fn is_released(&self, clip_id: i64) -> bool {
        let state = self.shared.lock();
        let running = state.running.as_ref().filter(|r| r.req.clip_id == clip_id).map(|r| r.req.released);
        let waiting = state.waiting.iter().find(|w| w.req.clip_id == clip_id).map(|w| w.req.released);
        running.or(waiting).unwrap_or(false)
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
            // Kept results are removed now (a crash leaves them to the start-up sweep).
            for w in &mut state.waiting {
                w.kept = None;
            }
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
        let (entry, kept, cancel) = {
            let mut state = shared.lock();
            loop {
                if state.closed {
                    return;
                }
                let now = Instant::now();
                if let Some(i) = state.next(now) {
                    let mut w = state.waiting.remove(i);
                    let kept = w.kept.take();
                    let cancel = Arc::new(AtomicBool::new(false));
                    state.running = Some(Running { req: w.req, cancel: cancel.clone() });
                    // Under the lock, as every event: a clip's events arrive in order.
                    shared.runner.event(event(&w.req, LoudnessPhase::Running, None));
                    break (w, kept, cancel);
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
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.runner.run(&entry.req, kept, &cancel)))
            .unwrap_or_else(|_| Outcome::Failed(crate::error::AppError::Io(std::io::Error::other("the normalisation crashed"))));
        {
            let mut state = shared.lock();
            // The request as it is now (asking again while it ran may have added to it).
            let mut current = state.running.take().map_or(entry.req, |r| r.req);
            let ended = match outcome {
                Outcome::Done(_) => event(&current, LoudnessPhase::Done, None),
                Outcome::Gone | Outcome::Skipped => event(&current, LoudnessPhase::Dropped, None),
                Outcome::Failed(e) => {
                    crate::applog::warn(&format!("clip {}: normalising its loudness failed: {e}", current.clip_id));
                    event(&current, LoudnessPhase::Failed, Some(e.message()))
                }
                Outcome::Cancelled if state.closed => event(&current, LoudnessPhase::Dropped, None),
                Outcome::Cancelled => {
                    // Stopped for a change to the clip or a move: again once that is over.
                    state.waiting.push(Waiting { req: current, ..entry });
                    event(&current, LoudnessPhase::Queued, None)
                }
                Outcome::Deferred(deferral) => {
                    let message = deferral.user_message();
                    // A player that let go of the file for this takes it back now; the job waits
                    // until it closes.
                    current.released = false;
                    let counted = deferral.kind != WaitKind::Busy;
                    let attempts = entry.attempts + u32::from(counted);
                    let busy_tries = entry.busy_tries + u32::from(!counted);
                    if state.closed {
                        event(&current, LoudnessPhase::Dropped, None)
                    } else if attempts >= MAX_ATTEMPTS {
                        crate::applog::warn(&format!(
                            "clip {}: loudness normalisation given up after {attempts} tries ({}); the clip stays as saved",
                            current.clip_id, deferral.why
                        ));
                        event(&current, LoudnessPhase::Dropped, Some(message))
                    } else {
                        if (counted && attempts == 1) || (!counted && busy_tries == 1) {
                            crate::applog::info(&format!(
                                "clip {}: loudness normalisation waits ({})",
                                current.clip_id, deferral.why
                            ));
                        }
                        let pause = if counted { shared.pauses[attempts as usize - 1] } else { retry_after(busy_tries) };
                        state.waiting.push(Waiting {
                            req: current,
                            not_before: Instant::now() + pause,
                            attempts,
                            busy_tries,
                            kept: deferral.kept,
                        });
                        event(&current, LoudnessPhase::Queued, Some(message))
                    }
                }
            };
            shared.runner.event(ended);
        }
        shared.changed.notify_all();
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
