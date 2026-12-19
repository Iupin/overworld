//! "Copy image": a screenshot onto the Windows clipboard, as a picture a paste takes.
//!
//! Two formats at once: `CF_DIB` (a 24-bit bitmap, which every program that takes pictures
//! accepts, chat apps included) and the registered "PNG" format with the file's own bytes (what
//! browsers, chat apps and Office prefer when it is there: exact, and smaller). Only the
//! `windows` crate and the `image` decoder already used for screenshots.

use std::path::Path;

use crate::error::{AppError, Result};

/// The clipboard's device-independent bitmap format (`CF_DIB`).
const CF_DIB: u32 = 8;

/// Puts the PNG at `png` on the clipboard (see the module notes). `owner`: a window of ours
/// (its `HWND`), which Windows wants as the clipboard's owner. Fails with a plain message if
/// the file is not a picture or the clipboard stays busy (another program holds it).
pub fn copy_png(png: &Path, owner: Option<isize>) -> Result<()> {
    let bytes = std::fs::read(png)?;
    let dib = {
        // Converted in place when the PNG is RGB already (ours are), and dropped once the
        // bitmap is built, so a large screenshot is not held three times over.
        let picture = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .map_err(|e| AppError::InvalidInput(format!("the screenshot could not be read as a picture ({e})")))?
            .into_rgb8();
        dib(picture.width(), picture.height(), picture.as_raw())?
    };
    // The "PNG" format is a bonus: the bitmap alone is a copied picture.
    let extra = match png_format() {
        Ok(format) => vec![(format, bytes.as_slice())],
        Err(e) => {
            crate::applog::warn(&format!("the clipboard's PNG format is not available: {e}"));
            Vec::new()
        }
    };
    set(owner, (CF_DIB, &dib), &extra)
}

/// A `CF_DIB`: a `BITMAPINFOHEADER` (24 bits, uncompressed), then the rows bottom-up, each
/// pixel blue, green, red, each row padded to 4 bytes. `rgb`: packed 8-bit RGB rows, top-down.
pub fn dib(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return Err(AppError::InvalidInput("the screenshot is empty".into()));
    }
    let stride = (w * 3).div_ceil(4) * 4;
    let image_size = u32::try_from(stride * h).map_err(|_| AppError::InvalidInput("the screenshot is too large".into()))?;
    let mut out = Vec::with_capacity(40 + stride * h);
    for field in [40u32, width, height] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&24u16.to_le_bytes()); // bits per pixel
    for field in [0u32 /* BI_RGB */, image_size, 0, 0, 0, 0] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    for row in rgb[..w * h * 3].chunks_exact(w * 3).rev() {
        out.extend(row.as_chunks::<3>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
        out.resize(out.len() + (stride - w * 3), 0);
    }
    Ok(out)
}

/// The registered clipboard format "PNG".
fn png_format() -> Result<u32> {
    use windows::core::w;
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    match unsafe { RegisterClipboardFormatW(w!("PNG")) } {
        0 => Err(AppError::Io(std::io::Error::last_os_error())),
        format => Ok(format),
    }
}

/// Closes the clipboard when dropped.
struct Opened;

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = unsafe { windows::Win32::System::DataExchange::CloseClipboard() };
    }
}

/// Replaces the clipboard's contents with `main` (format, bytes) and, as far as they can be
/// placed, `extra` (one that fails only gives a log line: the copy has succeeded once `main`
/// is on the clipboard). Waits a little for a program that holds the clipboard open.
fn set(owner: Option<isize>, main: (u32, &[u8]), extra: &[(u32, &[u8])]) -> Result<()> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::System::DataExchange::{EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    let owner = owner.map(|h| HWND(h as *mut core::ffi::c_void));
    let mut opened = None;
    for _ in 0..20 {
        if unsafe { OpenClipboard(owner) }.is_ok() {
            opened = Some(Opened);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let Some(_opened) = opened else {
        return Err(AppError::Io(std::io::Error::other(
            "the clipboard is in use by another program; try again",
        )));
    };
    unsafe { EmptyClipboard() }.map_err(|e| AppError::Io(std::io::Error::other(e.to_string())))?;
    let place = |format: u32, bytes: &[u8]| -> Result<()> {
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
            .map_err(|e| AppError::Io(std::io::Error::other(e.to_string())))?;
        let target = unsafe { GlobalLock(memory) };
        if target.is_null() {
            let _ = unsafe { GlobalFree(Some(memory)) };
            return Err(AppError::Io(std::io::Error::last_os_error()));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(memory);
        }
        // On success the clipboard owns the memory; otherwise it is ours to free.
        if let Err(e) = unsafe { SetClipboardData(format, Some(HANDLE(memory.0))) } {
            let _ = unsafe { GlobalFree(Some(memory)) };
            return Err(AppError::Io(std::io::Error::other(e.to_string())));
        }
        Ok(())
    };
    place(main.0, main.1)?;
    for (format, bytes) in extra {
        if let Err(e) = place(*format, bytes) {
            crate::applog::warn(&format!("the copied screenshot is on the clipboard as a bitmap only: {e}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dib_is_a_bottom_up_bgr_bitmap_with_padded_rows() {
        // 2 x 2: red, green / blue, white.
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let dib = dib(2, 2, &rgb).unwrap();
        let u32_at = |i: usize| u32::from_le_bytes(dib[i..i + 4].try_into().unwrap());
        let u16_at = |i: usize| u16::from_le_bytes(dib[i..i + 2].try_into().unwrap());
        assert_eq!((u32_at(0), u32_at(4), u32_at(8)), (40, 2, 2));
        assert_eq!((u16_at(12), u16_at(14), u32_at(16)), (1, 24, 0));
        // Rows of 6 bytes padded to 8.
        assert_eq!(u32_at(20), 16);
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(&dib[40..48], [255, 0, 0, 255, 255, 255, 0, 0], "the bottom row first: blue, white");
        assert_eq!(&dib[48..56], [0, 0, 255, 0, 255, 0, 0, 0], "then red, green");
        assert!(super::dib(0, 2, &[]).is_err());
        assert!(super::dib(2, 2, &rgb[..6]).is_err());
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_refused_before_the_clipboard_is_touched() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("a.png");
        std::fs::write(&bad, b"not a png").unwrap();
        assert!(matches!(copy_png(&bad, None), Err(AppError::InvalidInput(_))));
        assert!(matches!(copy_png(&dir.path().join("missing.png"), None), Err(AppError::Io(_))));
    }

    /// Writes the real clipboard (overwriting what is on it): run by hand only.
    #[test]
    #[ignore = "overwrites the clipboard"]
    fn a_copied_screenshot_is_on_the_clipboard_as_a_bitmap_and_a_png() {
        use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("a.png");
        std::fs::write(&shot, crate::library::screenshot_tests::png(64, 36)).unwrap();
        copy_png(&shot, None).unwrap();
        assert!(unsafe { IsClipboardFormatAvailable(CF_DIB) }.is_ok());
        assert!(unsafe { IsClipboardFormatAvailable(png_format().unwrap()) }.is_ok());
    }
}
