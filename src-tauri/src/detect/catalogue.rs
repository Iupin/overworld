//! Catalogue of installed games from all sources.

use std::path::{Path, PathBuf};

use crate::detect::{epic, steam};
use crate::types::{Game, GameSource};

/// A game the user added by picking its exe: named after the file stem, with the exe path
/// itself as `install_dir` and `manual:<lowercased exe path>` as id.
pub fn manual_game(exe: &Path) -> Game {
    Game {
        id: format!("manual:{}", exe.to_string_lossy().to_lowercase()),
        name: exe.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default(),
        install_dir: exe.to_path_buf(),
        source: GameSource::Manual,
        steam_app_id: None,
    }
}

/// All installed games: Steam first, then Epic, then manual entries, each id once
/// (the first occurrence wins). A missing launcher contributes nothing.
pub fn build(steam_root: Option<&Path>, epic_dir: Option<&Path>, manual: &[PathBuf]) -> Vec<Game> {
    let steam_games = steam_root.map(steam::scan).unwrap_or_default();
    let epic_games = epic_dir.map(epic::scan).unwrap_or_default();
    let manual_games = manual.iter().map(|exe| manual_game(exe));

    let mut games: Vec<Game> = Vec::new();
    for game in steam_games.into_iter().chain(epic_games).chain(manual_games) {
        if !games.iter().any(|g| g.id == game.id) {
            games.push(game);
        }
    }
    games
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

    #[test]
    fn manual_game_uses_lowercased_path_id_and_file_stem() {
        let game = manual_game(Path::new("C:\\Games\\Foo\\foo.exe"));
        assert_eq!(game.id, r"manual:c:\games\foo\foo.exe");
        assert_eq!(game.name, "foo");
        assert_eq!(game.install_dir, PathBuf::from(r"C:\Games\Foo\foo.exe"));
        assert_eq!(game.source, GameSource::Manual);
        assert_eq!(game.steam_app_id, None);
    }

    #[test]
    fn build_joins_steam_epic_and_manual() {
        let fixtures = Path::new(FIXTURES);
        let steam = fixtures.join(r"steam\scan");
        let epic = fixtures.join(r"epic\manifests");
        let manual = [PathBuf::from(r"C:\Games\Foo\foo.exe")];
        let ids: Vec<String> =
            build(Some(&steam), Some(&epic), &manual).into_iter().map(|g| g.id).collect();
        assert_eq!(ids, vec!["steam:1145360", "epic:Fortnite", r"manual:c:\games\foo\foo.exe"]);
    }

    #[test]
    fn build_without_launchers_has_only_manual_games_once_each() {
        let manual =
            [PathBuf::from(r"C:\Games\Foo\foo.exe"), PathBuf::from(r"c:\games\foo\FOO.exe")];
        let games = build(None, None, &manual);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "foo");
    }
}
