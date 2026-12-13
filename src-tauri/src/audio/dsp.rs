//! Pure signal processing for the microphone: the noise gate, the level meter and the
//! re-blocking of capture packets into 10 ms blocks. Everything works on interleaved
//! stereo f32 at [`RATE`] (the pipeline's internal format: WASAPI converts every device to
//! it, see `sources.rs`), in the range -1.0..=1.0.
//!
//! Levels are dBFS of the RMS value, where a full-scale square wave is 0 dB (so a
//! full-scale sine reads -3 dB). The gate compares the same measure that the meter shows,
//! so the threshold marker in the interface means what it says.

use super::mixer::{RATE, TICK_FRAMES};

/// Frames per processing block: 10 ms, the RNNoise frame and the writer's tick.
pub const BLOCK_FRAMES: usize = TICK_FRAMES;
/// Reported for silence (and anything quieter), instead of minus infinity.
pub const SILENCE_DB: f32 = -100.0;

/// dB of a mean square value (power), floored at [`SILENCE_DB`].
pub fn power_db(mean_square: f64) -> f32 {
    if mean_square <= 0.0 {
        return SILENCE_DB;
    }
    ((10.0 * mean_square.log10()) as f32).max(SILENCE_DB)
}

/// dB of an amplitude (sample peak), floored at [`SILENCE_DB`].
pub fn amplitude_db(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        return SILENCE_DB;
    }
    (20.0 * amplitude.log10()).max(SILENCE_DB)
}

/// Seconds to frames at [`RATE`].
const fn frames(seconds_ms: u32) -> u32 {
    RATE / 1000 * seconds_ms
}

// ---- noise gate ----

/// The gate closes this far below its (opening) threshold.
pub const GATE_HYSTERESIS_DB: f32 = 6.0;
/// Time constant of the gate's RMS level detector.
const DETECTOR_MS: f32 = 10.0;
/// Gain ramp from closed to open.
const ATTACK_FRAMES: u32 = frames(5);
/// How long the gate stays open after the level falls below the closing threshold.
const HOLD_FRAMES: u32 = frames(150);
/// Gain ramp from open to closed.
const RELEASE_FRAMES: u32 = frames(150);

/// A noise gate on interleaved stereo: an RMS level detector (one for both channels), open
/// at the threshold, closed [`GATE_HYSTERESIS_DB`] below it after a hold of 150 ms, with a
/// 5 ms linear attack ramp and a 150 ms linear release ramp of the gain, so the gain never
/// changes by more than 1/240 from one frame to the next (no clicks). Closed means silent.
#[derive(Debug, Clone)]
pub struct Gate {
    /// Smoothed mean square of the input.
    mean_square: f64,
    /// Detector smoothing per frame.
    alpha: f64,
    open: bool,
    hold_left: u32,
    gain: f32,
}

impl Default for Gate {
    fn default() -> Self {
        Gate::new()
    }
}

impl Gate {
    /// A gate that starts open (gain 1), so switching it on never cuts off a word already
    /// being spoken; it closes after the hold if the input is quiet.
    pub fn new() -> Gate {
        let alpha = 1.0 - (-1.0 / (f64::from(DETECTOR_MS) / 1000.0 * f64::from(RATE))).exp();
        Gate { mean_square: 0.0, alpha, open: true, hold_left: HOLD_FRAMES, gain: 1.0 }
    }

    /// Gates `samples` (interleaved stereo) in place. With `force_open` the gain ramps to 1
    /// whatever the level (used to fade out of the gate when it is switched off).
    pub fn process(&mut self, samples: &mut [f32], threshold_db: f32, force_open: bool) {
        // Compared in the power domain: no logarithm per frame.
        let open_at = 10f64.powf(f64::from(threshold_db) / 10.0);
        let close_at = 10f64.powf(f64::from(threshold_db - GATE_HYSTERESIS_DB) / 10.0);
        let attack = 1.0 / ATTACK_FRAMES as f32;
        let release = 1.0 / RELEASE_FRAMES as f32;
        for frame in samples.as_chunks_mut::<2>().0 {
            let power = (f64::from(frame[0]).powi(2) + f64::from(frame[1]).powi(2)) / 2.0;
            self.mean_square += self.alpha * (power - self.mean_square);
            if self.mean_square >= open_at {
                self.open = true;
                self.hold_left = HOLD_FRAMES;
            } else if self.open {
                if self.mean_square >= close_at {
                    // Between the two thresholds an open gate stays open.
                    self.hold_left = HOLD_FRAMES;
                } else if self.hold_left > 0 {
                    self.hold_left -= 1;
                } else {
                    self.open = false;
                }
            }
            self.gain = if self.open || force_open {
                (self.gain + attack).min(1.0)
            } else {
                (self.gain - release).max(0.0)
            };
            frame[0] *= self.gain;
            frame[1] *= self.gain;
        }
    }

