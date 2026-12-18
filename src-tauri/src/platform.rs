//! Windows version detection (CaptureMode/AudioMode), foreground window and window size.

// ---- window and process enumeration (detect) ----
//
// Query-only: processes and windows are enumerated, and processes are opened solely with
// PROCESS_QUERY_LIMITED_INFORMATION to read their exe path.

use crate::detect::matcher::{ProcInfo, WindowInfo};

/// Every running process whose exe path can be read, sorted by pid, each with its largest
/// visible, unowned, non-tool top-level window with a non-empty client area (`None` if it
/// has none). An uncloaked window is preferred over a cloaked one; cloaked windows are
/// reported with `cloaked: true`.
pub fn list_processes_with_windows() -> Vec<ProcInfo> {
    use std::collections::BTreeMap;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

    let mut found: Vec<FoundWindow> = Vec::new();
    // SAFETY: the callback only runs during this call and casts `lparam` back to `found`,
    // which outlives it.
    let _ = unsafe {
        EnumWindows(Some(collect_window), LPARAM(&mut found as *mut Vec<FoundWindow> as isize))
    };

    let rank = |w: &FoundWindow| (!w.cloaked, u64::from(w.width) * u64::from(w.height));
    let mut best: BTreeMap<u32, FoundWindow> = BTreeMap::new();
    for window in found {
        match best.get(&window.pid) {
            Some(current) if rank(current) >= rank(&window) => {}
            _ => {
                best.insert(window.pid, window);
            }
        }
    }

    let mut monitors: Vec<isize> = best.values().map(|w| w.monitor).collect();
    monitors.sort_unstable();
    monitors.dedup();
    let indices = monitor_indices(&monitors);

    let mut path_buffer = vec![0u16; 32_768];
    let mut pids = all_pids();
    pids.sort_unstable();
    pids.dedup();
    pids.into_iter()
        .filter_map(|pid| {
            let exe = process_exe(pid, &mut path_buffer)?;
            let window = best.remove(&pid).map(|w| WindowInfo {
                hwnd: w.hwnd,
                width: w.width,
                height: w.height,
                monitor_index: indices
                    .iter()
                    .find(|(monitor, _)| *monitor == w.monitor)
                    .map_or(0, |(_, index)| *index),
                cloaked: w.cloaked,
            });
            Some(ProcInfo { pid, exe, window })
        })
        .collect()
}

/// Whether `hwnd` is (still) a window (for the log of a capture that ended).
pub fn window_exists(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    // SAFETY: a plain query; any value is allowed.
    unsafe { IsWindow(Some(HWND(hwnd as *mut _))).as_bool() }
}

/// Whether the process `pid` is running (query-only; for the log of a capture that ended).
pub fn process_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: a query-only handle, closed before returning.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(process, &mut code).is_ok();
        let _ = CloseHandle(process);
        ok && code == STILL_ACTIVE.0 as u32
    }
}

/// The process owning the foreground window, if there is one.
pub fn foreground_pid() -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    // SAFETY: plain queries; a null or stale window yields pid 0.
    let pid = unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid
    };
    (pid != 0).then_some(pid)
}

struct FoundWindow {
    pid: u32,
    hwnd: isize,
    width: u32,
    height: u32,
    /// `HMONITOR` of the monitor nearest the window.
    monitor: isize,
    /// Hidden by DWM (suspended store app, other virtual desktop).
    cloaked: bool,
}

unsafe extern "system" fn collect_window(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    // SAFETY: `lparam` is the `&mut Vec<FoundWindow>` passed by `list_processes_with_windows`.
    let found = unsafe { &mut *(lparam.0 as *mut Vec<FoundWindow>) };
    if let Some(window) = describe_window(hwnd) {
        found.push(window);
    }
    windows::core::BOOL::from(true)
}

