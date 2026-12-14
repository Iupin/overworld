//! Keeps the microphone test's playback out of recordings.
//!
//! A capture that could record Overworld's own sound (the default output's loopback in
//! `System` audio mode, or a process tree that contains Overworld) takes a [`CaptureGuard`]
//! *before* its loopback opens and holds it until the loopback has closed. Taking the guard
//! waits (briefly) until a running microphone test has seen it, emptied the output device's
//! buffer and switched to silence, so no monitored sound can reach the capture. The test
//! keeps metering while muted.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};

use super::sources::{ProcEntry, ProcTree, SourceKind};

/// Longest a capture waits for a running test to mute (a test round is 10–20 ms).
pub const ACK_TIMEOUT: Duration = Duration::from_millis(250);

/// Captures that could record Overworld, and the test that must stay silent meanwhile.
#[derive(Debug, Default)]
pub struct MuteBoard {
    /// Open guards.
    captures: AtomicUsize,
    /// Bumped by every new guard.
    epoch: AtomicU64,
    /// Highest epoch a monitor has acted on.
    acked: AtomicU64,
    /// Running monitors (microphone tests).
    monitors: AtomicUsize,
}

static GLOBAL: LazyLock<Arc<MuteBoard>> = LazyLock::new(Arc::default);

/// Held by a capture that could record Overworld's sound, from before it opens until after
/// it closes.
#[derive(Debug)]
pub struct CaptureGuard(Arc<MuteBoard>);

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        self.0.captures.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Held by a running microphone test.
#[derive(Debug)]
pub struct MonitorGuard(Arc<MuteBoard>);

impl Drop for MonitorGuard {
    fn drop(&mut self) {
        self.0.monitors.fetch_sub(1, Ordering::SeqCst);
        // Nothing plays any more: release a capture waiting for this monitor.
        self.0.acked.fetch_max(self.0.epoch.load(Ordering::SeqCst), Ordering::SeqCst);
    }
}

impl MuteBoard {
    /// The app's board.
    pub fn global() -> Arc<MuteBoard> {
        GLOBAL.clone()
    }

    /// Registers a capture that could record Overworld's sound. Returns once a running
    /// test has muted (or after [`ACK_TIMEOUT`]), so call it before opening the loopback.
    pub fn capture(self: &Arc<Self>) -> CaptureGuard {
        self.captures.fetch_add(1, Ordering::SeqCst);
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let deadline = Instant::now() + ACK_TIMEOUT;
        while self.monitors.load(Ordering::SeqCst) > 0
            && self.acked.load(Ordering::SeqCst) < epoch
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        CaptureGuard(self.clone())
    }

    /// Registers a running monitor; it must call [`MuteBoard::state`] before every write
    /// and [`MuteBoard::acknowledge`] once it acted on a new epoch.
    pub fn monitor(self: &Arc<Self>) -> MonitorGuard {
        self.monitors.fetch_add(1, Ordering::SeqCst);
        MonitorGuard(self.clone())
    }

    /// `(muted, epoch)`: whether any capture could record Overworld's sound now, and the
    /// epoch to acknowledge after acting on it.
    pub fn state(&self) -> (bool, u64) {
        // The epoch first: a guard counts itself before bumping it, so seeing its epoch
        // means seeing it counted.
        let epoch = self.epoch.load(Ordering::SeqCst);
        (self.captures.load(Ordering::SeqCst) > 0, epoch)
    }

    /// The monitor has acted on `epoch` (muted and emptied its output if needed).
    pub fn acknowledge(&self, epoch: u64) {
        self.acked.fetch_max(epoch, Ordering::SeqCst);
    }
}

/// The processes whose tree a process loopback would capture `own` with: `own` itself
/// and each of its ancestors (for example the shell or a launcher that started Overworld).
pub fn trees_containing(own: u32, procs: &[ProcEntry]) -> Vec<u32> {
    let mut roots = ProcTree::new(procs).ancestors(own);
    roots.push(own);
    roots
}

