//! Epic Games Store library discovery (.item manifests).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::types::{Game, GameSource};

/// The game described by one Epic `.item` manifest (JSON), from its `DisplayName`,
/// `InstallLocation` and `AppName`. `None` if the JSON is malformed or a field is missing.
pub fn parse_item(json: &str) -> Option<Game> {
    let item: Value = serde_json::from_str(json).ok()?;
    let field = |key: &str| item.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty());
    let app_name = field("AppName")?;
    let name = field("DisplayName")?;
    let install_location = field("InstallLocation")?;
    Some(Game {
        id: format!("epic:{app_name}"),
        name: name.to_string(),
        install_dir: PathBuf::from(install_location),
        source: GameSource::Epic,
        steam_app_id: None,
    })
}

/// Every game with a readable `.item` manifest in `manifests_dir`
/// (`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`). Bad files are skipped.
pub fn scan(manifests_dir: &Path) -> Vec<Game> {
    let Ok(entries) = std::fs::read_dir(manifests_dir) else {
        return Vec::new();
    };
    let mut items: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("item")))
        .collect();
    items.sort();

    let mut games: Vec<Game> = Vec::new();
    for game in items
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|json| parse_item(&json))
    {
        if !games.iter().any(|g| g.id == game.id) {
            games.push(game);
        }
    }
    games
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::GameSource;
    use std::path::PathBuf;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/epic");

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
    }

    #[test]
    fn item_gives_id_name_and_install_location() {
        let game = parse_item(&fixture("valid.item")).unwrap();
        assert_eq!(game.id, "epic:Fortnite");
        assert_eq!(game.name, "Fortnite");
        assert_eq!(game.install_dir, PathBuf::from(r"C:\Program Files\Epic Games\Fortnite"));
        assert_eq!(game.source, GameSource::Epic);
        assert_eq!(game.steam_app_id, None);
    }

    #[test]
    fn malformed_item_is_none() {
        assert_eq!(parse_item(&fixture("malformed.item")), None);
        assert_eq!(parse_item("[]"), None);
    }

    #[test]
    fn item_missing_a_required_field_is_none() {
        assert_eq!(parse_item(r#"{"DisplayName":"A","InstallLocation":"C:\\A"}"#), None);
        assert_eq!(
            parse_item(r#"{"DisplayName":"A","AppName":"","InstallLocation":"C:\\A"}"#),
            None
        );
        assert_eq!(
            parse_item(r#"{"DisplayName":7,"AppName":"A","InstallLocation":"C:\\A"}"#),
            None
        );
    }

    #[test]
    fn scan_returns_only_the_good_manifest() {
        let games = scan(&Path::new(FIXTURES).join("manifests"));
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "epic:Fortnite");
    }

    #[test]
    fn scan_ignores_files_that_are_not_item_manifests() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), fixture("valid.item")).unwrap();
        assert!(scan(dir.path()).is_empty());
    }

    #[test]
    fn scan_of_missing_dir_is_empty() {
        assert!(scan(Path::new(r"Z:\definitely\not\here")).is_empty());
    }
}