/// A window worth capturing (possibly cloaked), or `None` for hidden, owned, tool and empty
/// windows.
/// A minimised window reports its restored client size, so minimising is not a resize.
fn describe_window(hwnd: windows::Win32::Foundation::HWND) -> Option<FoundWindow> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, GetClientRect, GetWindow, GetWindowLongW, GetWindowPlacement,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
        WINDOWPLACEMENT, WINDOW_EX_STYLE, WINDOW_STYLE, WS_EX_TOOLWINDOW,
    };

    // SAFETY: read-only window queries on a handle from EnumWindows; a window that has
    // since been destroyed makes them fail, which is handled.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindow(hwnd, GW_OWNER).is_ok() {
            return None;
        }
        let mut cloaked = 0u32;
        let cloaked_query = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let cloaked = cloaked_query.is_ok() && cloaked != 0;
        let ex_style = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        if ex_style.contains(WS_EX_TOOLWINDOW) {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }

        let (width, height) = if IsIconic(hwnd).as_bool() {
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            GetWindowPlacement(hwnd, &mut placement).ok()?;
            let mut frame = RECT::default();
            let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
            AdjustWindowRectEx(&mut frame, style, false, ex_style).ok()?;
            let normal = placement.rcNormalPosition;
            (
                (normal.right - normal.left) - (frame.right - frame.left),
                (normal.bottom - normal.top) - (frame.bottom - frame.top),
            )
        } else {
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client).ok()?;
            (client.right - client.left, client.bottom - client.top)
        };
        let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
            return None;
        };
        if width == 0 || height == 0 {
            return None;
        }

        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST).0 as isize;
        Some(FoundWindow { pid, hwnd: hwnd.0 as isize, width, height, monitor, cloaked })
    }
}

/// The longest a [`MonitorIndexCache`] is used before DXGI outputs are enumerated again, so
/// that removed or re-ordered displays are picked up.
const MONITOR_CACHE_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(30);

/// DXGI output indices by `HMONITOR`, as of the last enumeration.
#[derive(Debug, Default)]
struct MonitorIndexCache {
    indices: Vec<(isize, u32)>,
    /// When `indices` was enumerated; `None` before the first enumeration.
    built_at: Option<std::time::Instant>,
}

/// Whether to enumerate DXGI outputs again: the cache was never built
/// (`since_last_rebuild` is `None`), is older than [`MONITOR_CACHE_MAX_AGE`], or has no
/// index for a monitor handle in `seen` (a new monitor, or one without a DXGI output at
/// the last enumeration).
fn needs_monitor_rebuild(
    indices: &[(isize, u32)],
    seen: &[isize],
    since_last_rebuild: Option<std::time::Duration>,
) -> bool {
    since_last_rebuild.is_none_or(|elapsed| elapsed > MONITOR_CACHE_MAX_AGE)
        || seen.iter().any(|monitor| !indices.iter().any(|(known, _)| known == monitor))
}

static MONITOR_INDEX_CACHE: std::sync::Mutex<Option<MonitorIndexCache>> =
    std::sync::Mutex::new(None);

/// `(HMONITOR, output index)` pairs covering `seen` where DXGI knows the monitor,
/// enumerating DXGI outputs only when [`needs_monitor_rebuild`] says so.
fn monitor_indices(seen: &[isize]) -> Vec<(isize, u32)> {
    let mut cache = MONITOR_INDEX_CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = cache.get_or_insert_with(MonitorIndexCache::default);
    let since_last_rebuild = cache.built_at.map(|built_at| built_at.elapsed());
    if needs_monitor_rebuild(&cache.indices, seen, since_last_rebuild) {
        *cache = MonitorIndexCache {
            indices: dxgi_output_indices(),
            built_at: Some(std::time::Instant::now()),
        };
    }
    cache.indices.clone()
}

/// Ids of all running processes.
fn all_pids() -> Vec<u32> {
    use windows::Win32::System::ProcessStatus::EnumProcesses;

    let mut pids = vec![0u32; 1024];
    loop {
        let capacity = u32::try_from(pids.len() * std::mem::size_of::<u32>()).unwrap_or(u32::MAX);
        let mut needed = 0u32;
        // SAFETY: `pids` holds `capacity` bytes; `needed` receives the bytes written.
        if unsafe { EnumProcesses(pids.as_mut_ptr(), capacity, &mut needed) }.is_err() {
            return Vec::new();
        }
        // A full buffer may mean there were more processes: grow and ask again.
        if needed < capacity || pids.len() >= 1 << 20 {
            pids.truncate(needed as usize / std::mem::size_of::<u32>());
            return pids;
        }
        pids.resize(pids.len() * 2, 0);
    }
}

