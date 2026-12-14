//! One frame through Windows Graphics Capture, in our own process: never touches the game's
//! process (no injection, no hook; Windows' compositor hands us its copy of the window or
//! screen).
//!
//! - A Direct3D 11 device is made once per capture thread and kept.
//! - The capture item is the window (`CreateForWindow`) or the screen's monitor
//!   (`CreateForMonitor`); a free-threaded frame pool of one buffer at the item's size; the
//!   session without the yellow capture border where Windows allows turning it off (Windows
//!   11), and with the pointer only when asked (desktop capture). The first frame is taken,
//!   then the session and pool are closed.
//! - HDR: on a screen in HDR mode the frame is taken as 16-bit float scRGB and turned into
//!   an SDR picture by [`super::pixels`] with the screen's SDR white level; otherwise as
//!   8-bit BGRA.
//! - A window's frame includes its title bar and borders when it has them; it is cropped to
//!   the client area (what the game draws), as the recorder records it.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::core::{factory, Interface};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{ClientToScreen, MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow};

use super::pixels::{Frame, Pixels};

/// How long to wait for the first frame. The compositor hands one over within a frame or
/// two of the session starting; a window that gives none (minimised, hidden) fails.
pub const FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(1500);
/// SDR white level assumed when Windows does not say (its default "SDR content brightness").
const DEFAULT_SDR_WHITE_NITS: f32 = 200.0;

/// What to capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// A window, by handle.
    Window(isize),
    /// A screen, by DXGI output index on the first adapter (as desktop capture counts them).
    Screen(u32),
}

/// A screen's monitor handle and colour mode.
#[derive(Debug, Clone, Copy)]
struct ScreenInfo {
    monitor: HMONITOR,
    /// The screen is in HDR mode: the SDR white level in nits.
    hdr_white_nits: Option<f32>,
}

/// The part of a window's frame that is its client area: `(x, y, width, height)` in frame
/// pixels. `frame_origin` is where the frame's top left is on the screen (the window's
/// rectangle), `client` the client area on the screen. The whole frame when the client area
/// does not fit in it (or is empty), so nothing is cut wrongly.
pub fn client_crop(frame_origin: (i32, i32), client: RECT, frame_size: (u32, u32)) -> (u32, u32, u32, u32) {
    let whole = (0, 0, frame_size.0, frame_size.1);
    let x = client.left - frame_origin.0;
    let y = client.top - frame_origin.1;
    let (w, h) = (client.right - client.left, client.bottom - client.top);
    if x < 0 || y < 0 || w <= 0 || h <= 0 {
        return whole;
    }
    let (x, y, w, h) = (x as u32, y as u32, w as u32, h as u32);
    if x + w > frame_size.0 || y + h > frame_size.1 {
        return whole;
    }
    (x, y, w, h)
}

/// The SDR white level of the screen named `gdi_name` (`\\.\DISPLAY1`), in nits.
fn sdr_white_nits(gdi_name: &[u16; 32]) -> Option<f32> {
    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
    };
    // SAFETY: the buffers are sized by GetDisplayConfigBufferSizes; each request packet is a
    // properly sized, zeroed structure with its header filled in.
    unsafe {
        let (mut paths_len, mut modes_len) = (0u32, 0u32);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths_len, &mut modes_len).ok().ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); paths_len as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); modes_len as usize];
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths_len,
            paths.as_mut_ptr(),
            &mut modes_len,
            modes.as_mut_ptr(),
            None,
        )
        .ok()
        .ok()?;
        paths.truncate(paths_len as usize);
        for path in &paths {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 || &source.viewGdiDeviceName != gdi_name {
                continue;
            }
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut white.header) != 0 || white.SDRWhiteLevel == 0 {
                return None;
            }
            // In thousandths of 80 nits.
            return Some(white.SDRWhiteLevel as f32 / 1000.0 * 80.0);
        }
        None
    }
}

