//! Recording at full level (design `docs/superpowers/specs/2026-12-14-audio-loudness-design.md`
//! section A): the pure arithmetic that undoes the losses Windows adds before Overworld's
//! capture taps the sound, and the safety limiter after it.
//!
//! - The game's (or an allowed app's) slider in the Windows volume mixer: [`session_gain`].
//! - The master volume, for the endpoint loopback (System mode) only: [`master_gain`].
//! - Gain changes are ramped ([`Ramp`]), never stepped.
//! - Surround output devices: the capture is opened in the device's channel layout and
//!   mixed down here ([`downmix_gains`], [`downmix`]) instead of by Windows, whose
//!   normalised mix-down loses 5–16 dB.
//! - [`Limiter`] keeps every non-microphone slot below full scale after those gains.
//! - [`LevelInfo`] and [`describe`]: what is logged at the start of a recording and on change.
//!
//! The Windows reads that feed these live in `volumes.rs`.

/// The most the session (volume mixer) compensation boosts: +30 dB.
pub const SESSION_CAP_DB: f32 = 30.0;
/// The most the master volume compensation boosts: +40 dB.
pub const MASTER_CAP_DB: f32 = 40.0;
/// Gain changes are spread over this many frames (50 ms at 48 kHz).
pub const RAMP_FRAMES: u32 = 2_400;
/// The limiter's ceiling: −0.26 dBFS, as the save-time limiter of the mix.
pub const LIMIT: f32 = 0.97;
/// The limiter's release: the gain returns towards 1 with this time constant (100 ms).
const RELEASE_FRAMES: f32 = 4_800.0;

/// Linear gain of `db` decibels.
pub fn from_db(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Decibels of a linear gain (−inf for 0).
pub fn to_db(gain: f32) -> f32 {
    20.0 * gain.log10()
}

// ---- session (volume mixer) compensation ----

/// One Windows audio session of a captured process tree, as the volume mixer shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionVolume {
    /// `ISimpleAudioVolume::GetMasterVolume`, 0..=1.
    pub volume: f32,
    pub muted: bool,
    /// The session is playing (`AudioSessionStateActive`).
    pub active: bool,
}

/// What a tree's sessions mean for its capture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionGain {
    /// Linear gain that undoes the slider (1.0 when there is nothing to undo).
    pub gain: f32,
    /// Part or all of the tree's sound is muted in the volume mixer (or its slider is at
    /// zero): that sound is silence in the capture and cannot be brought back.
    pub muted: bool,
}

/// The gain that undoes a tree's volume mixer slider. Only the playing sessions count
/// when any plays (otherwise all do). Among the audible ones the highest volume is undone,
/// so no session is ever boosted above its full level; the boost is capped at
/// [`SESSION_CAP_DB`]. No sessions, or only muted ones: gain 1.
pub fn session_gain(sessions: &[SessionVolume]) -> SessionGain {
    let playing: Vec<&SessionVolume> = sessions.iter().filter(|s| s.active).collect();
    let considered: Vec<&SessionVolume> =
        if playing.is_empty() { sessions.iter().collect() } else { playing };
    let silent = |s: &&SessionVolume| s.muted || s.volume <= 0.0;
    let muted = considered.iter().any(silent);
    let loudest = considered
        .iter()
        .filter(|s| !silent(s))
        .map(|s| s.volume.min(1.0))
        .fold(None, |max: Option<f32>, v| Some(max.map_or(v, |m| m.max(v))));
    let gain = match loudest {
        Some(volume) => (1.0 / volume).min(from_db(SESSION_CAP_DB)),
        None => 1.0,
    };
    SessionGain { gain, muted }
}

// ---- master volume compensation ----

/// The gain that undoes the master volume (`IAudioEndpointVolume::GetMasterVolumeLevel`,
/// in dB) in an endpoint loopback, capped at [`MASTER_CAP_DB`]. 1.0 on an endpoint with a
/// hardware volume control, whose loopback may be tapped before the volume (research §5:
/// not measured, so not compensated), and for an unreadable level.
pub fn master_gain(level_db: f32, hardware_volume: bool) -> f32 {
    if hardware_volume || !level_db.is_finite() {
        return 1.0;
    }
    from_db((-level_db).clamp(0.0, MASTER_CAP_DB))
}