/// `(HMONITOR, output index on its adapter)` for every DXGI output: the index `ddagrab`
/// takes as `output_idx`.
fn dxgi_output_indices() -> Vec<(isize, u32)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    let mut outputs = Vec::new();
    // SAFETY: DXGI enumeration; each call's failure ends that level of the loop.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return outputs;
        };
        let mut adapter_index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            let mut output_index = 0;
            while let Ok(output) = adapter.EnumOutputs(output_index) {
                if let Ok(desc) = output.GetDesc() {
                    outputs.push((desc.Monitor.0 as isize, output_index));
                }
                output_index += 1;
            }
            adapter_index += 1;
        }
    }
    outputs
}

/// Full Win32 path of the process's exe, opened with query-only rights.
fn process_exe(pid: u32, buffer: &mut [u16]) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: the handle is closed before returning; `len` holds the buffer's length in
    // UTF-16 units on input and the path's length on success.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let queried = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        queried.ok()?;
        let path = buffer.get(..len as usize)?;
        Some(std::ffi::OsString::from_wide(path).into())
    }
}

#[cfg(test)]
mod detect_enumeration_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    #[ignore = "prints this machine's windowed processes; run manually with --nocapture"]
    fn print_processes_with_windows() {
        let procs = list_processes_with_windows();
        for proc in procs.iter().filter(|p| p.window.is_some()) {
            println!("{proc:?}");
        }
        let windowless = procs.iter().filter(|p| p.window.is_none()).count();
        println!("{} processes, {windowless} without a window", procs.len());
        println!("foreground pid: {:?}", foreground_pid());
        assert!(procs.iter().any(|p| p.window.is_some()));
        assert!(procs.iter().any(|p| p.window.is_none()));
    }

    const FRESH: Option<Duration> = Some(Duration::from_secs(1));

    #[test]
    fn monitor_cache_is_kept_while_fresh_and_every_handle_has_an_index() {
        let indices = [(1, 0), (2, 1)];
        assert!(!needs_monitor_rebuild(&indices, &[], FRESH));
        assert!(!needs_monitor_rebuild(&indices, &[1, 2], FRESH));
        assert!(!needs_monitor_rebuild(&indices, &[2], Some(MONITOR_CACHE_MAX_AGE)));
    }

    #[test]
    fn monitor_cache_rebuilds_for_an_unknown_handle() {
        assert!(needs_monitor_rebuild(&[(1, 0)], &[1, 3], FRESH));
    }

    #[test]
    fn monitor_cache_rebuilds_for_a_handle_without_an_index() {
        // Handle 2 was seen at the last rebuild but had no DXGI output then.
        assert!(needs_monitor_rebuild(&[(1, 0)], &[2], FRESH));
    }

    #[test]
    fn monitor_cache_rebuilds_after_thirty_seconds() {
        let stale = Some(MONITOR_CACHE_MAX_AGE + Duration::from_millis(1));
        assert_eq!(MONITOR_CACHE_MAX_AGE, Duration::from_secs(30));
        assert!(needs_monitor_rebuild(&[(1, 0)], &[1], stale));
        assert!(needs_monitor_rebuild(&[(1, 0)], &[], stale));
    }

    #[test]
    fn monitor_cache_that_was_never_built_rebuilds() {
        assert!(needs_monitor_rebuild(&[], &[], None));
        assert!(needs_monitor_rebuild(&[], &[1], None));
    }
}

// ---- end window and process enumeration (detect) ----

// ---- capability (audio): Windows build -> capture and audio modes ----

use crate::types::{AudioMode, CaptureMode};

/// First build with window capture without a border and per-process audio loopback on a
/// client edition (Windows 11; research section 8 and Decisions (i)).
pub const PROCESS_AUDIO_MIN_BUILD: u32 = 22_000;

/// This machine's Windows build number (e.g. 22631), read with `RtlGetVersion`, which is
/// not subject to manifest-based version lies. 0 if it cannot be read (legacy modes).
pub fn windows_build() -> u32 {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a properly sized OSVERSIONINFOW that outlives the call.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status.is_ok() {
        info.dwBuildNumber
    } else {
        0
    }
}

