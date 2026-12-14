//! Reading ffmpeg's `-progress` output, and turning it into a fraction, an ETA and events
//! no more often than a few times a second.

use std::time::{Duration, Instant};

/// One block of `-progress` output (ffmpeg writes one per `-stats_period`, ending with a
/// `progress=` line).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Snapshot {
    /// Output time written so far, seconds.
    pub out_time_s: f64,
    /// Video frames encoded so far.
    pub frames: u64,
    /// `progress=end`: ffmpeg has finished.
    pub end: bool,
}

/// Collects `key=value` lines into [`Snapshot`]s.
#[derive(Debug, Default)]
pub struct Parser {
    current: Snapshot,
}

impl Parser {
    /// Feeds one line; returns the snapshot when the line ends a block.
    pub fn line(&mut self, line: &str) -> Option<Snapshot> {
        let (key, value) = line.trim().split_once('=')?;
        let value = value.trim();
        match key {
            // `out_time_ms` is also microseconds (a historical misnomer); prefer `_us`.
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = value.parse::<i64>() {
                    self.current.out_time_s = (us.max(0) as f64) / 1e6;
                }
            }
            "frame" => {
                if let Ok(frames) = value.parse() {
                    self.current.frames = frames;
                }
            }
            "progress" => {
                self.current.end = value == "end";
                return Some(self.current);
            }
            _ => {}
        }
        None
    }
}

/// `out_time` as a share of the expected length, 0..=1.
pub fn fraction(out_time_s: f64, expected_s: f64) -> f64 {
    if expected_s <= 0.0 {
        return 0.0;
    }
    (out_time_s / expected_s).clamp(0.0, 1.0)
}

/// Seconds left at `fraction` done after `elapsed`, by the average rate so far; `None`
/// until there is enough to go on (1 s and 2 %).
pub fn eta_s(elapsed: Duration, fraction: f64) -> Option<f64> {
    if elapsed < Duration::from_secs(1) || fraction < 0.02 {
        return None;
    }
    if fraction >= 1.0 {
        return Some(0.0);
    }
    let secs = elapsed.as_secs_f64();
    Some(secs * (1.0 - fraction) / fraction)
}

/// Lets an event through at most once per `period` (the last one always passes).
#[derive(Debug)]
pub struct Throttle {
    period: Duration,
    last: Option<Instant>,
}

impl Throttle {
    pub fn new(period: Duration) -> Self {
        Throttle { period, last: None }
    }

    /// Whether to emit now; `last` forces it.
    pub fn ready(&mut self, now: Instant, last: bool) -> bool {
        let due = self.last.is_none_or(|t| now.duration_since(t) >= self.period);
        if due || last {
            self.last = Some(now);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_become_snapshots() {
        let mut p = Parser::default();
        let block = "frame=120\nfps=240.5\nout_time_us=2000000\nout_time_ms=2000000\nout_time=00:00:02.000000\nspeed=4x\nprogress=continue\n";
        let snaps: Vec<Snapshot> = block.lines().filter_map(|l| p.line(l)).collect();
        assert_eq!(snaps, vec![Snapshot { out_time_s: 2.0, frames: 120, end: false }]);
        let end = "frame=180\nout_time_us=N/A\nprogress=end\n";
        let snaps: Vec<Snapshot> = end.lines().filter_map(|l| p.line(l)).collect();
        // N/A keeps the last time.
        assert_eq!(snaps, vec![Snapshot { out_time_s: 2.0, frames: 180, end: true }]);
        assert_eq!(p.line("garbage"), None);
        assert_eq!(p.line("out_time_us=-5"), None);
        assert_eq!(p.line("progress=continue").unwrap().out_time_s, 0.0);
    }

    #[test]
    fn fraction_is_clamped() {
        assert_eq!(fraction(1.5, 3.0), 0.5);
        assert_eq!(fraction(4.0, 3.0), 1.0);
        assert_eq!(fraction(1.0, 0.0), 0.0);
    }

    #[test]
    fn eta_waits_for_enough_data() {
        assert_eq!(eta_s(Duration::from_millis(500), 0.5), None);
        assert_eq!(eta_s(Duration::from_secs(5), 0.01), None);
        assert_eq!(eta_s(Duration::from_secs(10), 0.25), Some(30.0));
        assert_eq!(eta_s(Duration::from_secs(10), 1.0), Some(0.0));
    }

    #[test]
    fn throttle_passes_five_a_second_and_the_last() {
        let mut t = Throttle::new(Duration::from_millis(200));
        let t0 = Instant::now();
        assert!(t.ready(t0, false));
        assert!(!t.ready(t0 + Duration::from_millis(100), false));
        assert!(t.ready(t0 + Duration::from_millis(100), true));
        assert!(!t.ready(t0 + Duration::from_millis(250), false));
        assert!(t.ready(t0 + Duration::from_millis(300), false));
    }
}
