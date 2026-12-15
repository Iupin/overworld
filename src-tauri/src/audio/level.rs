//! Recording at full level (design `docs/superpowers/specs/2026-12-14-audio-loudness-design.md`
//! section A): the pure arithmetic that undoes the losses Windows adds before Overworld's
//! capture taps the sound, and the safety limiter after it.
//!
//! - The game's (or an allowed app's) slider in the Windows volume mixer: [`session_gain`].
//! - The master volume, for the endpoint loopback (System mode) only: [`master_gain`].
//! - Gain changes are ramped ([`Ramp`]), never stepped.
//! - Surround output devices, only with the experimental setting on: the capture is opened
//!   in the device's channel layout and mixed down here ([`downmix_gains`], [`downmix`])
//!   with headroom, and [`ChannelMeter`] / [`assess_channels`] log what each channel held.
//! - [`Limiter`] keeps a non-microphone slot below full scale while a gain or mix-down is
//!   active; without either the slot is exactly as in 1.1.3 (see `audio/mod.rs`). The
//!   microphone slot (and the microphone test) uses one too, only while the microphone
//!   volume is above 100 (see `micfx::apply_volume`).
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
    /// The tree's sound is muted in the volume mixer (or its slider is at zero) and none
    /// of its considered sessions is audible: it is silence in the capture and cannot be
    /// brought back.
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
    let muted = !considered.is_empty() && considered.iter().all(silent);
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

