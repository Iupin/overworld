//! Windows reads for recording at full level: the output device's format and spatial
//! sound, its master volume, and the volume mixer sessions. All of it is read only;
//! nothing here changes a Windows setting. The arithmetic is in `level.rs`.
//!
//! A loopback source's volumes are followed on a level thread of its own ([`spawn`]),
//! never on its real-time capture thread: every [`POLL`] the thread reads the volumes and
//! publishes the gain the capture should ramp to through a [`GainLink`] (an atomic), so a
//! change is followed at most ~250 ms late; every [`REFRESH`] it re-lists the output
//! devices, the default device and the captured tree's processes. A read that fails leaves
//! the gain where it was (1 until the first reading) and is logged; it never holds up the
//! capture.
//!
//! - Process loopback ([`Target::Tree`]): the sessions of the captured tree, on every
//!   output device (process loopback captures the tree wherever it plays).
//! - Endpoint loopback ([`Target::Endpoint`]): every session on the default output device
//!   (see [`level::endpoint_session`]: only when everything playing is turned down is the
//!   slider undone) and the master volume.

use std::collections::HashSet;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume,
    ISpatialAudioClient, ENDPOINT_HARDWARE_SUPPORT_VOLUME,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use super::level::{
    self, master_gain, session_gain, CaptureLayout, DeviceInfo, LevelInfo, MasterInfo,
    SessionVolume,
};

/// How often the volumes are read.
pub const POLL: Duration = Duration::from_millis(250);
/// How often devices, the default device and the tree's processes are listed again.
pub const REFRESH: Duration = Duration::from_secs(2);
/// A read that keeps failing is logged again at most this often.
const FAILURE_LOG_INTERVAL: Duration = Duration::from_secs(60);
/// The level thread checks its stop flag at least this often.
const STOP_CHECK: Duration = Duration::from_millis(50);

/// The default output device (console role), if there is one.
pub fn default_render() -> Option<wasapi::Device> {
    wasapi::DeviceEnumerator::new().ok()?.get_default_device(wasapi::Direction::Render).ok()
}

/// `device`'s name, shared-mode mix format and whether spatial sound is on for it.
pub fn device_info(device: &wasapi::Device) -> Option<DeviceInfo> {
    let format = device.get_iaudioclient().ok()?.get_mixformat().ok()?;
    // SAFETY: plain COM activation and a getter on the activated interface.
    let spatial = unsafe {
        device
            .as_immdevice()
            .Activate::<ISpatialAudioClient>(CLSCTX_ALL, None)
            .and_then(|client| client.GetMaxDynamicObjectCount())
            .ok()
            .map(|objects| objects > 0)
    };
    Some(DeviceInfo {
        name: device.get_friendlyname().unwrap_or_default(),
        channels: format.get_nchannels(),
        rate: format.get_samplespersec(),
        mask: format.get_dwchannelmask(),
        spatial,
    })
}

/// The master volume control of one output device.
struct MasterVolume {
    control: IAudioEndpointVolume,
}

impl MasterVolume {
    fn open(device: &wasapi::Device) -> Option<MasterVolume> {
        // SAFETY: plain COM activation.
        let control: IAudioEndpointVolume =
            unsafe { device.as_immdevice().Activate(CLSCTX_ALL, None) }.ok()?;
        Some(MasterVolume { control })
    }

    fn read(&self) -> Option<MasterInfo> {
        // SAFETY: getters on a live interface.
        unsafe {
            Some(MasterInfo {
                db: self.control.GetMasterVolumeLevel().ok()?,
                scalar: self.control.GetMasterVolumeLevelScalar().ok()?,
                muted: self.control.GetMute().map(|m| m.as_bool()).unwrap_or(false),
                hardware: self
                    .control
                    .QueryHardwareSupport()
                    .is_ok_and(|support| support & ENDPOINT_HARDWARE_SUPPORT_VOLUME != 0),
            })
        }
    }
}

fn session_manager(device: &wasapi::Device) -> Option<IAudioSessionManager2> {
    // SAFETY: plain COM activation.
    unsafe { device.as_immdevice().Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }.ok()
}