/// The screen of DXGI output `index` on the first adapter (`Some(index)`), or the screen
/// whose monitor is `monitor` on any adapter.
fn find_screen(index: Option<u32>, monitor: Option<HMONITOR>) -> Option<ScreenInfo> {
    // SAFETY: DXGI enumeration; each failure ends that level of the loop.
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        let mut adapter_index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            let mut output_index = 0;
            while let Ok(output) = adapter.EnumOutputs(output_index) {
                let wanted = match (index, monitor) {
                    (Some(i), _) => adapter_index == 0 && output_index == i,
                    (None, Some(m)) => output.GetDesc().is_ok_and(|d| d.Monitor == m),
                    (None, None) => false,
                };
                if wanted {
                    let desc = output.GetDesc().ok()?;
                    let hdr = output
                        .cast::<IDXGIOutput6>()
                        .and_then(|o| o.GetDesc1())
                        .is_ok_and(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
                    return Some(ScreenInfo {
                        monitor: desc.Monitor,
                        hdr_white_nits: hdr.then(|| sdr_white_nits(&desc.DeviceName).unwrap_or(DEFAULT_SDR_WHITE_NITS)),
                    });
                }
                output_index += 1;
            }
            adapter_index += 1;
        }
        None
    }
}

/// The Direct3D device the captures of this thread use.
struct Device {
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
}

thread_local! {
    static DEVICE: RefCell<Option<Device>> = const { RefCell::new(None) };
}

fn new_device() -> windows::core::Result<Device> {
    let mut d3d = None;
    let mut context = None;
    // SAFETY: standard device creation with out-parameters for the device and its context.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            Some(&mut context),
        )?;
    }
    let d3d: ID3D11Device = d3d.ok_or_else(windows::core::Error::empty)?;
    let context = context.ok_or_else(windows::core::Error::empty)?;
    let dxgi: IDXGIDevice = d3d.cast()?;
    // SAFETY: wraps our own DXGI device for WinRT.
    let winrt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
    Ok(Device { d3d, context, winrt })
}

/// Makes this thread's Direct3D device ahead of the first capture (a few hundred
/// milliseconds once). Failures are left for the capture to report.
pub fn prepare() {
    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        return;
    }
    DEVICE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = new_device().ok();
        }
    });
}

/// Why a capture through WGC did not work.
#[derive(Debug)]
pub enum WgcError {
    /// Not possible for this target on this PC (no WGC, no item, no device): the FFmpeg
    /// fallback may work.
    Unavailable(String),
    /// The capture ran but gave no usable picture.
    Failed(String),
}

impl std::fmt::Display for WgcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WgcError::Unavailable(m) | WgcError::Failed(m) => f.write_str(m),
        }
    }
}

fn unavailable(what: &str) -> impl Fn(windows::core::Error) -> WgcError + '_ {
    move |e| WgcError::Unavailable(format!("{what}: {}", e.message()))
}

fn failed(what: &str) -> impl Fn(windows::core::Error) -> WgcError + '_ {
    move |e| WgcError::Failed(format!("{what}: {}", e.message()))
}

/// One frame of `item`, with the pointer when `pointer`. Blocks for up to
/// [`FIRST_FRAME_TIMEOUT`].
pub fn capture(item: Item, pointer: bool) -> Result<Frame, WgcError> {
    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        return Err(WgcError::Unavailable("Windows Graphics Capture is not supported on this PC".into()));
    }
    let result = DEVICE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Some(new_device().map_err(unavailable("no Direct3D device"))?);
        }
        let device = slot.as_ref().expect("set above");
        capture_with(device, item, pointer)
    });
    if result.is_err() {
        // A lost device (driver update, adapter reset) is made again next time; after any
        // other failure (a minimised window, no frame) it is kept, so the next press does not
        // pay for making one.
        DEVICE.with(|cell| {
            let mut slot = cell.borrow_mut();
            // SAFETY: a plain query on our own device.
            let lost = slot.as_ref().is_some_and(|d| unsafe { d.d3d.GetDeviceRemovedReason() }.is_err());
            if lost {
                *slot = None;
            }
        });
    }
    result
}