// ---- ramp ----

/// A gain applied to interleaved stereo frames that moves linearly to a new target over
/// [`RAMP_FRAMES`] frames. At a steady gain of exactly 1.0 the samples are left untouched.
#[derive(Debug, Clone)]
pub struct Ramp {
    current: f32,
    target: f32,
    step: f32,
    remaining: u32,
}

impl Default for Ramp {
    fn default() -> Self {
        Ramp::new(1.0)
    }
}

impl Ramp {
    pub fn new(gain: f32) -> Ramp {
        Ramp { current: gain, target: gain, step: 0.0, remaining: 0 }
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Starts moving to `target` (from wherever the gain is now).
    pub fn set_target(&mut self, target: f32) {
        if target == self.target {
            return;
        }
        self.target = target;
        self.remaining = RAMP_FRAMES;
        self.step = (target - self.current) / RAMP_FRAMES as f32;
    }

    /// Multiplies `samples` (interleaved stereo) by the gain, advancing the ramp per frame.
    pub fn apply(&mut self, samples: &mut [f32]) {
        for frame in samples.as_chunks_mut::<2>().0 {
            if self.remaining > 0 {
                self.remaining -= 1;
                self.current =
                    if self.remaining == 0 { self.target } else { self.current + self.step };
            } else if self.current == 1.0 {
                continue;
            }
            frame[0] *= self.current;
            frame[1] *= self.current;
        }
    }
}

// ---- surround mix-down ----

const FL: u32 = 0x1;
const FR: u32 = 0x2;
const FC: u32 = 0x4;
const LFE: u32 = 0x8;
const BL: u32 = 0x10;
const BR: u32 = 0x20;
const FLC: u32 = 0x40;
const FRC: u32 = 0x80;
const BC: u32 = 0x100;
const SL: u32 = 0x200;
const SR: u32 = 0x400;
const TC: u32 = 0x800;
const TFL: u32 = 0x1000;
const TFC: u32 = 0x2000;
const TFR: u32 = 0x4000;
const TBL: u32 = 0x8000;
const TBC: u32 = 0x1_0000;
const TBR: u32 = 0x2_0000;

/// −3 dB.
const HALF_POWER: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// `(left, right)` weight of one speaker position in the stereo mix-down (ITU-R BS.775
/// style, as research §6 recommends: L = FL + 0.707·C + 0.707·surround, LFE dropped; no
/// normalisation, the limiter after it catches the rare overs).
fn speaker_weights(speaker: u32) -> [f32; 2] {
    match speaker {
        FL | FLC => [1.0, 0.0],
        FR | FRC => [0.0, 1.0],
        FC | BC | TC | TFC | TBC => [HALF_POWER, HALF_POWER],
        BL | SL | TFL | TBL => [HALF_POWER, 0.0],
        BR | SR | TFR | TBR => [0.0, HALF_POWER],
        // LFE, and positions Windows does not define.
        _ => [0.0, 0.0],
    }
}

/// The usual channel mask for a channel count (KSAUDIO_SPEAKER_*), for a format that
/// gives none or a mask that does not match its channel count.
fn default_mask(channels: usize) -> u32 {
    match channels {
        1 => FC,
        2 => FL | FR,
        3 => FL | FR | FC,
        4 => FL | FR | BL | BR,
        5 => FL | FR | FC | BL | BR,
        6 => FL | FR | FC | LFE | BL | BR,
        7 => FL | FR | FC | LFE | BC | SL | SR,
        8 => FL | FR | FC | LFE | BL | BR | SL | SR,
        _ => 0,
    }
}

/// `mask` when it names exactly `channels` speakers, otherwise the usual mask for that
/// channel count (0 for a count without one).
pub fn channel_mask(channels: usize, mask: u32) -> u32 {
    if mask != 0 && mask.count_ones() as usize == channels {
        mask
    } else {
        default_mask(channels)
    }
}

/// Per input channel, its `(left, right)` weight in the stereo mix-down. WAVE channels
/// come in ascending speaker-bit order of the mask; channels beyond the mask's speakers
/// are dropped. A layout without a usable mask that is not a known one keeps its first
/// two channels as left and right.
pub fn downmix_gains(channels: usize, mask: u32) -> Vec<[f32; 2]> {
    let mask = channel_mask(channels, mask);
    let mut gains: Vec<[f32; 2]> =
        (0..32).map(|bit| 1u32 << bit).filter(|s| mask & s != 0).map(speaker_weights).collect();
    if gains.is_empty() {
        gains = vec![[1.0, 0.0], [0.0, 1.0]];
    }
    gains.resize(channels, [0.0, 0.0]);
    gains
}

/// Appends to `out` the stereo mix-down of interleaved `input` frames of
/// `gains.len()` channels (an incomplete last frame is ignored).
pub fn downmix(input: &[f32], gains: &[[f32; 2]], out: &mut Vec<f32>) {
    let channels = gains.len().max(1);
    out.reserve(input.len() / channels * 2);
    for frame in input.chunks_exact(channels) {
        let (mut left, mut right) = (0.0f32, 0.0f32);
        for (sample, [l, r]) in frame.iter().zip(gains) {
            left += sample * l;
            right += sample * r;
        }
        out.push(left);
        out.push(right);
    }
}

// ---- safety limiter ----

/// A zero-latency peak limiter on interleaved stereo frames: no output sample exceeds
/// [`LIMIT`]. The gain drops at once to what the frame's louder channel needs (both
/// channels alike, so the stereo image holds) and returns with a 100 ms time constant.
/// While the gain is 1 and every sample is at or below [`LIMIT`], the samples are left
/// exactly as they are.
#[derive(Debug, Clone)]
pub struct Limiter {
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Limiter { gain: 1.0 }
    }
}