/// Session managers of output devices, by device id.
#[derive(Default)]
struct SessionWatch {
    managers: Vec<(String, IAudioSessionManager2)>,
}

impl SessionWatch {
    /// Keeps the managers of every active output device still there and opens those of
    /// new ones.
    fn refresh_all(&mut self) {
        let Ok(enumerator) = wasapi::DeviceEnumerator::new() else { return };
        let Ok(collection) = enumerator.get_device_collection(wasapi::Direction::Render) else {
            return;
        };
        let count = collection.get_nbr_devices().unwrap_or(0);
        let mut managers = Vec::new();
        for index in 0..count {
            let Ok(device) = collection.get_device_at_index(index) else { continue };
            let Ok(id) = device.get_id() else { continue };
            if let Some(at) = self.managers.iter().position(|(known, _)| *known == id) {
                managers.push(self.managers.swap_remove(at));
            } else if let Some(manager) = session_manager(&device) {
                managers.push((id, manager));
            }
        }
        self.managers = managers;
    }

    /// Watches `device` only (the endpoint loopback's default device).
    fn watch_only(&mut self, id: &str, device: &wasapi::Device) {
        if self.managers.len() == 1 && self.managers[0].0 == id {
            return;
        }
        self.managers = session_manager(device).map(|m| (id.to_string(), m)).into_iter().collect();
    }

    /// Every session on the watched devices, with its process id (see [`merge_devices`]).
    fn read(&self) -> Result<Vec<(u32, SessionVolume)>, String> {
        merge_devices(self.managers.iter().map(|(_, manager)| Self::read_device(manager)))
    }

    /// The sessions of one device; `Err` when they cannot be listed.
    fn read_device(manager: &IAudioSessionManager2) -> Result<Vec<(u32, SessionVolume)>, String> {
        let mut found = Vec::new();
        // SAFETY: getters on live interfaces; each session is used only in this loop.
        unsafe {
            let sessions = manager
                .GetSessionEnumerator()
                .map_err(|e| format!("listing the volume mixer sessions failed: {e}"))?;
            for index in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(control) = sessions.GetSession(index) else { continue };
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
                let Ok(pid) = control2.GetProcessId() else { continue };
                let Ok(volume) = control.cast::<ISimpleAudioVolume>() else { continue };
                let Ok(level) = volume.GetMasterVolume() else { continue };
                found.push((
                    pid,
                    SessionVolume {
                        volume: level,
                        muted: volume.GetMute().map(|m| m.as_bool()).unwrap_or(false),
                        active: control.GetState().is_ok_and(|s| s == AudioSessionStateActive),
                    },
                ));
            }
        }
        Ok(found)
    }
}

/// The sessions of every watched device: a device whose sessions cannot be listed is skipped
/// (N2: one device that keeps failing must not freeze the gain of a process tree, whose
/// sessions are read on every device); `Err` only when every device failed. No device: none.
pub fn merge_devices<T>(devices: impl Iterator<Item = Result<Vec<T>, String>>) -> Result<Vec<T>, String> {
    let mut found = Vec::new();
    let mut failed = None;
    let mut read_any = false;
    for device in devices {
        match device {
            Ok(sessions) => {
                read_any = true;
                found.extend(sessions);
            }
            Err(e) => failed = Some(e),
        }
    }
    match failed {
        Some(e) if !read_any => Err(e),
        _ => Ok(found),
    }
}

/// What a loopback source captures, for its volumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A process tree (process loopback): its sessions' volumes are undone.
    Tree(u32),
    /// The default output device (endpoint loopback): the master volume is undone, and the
    /// volume mixer sliders when everything playing on it is turned down. `game` (0 when
    /// none is known) names the tree whose mute shows the chip.
    Endpoint { game: u32 },
}

/// What one poll read: `Err` / `None` where a read failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// Every session on the watched devices, with its process id.
    pub sessions: Result<Vec<(u32, SessionVolume)>, String>,
    /// The default output device's master volume.
    pub master: Option<MasterInfo>,
}