    /// Whether the gate is open (its gain is rising to or staying at 1).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The current gain, 0.0..=1.0.
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// The detector's level in dB.
    pub fn level_db(&self) -> f32 {
        power_db(self.mean_square)
    }
}

// ---- level meter ----

/// How long the peak indicator holds its highest value.
const PEAK_HOLD_FRAMES: u32 = frames(1000);
/// How fast the peak indicator falls after the hold, in dB per second.
const PEAK_FALL_DB_PER_S: f32 = 20.0;

/// One meter reading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterReading {
    /// RMS level of the audio since the previous reading, dBFS.
    pub db: f32,
    /// Sample peak, held for a second and then falling at 20 dB/s, dBFS.
    pub peak_db: f32,
}

/// Measures the audio fed to it between readings.
#[derive(Debug, Clone)]
pub struct Meter {
    sum_squares: f64,
    samples: usize,
    block_peak: f32,
    held_peak_db: f32,
    /// Frames the held peak still holds before it starts falling.
    hold_left: u32,
}

impl Default for Meter {
    fn default() -> Self {
        Meter { sum_squares: 0.0, samples: 0, block_peak: 0.0, held_peak_db: SILENCE_DB, hold_left: 0 }
    }
}

impl Meter {
    /// Adds interleaved stereo samples.
    pub fn add(&mut self, samples: &[f32]) {
        for s in samples {
            self.sum_squares += f64::from(*s) * f64::from(*s);
            self.block_peak = self.block_peak.max(s.abs());
        }
        self.samples += samples.len();
        self.advance_peak((samples.len() / 2) as u32);
    }

    /// Runs the held peak's clock for `frames` frames.
    fn advance_peak(&mut self, frames: u32) {
        let held_frames = frames.min(self.hold_left);
        self.hold_left -= held_frames;
        let falling = frames - held_frames;
        if falling > 0 && self.held_peak_db > SILENCE_DB {
            let fall = PEAK_FALL_DB_PER_S * falling as f32 / RATE as f32;
            self.held_peak_db = (self.held_peak_db - fall).max(SILENCE_DB);
        }
    }

    /// The reading over everything added since the previous reading.
    pub fn reading(&mut self) -> MeterReading {
        let db = if self.samples == 0 {
            SILENCE_DB
        } else {
            power_db(self.sum_squares / self.samples as f64)
        };
        let block_peak_db = amplitude_db(self.block_peak);
        if block_peak_db >= self.held_peak_db {
            self.held_peak_db = block_peak_db;
            self.hold_left = PEAK_HOLD_FRAMES;
        }
        self.sum_squares = 0.0;
        self.samples = 0;
        self.block_peak = 0.0;
        MeterReading { db, peak_db: self.held_peak_db }
    }
}

// ---- re-blocking ----

/// Cuts interleaved stereo audio arriving in packets of any length into blocks of
/// [`BLOCK_FRAMES`] frames, keeping the remainder for the next packet.
#[derive(Debug, Default, Clone)]
pub struct Blocks {
    pending: Vec<f32>,
}

impl Blocks {
    /// Appends `samples` and calls `each` with every complete block, in order.
    pub fn push(&mut self, samples: &[f32], mut each: impl FnMut(&mut [f32])) {
        self.pending.extend_from_slice(samples);
        let whole = self.pending.len() / (BLOCK_FRAMES * 2) * (BLOCK_FRAMES * 2);
        for block in self.pending[..whole].as_chunks_mut::<{ BLOCK_FRAMES * 2 }>().0 {
            each(block);
        }
        self.pending.drain(..whole);
    }

    /// Drops the remainder (after a device change).
    pub fn clear(&mut self) {
        self.pending.clear();
    }

