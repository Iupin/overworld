//! A screenshot's thumbnail for its library card: a small JPEG in the app's thumbnails folder,
//! so a card never loads the full PNG. Made from the PNG with the `image` crate (no FFmpeg).

use std::collections::BTreeSet;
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
    try_make(png, thumbs_dir, id).ok()
}

/// [`make`], saying why when it could not be made.
pub fn try_make(png: &Path, thumbs_dir: &Path, id: i64) -> Result<PathBuf, String> {
    std::fs::create_dir_all(thumbs_dir).map_err(|e| format!("cannot create the thumbnails folder: {e}"))?;
    let mut reader = image::ImageReader::open(png).map_err(|e| format!("cannot open the file: {e}"))?;
    reader.set_format(ImageFormat::Png);
    let picture = reader.decode().map_err(|e| format!("not a readable PNG: {e}"))?;
    let small = if picture.width() > WIDTH {
        let height = (u64::from(picture.height()) * u64::from(WIDTH) / u64::from(picture.width())).max(1);
        let height = u32::try_from(height).map_err(|_| "the picture is too tall".to_string())?;
        picture.thumbnail_exact(WIDTH, height)
    } else {
        picture
    };
    let jpg = unique_path(thumbs_dir, &format!("screenshot-{id}"), "jpg", |p| p.exists());
    let written = File::create_new(&jpg).map_err(|e| e.to_string()).and_then(|file| {
        let mut out = BufWriter::new(file);
        JpegEncoder::new_with_quality(&mut out, QUALITY)
            .encode_image(&small.to_rgb8())
            .map_err(|e| e.to_string())?;
        out.into_inner().map_err(|e| e.to_string())?.sync_all().map_err(|e| e.to_string())
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&jpg);
        return Err(format!("cannot write the thumbnail: {e}"));
    }
    Ok(jpg)
}

/// The thumbnail `made` for `id`, or `None`; a failure is logged (`log`) with its reason the
/// first time only for each screenshot (`said` remembers them across rounds), so a log says
/// why a card has no picture without repeating it at every rescan.
pub fn note_failure(made: Result<PathBuf, String>, id: i64, png: &Path, said: &mut BTreeSet<i64>, log: impl FnOnce(&str)) -> Option<PathBuf> {
    match made {
        Ok(jpg) => Some(jpg),
        Err(why) => {
            if said.insert(id) {
                let file = png.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                log(&format!("no thumbnail for screenshot {id} ({file}): {why}"));
            }
            None
        }
    }
}

/// [`make`] in Windows' background mode (low CPU and I/O priority), so decoding a 4K PNG right
/// after an in-game screenshot does not compete with the game and the recorder. Only the
/// picture is made in it: the mode ends before the caller touches the library, whose lock a
/// low-priority thread must never hold (the next screenshot's row, before its feedback, waits
/// for that lock).
pub fn make_in_background(png: &Path, thumbs_dir: &Path, id: i64) -> Result<PathBuf, String> {
    in_background_mode(set_thread_background, || try_make(png, thumbs_dir, id))
}

/// Runs `work` with `set_mode(true)` before and `set_mode(false)` after, also when `work`
/// panics.
pub fn in_background_mode<T>(set_mode: impl Fn(bool), work: impl FnOnce() -> T) -> T {
    struct Leave<F: Fn(bool)>(F);
    impl<F: Fn(bool)> Drop for Leave<F> {
        fn drop(&mut self) {
            (self.0)(false);
        }
    }
    set_mode(true);
    let _leave = Leave(set_mode);
    work()
}

/// Turns Windows' background mode on or off for the calling thread (as the Medal import does).
fn set_thread_background(on: bool) {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
    };
    let mode = if on { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_MODE_BACKGROUND_END };
    // SAFETY: the pseudo-handle of the calling thread is always valid.
    if let Err(e) = unsafe { SetThreadPriority(GetCurrentThread(), mode) } {
        crate::applog::warn(&format!("cannot change the screenshot thumbnails' priority: {e}"));
    }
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
    fn background_mode_ends_with_the_work_also_when_it_panics() {
        let log = std::cell::RefCell::new(Vec::new());
        let set = |on: bool| log.borrow_mut().push(if on { "on" } else { "off" });
        let made = in_background_mode(set, || {
            log.borrow_mut().push("work");
            5
        });
        assert_eq!(made, 5);
        assert_eq!(*log.borrow(), ["on", "work", "off"]);
        log.borrow_mut().clear();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            in_background_mode(set, || -> () { panic!("decode blew up (expected by this test)") })
        }));
        assert!(panicked.is_err());
        assert_eq!(*log.borrow(), ["on", "off"]);
    }

    #[test]
    fn the_library_is_written_only_after_background_mode_has_ended() {
        use crate::library::backfill::{fill_screenshot_thumbnails, Tries};
        use std::cell::Cell;
        let dir = tempfile::tempdir().unwrap();
        let lib = crate::library::Library::open_in_memory().unwrap();
        let folder = dir.path().join("Ember Run").join("Screenshots");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.png"), png(8, 8)).unwrap();
        lib.rescan(dir.path(), |_| None).unwrap();
        let background = Cell::new(false);
        let seen_in_background = Cell::new(None);
        let thumbs = dir.path().join("thumbs");
        let filled = fill_screenshot_thumbnails(
            &lib,
            &mut Tries::new(),
            |shot| in_background_mode(|on| background.set(on), || make(&shot.path, &thumbs, shot.id)),
            // Told after the thumbnail was stored.
            |_| seen_in_background.set(Some(background.get())),
        )
        .unwrap();
        assert_eq!(filled.changed, 1);
        assert_eq!(seen_in_background.get(), Some(false), "the store ran at normal priority");
        assert!(lib.list_screenshots().unwrap()[0].thumbnail_path.is_some());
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
        // With the reason.
        assert!(try_make(&shot, &thumbs, 1).unwrap_err().starts_with("not a readable PNG"));
        assert!(try_make(&dir.path().join("missing.png"), &thumbs, 2).unwrap_err().starts_with("cannot open the file"));
    }

    #[test]
    fn a_failure_is_logged_once_per_screenshot_with_its_reason() {
        let mut said = BTreeSet::new();
        let mut lines = Vec::new();
        let png = Path::new("D:\\Shots\\broken.png");
        for _ in 0..3 {
            let got = note_failure(Err("not a readable PNG: bad header".into()), 4, png, &mut said, |l| lines.push(l.to_string()));
            assert_eq!(got, None);
        }
        assert_eq!(lines, ["no thumbnail for screenshot 4 (broken.png): not a readable PNG: bad header"]);
        // Another screenshot is told about too; a made one gives its picture and no line.
        note_failure(Err("x".into()), 5, png, &mut said, |l| lines.push(l.to_string()));
        let jpg = PathBuf::from("t.jpg");
        assert_eq!(note_failure(Ok(jpg.clone()), 6, png, &mut said, |l| lines.push(l.to_string())), Some(jpg));
        assert_eq!(lines.len(), 2);
    }
}
