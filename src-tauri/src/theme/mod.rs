//! Theming the UI from a game's artwork.

pub mod artwork;
pub mod palette;

use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};

use crate::error::Result;
use artwork::{Download, SearchMatch};
use crate::types::{Game, Theme};
use palette::Rgb;

const THEME_FILE: &str = "theme.json";
const SEARCH_FILE: &str = "search.json";
/// File names of the hero, cover and logo, in `artwork::steam_urls` order.
const ARTWORK_FILES: [&str; 3] = ["hero.jpg", "cover.jpg", "logo.png"];
/// Longest readable prefix kept in a cache folder name.
const CACHE_KEY_PREFIX_LEN: usize = 48;

pub fn default_theme() -> Theme {
    Theme {
        game_id: None,
        dominant: palette::to_hex(palette::DEFAULT_DOMINANT),
        accent: palette::to_hex(palette::DEFAULT_ACCENT),
        surface: palette::to_hex(palette::DEFAULT_SURFACE),
        text: palette::to_hex(palette::TEXT),
        hero_path: None,
        cover_path: None,
        logo_path: None,
    }
}

/// The game's theme, from its Steam artwork, else its exe icon, else the default colours.
/// Never errors. Cached under `cache_dir` unless a download failed transiently.
pub async fn theme_for(game: &Game, cache_dir: &Path) -> Theme {
    theme_for_with(game, cache_dir, |url: String, dest: PathBuf| async move {
        artwork::download(&url, &dest).await
    })
    .await
}

/// [`theme_for`] with the download step injected: `fetch(url, dest)` writes the body of
/// `url` to `dest` and reports `Saved`, `Missing` (HTTP 404/410) or `Failed` (retry later).
/// Store-search JSON also goes through `fetch` (to a file in the game's cache folder).
///
/// The theme is cached only when nothing failed transiently; otherwise it is returned
/// (pointing at whatever did download) but `theme.json` is not written, so the next
/// sighting retries.
pub(crate) async fn theme_for_with<F, Fut>(game: &Game, cache_dir: &Path, fetch: F) -> Theme
where
    F: Fn(String, PathBuf) -> Fut,
    Fut: Future<Output = Download>,
{
    let dir = cache_dir.join(cache_key(&game.id));
    let mut network_failed = false;
    let mut paths: [Option<PathBuf>; 3] = [None, None, None];

    if fs::create_dir_all(&dir).is_ok() {
        let app_id = match game.steam_app_id {
            Some(id) => Some(id),
            None => match search_app_id(&fetch, &game.name, &dir).await {
                Fetched::Got(id) => Some(id),
                Fetched::Missing => None,
                Fetched::Failed => {
                    network_failed = true;
                    None
                }
            },
        };
        if let Some(app_id) = app_id {
            let [hero, cover, logo] = artwork::steam_urls(app_id);
            let [hero_file, cover_file, logo_file] = ARTWORK_FILES.map(|f| dir.join(f));
            let results = tokio::join!(
                fetch_file(&fetch, hero, hero_file),
                fetch_file(&fetch, cover, cover_file),
                fetch_file(&fetch, logo, logo_file),
            );
            for (slot, result) in paths.iter_mut().zip([results.0, results.1, results.2]) {
                match result {
                    Fetched::Got(path) => *slot = Some(path),
                    Fetched::Missing => {}
                    Fetched::Failed => network_failed = true,
                }
            }
        }
    }

    // Every downloaded file must be an image; a body that is not (an error or sign-in
    // page served with 200) is a transient failure. The palette comes from the hero,
    // else the cover.
    let mut colours = None;
    for (index, slot) in paths.iter_mut().enumerate() {
        let Some(path) = slot.clone() else { continue };
        let want_palette = index < 2 && colours.is_none();
        match blocking(move || check_image(&path, want_palette)).await {
            Some(palette) => colours = colours.or(palette),
            None => {
                remove_quietly(slot);
                network_failed = true;
            }
        }
    }
    if colours.is_none() {
        colours = icon_colours(&game.install_dir).await;
    }

    let mut theme = default_theme();
    theme.game_id = Some(game.id.clone());
    if let Some((dominant, accent)) = colours {
        let (dominant, accent, surface, text) = palette::build_theme_colors(dominant, accent);
        theme.dominant = palette::to_hex(dominant);
        theme.accent = palette::to_hex(accent);
        theme.surface = palette::to_hex(surface);
        theme.text = palette::to_hex(text);
    }
    let nothing_downloaded = paths.iter().all(Option::is_none);
    [theme.hero_path, theme.cover_path, theme.logo_path] = paths;

    if !network_failed {
        // A theme that cannot be cached is still usable; it is rebuilt next time.
        let _ = write_cache(&dir, &theme);
    } else if nothing_downloaded {
        // Not cached, so the next sighting retries; leave no empty folder behind.
        let _ = fs::remove_dir(&dir);
    }
    // Otherwise the files that did download stay (the returned theme points at them) and
    // are overwritten by the retry; only theme.json is withheld.
    theme
}