/// The volume mixer compensation of an endpoint loopback (System mode), which records
/// every program on the device together: the [`session_gain`] rule over *all* sessions on
/// the endpoint, so a slider is undone only when everything that plays is turned down and
/// never boosts another program above its full level (review I2). The chip follows the
/// game's own sessions (`game`, empty when no game is known).
pub fn endpoint_session(all: &[SessionVolume], game: &[SessionVolume]) -> SessionGain {
    SessionGain { gain: session_gain(all).gain, muted: session_gain(game).muted }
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

    /// The gain is steady at exactly 1.0: [`Ramp::apply`] leaves the samples untouched.
    pub fn is_unity(&self) -> bool {
        self.remaining == 0 && self.current == 1.0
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
///
/// The matrix has headroom (review I1): it is scaled so that the larger of the two sums
/// of weights is 1, so fully correlated content at full scale in every channel (a
/// virtual-surround driver copying a stereo game into all of them) cannot exceed full
/// scale before the limiter. For 7.1 that sum was 1 + 3·0.707 = 3.121 (+9.89 dB).
pub fn downmix_gains(channels: usize, mask: u32) -> Vec<[f32; 2]> {
    let mask = channel_mask(channels, mask);
    let mut gains: Vec<[f32; 2]> =
        (0..32).map(|bit| 1u32 << bit).filter(|s| mask & s != 0).map(speaker_weights).collect();
    if gains.is_empty() {
        gains = vec![[1.0, 0.0], [0.0, 1.0]];
    }
    gains.resize(channels, [0.0, 0.0]);
    let worst = worst_case_sum(&gains);
    if worst > 1.0 {
        for [l, r] in &mut gains {
            *l /= worst;
            *r /= worst;
        }
    }
    gains
}

/// The larger of the left and right sums of weights: the output for every input channel
/// at full scale with the same sign.
fn worst_case_sum(gains: &[[f32; 2]]) -> f32 {
    let left: f32 = gains.iter().map(|[l, _]| l.abs()).sum();
    let right: f32 = gains.iter().map(|[_, r]| r.abs()).sum();
    left.max(right)
}

/// The headroom (dB) the mix-down of this layout takes: how much a lone front channel is
/// lowered. 0 for stereo.
pub fn downmix_headroom_db(channels: usize, mask: u32) -> f32 {
    let mask = channel_mask(channels, mask);
    let unscaled: Vec<[f32; 2]> =
        (0..32).map(|bit| 1u32 << bit).filter(|s| mask & s != 0).map(speaker_weights).collect();
    to_db(worst_case_sum(&unscaled).max(1.0))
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

// ---- per-channel levels of a surround capture ----

/// One measuring window of [`ChannelMeter`]: 2 s at 48 kHz.
pub const METER_WINDOW_FRAMES: usize = 96_000;
/// The first windows are all reported (the first 10 s of a capture)...
const METER_FIRST_WINDOWS: u32 = 5;
/// ...then one in this many (once a minute).
const METER_EVERY: u32 = 30;
/// Below this peak a channel counts as silent (−90 dBFS).
const SILENT_PEAK: f32 = 3.16e-5;
/// Above this peak the data is not plausible (+12 dBFS).
const IMPLAUSIBLE_PEAK: f32 = 4.0;

/// Peak and RMS (linear) per input channel over one window, so a field log shows what
/// Windows delivered in a surround capture.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelLevels {
    /// 1-based number of the window since the capture started.
    pub window: u32,
    pub peak: Vec<f32>,
    pub rms: Vec<f32>,
    /// No sample was NaN or infinite.
    pub finite: bool,
}

/// Measures interleaved multichannel input window by window, cheaply enough for the
/// capture thread (no allocation except when a window is reported).
#[derive(Debug, Clone)]
pub struct ChannelMeter {
    peak: Vec<f32>,
    sum_sq: Vec<f64>,
    frames: usize,
    window: u32,
    finite: bool,
}

impl ChannelMeter {
    pub fn new(channels: usize) -> ChannelMeter {
        ChannelMeter {
            peak: vec![0.0; channels.max(1)],
            sum_sq: vec![0.0; channels.max(1)],
            frames: 0,
            window: 0,
            finite: true,
        }
    }

    /// Feeds interleaved frames (an incomplete last frame is ignored). Returns the levels
    /// of a window that completed and is due for the log: each of the first
    /// [`METER_FIRST_WINDOWS`], then every [`METER_EVERY`]th.
    pub fn feed(&mut self, input: &[f32]) -> Option<ChannelLevels> {
        let channels = self.peak.len();
        let mut due = None;
        for frame in input.chunks_exact(channels) {
            for ((sample, peak), sum) in frame.iter().zip(&mut self.peak).zip(&mut self.sum_sq) {
                if !sample.is_finite() {
                    self.finite = false;
                    continue;
                }
                *peak = peak.max(sample.abs());
                *sum += f64::from(*sample) * f64::from(*sample);
            }
            self.frames += 1;
            if self.frames == METER_WINDOW_FRAMES {
                self.window += 1;
                if self.window <= METER_FIRST_WINDOWS || self.window.is_multiple_of(METER_EVERY) {
                    due = Some(ChannelLevels {
                        window: self.window,
                        peak: self.peak.clone(),
                        rms: self
                            .sum_sq
                            .iter()
                            .map(|s| (s / METER_WINDOW_FRAMES as f64).sqrt() as f32)
                            .collect(),
                        finite: self.finite,
                    });
                }
                self.peak.fill(0.0);
                self.sum_sq.fill(0.0);
                self.frames = 0;
                self.finite = true;
            }
        }
        due
    }
}

/// What a surround capture's window shows about the data Windows delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelCheck {
    /// Plausible (a silent window proves nothing and is accepted).
    Fine,
    /// Only the front left and right channels carry sound. That is what a stereo game plays on
    /// a surround device (the normal case there), and also what Windows delivers when it hands
    /// over a stereo mix in the surround layout: the levels cannot tell the two apart, so this
    /// is a note for the field log, not a warning.
    FrontOnly,
    /// Not plausible data, with why: the surround path does not work on this device.
    Implausible(String),
}

impl ChannelCheck {
    /// The note logged (once per capture) for [`ChannelCheck::FrontOnly`].
    pub const FRONT_ONLY_NOTE: &'static str = "only the front left and right channels carry sound so far; \
        expected for a stereo game, and also what Windows delivers if it hands over a stereo mix in the \
        surround layout. If the game plays in surround, compare a clip with \"Record surround devices \
        channel by channel\" off";
}

/// What a surround capture's window shows (see [`ChannelCheck`]).
pub fn assess_channels(levels: &ChannelLevels) -> ChannelCheck {
    if !levels.finite {
        return ChannelCheck::Implausible("not plausible: the capture delivered NaN or infinite samples".into());
    }
    let audible = |c: usize| levels.peak.get(c).is_some_and(|p| *p >= SILENT_PEAK);
    let channels = levels.peak.len();
    if !(0..channels).any(audible) {
        return ChannelCheck::Fine;
    }
    if levels.peak.iter().any(|p| *p > IMPLAUSIBLE_PEAK) {
        return ChannelCheck::Implausible("not plausible: a channel peaks above +12 dBFS".into());
    }
    if channels > 2 {
        let front = audible(0) || audible(1);
        let rest = (2..channels).any(audible);
        if front && !rest {
            return ChannelCheck::FrontOnly;
        }
        if !front && rest {
            return ChannelCheck::Implausible(
                "not plausible: the front left and right channels are silent while others carry sound".into(),
            );
        }
    }
    ChannelCheck::Fine
}

/// The short name of a speaker bit.
fn speaker_name(speaker: u32) -> &'static str {
    match speaker {
        FL => "FL",
        FR => "FR",
        FC => "FC",
        LFE => "LFE",
        BL => "BL",
        BR => "BR",
        FLC => "FLC",
        FRC => "FRC",
        BC => "BC",
        SL => "SL",
        SR => "SR",
        TC => "TC",
        TFL => "TFL",
        TFC => "TFC",
        TFR => "TFR",
        TBL => "TBL",
        TBC => "TBC",
        TBR => "TBR",
        _ => "?",
    }
}

