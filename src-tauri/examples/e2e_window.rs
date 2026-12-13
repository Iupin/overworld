//! A small window whose picture changes all the time, standing in for a game in the
//! engine's end-to-end test (`engine::e2e_tests`). It is not a game and plays no sound.
//! Window capture only delivers frames when the picture changes, so a timer repaints it
//! about 60 times a second with a moving bar and a changing colour. It runs until it is
//! closed or killed; `--seconds N` makes it exit by itself after N seconds (a safety net).

#![windows_subsystem = "windows"]

use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, KillTimer,
    PostQuitMessage, RegisterClassW, SetTimer, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, CW_USEDEFAULT, MSG, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WM_DESTROY, WM_PAINT,
    WM_TIMER, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

const TIMER_ID: usize = 1;
static mut STARTED: Option<Instant> = None;
static mut LIFETIME_SECS: u64 = 600;

fn elapsed_secs() -> f64 {
    // SAFETY: written once in main before the window exists; only read afterwards, on the
    // same (UI) thread.
    unsafe { (*std::ptr::addr_of!(STARTED)).map_or(0.0, |s| s.elapsed().as_secs_f64()) }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: plain Win32 calls on this thread's own window.
    unsafe {
        match msg {
            WM_TIMER => {
                if elapsed_secs() > *std::ptr::addr_of!(LIFETIME_SECS) as f64 {
                    let _ = KillTimer(Some(hwnd), TIMER_ID);
                    PostQuitMessage(0);
                } else {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                let t = elapsed_secs();
                let shade = ((t * 90.0) as u32 % 200) + 30;
                let background =
                    CreateSolidBrush(COLORREF(shade | (40 << 8) | ((230 - shade) << 16)));
                FillRect(hdc, &client, background);
                let _ = DeleteObject(background.into());
                let width = (client.right - client.left).max(1);
                let x = ((t * 300.0) as i32) % width;
                let bar = RECT {
                    left: x,
                    top: client.top,
                    right: x + 40,
                    bottom: client.bottom,
                };
                let white = CreateSolidBrush(COLORREF(0x00ff_ffff));
                FillRect(hdc, &bar, white);
                let _ = DeleteObject(white.into());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn main() -> windows::core::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let lifetime = args
        .iter()
        .position(|a| a == "--seconds")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(600);
    // SAFETY: set before any window message can read them.
    unsafe {
        STARTED = Some(Instant::now());
        LIFETIME_SECS = lifetime;
    }
    // SAFETY: standard window class registration and message loop for this thread.
    unsafe {
        let class_name = w!("OverworldE2EWindow");
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("Overworld end-to-end test window"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            640,
            360,
            None,
            None,
            None,
            None,
        )?;
        // Created hidden (no WS_VISIBLE, which would show and activate it), then shown with
        // SW_SHOWNOACTIVATE so the test never takes the focus from whatever the user is doing.
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_ID, 16, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
