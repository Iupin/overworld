//! When automatic update checks run: shortly after start-up (without delaying it), then every
//! 6 hours with jitter while the app runs, and when the window is shown if the last check is
//! older than that. Pure: times are offsets from an arbitrary start (`Duration`), and the
//! jitter is passed in as a number in `0.0..=1.0`, so tests drive it with a fake clock.

use std::time::Duration;

/// The first automatic check: this long after start-up, plus up to [`STARTUP_JITTER`].
pub const STARTUP_DELAY: Duration = Duration::from_secs(20);
pub const STARTUP_JITTER: Duration = Duration::from_secs(10);
/// Between automatic checks: 6 hours, give or take [`INTERVAL_JITTER`].
pub const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
pub const INTERVAL_JITTER: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    /// When the last check (automatic or manual) ran, if one has.
    last_check: Option<Duration>,
    /// When the next automatic check is due.
    next_due: Duration,
}

impl Schedule {
    /// The schedule of an app started at `start`.
    pub fn starting_at(start: Duration, jitter: f64) -> Self {
        Schedule {
            last_check: None,
            next_due: start + STARTUP_DELAY + STARTUP_JITTER.mul_f64(clamp(jitter)),
        }
    }

    pub fn next_due(&self) -> Duration {
        self.next_due
    }

    pub fn last_check(&self) -> Option<Duration> {
        self.last_check
    }

    /// Whether the timer's check is due at `now`.
    pub fn is_due(&self, now: Duration) -> bool {
        now >= self.next_due
    }

    /// Whether showing the window at `now` should check: only once a check has run (the
    /// start-up check covers a window shown at start) and it is [`INTERVAL`] old or older.
    pub fn due_on_show(&self, now: Duration) -> bool {
        self.last_check
            .is_some_and(|last| now.saturating_sub(last) >= INTERVAL)
    }

    /// A check ran at `now`: the next automatic one is [`INTERVAL`] later, moved by up to
    /// [`INTERVAL_JITTER`] either way (`jitter` 0.0 is the earliest, 1.0 the latest).
    pub fn checked(&mut self, now: Duration, jitter: f64) {
        self.last_check = Some(now);
        let spread = INTERVAL_JITTER.mul_f64(2.0 * clamp(jitter));
        self.next_due = now + INTERVAL - INTERVAL_JITTER + spread;
    }
}

fn clamp(jitter: f64) -> f64 {
    if jitter.is_nan() {
        0.5
    } else {
        jitter.clamp(0.0, 1.0)
    }
}

/// A number in `0.0..1.0` that differs between calls and runs (for the jitter).
pub fn random_unit() -> f64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    (hasher.finish() >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }
    const HOUR: u64 = 3600;

    #[test]
    fn the_first_check_is_shortly_after_start_up() {
        let early = Schedule::starting_at(secs(100), 0.0);
        let late = Schedule::starting_at(secs(100), 1.0);
        assert_eq!(early.next_due(), secs(120));
        assert_eq!(late.next_due(), secs(130));
        assert!(!early.is_due(secs(119)));
        assert!(early.is_due(secs(120)));
        assert_eq!(early.last_check(), None);
    }

    #[test]
    fn later_checks_are_six_hours_apart_with_jitter() {
        let mut s = Schedule::starting_at(secs(0), 0.5);
        s.checked(secs(25), 0.0);
        assert_eq!(s.next_due(), secs(25 + 6 * HOUR - HOUR / 2));
        s.checked(secs(25), 1.0);
        assert_eq!(s.next_due(), secs(25 + 6 * HOUR + HOUR / 2));
        s.checked(secs(25), 0.5);
        assert_eq!(s.next_due(), secs(25 + 6 * HOUR));
        // Out-of-range jitter stays within the window.
        s.checked(secs(25), 7.0);
        assert_eq!(s.next_due(), secs(25 + 6 * HOUR + HOUR / 2));
        s.checked(secs(25), f64::NAN);
        assert_eq!(s.next_due(), secs(25 + 6 * HOUR));
    }

    #[test]
    fn showing_the_window_checks_only_after_six_hours() {
        let mut s = Schedule::starting_at(secs(0), 0.5);
        // Before the first check: the start-up check is still coming.
        assert!(!s.due_on_show(secs(10)));
        s.checked(secs(30), 0.5);
        assert!(!s.due_on_show(secs(30 + 6 * HOUR - 1)));
        assert!(s.due_on_show(secs(30 + 6 * HOUR)));
        // A manual check resets it.
        s.checked(secs(30 + 6 * HOUR), 0.5);
        assert!(!s.due_on_show(secs(30 + 7 * HOUR)));
    }

    #[test]
    fn a_simulated_day_checks_about_four_times() {
        let mut s = Schedule::starting_at(secs(0), 0.3);
        let mut checks = 0;
        let mut now = secs(0);
        while now < secs(24 * HOUR) {
            if s.is_due(now) {
                checks += 1;
                s.checked(now, (checks as f64 * 0.37) % 1.0);
            }
            now += secs(60);
        }
        assert!((4..=5).contains(&checks), "{checks}");
    }

    #[test]
    fn random_units_are_in_range() {
        for _ in 0..100 {
            let r = random_unit();
            assert!((0.0..1.0).contains(&r), "{r}");
        }
    }
}
