//! The microphone's effects: noise suppression (RNNoise, through the pure-Rust
//! `nnnoiseless`) and the noise gate, in that order, on 10 ms blocks of interleaved stereo
//! at 48 kHz. The microphone volume comes before both and is applied by the caller with
//! [`super::mixer::mix`] (as it always was), so the order is volume, suppression, gate.
//!
//! The same chain runs in the recorder's writer (on the microphone slot, one tick at a
//! time) and in the microphone test, so the test plays exactly what is recorded. With both
//! effects off the chain does not touch the samples at all.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use nnnoiseless::DenoiseState;

use super::dsp::{Gate, BLOCK_FRAMES};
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

/// Suppression then gate, switched on and off between blocks without clicks: suppression
/// cross-fades over one block when it is switched, the gate ramps its gain back to 1 before
/// it is dropped.
#[derive(Default)]
pub struct MicChain {
    suppressor: Option<Suppressor>,
    gate: Option<Gate>,
    /// The block as it came in, for cross-fades.
    dry: Vec<f32>,
}

impl MicChain {
    pub fn new() -> MicChain {
        MicChain::default()
    }

    /// Forgets all state (a new device or a restarted stream): the next block starts a
    /// fresh denoiser and a fresh (open) gate, without cross-fades.
    pub fn reset(&mut self) {
        if self.suppressor.is_some() {
            self.suppressor = Some(Suppressor::new());
        }
        if self.gate.is_some() {
            self.gate = Some(Gate::new());
        }
    }

    /// No effect is active or fading out: [`MicChain::process`] would leave samples as
    /// they are.
    pub fn is_idle(&self) -> bool {
        self.suppressor.is_none() && self.gate.is_none()
    }

    /// Whether the gate lets sound through (`true` when there is no gate).
    pub fn gate_open(&self) -> bool {
        self.gate.as_ref().is_none_or(Gate::is_open)
    }

    /// Processes one 10 ms block in place. `tap` sees the block after suppression and
    /// before the gate (the level the gate compares with its threshold). With both effects
    /// off and nothing fading out, `block` is not touched.
    pub fn process(&mut self, block: &mut [f32], fx: FxSettings, tap: impl FnOnce(&[f32])) {
        self.suppress(block, fx.suppression);
        tap(block);
        self.apply_gate(block, fx);
    }

    fn suppress(&mut self, block: &mut [f32], on: bool) {
        match (&mut self.suppressor, on) {
            (None, false) => {}
            (Some(suppressor), true) => suppressor.process(block),
            (None, true) => {
                let mut suppressor = Suppressor::new();
                self.dry.clear();
                self.dry.extend_from_slice(block);
                suppressor.process(block);
                crossfade(&self.dry, block, true);
                self.suppressor = Some(suppressor);
            }
            (Some(suppressor), false) => {
                self.dry.clear();
                self.dry.extend_from_slice(block);
                suppressor.process(block);
                crossfade(&self.dry, block, false);
                self.suppressor = None;
            }
        }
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

/// Mixes `dry` and the processed `wet` (in place in `wet`) with a linear ramp over the
/// block: from dry to wet when `to_wet`, else from wet to dry.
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
        assert!(chain.is_idle(), "suppression must be dropped after its fade-out block");
        // The first block of suppression starts at the dry signal (no jump).
        let first = 5 * BLOCK_FRAMES * 2;
        assert!((out[first] - input[first]).abs() < 0.01);
        // After switching off, blocks are untouched again.
        let later = 13 * BLOCK_FRAMES * 2;
        assert!(out[later..].iter().zip(&input[later..]).all(|(a, b)| a.to_bits() == b.to_bits()));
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

    /// Measures what suppression costs. Run with
    /// `cargo test --release --lib suppression_cpu_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing measurement; run in release with --ignored --nocapture"]
    fn suppression_cpu_cost() {
        let seconds = 20;
        let input = noise(0.05, ms(1000 * seconds), 13);
        let begun = std::time::Instant::now();
        let out = suppress_all(&input);
        let took = begun.elapsed();
        std::hint::black_box(out);
        let per_second = took / seconds as u32;
        println!(
            "suppression: {took:?} for {seconds} s of audio = {per_second:?} per second of audio \
             ({:.2} % of one core)",
            per_second.as_secs_f64() * 100.0
        );
        assert!(per_second < std::time::Duration::from_millis(200));
    }
}
