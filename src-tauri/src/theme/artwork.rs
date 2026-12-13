//! Locating and downloading game artwork.

use std::io;
use std::path::Path;
use std::time::Duration;

use image::RgbImage;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::error::{AppError, Result};

const STEAM_CDN: &str = "https://cdn.cloudflare.steamstatic.com/steam/apps";
const STORE_SEARCH: &str = "https://store.steampowered.com/api/storesearch/";
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "Overworld";
/// Icons wider than this are ignored as implausible.
const MAX_ICON_SIDE: i32 = 1024;

/// Hero banner, cover (library_600x900) and logo on Steam's public CDN.
pub fn steam_urls(app_id: u32) -> [String; 3] {
    ["library_hero.jpg", "library_600x900.jpg", "logo.png"].map(|file| format!("{STEAM_CDN}/{app_id}/{file}"))
}

pub fn store_search_url(name: &str) -> String {
    let params = [("term", name), ("l", "english"), ("cc", "US")];
    match reqwest::Url::parse_with_params(STORE_SEARCH, params) {
        Ok(url) => url.into(),
        // STORE_SEARCH is a valid constant URL, so this arm is unreachable in practice.
        Err(_) => STORE_SEARCH.to_string(),
    }
}

#[derive(Deserialize)]
struct StoreSearch {
    items: Vec<StoreItem>,
}

#[derive(Deserialize)]
struct StoreItem {
    id: u32,
    name: String,
}

/// The app id of the exact (case-insensitive) name match, else of the first result.
pub fn parse_store_search(json: &str, name: &str) -> Option<u32> {
    let search: StoreSearch = serde_json::from_str(json).ok()?;
    let wanted = name.trim().to_lowercase();
    search
        .items
        .iter()
        .find(|item| item.name.trim().to_lowercase() == wanted)
        .or_else(|| search.items.first())
        .map(|item| item.id)
}

/// Downloads `url` to `dest` (written via a `.part` file, then renamed).
///
/// HTTP 404/410 is reported as [`not_found_error`] (permanent: the resource does not
/// exist); every other failure is `AppError::Network` (transient: retry later).
pub async fn fetch_to(url: &str, dest: &Path) -> Result<()> {
    let network = |e: reqwest::Error| AppError::Network(e.to_string());
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
        .map_err(network)?;
    let response = client.get(url).send().await.map_err(network)?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
        return Err(not_found_error(url));
    }
    if !status.is_success() {
        return Err(AppError::Network(format!("HTTP {status} from {url}")));
    }
    let body = response.bytes().await.map_err(network)?;
    let part = dest.with_extension("part");
    tokio::fs::write(&part, &body).await?;
    tokio::fs::rename(&part, dest).await?;
    Ok(())
}

/// The error for "this URL does not exist" (HTTP 404/410): an `Io` error of kind `NotFound`.
pub fn not_found_error(url: &str) -> AppError {
    AppError::Io(io::Error::new(io::ErrorKind::NotFound, format!("not found: {url}")))
}

/// True for a permanent "does not exist" failure, false for one worth retrying.
pub fn is_not_found(err: &AppError) -> bool {
    matches!(err, AppError::Io(e) if e.kind() == io::ErrorKind::NotFound)
}

/// The exe's main icon as an image of its opaque pixels, or `None` if it has none.
pub fn exe_icon_image(exe: &Path) -> Option<RgbImage> {
    let (width, bgra) = exe_icon_bgra(exe)?;
    icon_pixels_to_image(width, &bgra)
}

/// Reads the exe's first large icon as top-down 32-bit BGRA rows: (width, pixels).
fn exe_icon_bgra(exe: &Path) -> Option<(u32, Vec<u8>)> {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows::core::HSTRING;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS,
    };
    use windows::Win32::UI::Shell::ExtractIconExW;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

    let file = HSTRING::from(exe.as_os_str());
    let mut icon = HICON::default();
    // SAFETY: every pointer passed points to a live local of the type the API expects;
    // the icon and both bitmaps GetIconInfo creates are released before returning; the
    // pixel buffer is sized for `height` rows of `width` 32-bit pixels, matching the
    // BITMAPINFO handed to GetDIBits.
    unsafe {
        if ExtractIconExW(&file, 0, Some(&mut icon), None, 1) == 0 || icon.is_invalid() {
            return None;
        }
        let mut info = ICONINFO::default();
        let have_info = GetIconInfo(icon, &mut info).is_ok();
        let _ = DestroyIcon(icon);
        if !have_info {
            return None;
        }

        let mut pixels = None;
        let mut bitmap = BITMAP::default();
        let described = !info.hbmColor.is_invalid()
            && GetObjectW(
                info.hbmColor.into(),
                size_of::<BITMAP>() as i32,
                Some(&mut bitmap as *mut BITMAP as *mut c_void),
            ) != 0;
        let (width, height) = (bitmap.bmWidth, bitmap.bmHeight.abs());
        if described && (1..=MAX_ICON_SIDE).contains(&width) && (1..=MAX_ICON_SIDE).contains(&height) {
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // negative = top-down rows
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut buffer = vec![0u8; width as usize * height as usize * 4];
            let dc = GetDC(None);
            let rows = GetDIBits(
                dc,
                info.hbmColor,
                0,
                height as u32,
                Some(buffer.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, dc);
            if rows == height {
                pixels = Some((width as u32, buffer));
            }
        }
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        pixels
    }
}

