//! Windows reads for recording at full level: the output device's format and spatial
//! sound, its master volume, and the volume mixer sessions of a process tree. All of it is
//! read only; nothing here changes a Windows setting. The arithmetic is in `level.rs`.
//!
//! A [`Tracker`] runs on a loopback source's capture thread (COM is initialised there):
//! every [`POLL`] it reads the volumes and returns the gain the source should ramp to, so
//! a change is followed at most ~250 ms late; every [`REFRESH`] it re-lists the output
//! devices, the default device and the captured tree's processes.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume,
    ISpatialAudioClient, ENDPOINT_HARDWARE_SUPPORT_VOLUME,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use super::level::{
    master_gain, session_gain, DeviceInfo, LevelInfo, MasterInfo, SessionVolume,
};

/// How often the volumes are read.
pub const POLL: Duration = Duration::from_millis(250);
/// How often devices, the default device and the tree's processes are listed again.
pub const REFRESH: Duration = Duration::from_secs(2);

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
    id: String,
    control: IAudioEndpointVolume,
}

impl MasterVolume {
    fn open(device: &wasapi::Device) -> Option<MasterVolume> {
        // SAFETY: plain COM activation.
        let control: IAudioEndpointVolume =
            unsafe { device.as_immdevice().Activate(CLSCTX_ALL, None) }.ok()?;
        Some(MasterVolume { id: device.get_id().ok()?, control })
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

/// The session managers of every active output device: a process's sound can play on any
/// of them, and process loopback captures it wherever it plays.
#[derive(Default)]
struct SessionWatch {
    managers: Vec<(String, IAudioSessionManager2)>,
}

impl SessionWatch {
    /// Keeps the managers of devices still active and opens those of new ones.
    fn refresh(&mut self) {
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
                continue;
            }
            // SAFETY: plain COM activation.
            if let Ok(manager) = unsafe {
                device.as_immdevice().Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
            } {
                managers.push((id, manager));
            }
        }
        self.managers = managers;
    }

    /// The volume mixer sessions of the processes in `pids`, on every device.
    fn read(&self, pids: &HashSet<u32>) -> Vec<SessionVolume> {
        let mut found = Vec::new();
        if pids.is_empty() {
            return found;
        }
        for (_, manager) in &self.managers {
            // SAFETY: getters on live interfaces; each session is used only in this loop.
            unsafe {
                let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
                for index in 0..sessions.GetCount().unwrap_or(0) {
                    let Ok(control) = sessions.GetSession(index) else { continue };
                    let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
                    let Ok(pid) = control2.GetProcessId() else { continue };
                    if !pids.contains(&pid) {
                        continue;
                    }
                    let Ok(volume) = control.cast::<ISimpleAudioVolume>() else { continue };
                    let Ok(level) = volume.GetMasterVolume() else { continue };
                    found.push(SessionVolume {
                        volume: level,
                        muted: volume.GetMute().map(|m| m.as_bool()).unwrap_or(false),
                        active: control.GetState().is_ok_and(|s| s == AudioSessionStateActive),
                    });
                }
            }
        }
        found
    }
}

/// What a loopback source captures, for its volumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A process tree (process loopback): its sessions' volumes are undone.
    Tree(u32),
    /// The default output device (endpoint loopback): the master volume is undone, and the
    /// game's sessions' volumes when the game is known (`game` non-zero).
    Endpoint { game: u32 },
}

/// Reads a loopback source's volumes and works out its gain. Lives on the capture thread.
pub struct Tracker {
    target: Target,
    sessions: SessionWatch,
    tree: HashSet<u32>,
    master: Option<MasterVolume>,
    next_poll: Instant,
    next_refresh: Instant,
    info: LevelInfo,
}

impl Tracker {
    /// `device` is the output device as found at the start, `capture_channels` the
    /// channel count the capture was opened with.
    pub fn new(target: Target, device: Option<DeviceInfo>, capture_channels: u16) -> Tracker {
        let now = Instant::now();
        Tracker {
            target,
            sessions: SessionWatch::default(),
            tree: HashSet::new(),
            master: None,
            next_poll: now,
            next_refresh: now,
            info: LevelInfo {
                device,
                master: None,
                sessions: Vec::new(),
                capture_channels,
                session_gain: 1.0,
                master_gain: 1.0,
                muted: false,
            },
        }
    }

    /// When a poll is due: reads the volumes and returns the gain to ramp to (session
    /// compensation times, for an endpoint, master compensation). `None` between polls.
    pub fn poll(&mut self, now: Instant) -> Option<f32> {
        if now < self.next_poll {
            return None;
        }
        self.next_poll = now + POLL;
        if now >= self.next_refresh {
            self.next_refresh = now + REFRESH;
            self.refresh();
        }
        let sessions = self.sessions.read(&self.tree);
        let session = session_gain(&sessions);
        let master = self.master.as_ref().and_then(MasterVolume::read);
        let master_gain = match (self.target, master) {
            (Target::Endpoint { .. }, Some(m)) => master_gain(m.db, m.hardware),
            _ => 1.0,
        };
        self.info.sessions = sessions;
        self.info.master = master;
        self.info.session_gain = session.gain;
        self.info.master_gain = master_gain;
        self.info.muted = session.muted;
        Some(session.gain * master_gain)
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
        if !self.tree.is_empty() {
            self.sessions.refresh();
        }
        // The endpoint loopback follows the default device: so does its master volume.
        if let Some(device) = default_render() {
            let id = device.get_id().ok();
            if self.master.as_ref().map(|m| Some(&m.id)) != Some(id.as_ref()) {
                self.master = MasterVolume::open(&device);
            }
        }
    }
}