fn capture_with(device: &Device, item: Item, pointer: bool) -> Result<Frame, WgcError> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(unavailable("Windows Graphics Capture cannot be started"))?;
    let (capture_item, screen, window) = match item {
        Item::Window(raw) => {
            let hwnd = HWND(raw as *mut _);
            // SAFETY: plain queries on a window handle; a stale handle only makes them fail.
            unsafe {
                if !IsWindow(Some(hwnd)).as_bool() {
                    return Err(WgcError::Failed("the game's window is gone".into()));
                }
                if IsIconic(hwnd).as_bool() {
                    return Err(WgcError::Failed("the game's window is minimised".into()));
                }
            }
            // SAFETY: the window handle was checked above.
            let capture_item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd) }
                .map_err(unavailable("the game's window cannot be captured"))?;
            // SAFETY: a valid window handle.
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            (capture_item, find_screen(None, Some(monitor)), Some(hwnd))
        }
        Item::Screen(index) => {
            let screen = find_screen(Some(index), None)
                .ok_or_else(|| WgcError::Unavailable(format!("there is no screen {}", index + 1)))?;
            // SAFETY: a monitor handle DXGI just returned.
            let capture_item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(screen.monitor) }
                .map_err(unavailable("the screen cannot be captured"))?;
            (capture_item, Some(screen), None)
        }
    };
    let hdr_white = screen.and_then(|s| s.hdr_white_nits);
    let format = if hdr_white.is_some() {
        DirectXPixelFormat::R16G16B16A16Float
    } else {
        DirectXPixelFormat::B8G8R8A8UIntNormalized
    };
    let size = capture_item.Size().map_err(failed("the capture has no size"))?;
    if size.Width <= 0 || size.Height <= 0 {
        return Err(WgcError::Failed("the window has no size (is it minimised?)".into()));
    }
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device.winrt, format, 1, size)
        .map_err(unavailable("no capture frame pool"))?;
    let session = pool.CreateCaptureSession(&capture_item).map_err(unavailable("no capture session"))?;
    // Both are refused on Windows versions without them; the capture works anyway.
    let _ = session.SetIsCursorCaptureEnabled(pointer);
    let _ = session.SetIsBorderRequired(false);
    let result = session
        .StartCapture()
        .map_err(unavailable("the capture did not start"))
        .and_then(|()| first_frame(device, &pool, window, hdr_white));
    let _ = session.Close();
    let _ = pool.Close();
    result
}