/// The theme stored by [`theme_for`], if present, for this game, and its images still exist.
pub fn cached(game_id: &str, cache_dir: &Path) -> Option<Theme> {
    let text = fs::read_to_string(cache_dir.join(cache_key(game_id)).join(THEME_FILE)).ok()?;
    let theme: Theme = serde_json::from_str(&text).ok()?;
    let images_present = [&theme.hero_path, &theme.cover_path, &theme.logo_path]
        .into_iter()
        .flatten()
        .all(|p| p.is_file());
    (theme.game_id.as_deref() == Some(game_id) && images_present).then_some(theme)
}

/// Outcome of one download: got it, permanently missing (404), or failed (retry later).
enum Fetched<T> {
    Got(T),
    Missing,
    Failed,
}

async fn fetch_file<F, Fut>(fetch: &F, url: String, dest: PathBuf) -> Fetched<PathBuf>
where
    F: Fn(String, PathBuf) -> Fut,
    Fut: Future<Output = Download>,
{
    match fetch(url, dest.clone()).await {
        Download::Saved => Fetched::Got(dest),
        Download::Missing => Fetched::Missing,
        Download::Failed(_) => Fetched::Failed,
    }
}

/// Looks the name up in Steam's store search. No match counts as `Missing`.
async fn search_app_id<F, Fut>(fetch: &F, name: &str, dir: &Path) -> Fetched<u32>
where
    F: Fn(String, PathBuf) -> Fut,
    Fut: Future<Output = Download>,
{
    match fetch_file(fetch, artwork::store_search_url(name), dir.join(SEARCH_FILE)).await {
        Fetched::Got(path) => {
            let json = fs::read_to_string(&path);
            let _ = fs::remove_file(&path);
            let Ok(json) = json else { return Fetched::Failed };
            match artwork::search_match(&json, name) {
                SearchMatch::Found(id) => Fetched::Got(id),
                SearchMatch::NoMatch => Fetched::Missing,
                SearchMatch::Unreadable => Fetched::Failed,
            }
        }
        Fetched::Missing => Fetched::Missing,
        Fetched::Failed => Fetched::Failed,
    }
}

/// Checks that a downloaded file is an image (format detected from its contents).
/// `None`: not an image. `Some(palette)`: an image, with its palette when `want_palette`
/// (which also requires it to decode fully).
fn check_image(path: &Path, want_palette: bool) -> Option<Option<(Rgb, Rgb)>> {
    // `ImageReader::new` (unlike `open`) does not fall back to the file extension, so a
    // non-image body saved as `logo.png` is not taken for a PNG.
    let file = std::io::BufReader::new(fs::File::open(path).ok()?);
    let reader = image::ImageReader::new(file).with_guessed_format().ok()?;
    reader.format()?;
    if !want_palette {
        return Some(None);
    }
    let image = reader.decode().ok()?;
    Some(Some(palette::extract(&image.to_rgb8())))
}

