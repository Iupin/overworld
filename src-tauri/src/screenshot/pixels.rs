//! A captured frame's pixels to an 8-bit sRGB picture, and that picture to PNG.
//!
//! SDR screens are captured as 8-bit BGRA, which only needs reordering. HDR screens are
//! captured as 16-bit float scRGB (linear, sRGB primaries, 1.0 = 80 nits), so the SDR
//! picture is made the way Windows shows SDR content on that screen: the SDR white level
//! (Settings → Display → HDR → "SDR content brightness") becomes white, everything up to it
//! keeps its exact tone, and the sRGB curve is applied (a picture saved without it looks
//! washed out). An 8-bit SDR picture has nothing above white, so brighter HDR highlights
//! become white: scaled down together on their brightest channel, so a bright orange stays
//! orange rather than turning yellow or white. Colours outside sRGB are clipped.

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};

use crate::error::{AppError, Result};

/// The pixels of a captured frame, rows packed without padding.
#[derive(Debug, Clone, PartialEq)]
pub enum Pixels {
    /// 4 bytes per pixel: blue, green, red, alpha (alpha ignored).
    Bgra8(Vec<u8>),
    /// 8 bytes per pixel: red, green, blue, alpha as little-endian 16-bit floats, scRGB.
    /// `sdr_white_nits` is the screen's SDR white level.
    ScRgb16F { data: Vec<u8>, sdr_white_nits: f32 },
    /// 3 bytes per pixel: red, green, blue, sRGB (the FFmpeg fallback's decoded picture).
    Rgb8(Vec<u8>),
}

/// A captured picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
}

/// scRGB's 1.0, in nits.
const SCRGB_ONE_NITS: f32 = 80.0;

/// A little-endian IEEE half float to `f32`.
pub fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        0x1f if mantissa == 0.0 => sign * f32::INFINITY,
        0x1f => f32::NAN,
        e => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}

/// The sRGB curve, for a linear value in 0..=1.
fn srgb_encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

fn to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// One scRGB pixel (linear, 1.0 = 80 nits) to 8-bit sRGB for a screen whose SDR white is
/// `sdr_white_nits`. A pixel brighter than SDR white is scaled down on its brightest
/// channel, so its hue keeps its balance; negative and non-finite values count as 0.
pub fn scrgb_to_srgb8(rgb: [f32; 3], sdr_white_nits: f32) -> [u8; 3] {
    let scale = SCRGB_ONE_NITS / sdr_white_nits.max(1.0);
    let linear = rgb.map(|c| if c.is_finite() { (c * scale).max(0.0) } else { 0.0 });
    let peak = linear.iter().copied().fold(0.0f32, f32::max);
    let gain = if peak > 1.0 { 1.0 / peak } else { 1.0 };
    linear.map(|c| to_byte(srgb_encode(c * gain)))
}

/// The frame as packed 8-bit RGB, `width * height * 3` bytes. `InvalidInput` when the pixel
/// data is shorter than the size says.
pub fn to_rgb8(frame: &Frame) -> Result<Vec<u8>> {
    let pixels = frame.width as usize * frame.height as usize;
    let short = |have: usize, per: usize| {
        AppError::InvalidInput(format!(
            "the captured picture is incomplete ({have} bytes for {}x{} at {per} bytes a pixel)",
            frame.width, frame.height
        ))
    };
    match &frame.pixels {
        Pixels::Bgra8(data) => {
            let data = data.get(..pixels * 4).ok_or_else(|| short(data.len(), 4))?;
            Ok(data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect())
        }
        Pixels::ScRgb16F { data, sdr_white_nits } => {
            let data = data.get(..pixels * 8).ok_or_else(|| short(data.len(), 8))?;
            let half = |p: &[u8; 8], i: usize| half_to_f32(u16::from_le_bytes([p[2 * i], p[2 * i + 1]]));
            Ok(data
                .as_chunks::<8>()
                .0
                .iter()
                .flat_map(|p| scrgb_to_srgb8([half(p, 0), half(p, 1), half(p, 2)], *sdr_white_nits))
                .collect())
        }
        Pixels::Rgb8(data) => Ok(data.get(..pixels * 3).ok_or_else(|| short(data.len(), 3))?.to_vec()),
    }
}

