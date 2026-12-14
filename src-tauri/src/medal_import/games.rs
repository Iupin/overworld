//! Which Overworld game a Medal game becomes, once per game and with no question asked:
//! an installed game (Steam/Epic/manual catalogue) by normalised name, else a game already in
//! the library, else an exact normalised-name match in Steam's store search (at most about one
//! request a second, backing off on HTTP 429), else Medal's name as a game of its own without
//! artwork (`folder:<name>`, what a rescan of that folder would give).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::desktop;
use crate::library::names::sanitize_file_name;
use crate::theme::artwork::{normalise_name, search_match, store_search_url, strip_punctuation, SearchMatch};
use crate::types::{Game, GameSource};

/// Least time between two store searches.
pub const SEARCH_INTERVAL: Duration = Duration::from_secs(1);
/// Largest store reply read (bytes).
const REPLY_LIMIT: usize = 1024 * 1024;
/// Waits after an HTTP 429, one per retry; then the game is left unmatched.
pub const BACKOFF: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(10)];

/// How a game was matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchedBy {
    Installed,
    Library,
    Store,
    /// Medal's own name, no artwork.
    Unmatched,
    /// Medal's desktop recordings: the "Desktop" entry.
    Desktop,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GameChoice {
    pub game: Game,
    pub by: MatchedBy,
}

impl GameChoice {
    /// Whether the game's artwork is fetched (every match; not Medal-only names or Desktop).
    pub fn wants_artwork(&self) -> bool {
        matches!(self.by, MatchedBy::Installed | MatchedBy::Library | MatchedBy::Store)
    }
}

fn same_name(a: &str, b: &str) -> bool {
    let (na, nb) = (normalise_name(a), normalise_name(b));
    (!na.is_empty() && na == nb) || {
        let (sa, sb) = (strip_punctuation(a), strip_punctuation(b));
        !sa.is_empty() && sa == sb
    }
}

/// The game for Medal's `name` (and its `alt` name). `library` is the library's `(id, name)`
/// list; `search` looks a name up in Steam's store (an app id for an exact match).
pub fn choose(
    name: &str,
    alt: Option<&str>,
    installed: &[Game],
    library: &[(String, String)],
    search: &mut dyn FnMut(&str) -> Option<u32>,
) -> GameChoice {
    let names: Vec<&str> = std::iter::once(name).chain(alt).filter(|n| !n.trim().is_empty()).collect();
    if normalise_name(name) == "desktop" {
        return GameChoice { game: desktop::desktop_game(), by: MatchedBy::Desktop };
    }
    for n in &names {
        if let Some(game) = installed.iter().find(|g| same_name(&g.name, n)) {
            return GameChoice { game: game.clone(), by: MatchedBy::Installed };
        }
    }
    for n in &names {
        if let Some((id, lib_name)) = library.iter().find(|(_, g)| same_name(g, n)) {
            return GameChoice { game: library_game(id, lib_name), by: MatchedBy::Library };
        }
    }
    for n in &names {
        if let Some(app_id) = search(n) {
            let id = format!("steam:{app_id}");
            // A game the library already has under this id keeps its name there.
            let known = library.iter().find(|(lib_id, _)| *lib_id == id).map(|(_, n)| n.clone());
            return GameChoice {
                game: Game {
                    id,
                    name: known.unwrap_or_else(|| name.to_string()),
                    install_dir: PathBuf::new(),
                    source: GameSource::Steam,
                    steam_app_id: Some(app_id),
                },
                by: MatchedBy::Store,
            };
        }
    }
    GameChoice {
        game: Game {
            id: format!("folder:{}", sanitize_file_name(name).to_lowercase()),
            name: name.to_string(),
            install_dir: PathBuf::new(),
            source: GameSource::Manual,
            steam_app_id: None,
        },
        by: MatchedBy::Unmatched,
    }
}

/// A game known only from the library (its id says where it came from).
fn library_game(id: &str, name: &str) -> Game {
    let steam_app_id = id.strip_prefix("steam:").and_then(|n| n.parse().ok());
    Game {
        id: id.to_string(),
        name: name.to_string(),
        install_dir: PathBuf::new(),
        source: if steam_app_id.is_some() { GameSource::Steam } else if id.starts_with("epic:") { GameSource::Epic } else { GameSource::Manual },
        steam_app_id,
    }
}

/// One HTTP GET's outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum HttpReply {
    /// 2xx with this body.
    Body(String),
    /// Another status code.
    Status(u16),
    /// No answer (offline, timeout).
    Failed,
}

/// Time for the throttle (a fake one in tests).
pub trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&self, d: Duration);
}

pub struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Steam store searches at most one per [`SEARCH_INTERVAL`], waiting [`BACKOFF`] after a 429.
pub struct StoreSearch<'a> {
    pub get: &'a dyn Fn(&str) -> HttpReply,
    pub clock: &'a dyn Clock,
    pub cancelled: &'a dyn Fn() -> bool,
    last: Option<Instant>,
}

