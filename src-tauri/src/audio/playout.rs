//! Feeding the microphone test's processed audio to the output device without crackle.
//!
//! The microphone and the output run on different clocks and the test's thread wakes a
//! little late now and then. [`Playout`] keeps a cushion of about 25 ms between them:
//!
//! - At the start and after an underrun (the device found nothing to play) it writes 10 ms
//!   or more of silence first, and fades the audio in after it.
//! - It keeps at most [`TARGET_PADDING`] frames in the device; the rest waits in its queue.
//! - Clock drift slowly moves the amount buffered. A smoothed measure of it outside
//!   [`LOW`]..[`HIGH`] repeats or drops one whole 10 ms block, spliced with a 2 ms
//!   cross-fade so nothing jumps. A queue above [`MAX_QUEUE`] is cut back the same way at
//!   once.
//!
//! Nothing here allocates after construction.

use std::collections::VecDeque;

use super::dsp::BLOCK_FRAMES;
use super::micfx::SPLICE_FRAMES;

/// Least silence written at the start and after an underrun (10 ms).
pub const PRIME_FRAMES: usize = BLOCK_FRAMES;
/// Audio buffered (in the device and the queue) that priming aims for (25 ms).
pub const TARGET_TOTAL: usize = 1_200;
/// Most frames kept in the device's buffer (25 ms).
pub const TARGET_PADDING: usize = 1_200;
/// Smoothed audio buffered below which a block is repeated (20 ms).
pub const LOW: usize = 960;
/// Smoothed audio buffered above which a block is dropped (40 ms).
pub const HIGH: usize = 1_920;
/// Most frames waiting in the queue (40 ms); beyond this a block is dropped at once.
pub const MAX_QUEUE: usize = 4 * BLOCK_FRAMES;
/// Smoothing of the buffered amount per fill (about 20 fills, 200 ms).
const SMOOTHING: f32 = 0.05;

/// Processed audio waiting for the output device, and the decisions about it.
pub struct Playout {
    queue: VecDeque<f32>,
    /// The last [`SPLICE_FRAMES`] frames written (as played: zeros while muted).
    tail: [f32; SPLICE_FRAMES * 2],
    scratch: Vec<f32>,
    /// Smoothed frames buffered; `None` until the first fill after a start.
    smoothed: Option<f32>,
    /// Frames still to fade in (after silence).
    fade_in: usize,
    muted: bool,
}

impl Default for Playout {
    fn default() -> Self {
        Playout {
            queue: VecDeque::with_capacity((MAX_QUEUE + 2 * BLOCK_FRAMES) * 2),
            tail: [0.0; SPLICE_FRAMES * 2],
            scratch: Vec::with_capacity(BLOCK_FRAMES * 2),
            smoothed: None,
            fade_in: 0,
            muted: false,
        }
    }
}

impl Playout {
    /// Queues processed interleaved stereo audio.
    pub fn push(&mut self, samples: &[f32]) {
        self.queue.extend(samples.iter().copied());
    }

    /// Frames waiting in the queue.
    pub fn queued_frames(&self) -> usize {
        self.queue.len() / 2
    }

    /// The smoothed amount buffered (device and queue), in frames.
    pub fn buffered_frames(&self) -> usize {
        self.smoothed.unwrap_or(0.0) as usize
    }

    /// Drops everything queued and starts over (a new microphone or output).
    pub fn reset(&mut self) {
        self.queue.clear();
        self.tail = [0.0; SPLICE_FRAMES * 2];
        self.smoothed = None;
        self.fade_in = 0;
    }

    /// While muted, silence is written in place of the audio (with the same timing).
    pub fn set_muted(&mut self, muted: bool) {
        if self.muted && !muted {
            self.fade_in = SPLICE_FRAMES;
        }
        self.muted = muted;
    }

    /// Replaces `out` with what to write to the device now, which holds `padding` frames.
    pub fn fill(&mut self, padding: usize, out: &mut Vec<f32>) {
        out.clear();
        let mut padding = padding;
        if padding == 0 {
            // Start, or an underrun: a cushion of silence, then the audio fades in.
            let silence = PRIME_FRAMES.max(TARGET_TOTAL.saturating_sub(self.queued_frames()));
            out.resize(silence * 2, 0.0);
            padding = silence;
            self.tail = [0.0; SPLICE_FRAMES * 2];
            self.fade_in = SPLICE_FRAMES;
            self.smoothed = None;
        }
        let excess = self.queued_frames().saturating_sub(MAX_QUEUE);
        if excess > 0 {
            self.drop_blocks(excess.div_ceil(BLOCK_FRAMES));
        }
        let total = (padding + self.queued_frames()) as f32;
        let smoothed = match self.smoothed {
            None => total,
            Some(s) => s + (total - s) * SMOOTHING,
        };
        self.smoothed = Some(smoothed);
        if smoothed > HIGH as f32 && self.queued_frames() >= BLOCK_FRAMES + SPLICE_FRAMES {
            self.drop_blocks(1);
            self.smoothed = Some(smoothed - BLOCK_FRAMES as f32);
        } else if smoothed < LOW as f32 && self.queued_frames() >= BLOCK_FRAMES {
            self.repeat_block();
            self.smoothed = Some(smoothed + BLOCK_FRAMES as f32);
        }
        let frames = TARGET_PADDING.saturating_sub(padding).min(self.queued_frames());
        let start = out.len();
        out.extend(self.queue.drain(..frames * 2));
        let written = &mut out[start..];
        if self.muted {
            written.fill(0.0);
        } else {
            for frame in written.as_chunks_mut::<2>().0.iter_mut() {
                if self.fade_in == 0 {
                    break;
                }
                let gain = (SPLICE_FRAMES - self.fade_in) as f32 / SPLICE_FRAMES as f32;
                frame[0] *= gain;
                frame[1] *= gain;
                self.fade_in -= 1;
            }
        }
        self.remember(out);
    }

