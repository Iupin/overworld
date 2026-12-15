//! The microphone's effects: noise suppression (RNNoise, through the pure-Rust
//! `nnnoiseless`) and the noise gate, in that order, on 10 ms blocks of interleaved stereo
//! at 48 kHz. The microphone volume comes before both and is applied by the caller with
//! [`apply_volume`] (up to 100 the plain [`super::mixer::mix`], as it always was; above 100
//! a boost with a safety limiter), so the order is volume, suppression, gate.
//!
//! The same chain runs in the recorder's writer (on the microphone slot, one tick at a
//! time) and in the microphone test, so the test plays exactly what is recorded. With both
//! effects off the chain does not touch the samples at all.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use nnnoiseless::DenoiseState;

use super::dsp::{Gate, BLOCK_FRAMES};
use super::level::Limiter;
use crate::types::{AudioSettings, MicNoiseSuppression};

const _: () = assert!(DenoiseState::FRAME_SIZE == BLOCK_FRAMES, "RNNoise frames must be 10 ms");

/// RNNoise works on samples scaled like 16-bit integers.
const I16_SCALE: f32 = 32_768.0;

/// The effect settings one block is processed with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxSettings {
    pub suppression: bool,
    pub gate: bool,
    pub threshold_db: f32,
}

impl FxSettings {
    pub fn from_audio(audio: &AudioSettings) -> FxSettings {
        FxSettings {
            suppression: audio.mic_noise_suppression == MicNoiseSuppression::On,
            gate: audio.mic_noise_gate.enabled,
            threshold_db: audio.mic_noise_gate.clamped().threshold_db,
        }
    }

    pub fn any(&self) -> bool {
        self.suppression || self.gate
    }
}

/// Effect settings shared between the thread that changes them and an audio thread that
/// reads them once per wake, without a lock.
#[derive(Debug, Default)]
pub struct FxControl {
    suppression: AtomicBool,
    gate: AtomicBool,
    threshold_bits: AtomicU32,
}

impl FxControl {
    pub fn new(fx: FxSettings) -> FxControl {
        let control = FxControl::default();
        control.set(fx);
        control
    }

    pub fn set(&self, fx: FxSettings) {
        self.threshold_bits.store(fx.threshold_db.to_bits(), Ordering::SeqCst);
        self.suppression.store(fx.suppression, Ordering::SeqCst);
        self.gate.store(fx.gate, Ordering::SeqCst);
    }

    /// Changes only the gate threshold (clamped to the allowed range).
    pub fn set_threshold(&self, threshold_db: f32) {
        let clamped = crate::types::MicNoiseGate { enabled: true, threshold_db }.clamped().threshold_db;
        self.threshold_bits.store(clamped.to_bits(), Ordering::SeqCst);
    }

    pub fn get(&self) -> FxSettings {
        FxSettings {
            suppression: self.suppression.load(Ordering::SeqCst),
            gate: self.gate.load(Ordering::SeqCst),
            threshold_db: f32::from_bits(self.threshold_bits.load(Ordering::SeqCst)),
        }
    }
}

/// RNNoise on one 10 ms stereo block: the two channels are averaged to mono (a microphone
/// is one voice; WASAPI gives a mono microphone as two equal channels), denoised, and the
/// result written to both channels. Adds RNNoise's own delay of one block (10 ms).
pub struct Suppressor {
    state: Box<DenoiseState<'static>>,
    mono_in: Vec<f32>,
    mono_out: Vec<f32>,
}

impl Default for Suppressor {
    fn default() -> Self {
        Suppressor::new()
    }
}

impl Suppressor {
    pub fn new() -> Suppressor {
        Suppressor {
            state: DenoiseState::new(),
            mono_in: vec![0.0; BLOCK_FRAMES],
            mono_out: vec![0.0; BLOCK_FRAMES],
        }
    }