impl Limiter {
    pub fn process(&mut self, samples: &mut [f32]) {
        let release = 1.0 - (-1.0 / RELEASE_FRAMES).exp();
        for frame in samples.as_chunks_mut::<2>().0 {
            if self.gain < 1.0 {
                self.gain += (1.0 - self.gain) * release;
                if self.gain > 0.999_99 {
                    self.gain = 1.0;
                }
            }
            let peak = frame[0].abs().max(frame[1].abs());
            if peak * self.gain > LIMIT {
                self.gain = LIMIT / peak;
            }
            if self.gain < 1.0 {
                frame[0] = (frame[0] * self.gain).clamp(-LIMIT, LIMIT);
                frame[1] = (frame[1] * self.gain).clamp(-LIMIT, LIMIT);
            }
        }
    }
}

// ---- what is logged ----

/// The output device as the capture found it when it started.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub name: String,
    pub channels: u16,
    pub rate: u32,
    pub mask: u32,
    /// Spatial sound (Windows Sonic, Dolby Atmos, DTS…) is on for the device: `None` when
    /// it could not be read.
    pub spatial: Option<bool>,
}

/// The master volume of the default output device.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MasterInfo {
    pub db: f32,
    pub scalar: f32,
    pub muted: bool,
    /// The device has a hardware volume control (not compensated, see [`master_gain`]).
    pub hardware: bool,
}

/// One capture source's levels: what it found and the gains it applies.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelInfo {
    pub device: Option<DeviceInfo>,
    pub master: Option<MasterInfo>,
    /// The sessions of the captured tree (process loopback), or of the game's tree
    /// (endpoint loopback while a game is known); empty when there are none.
    pub sessions: Vec<SessionVolume>,
    /// Channels the capture was opened with; above 2 Overworld mixes down to stereo.
    pub capture_channels: u16,
    /// The volume mixer compensation applied (linear).
    pub session_gain: f32,
    /// The master volume compensation applied (linear; 1 for process loopback).
    pub master_gain: f32,
    /// See [`SessionGain::muted`].
    pub muted: bool,
}

