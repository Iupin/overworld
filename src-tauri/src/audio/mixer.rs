//! Pure sample arithmetic: real-time pacing, mixing the processes of one slot, and
//! interleaving the slots into one multi-channel frame stream.

use std::time::Duration;

/// Sample rate of every source and of the pipe.
pub const RATE: u32 = 48_000;
/// Frames per writer tick: 10 ms at [`RATE`].
pub const TICK_FRAMES: usize = 480;

/// Frames to write now so that `frames_written` keeps up with `elapsed` real time, rounded
/// down to whole ticks of [`TICK_FRAMES`]. Never negative: a writer that is ahead waits.
pub fn frames_due(elapsed: Duration, frames_written: u64) -> u64 {
    let tick = TICK_FRAMES as u128;
    let frames = elapsed.as_nanos() * u128::from(RATE) / 1_000_000_000;
    let whole_ticks = u64::try_from(frames / tick * tick).unwrap_or(u64::MAX);
    whole_ticks.saturating_sub(frames_written)
}

/// Overwrites `out` with the sum of `sample * gain` over `inputs`, clamped to
/// `[-1.0, 1.0]`. An input shorter than `out` counts as silence for its missing tail; a
/// longer one is cut to `out`'s length. A NaN result becomes silence.
pub fn mix(inputs: &[(&[f32], f32)], out: &mut [f32]) {
    sum(inputs, out);
    for o in out.iter_mut() {
        *o = o.clamp(-1.0, 1.0);
    }
}

/// [`mix`] without the clamp: sums above full scale are kept for a limiter to bring down.
/// A NaN or infinite result becomes silence.
pub fn sum(inputs: &[(&[f32], f32)], out: &mut [f32]) {
    out.fill(0.0);
    for (input, gain) in inputs {
        for (o, sample) in out.iter_mut().zip(input.iter()) {
            *o += sample * gain;
        }
    }
    for o in out.iter_mut() {
        if !o.is_finite() {
            *o = 0.0;
        }
    }
}

/// The highest microphone volume: twice the captured amplitude (+6 dB).
pub const MAX_VOLUME: u8 = 200;

/// Linear gain for a 0..=[`MAX_VOLUME`] volume: 100 is the sound as captured (1.0), 200
/// twice its amplitude; values above [`MAX_VOLUME`] count as [`MAX_VOLUME`].
pub fn gain(volume: u8) -> f32 {
    f32::from(volume.min(MAX_VOLUME)) / 100.0
}

/// Appends to `out` one frame per stereo frame of the slots: `[s0L,s0R,s1L,s1R,...]`.
/// Each slot holds interleaved stereo samples (normally [`TICK_FRAMES`] frames); if their
/// lengths differ, only the frames every slot has are written.
pub fn interleave_slots(slots: &[&[f32]], out: &mut Vec<f32>) {
    let frames = slots.iter().map(|slot| slot.len() / 2).min().unwrap_or(0);
    out.reserve(frames * 2 * slots.len());
    for frame in 0..frames {
        for slot in slots {
            out.extend_from_slice(&slot[2 * frame..2 * frame + 2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_due_counts_whole_ticks_of_real_time() {
        assert_eq!(frames_due(Duration::from_secs(1), 0), 48_000);
        assert_eq!(frames_due(Duration::from_secs(1), 48_000), 0);
        assert_eq!(frames_due(Duration::from_millis(15), 0), 480);
    }

    #[test]
    fn frames_due_is_zero_when_ahead() {
        assert_eq!(frames_due(Duration::from_millis(5), 0), 0);
        assert_eq!(frames_due(Duration::from_secs(1), 96_000), 0);
    }

    #[test]
    fn mix_sums_inputs() {
        let a = [0.25, 0.25];
        let b = [0.5, -0.5];
        let mut out = [9.0; 2];
        mix(&[(&a, 1.0), (&b, 1.0)], &mut out);
        assert_eq!(out, [0.75, -0.25]);
    }

    #[test]
    fn mix_clamps() {
        let a = [0.8, -0.8];
        let mut out = [0.0; 2];
        mix(&[(&a, 1.0), (&a, 1.0)], &mut out);
        assert_eq!(out, [1.0, -1.0]);
    }

    #[test]
    fn sum_keeps_overs_and_silences_nan() {
        let a = [0.8, -0.8, f32::NAN];
        let mut out = [0.0; 3];
        sum(&[(&a, 1.0), (&a, 1.0)], &mut out);
        assert_eq!(out, [1.6, -1.6, 0.0]);
    }

    #[test]
    fn mix_treats_a_short_input_tail_as_silence() {
        let a = [0.1, 0.1, 0.1, 0.1];
        let b = [0.2, 0.2];
        let mut out = [0.0; 4];
        mix(&[(&a, 1.0), (&b, 1.0)], &mut out);
        assert!((out[0] - 0.3).abs() < 1e-6 && (out[1] - 0.3).abs() < 1e-6);
        assert_eq!(&out[2..], &[0.1, 0.1]);
    }

    #[test]
    fn mix_applies_gain() {
        let a = [0.5, -0.5];
        let mut out = [0.0; 2];
        mix(&[(&a, 0.5)], &mut out);
        assert_eq!(out, [0.25, -0.25]);
    }

    #[test]
    fn mix_of_nothing_is_silence() {
        let mut out = [0.7; 4];
        mix(&[], &mut out);
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn gain_is_linear() {
        assert_eq!(gain(0), 0.0);
        assert_eq!(gain(100), 1.0);
        assert_eq!(gain(50), 0.5);
        assert_eq!(gain(150), 1.5);
        assert_eq!(gain(200), 2.0, "200 is twice the amplitude (+6 dB)");
        assert_eq!(gain(201), 2.0);
        assert_eq!(gain(255), 2.0);
        assert_eq!(MAX_VOLUME, 200);
    }

    #[test]
    fn interleave_slots_alternates_stereo_pairs() {
        let mut out = Vec::new();
        interleave_slots(&[&[1.0, 2.0, 3.0, 4.0], &[5.0, 6.0, 7.0, 8.0]], &mut out);
        assert_eq!(out, [1.0, 2.0, 5.0, 6.0, 3.0, 4.0, 7.0, 8.0]);
    }

    #[test]
    fn interleave_slots_appends() {
        let mut out = vec![0.5];
        interleave_slots(&[&[1.0, 2.0]], &mut out);
        assert_eq!(out, [0.5, 1.0, 2.0]);
    }
}