    /// Frames waiting for the next block.
    pub fn pending_frames(&self) -> usize {
        self.pending.len() / 2
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::f32::consts::PI;

    /// Interleaved stereo sine (both channels equal), `amplitude` peak.
    pub(crate) fn sine(freq: f32, amplitude: f32, frames: usize, phase0: usize) -> Vec<f32> {
        (phase0..phase0 + frames)
            .flat_map(|i| {
                let s = amplitude * (2.0 * PI * freq * i as f32 / RATE as f32).sin();
                [s, s]
            })
            .collect()
    }

    /// Deterministic white noise, uniform in -amplitude..amplitude, both channels equal
    /// (the top 24 bits of a 64-bit linear congruential generator).
    pub(crate) fn noise(amplitude: f32, frames: usize, seed: u64) -> Vec<f32> {
        let mut x = seed;
        (0..frames)
            .flat_map(|_| {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let unit = (x >> 40) as f32 / (1u64 << 24) as f32;
                let s = amplitude * (unit * 2.0 - 1.0);
                [s, s]
            })
            .collect()
    }

    pub(crate) fn rms_db(samples: &[f32]) -> f32 {
        let ms = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum::<f64>()
            / samples.len().max(1) as f64;
        power_db(ms)
    }

    fn ms(n: usize) -> usize {
        RATE as usize / 1000 * n
    }

    #[test]
    fn db_helpers() {
        assert_eq!(power_db(1.0), 0.0);
        assert!((power_db(0.5) + 3.0103).abs() < 1e-3);
        assert_eq!(power_db(0.0), SILENCE_DB);
        assert!((amplitude_db(0.5) + 6.0206).abs() < 1e-3);
        assert_eq!(amplitude_db(0.0), SILENCE_DB);
    }

    // ---- gate ----

    /// Runs `gate` over `input` in 10 ms blocks; returns the output and the open state
    /// after each block.
    fn run_gate(gate: &mut Gate, input: &[f32], threshold: f32) -> (Vec<f32>, Vec<bool>) {
        let mut out = input.to_vec();
        let mut states = Vec::new();
        for block in out.chunks_mut(BLOCK_FRAMES * 2) {
            gate.process(block, threshold, false);
            states.push(gate.is_open());
        }
        (out, states)
    }

    #[test]
    fn gate_attenuates_quiet_noise_below_the_threshold_to_near_silence() {
        let mut gate = Gate::new();
        // Noise at about -55 dB RMS, threshold -45: after the hold and release it is gone.
        let input = noise(0.003, ms(1000), 7);
        assert!(rms_db(&input) < -50.0);
        let (out, states) = run_gate(&mut gate, &input, -45.0);
        assert!(!states.last().unwrap(), "gate should have closed");
        let tail = &out[ms(500) * 2..];
        assert!(rms_db(tail) <= SILENCE_DB + 1.0, "tail {} dB", rms_db(tail));
    }

    #[test]
    fn gate_passes_a_loud_tone_within_half_a_db_after_the_attack() {
        let mut gate = Gate::new();
        // Close it first with silence-level noise, then a tone at about -15 dB RMS.
        let mut input = noise(0.0005, ms(600), 3);
        input.extend(sine(440.0, 0.25, ms(500), 0));
        let (out, _) = run_gate(&mut gate, &input, -45.0);
        let start = ms(600) * 2;
        let after_attack = start + ms(20) * 2;
        let gained = rms_db(&out[after_attack..]) - rms_db(&input[after_attack..]);
        assert!(gained.abs() <= 0.5, "tone changed by {gained} dB");
        assert!(gate.is_open());
        assert_eq!(gate.gain(), 1.0);
    }

    #[test]
    fn gate_hysteresis_prevents_chatter_around_the_threshold() {
        let mut gate = Gate::new();
        let threshold = -30.0;
        // A tone whose level alternates every 20 ms between 1 dB above and 3 dB below the
        // threshold (both within the 6 dB hysteresis): the gate must stay open throughout.
        let rms_to_amp = |db: f32| 10f32.powf(db / 20.0) * 2f32.sqrt();
        let mut input = Vec::new();
        for i in 0..50 {
            let db = if i % 2 == 0 { threshold + 1.0 } else { threshold - 3.0 };
            input.extend(sine(300.0, rms_to_amp(db), ms(20), i * ms(20)));
        }
        let (_, states) = run_gate(&mut gate, &input, threshold);
        assert!(states.iter().all(|open| *open), "gate chattered: {states:?}");

        // Well below the closing threshold it closes, once, and stays closed.
        let quiet = sine(300.0, rms_to_amp(threshold - 12.0), ms(600), 0);
        let (_, states) = run_gate(&mut gate, &quiet, threshold);
        let changes = states.windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(changes, 1, "{states:?}");
        assert!(!states.last().unwrap());
    }

    #[test]
    fn gate_holds_before_it_releases() {
        let mut gate = Gate::new();
        let mut input = sine(300.0, 0.3, ms(200), 0);
        input.extend(noise(0.0001, ms(400), 9));
        let (_, states) = run_gate(&mut gate, &input, -40.0);
        // Blocks of 10 ms: open through the tone, then still open for the hold (about
        // 150 ms after the detector falls), closed afterwards.
        assert!(states[..20].iter().all(|o| *o));
        assert!(states[20..33].iter().all(|o| *o), "{states:?}");
        assert!(!states.last().unwrap());
    }

    #[test]
    fn gate_never_jumps_at_open_or_close() {
        let mut gate = Gate::new();
        // Quiet noise, a tone burst well above the threshold, quiet noise again.
        let mut input = noise(0.001, ms(400), 5);
        input.extend(sine(200.0, 0.5, ms(300), 0));
        input.extend(noise(0.001, ms(600), 6));
        let (out, states) = run_gate(&mut gate, &input, -40.0);
        assert!(states.iter().any(|o| !o) && states.iter().any(|o| *o));
        let max_step = |s: &[f32]| {
            s.chunks(2).collect::<Vec<_>>().windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max)
        };
        let input_step = max_step(&input);
        let output_step = max_step(&out);
        // The gain changes by at most 1/240 per frame; on a 0.5 signal that adds 0.0021.
        assert!(
            output_step <= input_step + 0.5 / ATTACK_FRAMES as f32 + 1e-4,
            "output step {output_step}, input step {input_step}"
        );
    }