/// The levels after a poll: `previous` updated with what `reading` could read. A failed
/// read keeps the previous sessions and gains.
pub fn next_levels(
    target: Target,
    tree: &HashSet<u32>,
    reading: &Reading,
    previous: &LevelInfo,
) -> LevelInfo {
    let mut info = previous.clone();
    if let Ok(sessions) = &reading.sessions {
        let of_tree: Vec<SessionVolume> =
            sessions.iter().filter(|(pid, _)| tree.contains(pid)).map(|(_, s)| *s).collect();
        let gain = match target {
            Target::Tree(_) => {
                let gain = session_gain(&of_tree);
                info.sessions = of_tree;
                gain
            }
            Target::Endpoint { .. } => {
                let all: Vec<SessionVolume> = sessions.iter().map(|(_, s)| *s).collect();
                let gain = level::endpoint_session(&all, &of_tree);
                info.sessions = all;
                gain
            }
        };
        info.session_gain = gain.gain;
        info.muted = gain.muted;
    }
    if let Some(master) = reading.master {
        info.master = Some(master);
        if matches!(target, Target::Endpoint { .. }) {
            info.master_gain = master_gain(master.db, master.hardware);
        }
    }
    info
}

/// Why a poll's reading is incomplete (its gains were kept), if it is.
fn reading_error(target: Target, reading: &Reading) -> Option<String> {
    if let Err(err) = &reading.sessions {
        return Some(err.clone());
    }
    (matches!(target, Target::Endpoint { .. }) && reading.master.is_none())
        .then(|| "the master volume could not be read".to_string())
}

/// Reads a loopback source's volumes and works out its gain. Lives on the level thread.
pub struct Tracker {
    target: Target,
    sessions: SessionWatch,
    tree: HashSet<u32>,
    master: Option<MasterVolume>,
    /// The default output device the master volume (and an endpoint's sessions) belong to.
    default_id: Option<String>,
    next_refresh: Instant,
    info: LevelInfo,
}

impl Tracker {
    /// `device` is the output device as found at the start, `layout` how the capture was
    /// opened.
    pub fn new(target: Target, device: Option<DeviceInfo>, layout: CaptureLayout) -> Tracker {
        Tracker {
            target,
            sessions: SessionWatch::default(),
            tree: HashSet::new(),
            master: None,
            default_id: None,
            next_refresh: Instant::now(),
            info: LevelInfo {
                device,
                master: None,
                sessions: Vec::new(),
                layout,
                session_gain: 1.0,
                master_gain: 1.0,
                muted: false,
            },
        }
    }

    /// Reads the volumes (re-listing devices and processes when due) and returns the gain
    /// to ramp to (session compensation times, for an endpoint, master compensation), with
    /// why the reading was incomplete, if it was (the gains it could not read are kept).
    pub fn poll(&mut self, now: Instant) -> (f32, Option<String>) {
        if now >= self.next_refresh {
            self.next_refresh = now + REFRESH;
            self.refresh();
        }
        let reading = Reading {
            sessions: self.sessions.read(),
            master: self.master.as_ref().and_then(MasterVolume::read),
        };
        self.info = next_levels(self.target, &self.tree, &reading, &self.info);
        (self.info.session_gain * self.info.master_gain, reading_error(self.target, &reading))
    }

    /// The levels as of the last poll.
    pub fn info(&self) -> &LevelInfo {
        &self.info
    }

    fn refresh(&mut self) {
        let root = match self.target {
            Target::Tree(pid) => pid,
            Target::Endpoint { game } => game,
        };
        self.tree = if root == 0 {
            HashSet::new()
        } else {
            crate::platform::process_tree(root).into_iter().collect()
        };
        let default = default_render();
        let default_id = default.as_ref().and_then(|d| d.get_id().ok());
        if let (Some(device), Some(id)) = (&default, &default_id) {
            if self.default_id.as_ref() != Some(id) {
                self.master = MasterVolume::open(device);
            }
            if let Target::Endpoint { .. } = self.target {
                // The endpoint loopback follows the default device: so do its sessions.
                self.sessions.watch_only(id, device);
            }
        }
        self.default_id = default_id;
        if let Target::Tree(_) = self.target {
            if !self.tree.is_empty() {
                self.sessions.refresh_all();
            }
        }
    }
}