/// `(Window, Process)` from build 22000 on; `(Monitor, System)` below it or when
/// `force_legacy` is set.
pub fn modes_for_build(build: u32, force_legacy: bool) -> (CaptureMode, AudioMode) {
    if build >= PROCESS_AUDIO_MIN_BUILD && !force_legacy {
        (CaptureMode::Window, AudioMode::Process)
    } else {
        (CaptureMode::Monitor, AudioMode::System)
    }
}

/// `root` and every process descended from it, from one Toolhelp snapshot of
/// `(pid, parent pid)` pairs (no process is opened). Just `[root]` if the snapshot fails.
pub fn process_tree(root: u32) -> Vec<u32> {
    let links: Vec<(u32, u32)> =
        toolhelp_processes().into_iter().map(|(pid, parent, _)| (pid, parent)).collect();
    descendants(root, &links)
}

/// Every running process from one Toolhelp snapshot: pid, parent pid, exe file name, and
/// its creation time where the process can be opened with query-only rights (0 if not).
/// Empty if the snapshot fails.
pub fn process_entries() -> Vec<crate::audio::ProcEntry> {
    toolhelp_processes()
        .into_iter()
        .map(|(pid, parent, exe)| crate::audio::ProcEntry {
            pid,
            parent,
            exe,
            started: process_start_time(pid).unwrap_or(0),
        })
        .collect()
}

/// `(pid, parent pid, exe file name)` of every process in one Toolhelp snapshot.
fn toolhelp_processes() -> Vec<(u32, u32, String)> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let mut found = Vec::new();
    // SAFETY: the snapshot handle is closed before returning; `entry` is properly sized.
    unsafe {
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                found.push((entry.th32ProcessID, entry.th32ParentProcessID, exe));
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = windows::Win32::Foundation::CloseHandle(snapshot);
        }
    }
    found
}

/// Creation time of a process (FILETIME as one number), opened with query-only rights.
fn process_start_time(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return None;
    }
    // SAFETY: the handle is closed before returning; the FILETIMEs outlive the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut created, mut exited, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let queried = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(process);
        queried.ok()?;
        Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }
}

/// `root` followed by every pid whose parent chain in `links` (`(pid, parent)`) reaches
/// `root`, in breadth-first order. A pid is listed once even if `links` has a cycle.
fn descendants(root: u32, links: &[(u32, u32)]) -> Vec<u32> {
    let mut tree = vec![root];
    let mut next = 0;
    while let Some(&parent) = tree.get(next) {
        for &(pid, _) in links.iter().filter(|(pid, ppid)| *ppid == parent && *pid != parent) {
            if !tree.contains(&pid) {
                tree.push(pid);
            }
        }
        next += 1;
    }
    tree
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn windows_11_gets_window_capture_and_process_audio() {
        assert_eq!(modes_for_build(22631, false), (CaptureMode::Window, AudioMode::Process));
        assert_eq!(modes_for_build(22000, false), (CaptureMode::Window, AudioMode::Process));
    }

    #[test]
    fn windows_10_gets_monitor_capture_and_system_audio() {
        assert_eq!(modes_for_build(19045, false), (CaptureMode::Monitor, AudioMode::System));
        assert_eq!(modes_for_build(21999, false), (CaptureMode::Monitor, AudioMode::System));
    }

    #[test]
    fn force_legacy_gives_monitor_and_system() {
        assert_eq!(modes_for_build(22631, true), (CaptureMode::Monitor, AudioMode::System));
    }

    #[test]
    fn windows_build_reads_a_real_build_number() {
        assert!(windows_build() >= 10_240, "got {}", windows_build());
    }

    #[test]
    fn descendants_follow_parent_links() {
        let links = [(10, 1), (11, 10), (12, 11), (20, 1), (13, 10)];
        assert_eq!(descendants(10, &links), vec![10, 11, 13, 12]);
        assert_eq!(descendants(99, &links), vec![99]);
        // A cycle does not loop forever.
        assert_eq!(descendants(5, &[(6, 5), (5, 6)]), vec![5, 6]);
    }

    #[test]
    fn process_tree_contains_the_root() {
        let me = std::process::id();
        assert_eq!(process_tree(me).first(), Some(&me));
    }
}

// ---- end capability (audio) ----

// ---- monitor size (recorder) ----