/// Whether capturing `kind` could record Overworld's own sound: the default output's
/// loopback, or a process tree that contains Overworld. Overworld's ancestors are looked up
/// once (they cannot change; a pid reused later only mutes needlessly).
pub fn could_capture_overworld(kind: &SourceKind) -> bool {
    static OWN_TREES: OnceLock<Vec<u32>> = OnceLock::new();
    match kind {
        SourceKind::SystemLoopback(_) => true,
        SourceKind::ProcessTree(pid) => OWN_TREES
            .get_or_init(|| trees_containing(std::process::id(), &crate::platform::process_entries()))
            .contains(pid),
        SourceKind::Microphone(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn entry(pid: u32, parent: u32) -> ProcEntry {
        ProcEntry { pid, parent, exe: format!("p{pid}.exe"), started: u64::from(pid) }
    }

    #[test]
    fn our_own_tree_and_every_ancestor_tree_contain_us() {
        let procs = [entry(1, 0), entry(5, 1), entry(9, 5), entry(7, 1)];
        let mut roots = trees_containing(9, &procs);
        roots.sort_unstable();
        assert_eq!(roots, [1, 5, 9], "not a sibling's (7) tree");
        assert!(could_capture_overworld(&SourceKind::SystemLoopback(0)));
        assert!(could_capture_overworld(&SourceKind::ProcessTree(std::process::id())));
        assert!(!could_capture_overworld(&SourceKind::Microphone("{mic}".into())));
        assert!(!could_capture_overworld(&SourceKind::ProcessTree(u32::MAX - 3)));
    }

    #[test]
    fn without_a_monitor_a_capture_does_not_wait_and_mutes_until_dropped() {
        let board = Arc::new(MuteBoard::default());
        assert!(!board.state().0);
        let begun = Instant::now();
        let guard = board.capture();
        assert!(begun.elapsed() < Duration::from_millis(50));
        assert!(board.state().0);
        let second = board.capture();
        drop(guard);
        assert!(board.state().0, "still one capture");
        drop(second);
        assert!(!board.state().0);
    }

    #[test]
    fn a_capture_waits_until_the_monitor_has_muted() {
        let board = Arc::new(MuteBoard::default());
        let monitor = board.monitor();
        let muted_at = Arc::new(std::sync::Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        // A monitor loop: sees the new epoch, "empties its output", then acknowledges.
        let (b, m, s) = (board.clone(), muted_at.clone(), stop.clone());
        let mut seen = board.state().1;
        let looper = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                let (muted, epoch) = b.state();
                if epoch != seen {
                    std::thread::sleep(Duration::from_millis(15));
                    if muted {
                        *m.lock().unwrap() = Some(Instant::now());
                    }
                    b.acknowledge(epoch);
                    seen = epoch;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let guard = board.capture();
        let opened = Instant::now();
        let muted = muted_at.lock().unwrap().expect("the monitor muted first");
        assert!(muted <= opened, "the capture opened only after the monitor muted");
        stop.store(true, Ordering::SeqCst);
        looper.join().unwrap();
        drop(guard);
        drop(monitor);
    }

    #[test]
    fn a_stuck_monitor_delays_a_capture_by_at_most_the_timeout_and_a_stopping_one_releases_it() {
        let board = Arc::new(MuteBoard::default());
        let monitor = board.monitor();
        let begun = Instant::now();
        drop(board.capture());
        let waited = begun.elapsed();
        assert!(waited >= ACK_TIMEOUT && waited < ACK_TIMEOUT * 3, "{waited:?}");
        let b = board.clone();
        let capture = std::thread::spawn(move || {
            let begun = Instant::now();
            drop(b.capture());
            begun.elapsed()
        });
        std::thread::sleep(Duration::from_millis(30));
        drop(monitor);
        assert!(capture.join().unwrap() < ACK_TIMEOUT);
    }
}