    #[test]
    fn gate_forced_open_ramps_back_to_unity() {
        let mut gate = Gate::new();
        let (_, states) = run_gate(&mut gate, &noise(0.0001, ms(500), 2), -40.0);
        assert!(!states.last().unwrap());
        assert_eq!(gate.gain(), 0.0);
        let mut piece = noise(0.0001, ms(2), 4);
        gate.process(&mut piece, -40.0, true);
        assert!(gate.gain() > 0.3 && gate.gain() < 0.5, "ramps, does not jump: {}", gate.gain());
        let mut rest = noise(0.0001, ms(8), 4);
        gate.process(&mut rest, -40.0, true);
        assert_eq!(gate.gain(), 1.0, "a 5 ms attack is done within one 10 ms block");
    }

    // ---- meter ----

    #[test]
    fn meter_reads_a_known_sine_within_half_a_db() {
        let mut meter = Meter::default();
        // Amplitude 0.5: RMS 0.3536 = -9.03 dBFS; peak -6.02 dBFS.
        meter.add(&sine(1000.0, 0.5, ms(40), 0));
        let reading = meter.reading();
        assert!((reading.db + 9.03).abs() <= 0.5, "{reading:?}");
        assert!((reading.peak_db + 6.02).abs() <= 0.5, "{reading:?}");
    }

    #[test]
    fn meter_peak_holds_for_a_second_then_falls() {
        let mut meter = Meter::default();
        meter.add(&sine(1000.0, 0.5, ms(40), 0));
        let loud = meter.reading();
        // Silence for 0.8 s: the peak is held.
        for _ in 0..20 {
            meter.add(&vec![0.0; ms(40) * 2]);
        }
        let held = meter.reading();
        assert_eq!(held.db, SILENCE_DB);
        assert!((held.peak_db - loud.peak_db).abs() < 1e-3, "{held:?}");
        // 0.8 s more: 0.6 s of falling at 20 dB/s = about 12 dB lower.
        for _ in 0..20 {
            meter.add(&vec![0.0; ms(40) * 2]);
        }
        let fallen = meter.reading();
        let drop = loud.peak_db - fallen.peak_db;
        assert!((drop - 12.0).abs() < 1.5, "fell {drop} dB");
    }

    #[test]
    fn meter_of_nothing_is_silence() {
        let mut meter = Meter::default();
        assert_eq!(meter.reading(), MeterReading { db: SILENCE_DB, peak_db: SILENCE_DB });
    }

    // ---- blocks ----

    #[test]
    fn blocks_cut_packets_of_any_length_into_whole_blocks_in_order() {
        let mut blocks = Blocks::default();
        let input: Vec<f32> = (0..(BLOCK_FRAMES * 3 + 17) * 2).map(|i| i as f32).collect();
        let mut out: Vec<f32> = Vec::new();
        let mut count = 0;
        // Packets of 7, 441, 1000, ... frames.
        let mut at = 0;
        for size in [7usize, 441, 1000, 3, 1000] {
            let end = (at + size * 2).min(input.len());
            blocks.push(&input[at..end], |b| {
                assert_eq!(b.len(), BLOCK_FRAMES * 2);
                out.extend_from_slice(b);
                count += 1;
            });
            at = end;
        }
        assert_eq!(count, 3);
        assert_eq!(out, input[..BLOCK_FRAMES * 3 * 2]);
        assert_eq!(blocks.pending_frames(), 17);
        blocks.clear();
        assert_eq!(blocks.pending_frames(), 0);
    }
}