/// The log line of one window of a surround capture: per channel, named after the
/// speaker in `mask` (or numbered), its peak and RMS in dBFS.
pub fn describe_channels(label: &str, mask: u32, levels: &ChannelLevels) -> String {
    let channels = levels.peak.len();
    let mask = channel_mask(channels, mask);
    let mut names: Vec<String> = (0..32)
        .map(|bit| 1u32 << bit)
        .filter(|s| mask & s != 0)
        .map(|s| speaker_name(s).to_string())
        .collect();
    names.extend((names.len()..channels).map(|c| format!("ch{}", c + 1)));
    let parts: Vec<String> = (0..channels)
        .map(|c| {
            let (peak, rms) = (levels.peak[c], levels.rms[c]);
            if peak < SILENT_PEAK {
                format!("{} silent", names[c])
            } else {
                format!("{} peak {:.1} dBFS rms {:.1}", names[c], to_db(peak), to_db(rms))
            }
        })
        .collect();
    format!(
        "audio channels {label} (window {} (2 s) of the capture{}): {}",
        levels.window,
        if levels.finite { "" } else { ", NaN/infinite samples seen" },
        parts.join(", ")
    )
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
    /// The limiter is still reducing the gain (releasing after an over).
    pub fn active(&self) -> bool {
        self.gain < 1.0
    }

    fn recover(&mut self, release: f32) {
        if self.gain < 1.0 {
            self.gain += (1.0 - self.gain) * release;
            // In f32 the release step rounds to nothing once the gain is within about
            // 1.4e-4 of 1 (the step is ~2e-4 of the distance), so it must snap before
            // that: the last 0.004 dB jump is inaudible.
            if self.gain > 0.999_5 {
                self.gain = 1.0;
            }
        }
    }

    /// For sound without a gain of Overworld's after an over: only lets the gain return to
    /// 1 (no new peak lowers it) and clamps at ±1 as 1.1.3 did, so the slot fades back to
    /// the plain mix instead of jumping and is never held down by near-full-scale content.
    pub fn release_only(&mut self, samples: &mut [f32]) {
        let release = 1.0 - (-1.0 / RELEASE_FRAMES).exp();
        for frame in samples.as_chunks_mut::<2>().0 {
            self.recover(release);
            if self.gain < 1.0 {
                frame[0] = (frame[0] * self.gain).clamp(-1.0, 1.0);
                frame[1] = (frame[1] * self.gain).clamp(-1.0, 1.0);
            }
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        let release = 1.0 - (-1.0 / RELEASE_FRAMES).exp();
        for frame in samples.as_chunks_mut::<2>().0 {
            self.recover(release);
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

/// How a loopback capture was opened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureLayout {
    /// The setting "Record surround devices channel by channel (experimental)".
    pub surround_mode: bool,
    /// Channels asked of Windows: 2 (as 1.1.3), or the device's count in surround mode.
    pub requested: u16,
    /// The speaker mask asked for.
    pub requested_mask: u32,
    /// Channels Windows accepted; above 2 Overworld mixes down to stereo.
    pub granted: u16,
}

/// One capture source's levels: what it found and the gains it applies.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelInfo {
    pub device: Option<DeviceInfo>,
    pub master: Option<MasterInfo>,
    /// The sessions of the captured tree (process loopback), or of the game's tree
    /// (endpoint loopback while a game is known); empty when there are none.
    pub sessions: Vec<SessionVolume>,
    pub layout: CaptureLayout,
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

/// The capture layout part of the log line: what was requested and granted, and who
/// mixes down. `device_channels` is the output device's channel count (0 if unknown).
fn describe_layout(layout: &CaptureLayout, device_channels: u16) -> String {
    let channels = |n: u16| if n == 2 { "stereo".to_string() } else { format!("{n} ch") };
    let requested = if layout.requested == 2 {
        "stereo".to_string()
    } else {
        format!("{} ch (mask 0x{:x})", layout.requested, layout.requested_mask)
    };
    let windows_mixes = if device_channels > 2 {
        format!("Windows mixes the device's {device_channels} channels down")
    } else {
        String::new()
    };
    let outcome = if layout.granted > 2 {
        format!(
            ": mixed down to stereo by Overworld (LFE dropped, {:.1} dB headroom)",
            downmix_headroom_db(usize::from(layout.granted), layout.requested_mask)
        )
    } else if layout.requested > 2 {
        format!(" (the request failed; {})", if windows_mixes.is_empty() { "Windows mixes down".into() } else { windows_mixes })
    } else if windows_mixes.is_empty() {
        String::new()
    } else {
        format!(" ({windows_mixes})")
    };
    format!(
        "capture requested {requested}, granted {}{outcome}; surround channel by channel {}",
        channels(layout.granted),
        if layout.surround_mode { "on" } else { "off" }
    )
}

/// The log line for one source's [`LevelInfo`]: device format and spatial sound, master
/// volume, the tree's session volumes, the capture layout requested and granted and who
/// mixes down, and the gains.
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
    let layout = describe_layout(&info.layout, info.device.as_ref().map_or(0, |d| d.channels));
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
        // A slider at zero records silence like a mute.
        assert_eq!(session_gain(&[session(0.0)]), SessionGain { gain: 1.0, muted: true });
        assert_eq!(session_gain(&[muted, session(0.0)]), SessionGain { gain: 1.0, muted: true });
    }

    #[test]
    fn a_tree_still_audible_from_another_session_is_not_reported_muted() {
        // Review M2: a muted session beside an audible one; the audible one's slider is
        // undone and the tree is still heard, so no chip.
        let muted = SessionVolume { volume: 0.5, muted: true, active: true };
        let g = session_gain(&[muted, session(0.25)]);
        assert!(close(g.gain, 4.0, 1e-6) && !g.muted, "{g:?}");
    }

    // ---- endpoint (System mode) ----

    #[test]
    fn endpoint_gain_never_boosts_other_programs_with_the_games_slider() {
        // Review I2: the game at 10 % in the mixer, voice chat at 100 %, both playing.
        let game = [session(0.1)];
        let all = [session(0.1), session(1.0)];
        let g = endpoint_session(&all, &game);
        assert_eq!(g, SessionGain { gain: 1.0, muted: false }, "chat would be boosted +20 dB");
    }

    #[test]
    fn endpoint_gain_boosts_only_when_everything_playing_is_turned_down() {
        let idle_full = SessionVolume { volume: 1.0, muted: false, active: false };
        let all = [session(0.1), session(0.5), idle_full];
        let g = endpoint_session(&all, &[session(0.1)]);
        assert!(close(g.gain, 2.0, 1e-6) && !g.muted, "{g:?}");
        // Without a known game (whole desktop) the same rule holds.
        let g = endpoint_session(&all, &[]);
        assert!(close(g.gain, 2.0, 1e-6) && !g.muted, "{g:?}");
    }

    #[test]
    fn endpoint_chip_follows_the_games_sessions_only() {
        let game_muted = SessionVolume { volume: 1.0, muted: true, active: true };
        let other_muted = SessionVolume { volume: 1.0, muted: true, active: true };
        let g = endpoint_session(&[game_muted, session(1.0)], &[game_muted]);
        assert_eq!(g, SessionGain { gain: 1.0, muted: true });
        // Another program muted: not the game's chip.
        let g = endpoint_session(&[other_muted, session(0.5)], &[session(0.5)]);
        assert!(!g.muted && close(g.gain, 2.0, 1e-6), "{g:?}");
        // No game known: no chip.
        assert!(!endpoint_session(&[other_muted], &[]).muted);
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
    fn ramp_is_unity_only_at_a_steady_gain_of_one() {
        let mut ramp = Ramp::default();
        assert!(ramp.is_unity());
        ramp.set_target(2.0);
        assert!(!ramp.is_unity());
        ramp.apply(&mut constant(RAMP_FRAMES as usize, 0.1));
        assert!(!ramp.is_unity(), "steady at 2");
        ramp.set_target(1.0);
        assert!(!ramp.is_unity(), "on its way back");
        ramp.apply(&mut constant(RAMP_FRAMES as usize, 0.1));
        assert!(ramp.is_unity());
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
    fn downmix_5_1_keeps_the_balance_with_headroom() {
        let (n, mask) = C51;
        // Worst case per side: FL + 0.707·FC + 0.707·BL = 2.414 (+7.66 dB), scaled to 1.
        let headroom = to_db(1.0 + 2.0 * HALF_POWER);
        assert!(close(downmix_headroom_db(n, mask), headroom, 0.01));
        let fl = downmixed_db(n, mask, &[0]);
        assert!(close(fl[0], -headroom, 0.01) && fl[1] == f32::NEG_INFINITY, "{fl:?}");
        let fc = downmixed_db(n, mask, &[2]);
        assert!(close(fc[0], fl[0] - 3.01, 0.01) && close(fc[1], fl[0] - 3.01, 0.01), "{fc:?}");
        assert_eq!(downmixed_db(n, mask, &[3]), [f32::NEG_INFINITY; 2], "LFE dropped");
        let bl = downmixed_db(n, mask, &[4]);
        assert!(close(bl[0], fl[0] - 3.01, 0.01), "{bl:?}");
        // Research §2: Windows' mix-down gave −10.62 (front-left only) and −13.63 (centre
        // only). Even with the headroom Overworld's is about 3 dB louder.
        assert!(fl[0] - (-10.62) >= 2.5, "{fl:?}");
        assert!(fc[0] - (-13.63) >= 2.5, "{fc:?}");
    }

    #[test]
    fn downmix_7_1_keeps_the_balance_with_headroom() {
        let (n, mask) = C71;
        // Worst case per side: FL + 0.707·(FC + BL + SL) = 3.121 (+9.89 dB), scaled to 1.
        let headroom = to_db(1.0 + 3.0 * HALF_POWER);
        assert!(close(headroom, 9.89, 0.01));
        assert!(close(downmix_headroom_db(n, mask), headroom, 0.01));
        let fl = downmixed_db(n, mask, &[0]);
        assert!(close(fl[0], -headroom, 0.01), "{fl:?}");
        let fc = downmixed_db(n, mask, &[2]);
        assert!(close(fc[0], fl[0] - 3.01, 0.01) && close(fc[1], fl[0] - 3.01, 0.01), "{fc:?}");
        let sides = downmixed_db(n, mask, &[6, 7]);
        assert!(close(sides[0], fl[0] - 3.01, 0.01) && close(sides[1], fl[0] - 3.01, 0.01), "{sides:?}");
        assert_eq!(downmixed_db(n, mask, &[3]), [f32::NEG_INFINITY; 2], "LFE dropped");
        // Research §2: Windows gave −13.48 (front-left only) and −16.46 (centre only).
        assert!(fl[0] - (-13.48) >= 3.0, "{fl:?}");
        assert!(fc[0] - (-16.46) >= 3.0, "{fc:?}");
    }

    #[test]
    fn downmix_of_fully_correlated_content_in_every_channel_stays_within_full_scale() {
        // Review I1: a virtual-surround driver that copies a stereo game into every channel.
        // The unscaled matrix summed 7.1 to 3.121 (+9.89 dB) per side; scaled, the worst
        // case of every channel at full scale with the same sign is exactly 1.0 (0 dBFS).
        let layouts = [
            (2, 0x3),
            (3, 0x7),
            (4, 0x33),
            (5, 0x37),
            (6, 0x3F),
            (6, 0x60F),
            (8, 0x63F),
            (12, 0x2_D63F),
            (18, 0x3_FFFF),
        ];
        for (n, mask) in layouts {
            let gains = downmix_gains(n, mask);
            for sign in [1.0f32, -1.0] {
                let mut out = Vec::new();
                downmix(&vec![sign; n], &gains, &mut out);
                let peak = out[0].abs().max(out[1].abs());
                assert!(peak <= 1.0 + 1e-6, "{n} ch 0x{mask:x}: worst case {peak}");
            }
            let left: f32 = gains.iter().map(|[l, _]| l).sum();
            let right: f32 = gains.iter().map(|[_, r]| r).sum();
            assert!(close(left.max(right), 1.0, 1e-5), "{n} ch 0x{mask:x}: worst-case sum {left}/{right}");
        }
        // Stereo is unchanged: no headroom taken.
        assert_eq!(downmix_gains(2, 0x3), vec![[1.0, 0.0], [0.0, 1.0]]);
        assert_eq!(downmix_headroom_db(2, 0x3), 0.0);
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
        let s = 1.0 / (1.0 + 2.0 * HALF_POWER);
        let input = [1.0, 0.5, 0.0, 9.0, 0.0, 0.0, 0.2, 0.4, 0.0, 9.0, 0.0, 0.0, 1.0];
        let mut out = vec![7.0];
        downmix(&input, &gains, &mut out);
        let want = [7.0, s, 0.5 * s, 0.2 * s, 0.4 * s];
        assert!(out.len() == 5 && out.iter().zip(want).all(|(a, b)| close(*a, b, 1e-6)), "{out:?}");
    }

    // ---- channel meter (surround captures) ----

    /// `frames` frames of `channels` interleaved channels: a sine at `level(c)` per channel.
    fn channel_signal(channels: usize, frames: usize, level: impl Fn(usize) -> f32) -> Vec<f32> {
        let level = &level;
        (0..frames)
            .flat_map(|i| {
                let s = (i as f32 * 0.05).sin();
                (0..channels).map(move |c| s * level(c))
            })
            .collect()
    }

    #[test]
    fn channel_meter_reports_the_first_windows_then_rarely() {
        let mut meter = ChannelMeter::new(8);
        let window = channel_signal(8, METER_WINDOW_FRAMES, |_| 0.5);
        let mut reported = Vec::new();
        for w in 0..65 {
            // Fed in packets of 480 frames, as WASAPI delivers them.
            for packet in window.chunks(480 * 8) {
                if let Some(levels) = meter.feed(packet) {
                    reported.push((w, levels.window));
                }
            }
        }
        let windows: Vec<u32> = reported.iter().map(|(_, n)| *n).collect();
        assert_eq!(windows, [1, 2, 3, 4, 5, 30, 60], "the first 10 s, then once a minute");
        assert!(reported.iter().all(|(w, n)| *w + 1 == *n as usize));
    }

    #[test]
    fn channel_meter_measures_peak_and_rms_per_channel() {
        let mut meter = ChannelMeter::new(6);
        let input = channel_signal(6, METER_WINDOW_FRAMES, |c| [0.5, 0.25, 0.0, 0.0, 0.1, 0.1][c]);
        let levels = meter.feed(&input).expect("first window");
        assert!(close(levels.peak[0], 0.5, 1e-3) && close(levels.peak[1], 0.25, 1e-3), "{levels:?}");
        assert_eq!(levels.peak[2], 0.0);
        // A sine's RMS is 3 dB under its peak.
        assert!(close(to_db(levels.rms[0]), to_db(0.5) - 3.01, 0.05), "{levels:?}");
        assert!(levels.finite);
    }

    #[test]
    fn channel_assessment_notes_front_only_sound_without_blaming_the_capture() {
        // A stereo game on a 7.1 device (or Windows' stereo mix in the layout): noted, not
        // warned, and the note neither claims a cause nor a level it cannot know (N11).
        let mut meter = ChannelMeter::new(8);
        let levels = meter
            .feed(&channel_signal(8, METER_WINDOW_FRAMES, |c| if c < 2 { 0.3 } else { 0.0 }))
            .unwrap();
        assert_eq!(assess_channels(&levels), ChannelCheck::FrontOnly);
        let note = ChannelCheck::FRONT_ONLY_NOTE;
        assert!(note.contains("expected for a stereo game"), "{note}");
        assert!(!note.contains("quieter") && !note.contains("does not work"), "{note}");
        // A stereo capture has no "rest" to compare: fine.
        let mut meter = ChannelMeter::new(2);
        let stereo = meter.feed(&channel_signal(2, METER_WINDOW_FRAMES, |_| 0.3)).unwrap();
        assert_eq!(assess_channels(&stereo), ChannelCheck::Fine);
    }

    #[test]
    fn channel_assessment_accepts_real_surround_and_silence() {
        let mut meter = ChannelMeter::new(8);
        let surround = meter.feed(&channel_signal(8, METER_WINDOW_FRAMES, |c| 0.1 + c as f32 * 0.01)).unwrap();
        assert_eq!(assess_channels(&surround), ChannelCheck::Fine);
        let silence = meter.feed(&vec![0.0; METER_WINDOW_FRAMES * 8]).unwrap();
        assert_eq!(assess_channels(&silence), ChannelCheck::Fine, "nothing playing proves nothing");
    }

    #[test]
    fn channel_assessment_flags_implausible_data() {
        let mut meter = ChannelMeter::new(6);
        let mut input = channel_signal(6, METER_WINDOW_FRAMES, |_| 0.2);
        input[7] = f32::NAN;
        let levels = meter.feed(&input).unwrap();
        assert!(!levels.finite);
        assert!(matches!(assess_channels(&levels), ChannelCheck::Implausible(why) if why.contains("not plausible")));
        let mut meter = ChannelMeter::new(6);
        let loud = meter.feed(&channel_signal(6, METER_WINDOW_FRAMES, |_| 8.0)).unwrap();
        assert!(matches!(assess_channels(&loud), ChannelCheck::Implausible(why) if why.contains("not plausible")));
        let mut meter = ChannelMeter::new(6);
        let no_front = meter.feed(&channel_signal(6, METER_WINDOW_FRAMES, |c| if c < 2 { 0.0 } else { 0.2 })).unwrap();
        assert!(matches!(assess_channels(&no_front), ChannelCheck::Implausible(why) if why.contains("not plausible")));
    }

    #[test]
    fn the_channel_line_names_each_speaker() {
        let mut meter = ChannelMeter::new(6);
        let levels = meter.feed(&channel_signal(6, METER_WINDOW_FRAMES, |c| if c == 3 { 0.0 } else { 0.5 })).unwrap();
        let line = describe_channels("Game (pid 4)", 0x3F, &levels);
        for part in ["audio channels Game (pid 4)", "window 1 (2 s)", "FL peak -6.0 dBFS rms -9.0", "LFE silent", "BR peak"] {
            assert!(line.contains(part), "{part:?} missing from {line:?}");
        }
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
            layout: CaptureLayout { surround_mode: true, requested: 8, requested_mask: 0x63F, granted: 8 },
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
            "capture requested 8 ch (mask 0x63f), granted 8 ch: mixed down to stereo by Overworld (LFE dropped, 9.9 dB headroom)",
            "surround channel by channel on",
            "mixer compensation +6.0 dB",
        ] {
            assert!(line.contains(part), "{part:?} missing from {line:?}");
        }
        assert!(!line.contains("master compensation"), "{line}");
        assert!(!line.contains("MUTED"), "{line}");
    }

    #[test]
    fn the_log_line_states_the_stereo_request_by_default_and_a_refused_surround_request() {
        let mut i = info();
        i.layout = CaptureLayout { surround_mode: false, requested: 2, requested_mask: 0x3, granted: 2 };
        let line = describe("Game", false, &i);
        for part in [
            "output \"Headset\" 8 ch (mask 0x63f) 48000 Hz, spatial sound off",
            "capture requested stereo, granted stereo (Windows mixes the device's 8 channels down)",
            "surround channel by channel off",
        ] {
            assert!(line.contains(part), "{part:?} missing from {line:?}");
        }
        i.layout = CaptureLayout { surround_mode: true, requested: 8, requested_mask: 0x63F, granted: 2 };
        let line = describe("Game", false, &i);
        assert!(
            line.contains("capture requested 8 ch (mask 0x63f), granted stereo (the request failed; Windows mixes the device's 8 channels down)"),
            "{line}"
        );
    }

    #[test]
    fn limiter_reports_whether_it_is_reducing() {
        let mut limiter = Limiter::default();
        assert!(!limiter.active());
        limiter.process(&mut [2.0, 0.0]);
        assert!(limiter.active());
        limiter.process(&mut vec![0.0; 2 * 2 * 48_000]);
        assert!(!limiter.active(), "back at 1 after the release");
    }

    #[test]
    fn release_only_fades_back_to_unity_without_new_limiting() {
        let mut limiter = Limiter::default();
        limiter.process(&mut [2.0, 0.0]);
        let start = limiter.gain;
        // Sustained 0.99 (above the ceiling) would hold `process` down; `release_only`
        // lets go, so the plain mix returns.
        let mut out = vec![0.99; 2 * 48_000];
        limiter.release_only(&mut out);
        assert!(close(out[0], 0.99 * start, 0.01), "{}", out[0]);
        assert!(out.windows(2).all(|w| w[1] >= w[0] - 1e-7), "only rises");
        assert!(!limiter.active());
        assert_eq!(*out.last().unwrap(), 0.99);
    }

    #[test]
    fn the_log_line_of_an_endpoint_shows_the_master_compensation_and_a_mute() {
        let mut i = info();
        i.layout = CaptureLayout { surround_mode: false, requested: 2, requested_mask: 0x3, granted: 2 };
        i.master_gain = master_gain(-10.5, false);
        i.muted = true;
        i.sessions.clear();
        i.device.as_mut().unwrap().spatial = None;
        let line = describe("System sound", true, &i);
        for part in [
            "(endpoint loopback)",
            "spatial sound unknown",
            "sessions [none]",
            "granted stereo",
            "master compensation +10.5 dB",
            "MUTED in the Windows volume mixer",
        ] {
            assert!(line.contains(part), "{part:?} missing from {line:?}");
        }
    }
}