    /// Denoises one block of [`BLOCK_FRAMES`] stereo frames in place. Any other length is
    /// left as it is (never happens: every caller cuts 10 ms blocks).
    pub fn process(&mut self, block: &mut [f32]) {
        if block.len() != BLOCK_FRAMES * 2 {
            return;
        }
        for (mono, frame) in self.mono_in.iter_mut().zip(block.as_chunks::<2>().0) {
            *mono = (frame[0] + frame[1]) * 0.5 * I16_SCALE;
        }
        self.state.process_frame(&mut self.mono_out, &self.mono_in);
        for (frame, mono) in block.as_chunks_mut::<2>().0.iter_mut().zip(&self.mono_out) {
            let s = (mono / I16_SCALE).clamp(-1.0, 1.0);
            let s = if s.is_nan() { 0.0 } else { s };
            frame[0] = s;
            frame[1] = s;
        }
    }
}

/// Frames of the short cross-fade that hides a 10 ms splice (2 ms).
pub const SPLICE_FRAMES: usize = 96;

/// Where suppression stands. Switching it changes the microphone's delay by RNNoise's one
/// block (10 ms), so each switch takes two blocks:
///
/// - On: a splice repeats the last 8 ms with a 2 ms cross-fade back to where the previous
///   block ended, so the dry signal continues one block late; the next block cross-fades
///   from that delayed dry signal to the denoised one, which lines up with it.
/// - Off: a block cross-fades from the denoised signal to the dry signal one block late
///   (lined up); the next block skips 10 ms with a 2 ms cross-fade into the current dry
///   signal.
///
/// Neither changes the number of samples, and nothing jumps.
enum Suppression {
    Off,
    /// The splice is done; the next block fades to denoised.
    Starting(Suppressor),
    On(Suppressor),
    /// The fade to dry is done; the next block skips back to the current signal.
    Stopping,
}

/// Suppression then gate, switched on and off between blocks without clicks (see
/// [`Suppression`]; the gate ramps its gain back to 1 before it is dropped). Input that is
/// not a finite number is treated as silence while an effect is active, so it can never
/// poison the gate's detector or RNNoise's state.
pub struct MicChain {
    suppression: Suppression,
    gate: Option<Gate>,
    /// The previous dry block (while suppression is not off).
    previous: Vec<f32>,
    /// The last [`SPLICE_FRAMES`] frames of the previous block as played (while off).
    tail: Vec<f32>,
    /// Scratch for the current dry block.
    dry: Vec<f32>,
}

impl Default for MicChain {
    fn default() -> Self {
        MicChain {
            suppression: Suppression::Off,
            gate: None,
            previous: vec![0.0; BLOCK_FRAMES * 2],
            tail: vec![0.0; SPLICE_FRAMES * 2],
            dry: Vec::with_capacity(BLOCK_FRAMES * 2),
        }
    }
}

impl MicChain {
    pub fn new() -> MicChain {
        MicChain::default()
    }

    /// Forgets all state (a new device or a restarted stream): the next block starts a
    /// fresh denoiser and a fresh (open) gate, without cross-fades.
    pub fn reset(&mut self) {
        self.suppression = match self.suppression {
            Suppression::Off | Suppression::Stopping => Suppression::Off,
            Suppression::Starting(_) | Suppression::On(_) => Suppression::On(Suppressor::new()),
        };
        if self.gate.is_some() {
            self.gate = Some(Gate::new());
        }
        self.previous.fill(0.0);
        self.tail.fill(0.0);
    }

    /// No effect is active or fading out: [`MicChain::process`] leaves samples as they are.
    pub fn is_idle(&self) -> bool {
        matches!(self.suppression, Suppression::Off) && self.gate.is_none()
    }

    /// Whether the gate lets sound through (`true` when there is no gate).
    pub fn gate_open(&self) -> bool {
        self.gate.as_ref().is_none_or(Gate::is_open)
    }