/// Waits for the pool's first frame and copies it (cropped to a window's client area) into
/// memory.
fn first_frame(
    device: &Device,
    pool: &Direct3D11CaptureFramePool,
    window: Option<HWND>,
    hdr_white: Option<f32>,
) -> Result<Frame, WgcError> {
    let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
    let frame = loop {
        if let Ok(frame) = pool.TryGetNextFrame() {
            break frame;
        }
        if Instant::now() > deadline {
            return Err(WgcError::Failed(
                "no picture arrived from Windows (is the window minimised or hidden?)".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let content = frame.ContentSize().map_err(failed("the frame has no size"))?;
    let surface = frame.Surface().map_err(failed("the frame has no picture"))?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(failed("the frame's picture cannot be read"))?;
    // SAFETY: the surface is a Direct3D 11 texture of our device.
    let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(failed("the frame's picture cannot be read"))?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` is a valid out-parameter.
    unsafe { texture.GetDesc(&mut desc) };
    let frame_size = (
        (content.Width.max(0) as u32).min(desc.Width),
        (content.Height.max(0) as u32).min(desc.Height),
    );
    let (x, y, width, height) = match window {
        Some(hwnd) => window_crop(hwnd, frame_size),
        None => (0, 0, frame_size.0, frame_size.1),
    };
    if width == 0 || height == 0 {
        return Err(WgcError::Failed("the picture is empty".into()));
    }
    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let bytes_per_pixel: usize = if hdr_white.is_some() { 8 } else { 4 };
    // SAFETY: a staging texture of our device, a copy of a region inside the source, then a
    // read mapping whose rows are copied within `RowPitch` and the region's width.
    let data = unsafe {
        let mut staging = None;
        device
            .d3d
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            .map_err(failed("no memory for the picture"))?;
        let staging: ID3D11Texture2D = staging.ok_or_else(|| WgcError::Failed("no memory for the picture".into()))?;
        let region = D3D11_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + width,
            bottom: y + height,
            back: 1,
        };
        let dst: ID3D11Resource = staging.cast().map_err(failed("the picture cannot be copied"))?;
        let src: ID3D11Resource = texture.cast().map_err(failed("the picture cannot be copied"))?;
        device.context.CopySubresourceRegion(&dst, 0, 0, 0, 0, &src, 0, Some(&region));
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        device
            .context
            .Map(&dst, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(failed("the picture cannot be read"))?;
        let row = width as usize * bytes_per_pixel;
        let mut data = Vec::with_capacity(row * height as usize);
        for line in 0..height as usize {
            let start = (mapped.pData as *const u8).add(line * mapped.RowPitch as usize);
            data.extend_from_slice(std::slice::from_raw_parts(start, row));
        }
        device.context.Unmap(&dst, 0);
        data
    };
    let pixels = match hdr_white {
        Some(sdr_white_nits) => Pixels::ScRgb16F { data, sdr_white_nits },
        None => Pixels::Bgra8(data),
    };
    Ok(Frame { width, height, pixels })
}

/// The client area of `hwnd` within its captured frame of `frame_size` (see
/// [`client_crop`]); the whole frame when the window's rectangles cannot be read.
fn window_crop(hwnd: HWND, frame_size: (u32, u32)) -> (u32, u32, u32, u32) {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    let whole = (0, 0, frame_size.0, frame_size.1);
    let mut bounds = RECT::default();
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: out-parameters of the right types and sizes for a window handle.
    let read = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut bounds as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            && GetClientRect(hwnd, &mut client).is_ok()
            && ClientToScreen(hwnd, &mut origin).as_bool()
    };
    if !read {
        return whole;
    }
    let on_screen = RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + client.right,
        bottom: origin.y + client.bottom,
    };
    client_crop((bounds.left, bounds.top), on_screen, frame_size)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    /// A plain, solid-coloured window of this test (title bar and borders, 320x200 client
    /// area), shown without taking focus; destroyed when dropped.
    pub(crate) struct TestWindow(pub(crate) HWND);

    impl TestWindow {
        pub(crate) fn new() -> TestWindow {
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{COLORREF, HINSTANCE};
            use windows::Win32::Graphics::Gdi::CreateSolidBrush;
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{
                AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, RegisterClassW, ShowWindow, SW_SHOWNOACTIVATE,
                WNDCLASSW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW,
            };
            unsafe extern "system" fn proc(
                hwnd: HWND,
                msg: u32,
                w: windows::Win32::Foundation::WPARAM,
                l: windows::Win32::Foundation::LPARAM,
            ) -> windows::Win32::Foundation::LRESULT {
                // SAFETY: default handling for every message.
                unsafe { DefWindowProcW(hwnd, msg, w, l) }
            }
            // SAFETY: plain Win32 window creation on this thread; the class lives for the
            // process and the window until drop.
            unsafe {
                // Like the app (per-monitor aware), so sizes are real pixels on a scaled screen.
                use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let module = GetModuleHandleW(PCWSTR::null()).unwrap();
                let class = WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: HINSTANCE(module.0),
                    lpszClassName: w!("OverworldScreenshotTest"),
                    // A solid teal: 0x00BBGGRR.
                    hbrBackground: CreateSolidBrush(COLORREF(0x0080_8000)),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let mut rect = RECT { left: 0, top: 0, right: 320, bottom: 200 };
                AdjustWindowRectEx(&mut rect, WS_OVERLAPPEDWINDOW, false, WS_EX_NOACTIVATE).unwrap();
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("OverworldScreenshotTest"),
                    w!("Overworld screenshot test"),
                    WS_OVERLAPPEDWINDOW,
                    120,
                    120,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    None,
                    None,
                    Some(HINSTANCE(module.0)),
                    None,
                )
                .unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let window = TestWindow(hwnd);
                for _ in 0..30 {
                    window.pump();
                    std::thread::sleep(Duration::from_millis(10));
                }
                window
            }
        }

        pub(crate) fn pump(&self) {
            use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, MSG, PM_REMOVE};
            let mut msg = MSG::default();
            // SAFETY: standard message pumping on the window's own thread.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
            // SAFETY: our own window, on its own thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// Captures a window this test makes, writes it as PNG into a temporary folder (deleted
    /// afterwards) and checks the file: the client area's size and colour. Prints only the
    /// timings and size.
    #[test]
    #[ignore = "captures a window of its own on the real desktop: cargo test --lib screenshot::wgc -- --ignored"]
    fn a_real_window_frame_is_written_as_a_png_of_its_client_area() {
        let window = TestWindow::new();
        let mut timings = Vec::new();
        let mut frame = None;
        // The first capture includes making the Direct3D device; later ones are the press case.
        for _ in 0..4 {
            window.pump();
            let started = Instant::now();
            frame = Some(capture(Item::Window(window.0 .0 as isize), false).unwrap());
            timings.push(started.elapsed().as_millis());
        }
        let frame = frame.unwrap();
        println!("window capture times (ms, first includes device creation): {timings:?}");
        assert_eq!((frame.width, frame.height), (320, 200));
        let dir = tempfile::tempdir().unwrap();
        let local = chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(12, 0, 0).unwrap();
        let png = super::super::pixels::encode_png(&frame).unwrap();
        let path = super::super::write_png(dir.path(), "Test", local, &png).unwrap();
        let picture = image::open(&path).unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (320, 200));
        // The middle is the window's own teal (on an HDR screen within rounding).
        let [r, g, b] = picture.get_pixel(160, 100).0;
        assert!(r < 8 && g.abs_diff(128) <= 4 && b.abs_diff(128) <= 4, "{r} {g} {b}");
        drop(dir);
        assert!(!path.exists());
    }

    /// Captures screen 1 with the pointer into a temporary folder (deleted afterwards) and
    /// checks only the file's size against the screen's. Prints only the timings and size.
    #[test]
    #[ignore = "captures the real screen into a temporary file: cargo test --lib screenshot::wgc -- --ignored"]
    fn a_real_screen_frame_has_the_screens_size() {
        let screen = find_screen(Some(0), None).unwrap();
        let mut timings = Vec::new();
        let mut frame = None;
        for _ in 0..3 {
            let started = Instant::now();
            frame = Some(capture(Item::Screen(0), true).unwrap());
            timings.push(started.elapsed().as_millis());
        }
        let frame = frame.unwrap();
        println!(
            "screen capture times (ms): {timings:?}; {}x{}, HDR: {}",
            frame.width,
            frame.height,
            screen.hdr_white_nits.is_some()
        );
        let size = crate::platform::monitor_size(0).unwrap();
        assert_eq!((frame.width, frame.height), (size.0, size.1));
        let dir = tempfile::tempdir().unwrap();
        let png = super::super::pixels::encode_png(&frame).unwrap();
        let path = dir.path().join("screen.png");
        std::fs::write(&path, png).unwrap();
        assert_eq!(image::open(&path).unwrap().to_rgb8().dimensions(), (frame.width, frame.height));
    }

    #[test]
    fn a_windowed_games_title_bar_and_borders_are_cropped_off() {
        // Frame 1000x800 at (100, 50); client 984x761 at (108, 81).
        assert_eq!(client_crop((100, 50), rect(108, 81, 1092, 842), (1000, 800)), (8, 31, 984, 761));
    }

    #[test]
    fn a_borderless_window_is_taken_whole() {
        assert_eq!(client_crop((0, 0), rect(0, 0, 2560, 1440), (2560, 1440)), (0, 0, 2560, 1440));
    }

    #[test]
    fn a_client_area_outside_the_frame_takes_the_whole_frame() {
        let whole = (0, 0, 800, 600);
        assert_eq!(client_crop((100, 100), rect(90, 120, 500, 500), (800, 600)), whole);
        assert_eq!(client_crop((0, 0), rect(10, 10, 900, 500), (800, 600)), whole);
        assert_eq!(client_crop((0, 0), rect(10, 10, 10, 500), (800, 600)), whole);
    }
}