impl<'a> StoreSearch<'a> {
    pub fn new(get: &'a dyn Fn(&str) -> HttpReply, clock: &'a dyn Clock, cancelled: &'a dyn Fn() -> bool) -> Self {
        StoreSearch { get, clock, cancelled, last: None }
    }

    /// Waits until a request to the store may be made ([`SEARCH_INTERVAL`] after the last),
    /// and counts one as made now. Also for requests made elsewhere (the artwork pipeline
    /// searches the store by name for a game without a Steam app id).
    pub fn pace(&mut self) {
        if let Some(last) = self.last {
            let since = self.clock.now().saturating_duration_since(last);
            if since < SEARCH_INTERVAL {
                self.clock.sleep(SEARCH_INTERVAL - since);
            }
        }
        self.last = Some(self.clock.now());
    }

    /// The app id of an item named exactly `name` (normalised); `None` for no match, a
    /// failure, or too many 429s.
    pub fn app_id(&mut self, name: &str) -> Option<u32> {
        let url = store_search_url(name);
        let mut backoff = BACKOFF.iter();
        loop {
            if (self.cancelled)() {
                return None;
            }
            self.pace();
            match (self.get)(&url) {
                HttpReply::Body(json) => {
                    return match search_match(&json, name) {
                        SearchMatch::Found(id) => Some(id),
                        SearchMatch::NoMatch | SearchMatch::Unreadable => None,
                    }
                }
                HttpReply::Status(429) => self.clock.sleep(*backoff.next()?),
                HttpReply::Status(_) | HttpReply::Failed => return None,
            }
        }
    }
}