/// Packs the opaque pixels of a BGRA icon into an RGB image at most 64 px wide (so the
/// palette sees only the icon, not its transparent background). Icons whose alpha channel
/// is entirely zero (old mask-only icons) are treated as fully opaque.
fn icon_pixels_to_image(width: u32, bgra: &[u8]) -> Option<RgbImage> {
    let (pixels, _) = bgra.as_chunks::<4>();
    let has_alpha = pixels.iter().any(|p| p[3] != 0);
    let opaque: Vec<[u8; 3]> = pixels
        .iter()
        .filter(|p| !has_alpha || p[3] >= 128)
        .map(|p| [p[2], p[1], p[0]])
        .collect();
    if opaque.is_empty() {
        return None;
    }
    let n = opaque.len() as u32;
    let w = width.clamp(1, 64).min(n);
    let h = n.div_ceil(w);
    Some(RgbImage::from_fn(w, h, |x, y| image::Rgb(opaque[((y * w + x) % n) as usize])))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from a real response of
    /// `https://store.steampowered.com/api/storesearch/?term=hades&l=english&cc=US`
    /// (2026-12-12): the exact match "Hades" is the second item.
    const HADES_SEARCH: &str = r#"{"total":10,"items":[
        {"type":"app","name":"Hades II","id":1145350,"price":{"currency":"USD","initial":2999,"final":2999},"tiny_image":"https:\/\/shared.akamai.steamstatic.com\/store_item_assets\/steam\/apps\/1145350\/capsule_231x87.jpg","metascore":"94","platforms":{"windows":true,"mac":true,"linux":false},"streamingvideo":false,"controller_support":"full"},
        {"type":"app","name":"Hades","id":1145360,"price":{"currency":"USD","initial":2499,"final":2499},"tiny_image":"https:\/\/shared.akamai.steamstatic.com\/store_item_assets\/steam\/apps\/1145360\/capsule_231x87.jpg","metascore":"93","platforms":{"windows":true,"mac":true,"linux":false},"streamingvideo":false,"controller_support":"full"},
        {"type":"app","name":"Hades' Star","id":755800,"tiny_image":"https:\/\/shared.akamai.steamstatic.com\/store_item_assets\/steam\/apps\/755800\/capsule_231x87.jpg","metascore":"","platforms":{"windows":true,"mac":true,"linux":false},"streamingvideo":false}
    ]}"#;

    #[test]
    fn steam_urls_contain_the_app_id() {
        let urls = steam_urls(1145360);
        for url in &urls {
            assert!(url.contains("1145360"), "{url}");
            assert!(url.starts_with("https://"), "{url}");
        }
        assert!(urls[0].ends_with("library_hero.jpg"));
        assert!(urls[1].ends_with("library_600x900.jpg"));
        assert!(urls[2].ends_with("logo.png"));
    }

    #[test]
    fn store_search_url_encodes_the_name() {
        let url = store_search_url("Ori: Will of the Wisps & more");
        assert!(url.starts_with("https://store.steampowered.com/api/storesearch/?"), "{url}");
        assert!(url.contains("term=Ori%3A+Will+of+the+Wisps+%26+more"), "{url}");
        assert!(!url.contains(' '));
    }

    #[test]
    fn store_search_prefers_exact_case_insensitive_match() {
        assert_eq!(parse_store_search(HADES_SEARCH, "hades"), Some(1145360));
        assert_eq!(parse_store_search(HADES_SEARCH, "HADES II"), Some(1145350));
    }

    #[test]
    fn store_search_falls_back_to_first_result() {
        assert_eq!(parse_store_search(HADES_SEARCH, "Hades Something"), Some(1145350));
    }

    #[test]
    fn store_search_with_no_results_or_bad_json_is_none() {
        assert_eq!(parse_store_search(r#"{"total":0,"items":[]}"#, "Hades"), None);
        assert_eq!(parse_store_search("not json", "Hades"), None);
    }

    #[test]
    fn not_found_is_distinguished_from_network_errors() {
        assert!(is_not_found(&not_found_error("https://example.invalid/x")));
        assert!(!is_not_found(&AppError::Network("timed out".into())));
    }

    #[test]
    fn icon_pixels_keep_only_opaque_pixels() {
        // 2x2 BGRA: one opaque red, one opaque green, two transparent black.
        let bgra = [0, 0, 255, 255, 0, 255, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0];
        let img = icon_pixels_to_image(2, &bgra).unwrap();
        assert!(img.pixels().all(|p| p.0 == [255, 0, 0] || p.0 == [0, 255, 0]));
    }

    #[test]
    fn icon_pixels_without_alpha_are_all_used() {
        let bgra = [10, 20, 30, 0, 10, 20, 30, 0];
        let img = icon_pixels_to_image(2, &bgra).unwrap();
        assert!(img.pixels().all(|p| p.0 == [30, 20, 10]));
        assert!(icon_pixels_to_image(2, &[]).is_none());
    }

    #[test]
    fn extracts_icon_of_a_system_exe() {
        let img = exe_icon_image(Path::new(r"C:\Windows\explorer.exe")).expect("explorer.exe has an icon");
        assert!(img.width() > 0 && img.height() > 0);
    }

    #[test]
    fn missing_exe_has_no_icon() {
        assert!(exe_icon_image(Path::new(r"C:\definitely\not\here.exe")).is_none());
    }
}
