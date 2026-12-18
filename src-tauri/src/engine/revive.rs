//! When a recording that stopped working is started again.
//!
//! Desktop capture is meant to record whenever the app runs, and a game's recording while
//! the game runs, so a session that failed (the recorder gave up after its own restarts: an
//! exclusive-fullscreen game took the screen duplication, a driver reset, an encoder that
//! kept failing) is started again by the engine's periodic recording check. The first restarts come at once (one per check), then
//! further apart, so a screen that cannot be recorded for a long time does not restart a
//! recording every few seconds. A recording that ran steadily for a while starts over with
//! quick restarts.

/// Restarts at each check (every few seconds) before they slow down.
const QUICK: u32 = 3;
/// Checks between restarts once they slow down; doubles with each restart after that.
const SLOW_CHECKS: u32 = 6;
/// The longest wait between restarts, in checks (5 minutes at a 5 s check).
const MAX_CHECKS: u32 = 60;
/// Checks in a row that found it recording before it counts as steady again (1 minute).
const STEADY_CHECKS: u32 = 12;

/// The restart schedule of a desktop recording that stopped working.
#[derive(Debug, Default, PartialEq)]
pub struct Revive {
    /// Restarts since the recording last ran steadily.
    attempts: u32,
    /// Checks to let pass before the next restart.
    wait: u32,
    /// Checks in a row that found it recording.
    healthy: u32,
}

impl Revive {
    /// A check found the recording not running: true if it is to be started again now.
    pub fn due(&mut self) -> bool {
        self.healthy = 0;
        if self.wait > 0 {
            self.wait -= 1;
            return false;
        }
        self.restarted();
        true
    }

    /// It is started again now, also outside the schedule (a game stopped).
    pub fn restarted(&mut self) {
        self.healthy = 0;
        self.attempts += 1;
        self.wait = wait_after(self.attempts);
    }

    /// A check found it recording. True once it has recorded steadily after restarts (the
    /// schedule starts over).
    pub fn running(&mut self) -> bool {
        if self.attempts == 0 {
            return false;
        }
        self.healthy += 1;
        if self.healthy < STEADY_CHECKS {
            return false;
        }
        *self = Revive::default();
        true
    }
}

/// Checks to let pass after restart number `attempts`.
fn wait_after(attempts: u32) -> u32 {
    if attempts < QUICK {
        return 0;
    }
    let doublings = (attempts - QUICK).min(8);
    (SLOW_CHECKS << doublings).min(MAX_CHECKS) - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checks (from the first that found it down) at which a restart happens, over
    /// `checks` checks that all find it down.
    fn restarts_over(checks: u32) -> Vec<u32> {
        let mut revive = Revive::default();
        (0..checks).filter(|_| revive.due()).collect()
    }

    #[test]
    fn three_quick_restarts_then_further_apart_up_to_five_minutes() {
        // 5 s per check: 0, 5, 10 s; then 30 s, 60 s, 120 s, 240 s and 300 s apart.
        assert_eq!(restarts_over(600), [0, 1, 2, 8, 20, 44, 92, 152, 212, 272, 332, 392, 452, 512, 572]);
    }

    #[test]
    fn a_steady_recording_starts_the_schedule_over() {
        let mut revive = Revive::default();
        for _ in 0..4 {
            while !revive.due() {}
        }
        assert_eq!(revive.attempts, 4);
        for _ in 0..STEADY_CHECKS - 1 {
            assert!(!revive.running());
        }
        assert!(revive.running(), "steady after a minute");
        assert_eq!(revive, Revive::default());
        assert!(revive.due(), "a new failure is restarted at once");
    }

    #[test]
    fn a_failure_before_it_is_steady_keeps_the_slow_schedule() {
        let mut revive = Revive::default();
        for _ in 0..3 {
            assert!(revive.due());
        }
        // It records for a moment, then fails again: no quick restart.
        assert!(!revive.running());
        assert!(!revive.due());
    }

    #[test]
    fn a_restart_outside_the_schedule_counts_as_one() {
        let mut revive = Revive::default();
        revive.restarted();
        revive.restarted();
        revive.restarted();
        assert!(!revive.due(), "the fourth waits 30 s");
        // A recording that never needed a restart has nothing to start over.
        let mut fresh = Revive::default();
        assert!(!fresh.running());
        assert_eq!(fresh, Revive::default());
    }
}
