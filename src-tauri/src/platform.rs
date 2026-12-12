//! Windows version detection (CaptureMode/AudioMode), foreground window and window size.

// ---- window and process enumeration (detect) ----
//
// Query-only: windows are enumerated, and processes are opened solely with
// PROCESS_QUERY_LIMITED_INFORMATION to read their exe path.

use crate::detect::matcher::{ProcInfo, WindowInfo};

/// Every process that owns at least one visible (not cloaked), unowned, non-tool top-level window with a
/// non-empty client area, with its largest such window. Processes whose exe path cannot be
/// read are left out. Sorted by pid.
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

    let mut largest: BTreeMap<u32, FoundWindow> = BTreeMap::new();
    for window in found {
        let area = |w: &FoundWindow| u64::from(w.width) * u64::from(w.height);
        match largest.get(&window.pid) {
            Some(best) if area(best) >= area(&window) => {}
            _ => {
                largest.insert(window.pid, window);
            }
        }
    }

    let outputs = dxgi_output_indices();
    let mut path_buffer = vec![0u16; 32_768];
    largest
        .into_values()
        .filter_map(|window| {
            let exe = process_exe(window.pid, &mut path_buffer)?;
            let monitor_index = outputs
                .iter()
                .find(|(monitor, _)| *monitor == window.monitor)
                .map_or(0, |(_, index)| *index);
            Some(ProcInfo {
                pid: window.pid,
                exe,
                window: Some(WindowInfo {
                    hwnd: window.hwnd,
                    width: window.width,
                    height: window.height,
                    monitor_index,
                }),
            })
        })
        .collect()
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

/// A window worth capturing, or `None` for hidden, cloaked, owned, tool and empty windows.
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
        // Cloaked windows (suspended store apps, other virtual desktops) are not on screen.
        let mut cloaked = 0u32;
        let cloaked_query = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked_query.is_ok() && cloaked != 0 {
            return None;
        }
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
        Some(FoundWindow { pid, hwnd: hwnd.0 as isize, width, height, monitor })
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

    #[test]
    #[ignore = "prints this machine's windowed processes; run manually with --nocapture"]
    fn print_processes_with_windows() {
        let procs = list_processes_with_windows();
        for proc in &procs {
            println!("{proc:?}");
        }
        println!("foreground pid: {:?}", foreground_pid());
        assert!(!procs.is_empty());
        assert!(procs.iter().all(|p| p.window.is_some()));
    }
}

// ---- end window and process enumeration (detect) ----
