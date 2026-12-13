//! Extracting a colour palette from artwork.

use image::imageops::{self, FilterType};
use image::RgbImage;

/// An sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Colours of the default theme, also used when an image has no pixels.
pub const DEFAULT_DOMINANT: Rgb = Rgb(0x1b, 0x1d, 0x23);
pub const DEFAULT_ACCENT: Rgb = Rgb(0x7a, 0xa2, 0xf7);
pub const DEFAULT_SURFACE: Rgb = Rgb(0x11, 0x13, 0x18);
pub const TEXT: Rgb = Rgb(0xf2, 0xf2, 0xf2);

/// Images are downscaled to this width before counting colours.
const SAMPLE_WIDTH: u32 = 64;
/// A bucket whose colour spread (max - min channel) is below this counts as grey.
const GREY_CHROMA: u8 = 32;
/// The accent must be at least this far (RGB distance) from the dominant colour.
const ACCENT_MIN_DISTANCE: f64 = 100.0;
/// The accent bucket must hold at least 1 / ACCENT_MIN_SHARE of the pixels, to ignore noise.
const ACCENT_MIN_SHARE: u64 = 200;
/// Surface lightness ceiling (HSL).
const SURFACE_MAX_LIGHTNESS: f64 = 0.12;
/// WCAG AA contrast for normal text.
const MIN_CONTRAST: f64 = 4.5;

pub fn to_hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

/// WCAG 2 contrast ratio, 1.0 ..= 21.0.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn relative_luminance(c: Rgb) -> f64 {
    let lin = |v: u8| {
        let s = v as f64 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

#[derive(Clone, Copy, Default)]
struct Bucket {
    count: u32,
    sum: [u64; 3],
}

impl Bucket {
    fn mean(&self) -> Rgb {
        let n = self.count.max(1) as u64;
        let ch = |i: usize| (self.sum[i] / n) as u8;
        Rgb(ch(0), ch(1), ch(2))
    }
}

/// Returns (dominant, accent). Colours are counted in 4-bit-per-channel buckets on a copy
/// scaled to 64 px wide; each bucket is represented by the mean of its pixels.
pub fn extract(img: &RgbImage) -> (Rgb, Rgb) {
    if img.width() == 0 || img.height() == 0 {
        return (DEFAULT_DOMINANT, DEFAULT_ACCENT);
    }
    let scaled;
    let sample = if img.width() > SAMPLE_WIDTH {
        let height = (img.height() as u64 * SAMPLE_WIDTH as u64 / img.width() as u64).max(1) as u32;
        scaled = imageops::resize(img, SAMPLE_WIDTH, height, FilterType::Triangle);
        &scaled
    } else {
        img
    };

    let mut buckets = vec![Bucket::default(); 4096];
    for p in sample.pixels() {
        let [r, g, b] = p.0;
        let index = ((r as usize >> 4) << 8) | ((g as usize >> 4) << 4) | (b as usize >> 4);
        let bucket = &mut buckets[index];
        bucket.count += 1;
        bucket.sum[0] += r as u64;
        bucket.sum[1] += g as u64;
        bucket.sum[2] += b as u64;
    }
    let total = sample.width() as u64 * sample.height() as u64;
    let used: Vec<(u32, Rgb)> = buckets.iter().filter(|b| b.count > 0).map(|b| (b.count, b.mean())).collect();

    let dominant = used
        .iter()
        .filter(|(_, c)| chroma(*c) >= GREY_CHROMA)
        .max_by_key(|(count, _)| *count)
        .or_else(|| used.iter().max_by_key(|(count, _)| *count))
        .map(|(_, c)| *c)
        .unwrap_or(DEFAULT_DOMINANT);

    let accent = used
        .iter()
        .filter(|(count, c)| *count as u64 * ACCENT_MIN_SHARE >= total && distance(*c, dominant) >= ACCENT_MIN_DISTANCE)
        .max_by_key(|(count, c)| (chroma(*c), *count))
        .map(|(_, c)| *c)
        .unwrap_or(dominant);

    (dominant, accent)
}

/// Returns (dominant, accent, surface, text): surface is the dominant colour darkened to
/// HSL lightness <= 0.12, text is #f2f2f2, and the accent is lightened until it reaches
/// WCAG AA contrast (4.5) against the surface.
pub fn build_theme_colors(dominant: Rgb, accent: Rgb) -> (Rgb, Rgb, Rgb, Rgb) {
    let (h, s, l) = to_hsl(dominant);
    let mut target = l.min(SURFACE_MAX_LIGHTNESS);
    let mut surface = from_hsl(h, s, target);
    // Rounding to 8-bit channels can land just above the ceiling; step down until it doesn't.
    while (lightness(surface) > SURFACE_MAX_LIGHTNESS || contrast_ratio(TEXT, surface) < MIN_CONTRAST) && target > 0.0 {
        target = (target - 0.005).max(0.0);
        surface = from_hsl(h, s, target);
    }

    let (ah, a_s, mut al) = to_hsl(accent);
    let mut lifted = accent;
    // Terminates: at lightness 1.0 the accent is white, which contrasts >= 12 with any surface.
    while contrast_ratio(lifted, surface) < MIN_CONTRAST && al < 1.0 {
        al = (al + 0.02).min(1.0);
        lifted = from_hsl(ah, a_s, al);
    }

    (dominant, lifted, surface, TEXT)
}

fn chroma(c: Rgb) -> u8 {
    c.0.max(c.1).max(c.2) - c.0.min(c.1).min(c.2)
}

fn distance(a: Rgb, b: Rgb) -> f64 {
    let d = |x: u8, y: u8| (x as f64 - y as f64).powi(2);
    (d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)).sqrt()
}