/// Palette of the exe's icon, when `install_dir` is an `.exe` file (manual games).
async fn icon_colours(install_dir: &Path) -> Option<(Rgb, Rgb)> {
    let is_exe = install_dir.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && install_dir.is_file();
    if !is_exe {
        return None;
    }
    let exe = install_dir.to_path_buf();
    blocking(move || artwork::exe_icon_image(&exe).map(|img| palette::extract(&img))).await
}

/// Runs CPU-bound or blocking work off the async executor.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok().flatten()
}

fn remove_quietly(slot: &mut Option<PathBuf>) {
    if let Some(path) = slot.take() {
        let _ = fs::remove_file(path);
    }
}

fn write_cache(dir: &Path, theme: &Theme) -> Result<()> {
    let json = serde_json::to_vec_pretty(theme).map_err(std::io::Error::from)?;
    let part = dir.join(format!("{THEME_FILE}.part"));
    let written = fs::write(&part, json).and_then(|()| fs::rename(&part, dir.join(THEME_FILE)));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    Ok(written?)
}

/// Folder name for a game id: a readable, filesystem-safe prefix plus a stable hash of the
/// full id, so ids that sanitize alike (or are very long) still get distinct folders.
fn cache_key(game_id: &str) -> String {
    let readable: String = game_id
        .chars()
        .take(CACHE_KEY_PREFIX_LEN)
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    format!("{readable}-{:016x}", fnv1a(game_id.as_bytes()))
}

