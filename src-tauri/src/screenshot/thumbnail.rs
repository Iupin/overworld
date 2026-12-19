//! A screenshot's thumbnail for its library card: a small JPEG in the app's thumbnails folder,
//! so a card never loads the full PNG. Made from the PNG with the `image` crate (no FFmpeg).

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::ImageFormat;

use crate::library::names::unique_path;

/// A thumbnail's width (as clips' are made); the height keeps the picture's proportions.
pub const WIDTH: u32 = 480;
/// JPEG quality (0-100).
const QUALITY: u8 = 82;

/// Makes the thumbnail of the screenshot `id` whose file is `png`: `<thumbs_dir>\screenshot-<id>.jpg`
/// (numbered if taken, so it never overwrites anything, also not a clip's thumbnail, which is
/// named after the clip). `None` (and no file left) if the PNG cannot be read or the JPEG
/// written.
pub fn make(png: &Path, thumbs_dir: &Path, id: i64) -> Option<PathBuf> {
    std::fs::create_dir_all(thumbs_dir).ok()?;
    let mut reader = image::ImageReader::open(png).ok()?;
    reader.set_format(ImageFormat::Png);
    let picture = reader.decode().ok()?;
    let small = if picture.width() > WIDTH {
        let height = (u64::from(picture.height()) * u64::from(WIDTH) / u64::from(picture.width())).max(1);
        picture.thumbnail_exact(WIDTH, u32::try_from(height).ok()?)
    } else {
        picture
    };
    let jpg = unique_path(thumbs_dir, &format!("screenshot-{id}"), "jpg", |p| p.exists());
    let written = File::create_new(&jpg).ok().and_then(|file| {
        let mut out = BufWriter::new(file);
        JpegEncoder::new_with_quality(&mut out, QUALITY).encode_image(&small.to_rgb8()).ok()?;
        out.into_inner().ok()?.sync_all().ok()
    });
    if written.is_none() {
        let _ = std::fs::remove_file(&jpg);
        return None;
    }
    Some(jpg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::screenshot_tests::png;

    #[test]
    fn a_thumbnail_is_a_small_jpeg_of_the_same_proportions() {
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("a.png");
        std::fs::write(&shot, png(1920, 1080)).unwrap();
        let thumbs = dir.path().join("thumbs");
        let jpg = make(&shot, &thumbs, 7).unwrap();
        assert_eq!(jpg, thumbs.join("screenshot-7.jpg"));
        let made = image::open(&jpg).unwrap();
        assert_eq!((made.width(), made.height()), (480, 270));
        assert_eq!(image::guess_format(&std::fs::read(&jpg).unwrap()).unwrap(), ImageFormat::Jpeg);
        // Never over an existing file.
        let again = make(&shot, &thumbs, 7).unwrap();
        assert_eq!(again, thumbs.join("screenshot-7 (2).jpg"));
    }

    #[test]
    fn a_small_screenshot_keeps_its_size() {
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("a.png");
        std::fs::write(&shot, png(200, 100)).unwrap();
        let made = image::open(make(&shot, dir.path(), 1).unwrap()).unwrap();
        assert_eq!((made.width(), made.height()), (200, 100));
    }

    #[test]
    fn a_file_that_is_not_a_picture_gives_none_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("a.png");
        std::fs::write(&shot, b"not a png").unwrap();
        let thumbs = dir.path().join("thumbs");
        assert_eq!(make(&shot, &thumbs, 1), None);
        assert_eq!(make(&dir.path().join("missing.png"), &thumbs, 2), None);
        assert_eq!(std::fs::read_dir(&thumbs).unwrap().count(), 0);
    }
}