fn lightness(c: Rgb) -> f64 {
    to_hsl(c).2
}

/// HSL with hue in degrees and saturation/lightness in 0..=1.
fn to_hsl(c: Rgb) -> (f64, f64, f64) {
    let (r, g, b) = (c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> Rgb {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let ch = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgb(ch(r), ch(g), ch(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Rgb = Rgb(255, 255, 255);
    const BLACK: Rgb = Rgb(0, 0, 0);

    fn near(a: Rgb, b: Rgb, tolerance: i16) -> bool {
        let d = |x: u8, y: u8| (x as i16 - y as i16).abs() <= tolerance;
        d(a.0, b.0) && d(a.1, b.1) && d(a.2, b.2)
    }

    #[test]
    fn contrast_of_white_on_black_is_21() {
        assert!((contrast_ratio(WHITE, BLACK) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(BLACK, WHITE) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(WHITE, WHITE) - 1.0).abs() < 0.01);
    }

    #[test]
    fn hex_is_lowercase_rrggbb() {
        assert_eq!(to_hex(Rgb(255, 0, 128)), "#ff0080");
        assert_eq!(to_hex(Rgb(1, 2, 3)), "#010203");
    }

    #[test]
    fn solid_image_dominant_is_that_colour() {
        let img = RgbImage::from_pixel(200, 100, image::Rgb([200, 30, 30]));
        let (dominant, _) = extract(&img);
        assert!(near(dominant, Rgb(200, 30, 30), 16), "{dominant:?}");
    }

    #[test]
    fn mostly_blue_image_with_orange_gives_blue_dominant_and_orange_accent() {
        // Left 70 % dark blue, right 30 % orange.
        let img = RgbImage::from_fn(200, 100, |x, _| {
            if x < 140 {
                image::Rgb([20, 30, 90])
            } else {
                image::Rgb([240, 140, 20])
            }
        });
        let (dominant, accent) = extract(&img);
        assert!(dominant.2 > dominant.0 + 30 && dominant.2 > dominant.1 + 30, "dominant {dominant:?}");
        assert!(accent.0 > 180 && accent.1 > 90 && accent.2 < 80, "accent {accent:?}");
    }

    #[test]
    fn grey_image_still_yields_a_palette() {
        let img = RgbImage::from_pixel(10, 10, image::Rgb([128, 128, 128]));
        let (dominant, _) = extract(&img);
        assert!(near(dominant, Rgb(128, 128, 128), 16), "{dominant:?}");
    }

    #[test]
    fn empty_image_does_not_panic() {
        let _ = extract(&RgbImage::new(0, 0));
    }

    #[test]
    fn built_colours_meet_wcag_aa_against_surface() {
        let inputs = [
            (WHITE, WHITE),
            (BLACK, BLACK),
            (Rgb(128, 128, 128), Rgb(128, 128, 128)),
            (Rgb(200, 30, 30), Rgb(20, 30, 90)),
            (Rgb(0, 255, 0), Rgb(0, 0, 255)),
        ];
        for (dominant, accent) in inputs {
            let (d, a, surface, text) = build_theme_colors(dominant, accent);
            assert_eq!(d, dominant);
            assert_eq!(text, Rgb(0xf2, 0xf2, 0xf2));
            assert!(lightness(surface) <= 0.12, "surface {surface:?} for {dominant:?}");
            assert!(contrast_ratio(text, surface) >= 4.5, "text on {surface:?}");
            assert!(contrast_ratio(a, surface) >= 4.5, "accent {a:?} on {surface:?}");
        }
    }
}