    /// Processes one 10 ms block in place. `tap` sees the block after suppression and
    /// before the gate (the level the gate compares with its threshold). With both effects
    /// off and nothing fading out, `block` is not touched.
    pub fn process(&mut self, block: &mut [f32], fx: FxSettings, tap: impl FnOnce(&[f32])) {
        if block.len() != BLOCK_FRAMES * 2 {
            tap(block);
            return;
        }
        if !(self.is_idle() && !fx.any()) {
            for s in block.iter_mut() {
                if !s.is_finite() {
                    *s = 0.0;
                }
            }
        }
        self.suppress(block, fx.suppression);
        tap(block);
        self.apply_gate(block, fx);
    }

    fn suppress(&mut self, block: &mut [f32], on: bool) {
        let state = std::mem::replace(&mut self.suppression, Suppression::Off);
        self.suppression = match (state, on) {
            (Suppression::Off, false) => {
                self.tail.copy_from_slice(&block[block.len() - SPLICE_FRAMES * 2..]);
                Suppression::Off
            }
            (Suppression::Off, true) => {
                let mut suppressor = Suppressor::new();
                self.previous.copy_from_slice(block);
                // Warms the network with this block; its output (the block before, which
                // it never saw) is not used.
                self.dry.clear();
                self.dry.extend_from_slice(block);
                suppressor.process(&mut self.dry);
                // Repeat: the block's end fades back into the previous block's end, which
                // the next block (this one again, delayed) continues from.
                let start = block.len() - SPLICE_FRAMES * 2;
                crossfade(&self.tail, &mut block[start..], false);
                Suppression::Starting(suppressor)
            }
            (Suppression::Starting(mut suppressor), _) => {
                self.dry.clear();
                self.dry.extend_from_slice(block);
                suppressor.process(block);
                crossfade(&self.previous, block, true);
                std::mem::swap(&mut self.previous, &mut self.dry);
                Suppression::On(suppressor)
            }
            (Suppression::On(mut suppressor), true) => {
                self.dry.clear();
                self.dry.extend_from_slice(block);
                suppressor.process(block);
                std::mem::swap(&mut self.previous, &mut self.dry);
                Suppression::On(suppressor)
            }
            (Suppression::On(mut suppressor), false) => {
                self.dry.clear();
                self.dry.extend_from_slice(block);
                suppressor.process(block);
                crossfade(&self.previous, block, false);
                std::mem::swap(&mut self.previous, &mut self.dry);
                Suppression::Stopping
            }
            (Suppression::Stopping, _) => {
                // Skip: the previous dry block's start fades into this block's start.
                let n = SPLICE_FRAMES * 2;
                let head = &mut block[..n];
                let skipped = &self.previous[..n];
                for (i, (out, from)) in head.as_chunks_mut::<2>().0.iter_mut().zip(skipped.as_chunks::<2>().0).enumerate() {
                    let t = (i + 1) as f32 / SPLICE_FRAMES as f32;
                    out[0] = from[0] + (out[0] - from[0]) * t;
                    out[1] = from[1] + (out[1] - from[1]) * t;
                }
                self.tail.copy_from_slice(&block[block.len() - n..]);
                Suppression::Off
            }
        };
    }

    fn apply_gate(&mut self, block: &mut [f32], fx: FxSettings) {
        if fx.gate && self.gate.is_none() {
            self.gate = Some(Gate::new());
        }
        if let Some(gate) = &mut self.gate {
            gate.process(block, fx.threshold_db, !fx.gate);
            if !fx.gate && gate.gain() >= 1.0 {
                self.gate = None;
            }
        }
    }
}

/// The microphone volume, before suppression and gate: overwrites `out` with the sum of
/// `inputs` at their gains (all at the volume's gain, see [`super::mixer::gain`]).
///
/// - Up to unity (volume ≤ 100) this is [`super::mixer::mix`] (clamped at ±1), exactly as
///   in 1.3.0, once `limiter` has finished releasing after a boost.
/// - Above unity the sum is not clamped but goes through `limiter`, so the boosted
///   microphone never exceeds [`super::level::LIMIT`] and the suppressor and gate after it
///   never see a clipped signal. The limiter is transparent while the boosted sound stays
///   below that ceiling: then the boost is exactly linear.
///
/// No allocation, no lock: runs on the writer's and the microphone test's threads.
pub fn apply_volume(inputs: &[(&[f32], f32)], limiter: &mut Limiter, out: &mut [f32]) {
    if inputs.iter().any(|(_, gain)| *gain > 1.0) {
        super::mixer::sum(inputs, out);
        limiter.process(out);
    } else {
        super::mixer::mix(inputs, out);
        if limiter.active() {
            limiter.release_only(out);
        }
    }
}