/// A GET with the app's network settings (10 s timeout, User-Agent "Overworld"), blocking.
pub fn http_get(url: &str) -> HttpReply {
    tauri::async_runtime::block_on(async {
        let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(10)).user_agent("Overworld").build() else {
            return HttpReply::Failed;
        };
        match client.get(url).send().await {
            Ok(mut r) if r.status().is_success() => {
                // A search reply is a few kB; anything past the limit is not read.
                let mut body = Vec::new();
                loop {
                    match r.chunk().await {
                        Ok(Some(chunk)) if body.len() + chunk.len() <= REPLY_LIMIT => body.extend_from_slice(&chunk),
                        Ok(Some(_)) | Err(_) => return HttpReply::Failed,
                        Ok(None) => break,
                    }
                }
                String::from_utf8(body).map_or(HttpReply::Failed, HttpReply::Body)
            }
            Ok(r) => HttpReply::Status(r.status().as_u16()),
            Err(_) => HttpReply::Failed,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn installed(id: &str, name: &str) -> Game {
        Game { id: id.into(), name: name.into(), install_dir: PathBuf::from(r"C:\Games\x"), source: GameSource::Steam, steam_app_id: None }
    }

    fn no_search(_: &str) -> Option<u32> {
        panic!("no store search expected")
    }

    #[test]
    fn installed_games_come_first_then_the_library_then_the_store() {
        let inst = [installed("steam:10", "Ember Run™")];
        let lib = vec![("epic:ab".to_string(), "Ember Run".to_string()), ("folder:sky harbor".to_string(), "Sky Harbor".to_string())];
        let c = choose("EMBER RUN", None, &inst, &lib, &mut no_search);
        assert_eq!((c.game.id.as_str(), c.by), ("steam:10", MatchedBy::Installed));
        let c = choose("Sky-Harbor", None, &inst, &lib, &mut no_search);
        assert_eq!((c.game.id.as_str(), c.game.name.as_str(), c.by), ("folder:sky harbor", "Sky Harbor", MatchedBy::Library));
        let searched = RefCell::new(Vec::new());
        let c = choose("Moss Lantern", None, &inst, &lib, &mut |n| {
            searched.borrow_mut().push(n.to_string());
            Some(777)
        });
        assert_eq!(searched.into_inner(), ["Moss Lantern"]);
        assert_eq!((c.game.id.as_str(), c.game.steam_app_id, c.by), ("steam:777", Some(777), MatchedBy::Store));
        assert!(c.wants_artwork());
    }

    #[test]
    fn the_other_name_is_tried_too() {
        let inst = [installed("steam:10", "Ember Run Remastered")];
        let c = choose("ER", Some("Ember Run: Remastered"), &inst, &[], &mut no_search);
        assert_eq!(c.game.id, "steam:10");
        let searched = RefCell::new(Vec::new());
        choose("ER", Some("Ember Run 2"), &[], &[], &mut |n| {
            searched.borrow_mut().push(n.to_string());
            None
        });
        assert_eq!(searched.into_inner(), ["ER", "Ember Run 2"]);
    }

    #[test]
    fn no_match_keeps_medals_name_without_artwork() {
        let c = choose("Quiet: Valley?", None, &[], &[], &mut |_| None);
        assert_eq!(c.game.id, "folder:quiet valley");
        assert_eq!(c.game.name, "Quiet: Valley?");
        assert_eq!(c.by, MatchedBy::Unmatched);
        assert!(!c.wants_artwork());
    }

    #[test]
    fn a_store_match_for_a_game_the_library_has_keeps_its_library_name() {
        let lib = vec![("steam:777".to_string(), "Moss Lantern (Deluxe)".to_string())];
        let c = choose("Moss Lantern", None, &[], &lib, &mut |_| Some(777));
        assert_eq!((c.game.id.as_str(), c.game.name.as_str()), ("steam:777", "Moss Lantern (Deluxe)"));
    }

    #[test]
    fn desktop_recordings_go_to_the_desktop_entry() {
        let c = choose("Desktop", None, &[], &[], &mut no_search);
        assert_eq!((c.game.id.as_str(), c.by), ("desktop", MatchedBy::Desktop));
        assert!(!c.wants_artwork());
    }

    /// A clock that only moves when slept.
    struct FakeClock {
        at: Cell<Instant>,
        slept: RefCell<Vec<Duration>>,
    }

    impl FakeClock {
        fn new() -> Self {
            FakeClock { at: Cell::new(Instant::now()), slept: RefCell::new(Vec::new()) }
        }
        fn advance(&self, d: Duration) {
            self.at.set(self.at.get() + d);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.at.get()
        }
        fn sleep(&self, d: Duration) {
            self.slept.borrow_mut().push(d);
            self.advance(d);
        }
    }

    const MOSS: &str = r#"{"total":2,"items":[{"type":"app","name":"Moss Lantern II","id":778},{"type":"app","name":"Moss Lantern","id":777}]}"#;

    #[test]
    fn searches_are_at_least_a_second_apart_and_match_exactly() {
        let clock = FakeClock::new();
        let calls = RefCell::new(Vec::new());
        let get = |url: &str| {
            calls.borrow_mut().push((url.to_string(), clock.now()));
            HttpReply::Body(MOSS.into())
        };
        let mut search = StoreSearch::new(&get, &clock, &|| false);
        assert_eq!(search.app_id("moss lantern"), Some(777));
        clock.advance(Duration::from_millis(300));
        assert_eq!(search.app_id("Moss Lantern 3"), None, "no exact match: nothing");
        assert_eq!(search.app_id("Moss Lantern II"), Some(778));
        let calls = calls.into_inner();
        assert_eq!(calls.len(), 3);
        assert!(calls[0].0.contains("term=moss+lantern"));
        for pair in calls.windows(2) {
            assert!(pair[1].1 - pair[0].1 >= SEARCH_INTERVAL);
        }
        assert_eq!(clock.slept.borrow()[0], Duration::from_millis(700));
    }

    #[test]
    fn a_429_backs_off_and_retries_then_gives_up() {
        let clock = FakeClock::new();
        let replies = RefCell::new(vec![HttpReply::Status(429), HttpReply::Body(MOSS.into())]);
        let get = |_: &str| replies.borrow_mut().remove(0);
        let mut search = StoreSearch::new(&get, &clock, &|| false);
        assert_eq!(search.app_id("Moss Lantern"), Some(777));
        assert_eq!(clock.slept.borrow()[0], BACKOFF[0]);

        let clock = FakeClock::new();
        let count = Cell::new(0);
        let get = |_: &str| {
            count.set(count.get() + 1);
            HttpReply::Status(429)
        };
        let mut search = StoreSearch::new(&get, &clock, &|| false);
        assert_eq!(search.app_id("Moss Lantern"), None);
        assert_eq!(count.get(), 1 + BACKOFF.len());
        let slept = clock.slept.borrow();
        for b in BACKOFF {
            assert!(slept.contains(&b));
        }
    }

    #[test]
    fn other_failures_are_no_match_without_retry() {
        let clock = FakeClock::new();
        for reply in [HttpReply::Status(500), HttpReply::Failed, HttpReply::Body("<html>".into())] {
            let count = Cell::new(0);
            let get = |_: &str| {
                count.set(count.get() + 1);
                reply.clone()
            };
            let mut search = StoreSearch::new(&get, &clock, &|| false);
            assert_eq!(search.app_id("Moss Lantern"), None);
            assert_eq!(count.get(), 1);
        }
    }

    #[test]
    fn a_cancelled_import_searches_no_more() {
        let clock = FakeClock::new();
        let get = |_: &str| -> HttpReply { panic!("no request after cancel") };
        let mut search = StoreSearch::new(&get, &clock, &|| true);
        assert_eq!(search.app_id("Moss Lantern"), None);
    }

    #[test]
    fn artwork_lookups_are_paced_like_searches() {
        let clock = FakeClock::new();
        let get = |_: &str| HttpReply::Body(MOSS.into());
        let never = || false;
        let mut store = StoreSearch::new(&get, &clock, &never);
        assert_eq!(store.app_id("Moss Lantern"), Some(777));
        store.pace();
        store.pace();
        assert_eq!(*clock.slept.borrow(), [SEARCH_INTERVAL, SEARCH_INTERVAL]);
    }

}