/// The gain a level thread publishes for its capture thread, and the flag that stops it.
#[derive(Debug)]
pub struct GainLink {
    /// f32 bits; NaN until the first reading.
    gain: AtomicU32,
    stop: AtomicBool,
}

impl GainLink {
    pub fn new() -> Arc<GainLink> {
        Arc::new(GainLink { gain: AtomicU32::new(f32::NAN.to_bits()), stop: AtomicBool::new(false) })
    }

    /// The gain to ramp to; `None` until the level thread has read the volumes once.
    pub fn gain(&self) -> Option<f32> {
        let gain = f32::from_bits(self.gain.load(Ordering::Relaxed));
        (!gain.is_nan()).then_some(gain)
    }

    pub fn set_gain(&self, gain: f32) {
        if gain.is_finite() {
            self.gain.store(gain.to_bits(), Ordering::Relaxed);
        }
    }

    /// Ends the level thread at its next check.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// Starts the level thread of a loopback source: it follows `target`'s volumes, stores the
/// gain in `link` and hands the levels to `publish`, until `link` is stopped. `device`
/// is read on the thread when `None`. Returns false if the thread could not be started
/// (the capture then stays at gain 1, as when nothing can be read).
pub fn spawn(
    target: Target,
    device: Option<DeviceInfo>,
    layout: CaptureLayout,
    link: Arc<GainLink>,
    publish: impl Fn(&LevelInfo) + Send + 'static,
) -> bool {
    std::thread::Builder::new()
        .name("overworld-audio-levels".into())
        .spawn(move || {
            if let Err(err) = wasapi::initialize_mta().ok() {
                crate::applog::warn(&format!(
                    "audio: the volume reader for {target:?} could not start ({err}); recording at the volume Windows delivers"
                ));
                return;
            }
            let run = std::panic::catch_unwind(AssertUnwindSafe(|| {
                follow(target, device, layout, &link, &publish)
            }));
            if run.is_err() {
                crate::applog::warn(&format!(
                    "audio: the volume reader for {target:?} stopped unexpectedly; the gain stays at its last value"
                ));
            }
            // SAFETY: balances the initialisation above; every COM object of `follow` is
            // dropped.
            unsafe { wasapi::deinitialize() };
        })
        .is_ok()
}

fn follow(
    target: Target,
    device: Option<DeviceInfo>,
    layout: CaptureLayout,
    link: &GainLink,
    publish: &dyn Fn(&LevelInfo),
) {
    let device = device.or_else(|| default_render().and_then(|d| device_info(&d)));
    let mut tracker = Tracker::new(target, device, layout);
    let mut logged_failure: Option<Instant> = None;
    while !link.stopped() {
        let polled = Instant::now();
        let (gain, error) = tracker.poll(polled);
        link.set_gain(gain);
        publish(tracker.info());
        match error {
            Some(err) => {
                if logged_failure.is_none_or(|at| polled.duration_since(at) >= FAILURE_LOG_INTERVAL) {
                    crate::applog::warn(&format!(
                        "audio: reading the volumes for {target:?} failed ({err}); the gain stays at {:+.1} dB",
                        level::to_db(gain)
                    ));
                    logged_failure = Some(polled);
                }
            }
            None if logged_failure.take().is_some() => {
                crate::applog::info(&format!("audio: reading the volumes for {target:?} works again"));
            }
            None => {}
        }
        while !link.stopped() && polled.elapsed() < POLL {
            std::thread::sleep(STOP_CHECK.min(POLL.saturating_sub(polled.elapsed())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(volume: f32, active: bool) -> SessionVolume {
        SessionVolume { volume, muted: false, active }
    }

    #[test]
    fn a_device_whose_sessions_cannot_be_listed_is_skipped_unless_all_fail() {
        let ok = |v: Vec<u32>| Ok::<_, String>(v);
        let bad = || Err::<Vec<u32>, _>("listing failed".to_string());
        assert_eq!(merge_devices([ok(vec![1, 2]), bad(), ok(vec![3])].into_iter()), Ok(vec![1, 2, 3]));
        assert_eq!(merge_devices([bad(), ok(vec![])].into_iter()), Ok(vec![]));
        assert_eq!(merge_devices([bad(), bad()].into_iter()), Err("listing failed".to_string()));
        assert_eq!(merge_devices(std::iter::empty::<Result<Vec<u32>, String>>()), Ok(vec![]));
    }

    fn start() -> LevelInfo {
        Tracker::new(
            Target::Tree(1),
            None,
            CaptureLayout { surround_mode: false, requested: 2, requested_mask: 0x3, granted: 2 },
        )
        .info()
        .clone()
    }

    fn master(db: f32) -> MasterInfo {
        MasterInfo { db, scalar: 0.5, muted: false, hardware: false }
    }

    #[test]
    fn a_tree_counts_only_its_own_sessions() {
        let tree = HashSet::from([10, 11]);
        let reading = Reading {
            sessions: Ok(vec![(10, s(0.5, true)), (11, s(0.25, true)), (99, s(1.0, true))]),
            master: Some(master(-10.0)),
        };
        let info = next_levels(Target::Tree(10), &tree, &reading, &start());
        assert_eq!(info.session_gain, 2.0);
        assert_eq!(info.sessions.len(), 2);
        assert_eq!(info.master_gain, 1.0, "process loopback ignores the master volume");
        assert_eq!(info.master, Some(master(-10.0)), "shown in the log all the same");
    }

    #[test]
    fn an_endpoint_counts_every_session_on_it_and_the_master_volume() {
        // Review I2: the game (10) at 10 %, another program (99) at 100 %: no boost.
        let tree = HashSet::from([10]);
        let reading = Reading {
            sessions: Ok(vec![(10, s(0.1, true)), (99, s(1.0, true))]),
            master: Some(master(-20.0)),
        };
        let target = Target::Endpoint { game: 10 };
        let info = next_levels(target, &tree, &reading, &start());
        assert_eq!(info.session_gain, 1.0);
        assert!((info.master_gain - 10.0).abs() < 1e-4, "{}", info.master_gain);
        // The other program stops: now everything playing is turned down.
        let reading = Reading {
            sessions: Ok(vec![(10, s(0.1, true)), (99, s(1.0, false))]),
            master: Some(master(0.0)),
        };
        let info = next_levels(target, &tree, &reading, &info);
        assert!((info.session_gain - 10.0).abs() < 1e-4, "{}", info.session_gain);
    }

    #[test]
    fn a_failed_read_keeps_the_last_gains() {
        let tree = HashSet::from([10]);
        let target = Target::Endpoint { game: 10 };
        let good = Reading { sessions: Ok(vec![(10, s(0.5, true))]), master: Some(master(-6.0)) };
        let before = next_levels(target, &tree, &good, &start());
        assert_eq!(before.session_gain, 2.0);
        let failed = Reading { sessions: Err("busy".into()), master: None };
        let after = next_levels(target, &tree, &failed, &before);
        assert_eq!(after, before);
        assert!(reading_error(target, &failed).is_some());
        assert_eq!(reading_error(target, &good), None);
        // Neutral at the start.
        let first = next_levels(target, &tree, &failed, &start());
        assert_eq!((first.session_gain, first.master_gain), (1.0, 1.0));
    }

    #[test]
    fn a_process_tree_does_not_need_the_master_volume() {
        let reading = Reading { sessions: Ok(Vec::new()), master: None };
        assert_eq!(reading_error(Target::Tree(1), &reading), None);
    }

    #[test]
    fn the_gain_link_is_empty_until_the_first_reading() {
        let link = GainLink::new();
        assert_eq!(link.gain(), None);
        link.set_gain(2.0);
        assert_eq!(link.gain(), Some(2.0));
        link.set_gain(f32::NAN);
        assert_eq!(link.gain(), Some(2.0), "a bad value is ignored");
        assert!(!link.stopped());
        link.stop();
        assert!(link.stopped());
    }
}