/// 64-bit FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| (hash ^ *b as u64).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::error::AppError;
    use crate::types::GameSource;

    fn steam_game() -> Game {
        Game {
            id: "steam:1145360".into(),
            name: "Hades".into(),
            install_dir: PathBuf::from(r"C:\Games\Hades"),
            source: GameSource::Steam,
            steam_app_id: Some(1145360),
        }
    }

    fn epic_game() -> Game {
        Game {
            id: "epic:Hades".into(),
            name: "Hades".into(),
            install_dir: PathBuf::from(r"C:\Games\Epic\Hades"),
            source: GameSource::Epic,
            steam_app_id: None,
        }
    }

    fn write_png(dest: &Path, colour: [u8; 3]) {
        image::RgbImage::from_pixel(120, 40, image::Rgb(colour))
            .save_with_format(dest, image::ImageFormat::Png)
            .unwrap();
    }

    fn assert_default_colours(theme: &Theme) {
        let d = default_theme();
        assert_eq!(
            (&theme.dominant, &theme.accent, &theme.surface, &theme.text),
            (&d.dominant, &d.accent, &d.surface, &d.text)
        );
    }

    #[test]
    fn default_theme_values() {
        let t = default_theme();
        assert_eq!(t.game_id, None);
        assert_eq!(t.dominant, "#1b1d23");
        assert_eq!(t.accent, "#7aa2f7");
        assert_eq!(t.surface, "#111318");
        assert_eq!(t.text, "#f2f2f2");
        assert_eq!((t.hero_path, t.cover_path, t.logo_path), (None, None, None));
    }

    /// What the fake network answers for a URL.
    #[derive(Clone, Copy)]
    enum Reply {
        Png([u8; 3]),
        Body(&'static str),
        Missing,
        Offline,
    }

    const HADES_SEARCH: &str =
        r#"{"total":2,"items":[{"type":"app","name":"Hades II","id":1145350},{"type":"app","name":"Hades","id":1145360}]}"#;

    /// A fetch closure answering from `script`, never touching the network.
    fn scripted(script: impl Fn(&str) -> Reply) -> impl Fn(String, PathBuf) -> std::future::Ready<Download> {
        move |url: String, dest: PathBuf| {
            std::future::ready(match script(&url) {
                Reply::Png(colour) => {
                    write_png(&dest, colour);
                    Download::Saved
                }
                Reply::Body(body) => {
                    std::fs::write(&dest, body).unwrap();
                    Download::Saved
                }
                Reply::Missing => Download::Missing,
                Reply::Offline => Download::Failed(AppError::Network("offline".into())),
            })
        }
    }

    fn is_hero(url: &str) -> bool {
        url.ends_with("library_hero.jpg")
    }

    fn is_logo(url: &str) -> bool {
        url.ends_with("logo.png")
    }

    #[tokio::test]
    async fn cached_round_trips_a_theme_written_by_theme_for() {
        let cache = tempfile::tempdir().unwrap();
        let requested = Mutex::new(Vec::new());
        let fetch = scripted(|url| {
            requested.lock().unwrap().push(url.to_string());
            if is_logo(url) { Reply::Missing } else { Reply::Png([200, 30, 30]) }
        });
        let theme = theme_for_with(&steam_game(), cache.path(), fetch).await;

        assert_eq!(theme.game_id.as_deref(), Some("steam:1145360"));
        assert_ne!(theme.dominant, default_theme().dominant);
        assert!(theme.hero_path.as_ref().is_some_and(|p| p.is_file()));
        assert!(theme.cover_path.as_ref().is_some_and(|p| p.is_file()));
        assert_eq!(theme.logo_path, None, "a 404 logo is definitively absent");
        assert!(requested.lock().unwrap().iter().all(|u| u.contains("1145360")));

        assert_eq!(cached("steam:1145360", cache.path()), Some(theme));
        assert_eq!(cached("steam:1", cache.path()), None);
    }

    #[tokio::test]
    async fn non_steam_game_uses_store_search_through_the_same_fetch() {
        let cache = tempfile::tempdir().unwrap();
        let requested = Mutex::new(Vec::new());
        let fetch = scripted(|url| {
            requested.lock().unwrap().push(url.to_string());
            if url.contains("storesearch") { Reply::Body(HADES_SEARCH) } else { Reply::Png([20, 30, 90]) }
        });
        let theme = theme_for_with(&epic_game(), cache.path(), fetch).await;

        let requested = requested.into_inner().unwrap();
        assert!(requested[0].contains("storesearch"));
        assert!(requested[1..].iter().all(|u| u.contains("/1145360/")), "{requested:?}");
        assert_eq!(theme.game_id.as_deref(), Some("epic:Hades"));
        assert!(theme.logo_path.is_some());
        assert_eq!(cached("epic:Hades", cache.path()), Some(theme));
    }

    #[tokio::test]
    async fn store_search_without_an_exact_match_fetches_no_artwork() {
        let cache = tempfile::tempdir().unwrap();
        let mut game = epic_game();
        game.name = "Hades Something".into();
        let requested = Mutex::new(Vec::new());
        let fetch = scripted(|url| {
            requested.lock().unwrap().push(url.to_string());
            if url.contains("storesearch") { Reply::Body(HADES_SEARCH) } else { Reply::Png([20, 30, 90]) }
        });
        let theme = theme_for_with(&game, cache.path(), fetch).await;

        assert_eq!(requested.into_inner().unwrap().len(), 1, "only the search is requested");
        assert_default_colours(&theme);
        assert_eq!(cached("epic:Hades", cache.path()), Some(theme), "no match is definitive");
    }

    #[tokio::test]
    async fn fetch_failure_gives_default_colours_and_writes_nothing() {
        let cache = tempfile::tempdir().unwrap();
        for game in [steam_game(), epic_game()] {
            let theme = theme_for_with(&game, cache.path(), scripted(|_| Reply::Offline)).await;
            assert_default_colours(&theme);
            assert_eq!(theme.game_id.as_deref(), Some(game.id.as_str()));
            assert_eq!(cached(&game.id, cache.path()), None);
        }
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0, "cache dir must stay empty");
    }

    #[tokio::test]
    async fn partial_network_failure_is_returned_but_not_cached_and_retry_succeeds() {
        let cache = tempfile::tempdir().unwrap();
        let fetch = scripted(|url| if is_hero(url) { Reply::Offline } else { Reply::Png([200, 30, 30]) });
        let theme = theme_for_with(&steam_game(), cache.path(), fetch).await;

        assert_ne!(theme.dominant, default_theme().dominant, "colours from the cover");
        assert_eq!(theme.hero_path, None);
        assert!(theme.cover_path.as_ref().is_some_and(|p| p.is_file()), "returned paths must exist");
        assert!(theme.logo_path.as_ref().is_some_and(|p| p.is_file()), "returned paths must exist");
        assert_eq!(cached("steam:1145360", cache.path()), None, "retry on next sighting");

        let retried = theme_for_with(&steam_game(), cache.path(), scripted(|_| Reply::Png([20, 30, 90]))).await;
        assert!(retried.hero_path.as_ref().is_some_and(|p| p.is_file()));
        assert_eq!(cached("steam:1145360", cache.path()), Some(retried.clone()));
        assert_ne!(retried.dominant, theme.dominant, "retry overwrote the earlier files");
    }

    #[tokio::test]
    async fn undecodable_hero_counts_as_a_transient_failure() {
        let cache = tempfile::tempdir().unwrap();
        let fetch = scripted(|url| if is_hero(url) { Reply::Body("<html>proxy error</html>") } else { Reply::Png([200, 30, 30]) });
        let theme = theme_for_with(&steam_game(), cache.path(), fetch).await;

        assert_ne!(theme.dominant, default_theme().dominant, "colours from the cover");
        assert_eq!(theme.hero_path, None);
        assert_eq!(cached("steam:1145360", cache.path()), None);
    }

    #[tokio::test]
    async fn logo_that_is_not_an_image_counts_as_a_transient_failure() {
        let cache = tempfile::tempdir().unwrap();
        let fetch = scripted(|url| if is_logo(url) { Reply::Body("<html>rate limited</html>") } else { Reply::Png([200, 30, 30]) });
        let theme = theme_for_with(&steam_game(), cache.path(), fetch).await;

        assert_eq!(theme.logo_path, None);
        assert_eq!(cached("steam:1145360", cache.path()), None);
    }

    #[tokio::test]
    async fn unparseable_search_reply_counts_as_a_transient_failure() {
        let cache = tempfile::tempdir().unwrap();
        let fetch = scripted(|url| {
            if url.contains("storesearch") { Reply::Body("<html>Sign in to the Wi-Fi</html>") } else { Reply::Png([200, 30, 30]) }
        });
        let theme = theme_for_with(&epic_game(), cache.path(), fetch).await;

        assert_default_colours(&theme);
        assert_eq!(cached("epic:Hades", cache.path()), None);
    }

    #[tokio::test]
    async fn no_artwork_anywhere_caches_the_default_so_it_is_not_refetched() {
        let cache = tempfile::tempdir().unwrap();
        let theme = theme_for_with(&steam_game(), cache.path(), scripted(|_| Reply::Missing)).await;
        assert_default_colours(&theme);
        assert_eq!(theme.game_id.as_deref(), Some("steam:1145360"));
        assert_eq!(cached("steam:1145360", cache.path()), Some(theme));
    }

    #[tokio::test]
    async fn manual_exe_without_artwork_uses_its_icon_colours() {
        let cache = tempfile::tempdir().unwrap();
        let game = Game {
            id: r"manual:c:\windows\explorer.exe".into(),
            name: "zz no such game zz".into(),
            install_dir: PathBuf::from(r"C:\Windows\explorer.exe"),
            source: GameSource::Manual,
            steam_app_id: None,
        };
        let fetch = scripted(|url| if url.contains("storesearch") { Reply::Body(r#"{"total":0,"items":[]}"#) } else { Reply::Missing });
        let theme = theme_for_with(&game, cache.path(), fetch).await;
        assert_ne!(theme.dominant, default_theme().dominant, "icon colours expected");
        assert_eq!(cached(&game.id, cache.path()), Some(theme));
    }

    #[test]
    fn cache_keys_are_filesystem_safe_and_distinct() {
        let a = cache_key(r"manual:c:\games\a b.exe");
        let b = cache_key(r"manual:c:\games\a_b.exe");
        assert_ne!(a, b);
        for key in [&a, &b, &cache_key("steam:1145360")] {
            assert!(key.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)), "{key}");
        }
    }
}