/// Mixes `dry` and the processed `wet` (in place in `wet`) with a linear ramp over the
/// slice: from dry to wet when `to_wet`, else from wet to dry.
fn crossfade(dry: &[f32], wet: &mut [f32], to_wet: bool) {
    let frames = wet.len() / 2;
    for (i, (w, d)) in wet.as_chunks_mut::<2>().0.iter_mut().zip(dry.as_chunks::<2>().0).enumerate() {
        let t = (i + 1) as f32 / frames as f32;
        let wet_share = if to_wet { t } else { 1.0 - t };
        w[0] = d[0] + (w[0] - d[0]) * wet_share;
        w[1] = d[1] + (w[1] - d[1]) * wet_share;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::tests::{noise, rms_db, sine};
    use crate::audio::mixer::RATE;
    use crate::types::MicNoiseGate;
    use std::f32::consts::PI;

    const OFF: FxSettings = FxSettings { suppression: false, gate: false, threshold_db: -45.0 };
    const NS: FxSettings = FxSettings { suppression: true, gate: false, threshold_db: -45.0 };

    fn ms(n: usize) -> usize {
        RATE as usize / 1000 * n
    }

    /// Runs `input` through a suppressor in blocks.
    fn suppress_all(input: &[f32]) -> Vec<f32> {
        let mut suppressor = Suppressor::new();
        let mut out = input.to_vec();
        for block in out.as_chunks_mut::<{ BLOCK_FRAMES * 2 }>().0 {
            suppressor.process(block);
        }
        out
    }

    /// A crude voiced sound: a 140 Hz sawtooth-like harmonic series (20 harmonics falling
    /// 6 dB per octave) with a slow vibrato, shaped into 250 ms "syllables" with short
    /// pauses. Nothing like real speech in its formants or noise components; it only shows
    /// that a strongly periodic signal in the voice range is mostly kept while broadband
    /// noise is removed.
    fn voiced(frames: usize, amplitude: f32) -> Vec<f32> {
        let mut phase = 0.0f32;
        (0..frames)
            .flat_map(|i| {
                let t = i as f32 / RATE as f32;
                let f0 = 140.0 + 6.0 * (2.0 * PI * 5.0 * t).sin();
                phase += 2.0 * PI * f0 / RATE as f32;
                let syllable = (t % 0.3) / 0.25;
                let envelope = if syllable < 1.0 { (PI * syllable).sin() } else { 0.0 };
                let s: f32 = (1..=20).map(|h| (phase * h as f32).sin() / h as f32).sum();
                let s = amplitude * envelope * s * 0.5;
                [s, s]
            })
            .collect()
    }

    /// Level drop in dB from `input` to its suppressed version, skipping the first half
    /// second (the network settles in).
    fn drop_db(input: &[f32]) -> f32 {
        let out = suppress_all(input);
        let skip = ms(500) * 2;
        rms_db(&input[skip..]) - rms_db(&out[skip..])
    }

    // What these show, honestly: RNNoise's effect depends on the kind of noise. Measured
    // here (3 s, after 0.5 s of settling): white noise at -31 dB drops about 14 dB,
    // low-frequency rumble (one-pole low-passed noise) about 43 dB, while pink noise only
    // drops about 8 dB (the network takes much of it for voice). The thresholds below leave
    // margin under those numbers; they check that the wrapper feeds RNNoise correctly
    // (scale, mono, block size), not how good RNNoise is on real rooms and real voices.

    #[test]
    fn suppression_reduces_white_noise() {
        let drop = drop_db(&noise(0.05, ms(3000), 11));
        println!("white noise dropped {drop:.1} dB");
        assert!(drop >= 8.0, "white noise only dropped {drop:.1} dB");
    }

    #[test]
    fn suppression_removes_low_frequency_rumble() {
        let white = noise(0.02, ms(3000), 12);
        let mut y = 0.0f32;
        let rumble: Vec<f32> = white
            .chunks(2)
            .flat_map(|f| {
                y = 0.98 * y + f[0];
                [y, y]
            })
            .collect();
        let drop = drop_db(&rumble);
        println!("rumble dropped {drop:.1} dB");
        assert!(drop >= 25.0, "rumble only dropped {drop:.1} dB");
    }

    #[test]
    fn suppression_keeps_most_of_a_voiced_signal() {
        let input = voiced(ms(3000), 0.3);
        let out = suppress_all(&input);
        let skip = ms(500) * 2;
        let before = rms_db(&input[skip..]);
        let after = rms_db(&out[skip..]);
        println!("voiced: {before:.1} dB -> {after:.1} dB");
        assert!(before - after <= 6.0, "voiced signal dropped {:.1} dB", before - after);
    }

    #[test]
    fn suppression_of_voice_in_noise_improves_the_ratio() {
        let voice = voiced(ms(3000), 0.3);
        let hiss = noise(0.03, ms(3000), 21);
        let mixed: Vec<f32> = voice.iter().zip(&hiss).map(|(v, n)| v + n).collect();
        let out = suppress_all(&mixed);
        // In the pauses between syllables only noise is left: compare the pause level.
        let pause = |s: &[f32]| -> Vec<f32> {
            s.chunks(2)
                .enumerate()
                .filter(|(i, _)| (*i as f32 / RATE as f32) % 0.3 > 0.26)
                .filter(|(i, _)| *i > ms(500))
                .flat_map(|(_, f)| f.to_vec())
                .collect()
        };
        let pause_drop = rms_db(&pause(&mixed)) - rms_db(&pause(&out));
        let skip = ms(500) * 2;
        let total_drop = rms_db(&mixed[skip..]) - rms_db(&out[skip..]);
        println!("voice+noise: pauses dropped {pause_drop:.1} dB, overall {total_drop:.1} dB");
        assert!(pause_drop >= total_drop + 6.0);
    }

    #[test]
    fn a_suppressed_block_is_mono_on_both_channels_and_in_range() {
        let mut block: Vec<f32> = (0..BLOCK_FRAMES).flat_map(|i| [0.9, if i % 2 == 0 { -0.9 } else { 0.9 }]).collect();
        Suppressor::new().process(&mut block);
        assert!(block.chunks(2).all(|f| f[0] == f[1] && f[0].abs() <= 1.0));
    }

    #[test]
    fn chain_with_both_effects_off_leaves_samples_bit_identical() {
        let mut chain = MicChain::new();
        let input = noise(0.2, BLOCK_FRAMES, 5);
        let mut block = input.clone();
        let mut tapped = Vec::new();
        chain.process(&mut block, OFF, |b| tapped = b.to_vec());
        assert!(block.iter().zip(&input).all(|(a, b)| a.to_bits() == b.to_bits()));
        assert_eq!(tapped, input);
        assert!(chain.is_idle());
        assert!(chain.gate_open());
    }

    #[test]
    fn chain_switches_suppression_with_a_crossfade_and_becomes_idle_again() {
        let mut chain = MicChain::new();
        let input = sine(300.0, 0.3, ms(200), 0);
        let mut out = input.clone();
        for (i, block) in out.as_chunks_mut::<{ BLOCK_FRAMES * 2 }>().0.iter_mut().enumerate() {
            let fx = if (5..12).contains(&i) { NS } else { OFF };
            chain.process(block, fx, |_| {});
        }
        assert!(chain.is_idle(), "suppression must be dropped after its fade-out blocks");
        // The first block of suppression starts at the dry signal (no jump).
        let first = 5 * BLOCK_FRAMES * 2;
        assert!((out[first] - input[first]).abs() < 0.01);
        // Two blocks after switching off, blocks are untouched again.
        let later = 14 * BLOCK_FRAMES * 2;
        assert!(out[later..].iter().zip(&input[later..]).all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    /// A voiced sound with a gliding pitch (150 Hz +- 30 Hz, 12 harmonics) and no pauses:
    /// RNNoise keeps its level, and it is not periodic over 10 ms, so a signal and its copy
    /// 10 ms later partly cancel when mixed.
    fn glide(frames: usize) -> Vec<f32> {
        let mut phase = 0.0f32;
        (0..frames)
            .flat_map(|i| {
                let t = i as f32 / RATE as f32;
                phase += 2.0 * PI * (150.0 + 30.0 * (2.0 * PI * 3.0 * t).sin()) / RATE as f32;
                let s: f32 = (1..=12).map(|h| (phase * h as f32).sin() / h as f32).sum::<f32>() * 0.1;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn suppression_delays_by_one_block() {
        let input = glide(ms(2000));
        let out = suppress_all(&input);
        let skip = ms(1000) * 2;
        let lag = (0..1200usize)
            .max_by_key(|lag| {
                let acc: f64 = (skip..out.len()).step_by(2).map(|i| out[i] as f64 * input[i - lag * 2] as f64).sum();
                (acc * 1e6) as i64
            })
            .unwrap();
        assert!(lag.abs_diff(BLOCK_FRAMES) <= 2, "RNNoise delay {lag} frames");
    }

    #[test]
    fn toggling_suppression_keeps_the_level_and_makes_no_jumps() {
        let input = glide(ms(1200));
        let mut out = input.clone();
        let mut chain = MicChain::new();
        for (i, block) in out.as_chunks_mut::<{ BLOCK_FRAMES * 2 }>().0.iter_mut().enumerate() {
            let fx = if (40..80).contains(&i) { NS } else { OFF };
            chain.process(block, fx, |_| {});
        }
        assert!(chain.is_idle());
        // Largest sample step of the input itself, and of the output.
        let step = |s: &[f32]| s.chunks(2).zip(s.chunks(2).skip(1)).map(|(a, b)| (b[0] - a[0]).abs()).fold(0.0, f32::max);
        let (natural, got) = (step(&input), step(&out[ms(20) * 2..]));
        println!("largest step: input {natural:.4}, output {got:.4}");
        assert!(got <= natural * 1.5 + 0.005, "a jump of {got} (input {natural})");
        // Level in 5 ms windows around both switches stays near the steady level: no dip
        // to silence, no 10 ms comb cancellation.
        let reference = rms_db(&input);
        for (from, to) in [(38, 45), (78, 85)] {
            for w in (from * 2..to * 2).map(|half| &out[half * BLOCK_FRAMES..(half + 1) * BLOCK_FRAMES]) {
                let level = rms_db(w);
                assert!(level > reference - 4.0, "level {level:.1} dB near a switch (steady {reference:.1} dB)");
            }
        }
    }

    #[test]
    fn non_finite_input_is_treated_as_silence_and_does_not_poison_the_effects() {
        for fx in [
            FxSettings { suppression: false, gate: true, threshold_db: -40.0 },
            FxSettings { suppression: true, gate: true, threshold_db: -40.0 },
        ] {
            let mut chain = MicChain::new();
            let mut bad = vec![f32::NAN; BLOCK_FRAMES * 2];
            bad[10] = f32::INFINITY;
            bad[11] = f32::NEG_INFINITY;
            chain.process(&mut bad, fx, |_| {});
            assert!(bad.iter().all(|s| s.is_finite()), "{fx:?}");
            let mut tone = glide(ms(1000));
            for block in tone.as_chunks_mut::<{ BLOCK_FRAMES * 2 }>().0 {
                chain.process(block, fx, |_| {});
            }
            assert!(chain.gate_open(), "{fx:?}: the gate opens for a loud signal afterwards");
            let tail = &tone[tone.len() - ms(200) * 2..];
            assert!(tail.iter().all(|s| s.is_finite()) && rms_db(tail) > -40.0, "{fx:?}: {}", rms_db(tail));
        }
    }

    #[test]
    fn chain_gate_off_fades_back_and_then_leaves_samples_untouched() {
        let mut chain = MicChain::new();
        let gate = FxSettings { suppression: false, gate: true, threshold_db: -30.0 };
        let mut quiet = noise(0.001, ms(500), 3);
        for block in quiet.as_chunks_mut::<{ BLOCK_FRAMES * 2 }>().0 {
            chain.process(block, gate, |_| {});
        }
        assert!(!chain.gate_open());
        let input = noise(0.001, BLOCK_FRAMES, 4);
        let mut block = input.clone();
        chain.process(&mut block, OFF, |_| {});
        assert!(chain.is_idle(), "the 5 ms ramp ends inside the block");
        assert!(block[0].abs() < input[0].abs() + 1e-9 && block[0].abs() <= 0.001 / 200.0);
        let mut block = input.clone();
        chain.process(&mut block, OFF, |_| {});
        assert_eq!(block, input);
    }

    #[test]
    fn chain_reset_keeps_the_effects_but_forgets_their_state() {
        let mut chain = MicChain::new();
        let gate = FxSettings { suppression: true, gate: true, threshold_db: -30.0 };
        let mut quiet = noise(0.0005, ms(500), 3);
        for block in quiet.as_chunks_mut::<{ BLOCK_FRAMES * 2 }>().0 {
            chain.process(block, gate, |_| {});
        }
        assert!(!chain.gate_open());
        chain.reset();
        assert!(chain.gate_open(), "a fresh gate starts open");
        assert!(!chain.is_idle());
    }

    #[test]
    fn fx_settings_follow_the_audio_settings_and_clamp_the_threshold() {
        let mut audio = AudioSettings::default();
        assert_eq!(FxSettings::from_audio(&audio), OFF);
        audio.mic_noise_suppression = MicNoiseSuppression::On;
        audio.mic_noise_gate = MicNoiseGate { enabled: true, threshold_db: -90.0 };
        let fx = FxSettings::from_audio(&audio);
        assert_eq!(fx, FxSettings { suppression: true, gate: true, threshold_db: -70.0 });
        let control = FxControl::new(OFF);
        control.set(fx);
        assert_eq!(control.get(), fx);
    }

    // ---- volume ----

    use crate::audio::level::LIMIT;
    use crate::audio::mixer::{gain, mix};

    /// `input` through [`apply_volume`] at `volume` in 10 ms blocks with one limiter.
    fn at_volume(input: &[f32], volume: u8, limiter: &mut Limiter) -> Vec<f32> {
        let mut out = vec![0.0; input.len()];
        for (block, o) in input.chunks(BLOCK_FRAMES * 2).zip(out.chunks_mut(BLOCK_FRAMES * 2)) {
            apply_volume(&[(block, gain(volume))], limiter, o);
        }
        out
    }

    #[test]
    fn volume_up_to_100_is_bit_identical_to_the_plain_mix_of_1_3_0() {
        // Includes overs (a source above full scale), which the plain mix clamps.
        let input: Vec<f32> = noise(0.6, ms(200), 8).iter().map(|s| s * 2.0).collect();
        for volume in [0, 1, 37, 50, 99, 100] {
            let got = at_volume(&input, volume, &mut Limiter::default());
            let mut expected = vec![0.0; input.len()];
            for (block, e) in input.chunks(BLOCK_FRAMES * 2).zip(expected.chunks_mut(BLOCK_FRAMES * 2)) {
                mix(&[(block, gain(volume))], e);
            }
            assert!(got.iter().zip(&expected).all(|(a, b)| a.to_bits() == b.to_bits()), "volume {volume}");
        }
    }

    #[test]
    fn volume_above_100_is_a_linear_boost_while_below_the_limit() {
        let input = sine(440.0, 0.4, ms(100), 0);
        let mut limiter = Limiter::default();
        let out = at_volume(&input, 150, &mut limiter);
        assert!(out.iter().zip(&input).all(|(o, i)| *o == i * 1.5), "0.4 at 150 % is 0.6, untouched by the limiter");
        assert!(!limiter.active());
        let out = at_volume(&input, 200, &mut limiter);
        assert!(out.iter().zip(&input).all(|(o, i)| *o == i * 2.0), "0.4 at 200 % is 0.8 (+6 dB)");
        assert!(!limiter.active());
    }

    #[test]
    fn volume_200_on_a_full_scale_input_never_exceeds_the_limit() {
        let square: Vec<f32> = (0..ms(500)).flat_map(|i| if (i / 50) % 2 == 0 { [1.0, 1.0] } else { [-1.0, -1.0] }).collect();
        let mut overs = sine(1000.0, 1.0, ms(500), 0);
        overs.extend(noise(1.0, ms(500), 9));
        overs.extend(square);
        let mut limiter = Limiter::default();
        let out = at_volume(&overs, 200, &mut limiter);
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak <= LIMIT, "peak {peak}");
        assert!(limiter.active(), "the limiter engaged");
        // Several inputs on the slot (a source restarting) are limited together.
        let mut out = vec![0.0; BLOCK_FRAMES * 2];
        let full = vec![1.0; BLOCK_FRAMES * 2];
        apply_volume(&[(&full, 2.0), (&full, 2.0)], &mut Limiter::default(), &mut out);
        assert!(out.iter().all(|s| s.abs() <= LIMIT));
    }

    #[test]
    fn lowering_the_volume_to_100_fades_the_limiter_out_then_is_the_plain_mix_again() {
        let mut limiter = Limiter::default();
        at_volume(&sine(500.0, 1.0, ms(100), 0), 200, &mut limiter);
        assert!(limiter.active());
        let input = sine(500.0, 0.5, ms(2000), 0);
        let out = at_volume(&input, 100, &mut limiter);
        // No jump back up to the full level: the first peak is still held down.
        assert!(out[48].abs() < input[48].abs() * 0.6, "{} vs {}", out[48], input[48]);
        let step = out.chunks(2).zip(out.chunks(2).skip(1)).map(|(a, b)| (b[0] - a[0]).abs()).fold(0.0, f32::max);
        assert!(step < 0.1, "a jump of {step}");
        assert!(!limiter.active());
        let tail = ms(1500) * 2;
        assert!(out[tail..].iter().zip(&input[tail..]).all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    /// Measures what suppression costs, on noise and on exact digital silence (a muted
    /// microphone: subnormal numbers inside the network could make it much slower). Run
    /// with `cargo test --release --lib suppression_cpu_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing measurement; run in release with --ignored --nocapture"]
    fn suppression_cpu_cost() {
        let seconds = 20;
        let cost = |input: &[f32]| {
            let begun = std::time::Instant::now();
            std::hint::black_box(suppress_all(input));
            begun.elapsed() / seconds as u32
        };
        let noisy = cost(&noise(0.05, ms(1000 * seconds), 13));
        let silent = cost(&vec![0.0; ms(1000 * seconds) * 2]);
        // Silence after sound: the network's state decays towards zero.
        let mut fading = noise(0.05, ms(1000), 14);
        fading.resize(ms(1000 * seconds) * 2, 0.0);
        let after_sound = cost(&fading);
        for (what, per_second) in [("noise", noisy), ("digital silence", silent), ("silence after sound", after_sound)] {
            println!(
                "suppression on {what}: {per_second:?} per second of audio ({:.2} % of one core)",
                per_second.as_secs_f64() * 100.0
            );
        }
        assert!(noisy < std::time::Duration::from_millis(200));
        assert!(silent < noisy * 2 && after_sound < noisy * 2, "silence is much slower: subnormals");
    }
}