fn percent(v: f32) -> String {
    format!("{:.0} %", v * 100.0)
}

fn signed_db(gain: f32) -> String {
    format!("{:+.1} dB", to_db(gain))
}

/// The log line for one source's [`LevelInfo`]: device format and spatial sound, master
/// volume, the tree's session volumes, the capture layout and mix-down, and the gains.
pub fn describe(label: &str, endpoint: bool, info: &LevelInfo) -> String {
    let device = match &info.device {
        Some(d) => format!(
            "output \"{}\" {} ch (mask 0x{:x}) {} Hz, spatial sound {}",
            d.name,
            d.channels,
            d.mask,
            d.rate,
            match d.spatial {
                Some(true) => "on",
                Some(false) => "off",
                None => "unknown",
            }
        ),
        None => "output unknown".to_string(),
    };
    let master = match &info.master {
        Some(m) => format!(
            "master {} ({:.1} dB){}{}",
            percent(m.scalar),
            m.db,
            if m.muted { " muted" } else { "" },
            if m.hardware { " hardware volume" } else { "" }
        ),
        None => "master unknown".to_string(),
    };
    let sessions = if info.sessions.is_empty() {
        "none".to_string()
    } else {
        info.sessions
            .iter()
            .map(|s| {
                format!(
                    "{}{}{}",
                    percent(s.volume),
                    if s.muted { " muted" } else { "" },
                    if s.active { "" } else { " idle" }
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let layout = if info.capture_channels > 2 {
        format!("captured {} ch, mixed down to stereo by Overworld (LFE dropped)", info.capture_channels)
    } else {
        "captured stereo".to_string()
    };
    let master_gain = if endpoint {
        format!(", master compensation {}", signed_db(info.master_gain))
    } else {
        String::new()
    };
    format!(
        "audio level {label} ({}): {device}; {master}; sessions [{sessions}]; {layout}; \
         mixer compensation {}{master_gain}{}",
        if endpoint { "endpoint loopback" } else { "process loopback" },
        signed_db(info.session_gain),
        if info.muted { "; MUTED in the Windows volume mixer" } else { "" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tolerance: f32) -> bool {
        (a - b).abs() <= tolerance
    }

    fn session(volume: f32) -> SessionVolume {
        SessionVolume { volume, muted: false, active: true }
    }

    // ---- session gain ----

    #[test]
    fn session_gain_undoes_the_slider() {
        assert_eq!(session_gain(&[session(1.0)]), SessionGain { gain: 1.0, muted: false });
        assert!(close(to_db(session_gain(&[session(0.5)]).gain), 6.02, 0.01));
        assert!(close(to_db(session_gain(&[session(0.25)]).gain), 12.04, 0.01));
    }

    #[test]
    fn session_gain_without_sessions_is_one() {
        assert_eq!(session_gain(&[]), SessionGain { gain: 1.0, muted: false });
    }

    #[test]
    fn session_gain_uses_the_highest_of_several_volumes() {
        let g = session_gain(&[session(0.25), session(0.5), session(0.1)]);
        assert!(close(g.gain, 2.0, 1e-6), "{g:?}");
        assert!(!g.muted);
    }

    #[test]
    fn session_gain_counts_only_playing_sessions_when_any_plays() {
        let idle_full = SessionVolume { volume: 1.0, muted: false, active: false };
        let g = session_gain(&[idle_full, session(0.5)]);
        assert!(close(g.gain, 2.0, 1e-6), "{g:?}");
        // Nothing plays: all sessions count.
        let idle_half = SessionVolume { active: false, ..session(0.5) };
        let g = session_gain(&[idle_full, idle_half]);
        assert_eq!(g.gain, 1.0);
    }

    #[test]
    fn session_gain_is_capped_at_30_db() {
        assert!(close(to_db(session_gain(&[session(0.01)]).gain), SESSION_CAP_DB, 0.01));
        assert!(close(to_db(session_gain(&[session(0.001)]).gain), SESSION_CAP_DB, 0.01));
    }

    #[test]
    fn a_muted_session_is_reported_and_not_boosted() {
        let muted = SessionVolume { volume: 0.5, muted: true, active: true };
        assert_eq!(session_gain(&[muted]), SessionGain { gain: 1.0, muted: true });
        // A muted session beside an audible one: the audible one's slider is undone and
        // the chip still shows.
        let g = session_gain(&[muted, session(0.25)]);
        assert!(close(g.gain, 4.0, 1e-6) && g.muted, "{g:?}");
        // A slider at zero records silence like a mute.
        assert_eq!(session_gain(&[session(0.0)]), SessionGain { gain: 1.0, muted: true });
    }

    // ---- master gain ----

    #[test]
    fn master_gain_undoes_the_master_volume_in_db() {
        assert_eq!(master_gain(0.0, false), 1.0);
        assert!(close(to_db(master_gain(-10.51, false)), 10.51, 0.001));
        assert!(close(to_db(master_gain(-20.99, false)), 20.99, 0.001));
    }

    #[test]
    fn master_gain_is_capped_at_40_db() {
        assert!(close(to_db(master_gain(-65.0, false)), MASTER_CAP_DB, 0.001));
        assert!(close(to_db(master_gain(-96.0, false)), MASTER_CAP_DB, 0.001));
    }

    #[test]
    fn master_gain_never_cuts_and_skips_hardware_volume() {
        assert_eq!(master_gain(3.0, false), 1.0, "a level above 0 dB is not cut");
        assert_eq!(master_gain(-20.0, true), 1.0, "hardware volume is not compensated");
        assert_eq!(master_gain(f32::NAN, false), 1.0);
    }

    // ---- ramp ----

    fn constant(frames: usize, value: f32) -> Vec<f32> {
        vec![value; frames * 2]
    }

    #[test]
    fn ramp_at_unity_leaves_samples_bit_identical() {
        let input: Vec<f32> = (0..960).map(|i| ((i as f32) * 0.37).sin() * 0.3).collect();
        let mut out = input.clone();
        Ramp::default().apply(&mut out);
        assert!(input.iter().zip(&out).all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    #[test]
    fn ramp_reaches_the_target_after_the_ramp_and_moves_without_jumps() {
        let mut ramp = Ramp::new(1.0);
        ramp.set_target(4.0);
        // Fed in uneven blocks, as WASAPI packets come.
        let mut out = Vec::new();
        for block in [100, 480, 7, 1_000, 2_000] {
            let mut piece = constant(block, 0.1);
            ramp.apply(&mut piece);
            out.extend(piece);
        }
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        let max_step = left.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        // The full change is 0.3 over 2400 frames: no step may be larger than one share.
        assert!(max_step <= 0.3 / RAMP_FRAMES as f32 * 1.01, "step {max_step}");
        assert!(close(left[RAMP_FRAMES as usize - 1], 0.4, 1e-6));
        assert!(left[RAMP_FRAMES as usize..].iter().all(|s| close(*s, 0.4, 1e-6)));
        assert!(left[..RAMP_FRAMES as usize].windows(2).all(|w| w[1] >= w[0]), "monotonic");
    }

    #[test]
    fn ramp_retargeted_midway_continues_from_where_it_is() {
        let mut ramp = Ramp::new(1.0);
        ramp.set_target(3.0);
        let mut a = constant(1_200, 1.0);
        ramp.apply(&mut a);
        let midway = a[a.len() - 1];
        ramp.set_target(1.0);
        let mut b = constant(10, 1.0);
        ramp.apply(&mut b);
        assert!((b[0] - midway).abs() < 0.01, "{midway} then {}", b[0]);
        let mut c = constant(RAMP_FRAMES as usize, 1.0);
        ramp.apply(&mut c);
        assert_eq!(c[c.len() - 1], 1.0);
    }

    // ---- downmix ----

    /// Level (dB) of the left output for unit input on the channels in `on`.
    fn downmixed_db(channels: usize, mask: u32, on: &[usize]) -> [f32; 2] {
        let gains = downmix_gains(channels, mask);
        let frame: Vec<f32> = (0..channels).map(|c| if on.contains(&c) { 1.0 } else { 0.0 }).collect();
        let mut out = Vec::new();
        downmix(&frame, &gains, &mut out);
        [to_db(out[0].abs()), to_db(out[1].abs())]
    }

    // Channel indices of 5.1 (0x3F: FL FR FC LFE BL BR) and 7.1 (0x63F: … SL SR).
    const C51: (usize, u32) = (6, 0x3F);
    const C71: (usize, u32) = (8, 0x63F);

    #[test]
    fn downmix_5_1_keeps_front_and_centre_at_level() {
        let (n, mask) = C51;
        let fl = downmixed_db(n, mask, &[0]);
        assert!(close(fl[0], 0.0, 0.01) && fl[1] == f32::NEG_INFINITY, "{fl:?}");
        let fc = downmixed_db(n, mask, &[2]);
        assert!(close(fc[0], -3.01, 0.01) && close(fc[1], -3.01, 0.01), "{fc:?}");
        assert_eq!(downmixed_db(n, mask, &[3]), [f32::NEG_INFINITY; 2], "LFE dropped");
        let bl = downmixed_db(n, mask, &[4]);
        assert!(close(bl[0], -3.01, 0.01), "{bl:?}");
        // Research §2: Windows' mix-down gave −10.62 (front-left only) and −13.63 (centre
        // only). Overworld's must be at least 10 dB louder for both.
        assert!(fl[0] - (-10.62) >= 10.0);
        assert!(fc[0] - (-13.63) >= 10.0);
    }

    #[test]
    fn downmix_7_1_keeps_front_and_centre_at_level() {
        let (n, mask) = C71;
        let fl = downmixed_db(n, mask, &[0]);
        assert!(close(fl[0], 0.0, 0.01), "{fl:?}");
        let fc = downmixed_db(n, mask, &[2]);
        assert!(close(fc[0], -3.01, 0.01) && close(fc[1], -3.01, 0.01), "{fc:?}");
        let sides = downmixed_db(n, mask, &[6, 7]);
        assert!(close(sides[0], -3.01, 0.01) && close(sides[1], -3.01, 0.01), "{sides:?}");
        assert_eq!(downmixed_db(n, mask, &[3]), [f32::NEG_INFINITY; 2], "LFE dropped");
        // Research §2: Windows gave −13.48 (front-left only) and −16.46 (centre only).
        assert!(fl[0] - (-13.48) >= 13.0);
        assert!(fc[0] - (-16.46) >= 13.0);
    }

    #[test]
    fn downmix_of_uncorrelated_surround_content_is_not_quieter_than_stereo() {
        // Equal-power, uncorrelated content on every channel but LFE: the power sum per
        // side is FL + 0.5·FC + 0.5·BL (5.1) and + 0.5·SL (7.1): +3.0 / +4.0 dB over one
        // channel; Windows' normalised mix-down was ~5 dB *under* (research §2).
        for ((n, mask), want) in [(C51, 10.0 * 2.0f32.log10()), (C71, 10.0 * 2.5f32.log10())] {
            let gains = downmix_gains(n, mask);
            let power: f32 = gains.iter().map(|[l, _]| l * l).sum();
            let got = 10.0 * power.log10();
            assert!(got >= 2.0 && close(got, want, 0.01), "{n} ch: {got} dB, want {want}");
        }
    }

    #[test]
    fn downmix_with_a_missing_or_wrong_mask_uses_the_usual_layout() {
        assert_eq!(downmix_gains(6, 0), downmix_gains(6, 0x3F));
        assert_eq!(downmix_gains(8, 0x3), downmix_gains(8, 0x63F));
        // Unknown layout: first two channels as left and right, the rest dropped.
        assert_eq!(downmix_gains(12, 0), {
            let mut g = vec![[1.0, 0.0], [0.0, 1.0]];
            g.resize(12, [0.0, 0.0]);
            g
        });
    }

    #[test]
    fn downmix_interleaves_frames_and_ignores_a_partial_frame() {
        let gains = downmix_gains(6, 0x3F);
        let input = [1.0, 0.5, 0.0, 9.0, 0.0, 0.0, 0.2, 0.4, 0.0, 9.0, 0.0, 0.0, 1.0];
        let mut out = vec![7.0];
        downmix(&input, &gains, &mut out);
        assert_eq!(out, [7.0, 1.0, 0.5, 0.2, 0.4]);
    }

    // ---- limiter ----

    #[test]
    fn limiter_is_transparent_below_the_ceiling() {
        let input: Vec<f32> = (0..9_600).map(|i| ((i as f32) * 0.05).sin() * LIMIT).collect();
        let mut out = input.clone();
        Limiter::default().process(&mut out);
        assert!(input.iter().zip(&out).all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    #[test]
    fn limiter_keeps_every_sample_below_full_scale() {
        // A 997 Hz tone at +12 dBFS for 0.5 s, between quiet passages (1.25 s after it).
        let mut out: Vec<f32> = (0..96_000)
            .flat_map(|i| {
                let loud = (12_000..36_000).contains(&i);
                let amp = if loud { 4.0 } else { 0.1 };
                let s = amp * (i as f32 * 2.0 * std::f32::consts::PI * 997.0 / 48_000.0).sin();
                [s, -s]
            })
            .collect();
        Limiter::default().process(&mut out);
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak <= LIMIT, "peak {peak}");
        // The loud part comes out at the ceiling, not crushed below it.
        let loud_peak = out[2 * 20_000..2 * 30_000].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(loud_peak > LIMIT * 0.99, "{loud_peak}");
        // Well after the release (100 ms time constant) the quiet part is back at its level.
        let tail_peak = out[2 * 95_000..].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(close(tail_peak, 0.1, 0.002), "{tail_peak}");
    }

    #[test]
    fn limiter_reduces_both_channels_alike() {
        let mut out = vec![2.0, 0.5];
        Limiter::default().process(&mut out);
        assert!(close(out[0] / out[1], 4.0, 1e-5), "{out:?}");
    }

    // ---- log line ----

    fn info() -> LevelInfo {
        LevelInfo {
            device: Some(DeviceInfo {
                name: "Headset".into(),
                channels: 8,
                rate: 48_000,
                mask: 0x63F,
                spatial: Some(false),
            }),
            master: Some(MasterInfo { db: -10.5, scalar: 0.5, muted: false, hardware: false }),
            sessions: vec![session(0.5), SessionVolume { volume: 1.0, muted: true, active: false }],
            capture_channels: 8,
            session_gain: 2.0,
            master_gain: 1.0,
            muted: false,
        }
    }

    #[test]
    fn the_log_line_names_format_volumes_layout_and_gains() {
        let line = describe("Game", false, &info());
        for part in [
            "audio level Game (process loopback)",
            "output \"Headset\" 8 ch (mask 0x63f) 48000 Hz, spatial sound off",
            "master 50 % (-10.5 dB)",
            "sessions [50 %, 100 % muted idle]",
            "captured 8 ch, mixed down to stereo by Overworld (LFE dropped)",
            "mixer compensation +6.0 dB",
        ] {
            assert!(line.contains(part), "{part:?} missing from {line:?}");
        }
        assert!(!line.contains("master compensation"), "{line}");
        assert!(!line.contains("MUTED"), "{line}");
    }

    #[test]
    fn the_log_line_of_an_endpoint_shows_the_master_compensation_and_a_mute() {
        let mut i = info();
        i.capture_channels = 2;
        i.master_gain = master_gain(-10.5, false);
        i.muted = true;
        i.sessions.clear();
        i.device.as_mut().unwrap().spatial = None;
        let line = describe("System sound", true, &i);
        for part in [
            "(endpoint loopback)",
            "spatial sound unknown",
            "sessions [none]",
            "captured stereo",
            "master compensation +10.5 dB",
            "MUTED in the Windows volume mixer",
        ] {
            assert!(line.contains(part), "{part:?} missing from {line:?}");
        }
    }
}