/// Native size in pixels of DXGI output `output_index` (the index `ddagrab` takes as
/// `output_idx`, on the first adapter that has such an output), rotation applied. `None`
/// if there is no such output.
pub fn monitor_size(output_index: u32) -> Option<(u32, u32)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    // SAFETY: DXGI enumeration; each failure ends that level of the loop.
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        let mut adapter_index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            if let Ok(desc) = adapter.EnumOutputs(output_index).and_then(|o| o.GetDesc()) {
                let r = desc.DesktopCoordinates;
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                if let (Ok(w), Ok(h)) = (u32::try_from(w), u32::try_from(h)) {
                    if w > 0 && h > 0 {
                        return Some((w, h));
                    }
                }
            }
            adapter_index += 1;
        }
    }
    None
}

/// The screens desktop capture can record: the outputs of the first graphics adapter (the
/// one `ddagrab` opens by default, so only its output indices are reachable), in output
/// order, named "Display N" in that order. Screens on another adapter are not listed.
pub fn list_screens() -> Vec<crate::desktop::Screen> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

    let mut screens = Vec::new();
    // SAFETY: DXGI enumeration and a monitor query on the handle DXGI returned; each
    // failure skips that output or ends the loop.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return screens;
        };
        let Ok(adapter) = factory.EnumAdapters1(0) else {
            return screens;
        };
        let mut output_index = 0;
        while let Ok(output) = adapter.EnumOutputs(output_index) {
            if let Ok(desc) = output.GetDesc() {
                let r = desc.DesktopCoordinates;
                let size = (u32::try_from(r.right - r.left), u32::try_from(r.bottom - r.top));
                let len = desc.DeviceName.iter().position(|c| *c == 0).unwrap_or(desc.DeviceName.len());
                let id = String::from_utf16_lossy(&desc.DeviceName[..len]);
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let primary = GetMonitorInfoW(desc.Monitor, &mut info).as_bool()
                    && info.dwFlags & MONITORINFOF_PRIMARY != 0;
                if let (Ok(width), Ok(height)) = size {
                    if width > 0 && height > 0 && !id.is_empty() {
                        let name = crate::desktop::display_name(screens.len());
                        screens.push(crate::desktop::Screen {
                            monitor: crate::types::Monitor { id, name, width, height, primary },
                            output_index,
                        });
                    }
                }
            }
            output_index += 1;
        }
    }
    screens
}

#[cfg(test)]
mod monitor_size_tests {
    #[test]
    #[ignore = "reads this machine's displays; run with --ignored --nocapture"]
    fn first_monitor_has_a_size() {
        let size = super::monitor_size(0);
        println!("output 0: {size:?}");
        assert!(size.is_some_and(|(w, h)| w >= 640 && h >= 480));
        assert_eq!(super::monitor_size(99), None);
    }

    #[test]
    fn listed_screens_have_a_size_and_at_most_one_primary() {
        let screens = super::list_screens();
        assert!(screens.iter().filter(|s| s.monitor.primary).count() <= 1);
        for (position, screen) in screens.iter().enumerate() {
            assert!(screen.monitor.width > 0 && screen.monitor.height > 0);
            assert!(screen.monitor.id.starts_with(r"\\.\"), "{}", screen.monitor.id);
            assert_eq!(screen.monitor.name, format!("Display {}", position + 1));
            assert_eq!(super::monitor_size(screen.output_index), Some((screen.monitor.width, screen.monitor.height)));
        }
    }
}

// ---- end monitor size (recorder) ----

// ---- feedback sounds (saves) ----

/// Plays a WAV file held in memory without waiting: the call returns at once and the sound
/// plays on a winmm thread (a sound already playing from this process stops). Uses the
/// system-sounds volume (`SND_SYSTEM`). Toasts are muted by Windows during full-screen
/// games; this sound is not. Best effort: false if winmm refused to start it.
pub fn play_wav(wav: &'static [u8]) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_SYSTEM};
    // SAFETY: with SND_MEMORY the pointer is the WAV image itself (not a string); it is
    // 'static, so it stays valid for the whole asynchronous playback.
    unsafe { PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT | SND_SYSTEM) }
        .as_bool()
}

// ---- end feedback sounds (saves) ----