    /// Keeps the last [`SPLICE_FRAMES`] frames written.
    fn remember(&mut self, written: &[f32]) {
        let n = written.len().min(self.tail.len());
        self.tail.copy_within(n.., 0);
        let keep = self.tail.len() - n;
        self.tail[keep..].copy_from_slice(&written[written.len() - n..]);
    }

    /// Drops the next `blocks` blocks: what would have been played next fades into what
    /// follows them (only whole blocks are dropped, and one at least
    /// [`SPLICE_FRAMES`] long must follow; a queue with less is left alone).
    fn drop_blocks(&mut self, blocks: usize) {
        let n = SPLICE_FRAMES * 2;
        let blocks = blocks.min(self.queued_frames().saturating_sub(SPLICE_FRAMES) / BLOCK_FRAMES);
        if blocks == 0 {
            return;
        }
        let skip = blocks * BLOCK_FRAMES * 2;
        for i in 0..n {
            let t = ((i / 2) + 1) as f32 / SPLICE_FRAMES as f32;
            let from = self.queue[i];
            let to = self.queue[skip + i];
            self.queue[skip + i] = from + (to - from) * t;
        }
        self.queue.drain(..skip);
    }

    /// Plays the next block twice: a copy of it goes first, whose end fades into what was
    /// last written, which the block itself follows on from.
    fn repeat_block(&mut self) {
        let n = BLOCK_FRAMES * 2;
        let splice = SPLICE_FRAMES * 2;
        self.scratch.clear();
        self.scratch.extend(self.queue.range(..n));
        for i in 0..splice {
            let t = ((i / 2) + 1) as f32 / SPLICE_FRAMES as f32;
            let from = self.scratch[n - splice + i];
            self.scratch[n - splice + i] = from + (self.tail[i] - from) * t;
        }
        for s in self.scratch.iter().rev() {
            self.queue.push_front(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::mixer::RATE;
    /// A gliding tone (150 Hz +- 30 Hz with two overtones), not periodic over 10 ms, from
    /// sample index `from` on, interleaved stereo.
    fn glide(from: usize, frames: usize) -> Vec<f32> {
        (from..from + frames)
            .flat_map(|i| {
                use std::f64::consts::TAU;
                let t = i as f64 / RATE as f64;
                // A 150 Hz tone whose frequency swings +-30 Hz at 3 Hz.
                let p = (TAU * (150.0 * t - 30.0 / (TAU * 3.0) * ((TAU * 3.0 * t).cos() - 1.0))) as f32;
                let s = 0.2 * p.sin() + 0.06 * (2.0 * p).sin() + 0.03 * (3.0 * p).sin();
                [s, s]
            })
            .collect()
    }

    struct Outcome {
        /// Left channel as the device played it (zeros where it ran dry).
        played: Vec<f32>,
        /// Frames the device found empty, after the first 200 ms.
        underruns: usize,
        /// Most audio buffered (device and queue) seen at a fill, after the first second.
        max_buffered: usize,
        /// Most audio buffered in the last second.
        max_buffered_last_second: usize,
    }

    /// Simulates `seconds` of a test: the microphone delivers 10 ms packets on its own
    /// clock (`mic_speed` times the output's), the thread wakes `late(k)` frames after
    /// packet `k`, and the device plays one frame per output frame.
    fn simulate(seconds: usize, mic_speed: f64, mut late: impl FnMut(usize) -> usize) -> Outcome {
        let total = seconds * RATE as usize;
        let mut playout = Playout::default();
        let mut device: VecDeque<f32> = VecDeque::new();
        let mut played = Vec::with_capacity(total);
        let mut underruns = 0;
        let (mut max_buffered, mut max_last) = (0, 0);
        let arrival = |k: usize| ((k + 1) as f64 * BLOCK_FRAMES as f64 / mic_speed) as usize;
        let mut delivered = 0;
        let mut out = Vec::new();
        let mut k = 0;
        let mut now = 0;
        while now < total {
            let wake = (arrival(k) + late(k)).max(now);
            while now < wake.min(total) {
                match (device.pop_front(), device.pop_front()) {
                    (Some(l), Some(_)) => played.push(l),
                    _ => {
                        played.push(0.0);
                        if now > RATE as usize / 5 {
                            underruns += 1;
                        }
                    }
                }
                now += 1;
            }
            while arrival(delivered) <= wake {
                playout.push(&glide(delivered * BLOCK_FRAMES, BLOCK_FRAMES));
                delivered += 1;
            }
            playout.fill(device.len() / 2, &mut out);
            device.extend(out.iter().copied());
            let buffered = device.len() / 2 + playout.queued_frames();
            if now > RATE as usize {
                max_buffered = max_buffered.max(buffered);
            }
            if now + RATE as usize > total {
                max_last = max_last.max(buffered);
            }
            k = delivered;
        }
        Outcome { played, underruns, max_buffered, max_buffered_last_second: max_last }
    }

    /// Largest step between neighbouring samples after the first 200 ms.
    fn largest_step(played: &[f32]) -> f32 {
        let from = RATE as usize / 5;
        played[from..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    fn natural_step() -> f32 {
        let g = glide(0, RATE as usize);
        g.chunks(2).zip(g.chunks(2).skip(1)).map(|(a, b)| (b[0] - a[0]).abs()).fold(0.0, f32::max)
    }

    /// Wake-up lateness: deterministic pseudo-random, 0..=`max` frames.
    fn jitter(max: usize) -> impl FnMut(usize) -> usize {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        move |_| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((x >> 33) as usize) % (max + 1)
        }
    }

    #[test]
    fn steady_clocks_with_late_wake_ups_play_without_gaps_or_jumps() {
        // Wake-ups up to 9 ms late.
        let outcome = simulate(20, 1.0, jitter(432));
        assert_eq!(outcome.underruns, 0);
        let (step, natural) = (largest_step(&outcome.played), natural_step());
        assert!(step <= natural * 1.5 + 0.01, "jump {step} (natural {natural})");
        assert!(outcome.max_buffered <= 2 * TARGET_TOTAL, "{}", outcome.max_buffered);
    }

    #[test]
    fn a_fast_or_slow_microphone_clock_is_absorbed_smoothly_and_latency_stays_bounded() {
        // 0.5 % either way: 100 ms of drift in 20 s, far more than real devices.
        for speed in [1.005, 0.995] {
            let outcome = simulate(20, speed, jitter(240));
            assert_eq!(outcome.underruns, 0, "speed {speed}");
            let (step, natural) = (largest_step(&outcome.played), natural_step());
            assert!(step <= natural * 1.5 + 0.01, "speed {speed}: jump {step} (natural {natural})");
            assert!(outcome.max_buffered <= HIGH + 2 * BLOCK_FRAMES, "speed {speed}: {}", outcome.max_buffered);
            assert!(
                outcome.max_buffered_last_second <= HIGH + 2 * BLOCK_FRAMES,
                "speed {speed}: latency grew to {}",
                outcome.max_buffered_last_second
            );
        }
    }

    #[test]
    fn a_long_stall_recovers_with_a_fresh_cushion_and_bounded_latency() {
        // Every 2 s the thread stalls for 40 ms (more than the cushion).
        let outcome = simulate(10, 1.0, |k| if k % 200 == 199 { 1_920 } else { 0 });
        assert!(outcome.underruns > 0, "a 40 ms stall cannot be bridged");
        assert!(outcome.max_buffered <= HIGH + 2 * BLOCK_FRAMES, "{}", outcome.max_buffered);
        // Jumps happen only where the device ran dry (one into the gap, at most one out).
        let from = RATE as usize / 5;
        let natural = natural_step();
        let jumps = outcome.played[from..].windows(2).filter(|w| (w[1] - w[0]).abs() > natural * 1.5 + 0.01).count();
        assert!(jumps <= 2 * 5, "{jumps} jumps for 4-5 stalls");
    }

    #[test]
    fn the_start_is_primed_with_silence_and_fades_in() {
        let mut playout = Playout::default();
        playout.push(&vec![0.5; BLOCK_FRAMES * 2]);
        let mut out = Vec::new();
        playout.fill(0, &mut out);
        let silence = TARGET_TOTAL - BLOCK_FRAMES;
        assert!(out[..silence * 2].iter().all(|s| *s == 0.0));
        assert_eq!(out.len() / 2, silence + BLOCK_FRAMES);
        assert!(out[silence * 2] < 0.05 && out[(silence + SPLICE_FRAMES) * 2] == 0.5, "fades in over 2 ms");
    }

    #[test]
    fn muted_playout_writes_silence_with_the_same_timing_and_fades_back_in() {
        let mut playout = Playout::default();
        playout.set_muted(true);
        playout.push(&vec![0.5; BLOCK_FRAMES * 2]);
        let mut out = Vec::new();
        playout.fill(0, &mut out);
        assert!(out.iter().all(|s| *s == 0.0));
        assert_eq!(playout.queued_frames(), 0);
        playout.set_muted(false);
        playout.push(&vec![0.5; BLOCK_FRAMES * 2]);
        playout.fill(600, &mut out);
        assert!(out[0] < 0.05 && *out.last().unwrap() == 0.5);
    }
}