/// The frame as a PNG file's bytes (8-bit RGB, fast compression: a 4K picture encodes in a
/// fraction of a second).
pub fn encode_png(frame: &Frame) -> Result<Vec<u8>> {
    if frame.width == 0 || frame.height == 0 {
        return Err(AppError::InvalidInput("the captured picture is empty".into()));
    }
    let rgb = to_rgb8(frame)?;
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(&rgb, frame.width, frame.height, ExtendedColorType::Rgb8)
        .map_err(|e| AppError::InvalidInput(format!("the picture could not be encoded as PNG: {e}")))?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `f32` to a half's bits (for whole test values only: exact for small integers and
    /// simple fractions).
    fn half(v: f32) -> u16 {
        if v == 0.0 {
            return 0;
        }
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let mantissa = ((bits >> 13) & 0x3ff) as u16;
        sign | ((exponent as u16) << 10) | mantissa
    }

    #[test]
    fn halves_decode() {
        assert_eq!(half_to_f32(0x0000), 0.0);
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0x7bff), 65504.0);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
        assert_eq!(half_to_f32(0x7c00), f32::INFINITY);
        assert!(half_to_f32(0x7e00).is_nan());
        for v in [0.25, 1.0, 2.5, 12.5, -3.0] {
            assert_eq!(half_to_f32(half(v)), v);
        }
    }

    #[test]
    fn sdr_white_on_an_hdr_screen_is_white_and_black_is_black() {
        // SDR white at 240 nits is 3.0 in scRGB.
        assert_eq!(scrgb_to_srgb8([3.0, 3.0, 3.0], 240.0), [255, 255, 255]);
        assert_eq!(scrgb_to_srgb8([0.0, 0.0, 0.0], 240.0), [0, 0, 0]);
        // At 80 nits SDR white is scRGB 1.0, as on an SDR screen.
        assert_eq!(scrgb_to_srgb8([1.0, 1.0, 1.0], 80.0), [255, 255, 255]);
    }

    #[test]
    fn sdr_content_keeps_its_tone_so_it_is_not_washed_out() {
        // 18% grey of SDR white at 200 nits: sRGB 118 (as on an SDR screen).
        let grey = 0.18 * 200.0 / 80.0;
        assert_eq!(scrgb_to_srgb8([grey, grey, grey], 200.0), [118, 118, 118]);
        // A pure SDR red stays pure red.
        assert_eq!(scrgb_to_srgb8([2.5 * 0.5, 0.0, 0.0], 200.0)[1..], [0, 0]);
    }

    #[test]
    fn highlights_become_white_keeping_their_hue() {
        let white = 200.0;
        let at = |nits: f32| scrgb_to_srgb8([nits / 80.0; 3], white)[0];
        let levels: Vec<u8> = [50.0, 100.0, 150.0, 199.0, 200.0, 600.0, 10_000.0].map(at).to_vec();
        assert!(levels.windows(2).all(|w| w[0] <= w[1]), "{levels:?}");
        assert!(at(199.0) < 255);
        assert_eq!(at(600.0), 255);
        // A bright orange stays orange (red 2x green), not yellow: green is not clipped on its own.
        let [r, g, b] = scrgb_to_srgb8([20.0, 10.0, 0.0], white);
        assert_eq!((r, b), (255, 0));
        assert_eq!(g, scrgb_to_srgb8([2.5, 1.25, 0.0], white)[1]);
        assert!(g < 200, "{g}");
    }

    #[test]
    fn out_of_range_values_never_panic() {
        for v in [f32::NAN, f32::INFINITY, -1.0, -0.0, 1e30] {
            let _ = scrgb_to_srgb8([v, 0.5, v], 240.0);
        }
        assert_eq!(scrgb_to_srgb8([-1.0, f32::NAN, 0.0], 240.0), [0, 0, 0]);
        // A white level of 0 is treated as 1 nit, not a division by zero.
        assert_eq!(scrgb_to_srgb8([1.0; 3], 0.0), [255; 3]);
    }

    #[test]
    fn bgra_becomes_rgb() {
        let frame = Frame {
            width: 2,
            height: 1,
            pixels: Pixels::Bgra8(vec![1, 2, 3, 255, 10, 20, 30, 0]),
        };
        assert_eq!(to_rgb8(&frame).unwrap(), [3, 2, 1, 30, 20, 10]);
    }

    #[test]
    fn scrgb_becomes_rgb() {
        let px = |r: f32, g: f32, b: f32| [half(r), half(g), half(b), half(1.0)].map(u16::to_le_bytes).concat();
        let frame = Frame {
            width: 2,
            height: 1,
            pixels: Pixels::ScRgb16F {
                data: [px(1.0, 0.0, 0.0), px(0.0, 0.0, 1.0)].concat(),
                sdr_white_nits: 80.0,
            },
        };
        assert_eq!(to_rgb8(&frame).unwrap(), [255, 0, 0, 0, 0, 255]);
    }

    #[test]
    fn incomplete_pixel_data_is_an_error() {
        let frame = Frame {
            width: 2,
            height: 2,
            pixels: Pixels::Bgra8(vec![0; 12]),
        };
        assert!(matches!(to_rgb8(&frame), Err(AppError::InvalidInput(m)) if m.contains("incomplete")));
        let empty = Frame { width: 0, height: 4, pixels: Pixels::Rgb8(vec![]) };
        assert!(encode_png(&empty).is_err());
    }

    #[test]
    fn the_png_has_the_frames_size_and_pixels() {
        let frame = Frame {
            width: 3,
            height: 2,
            pixels: Pixels::Bgra8((0..24).map(|i| i as u8 * 10).collect()),
        };
        let png = encode_png(&frame).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (3, 2));
        assert_eq!(decoded.into_raw(), to_rgb8(&frame).unwrap());
    }
}
