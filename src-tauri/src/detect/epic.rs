//! Epic Games Store library discovery (.item manifests).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::types::{Game, GameSource};

/// The game described by one Epic `.item` manifest (JSON, optionally BOM-prefixed), from
/// its `DisplayName`, `InstallLocation` (normalised to backslash separators) and `AppName`.
/// `None` if the JSON is malformed, a field is missing, or the manifest is not a base game.
pub fn parse_item(json: &str) -> Option<Game> {
    let item: Value = serde_json::from_str(json.strip_prefix('\u{feff}').unwrap_or(json)).ok()?;
    let field = |key: &str| item.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty());
    let app_name = field("AppName")?;
    let name = field("DisplayName")?;
    let install_location = field("InstallLocation")?;
    if !is_base_game(&item, app_name) {
        return None;
    }
    Some(Game {
        id: format!("epic:{app_name}"),
        name: name.to_string(),
        install_dir: super::normalise_dir(install_location),
        source: GameSource::Epic,
        steam_app_id: None,
    })
}

/// Not a DLC/add-on (`MainGameAppName` present, non-empty and not `app_name`) and not an
/// engine or plugin (`AppCategories` present without "games"). Lacking both, it is a game.
fn is_base_game(item: &Value, app_name: &str) -> bool {
    let main_game = item.get("MainGameAppName").and_then(Value::as_str).map(str::trim);
    if main_game.is_some_and(|main| !main.is_empty() && main != app_name) {
        return false;
    }
    match item.get("AppCategories") {
        None => true,
        Some(categories) => categories.as_array().is_some_and(|categories| {
            categories.iter().any(|c| c.as_str().is_some_and(|c| c.eq_ignore_ascii_case("games")))
        }),
    }
}

/// Every game with a readable `.item` manifest in `manifests_dir`
/// (`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`). Bad files and manifests that are not
/// base games are skipped.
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
    fn dlc_and_engine_manifests_are_none() {
        assert_eq!(parse_item(&fixture("dlc.item")), None);
        assert_eq!(parse_item(&fixture("engine.item")), None);
        let plugin = r#"{"DisplayName":"A","AppName":"A","InstallLocation":"C:\\A",
            "AppCategories":["plugins"]}"#;
        assert_eq!(parse_item(plugin), None);
    }

    #[test]
    fn manifest_without_category_fields_is_kept() {
        let game =
            parse_item(r#"{"DisplayName":"A","AppName":"A","InstallLocation":"C:\\A"}"#).unwrap();
        assert_eq!(game.id, "epic:A");
        let empty_main = r#"{"DisplayName":"A","AppName":"A","InstallLocation":"C:\\A",
            "MainGameAppName":""}"#;
        assert!(parse_item(empty_main).is_some());
    }

    #[test]
    fn bom_prefixed_item_parses() {
        let json = fixture("bom.item");
        assert!(json.starts_with('\u{feff}'));
        let game = parse_item(&json).unwrap();
        assert_eq!(game.id, "epic:Sugar");
        assert_eq!(game.name, "Rocket League");
    }

    #[test]
    fn forward_slash_install_location_is_normalised() {
        let game = parse_item(&fixture("forward_slash.item")).unwrap();
        assert_eq!(game.install_dir.as_os_str(), r"D:\Epic Games\Hades");
    }

    #[test]
    fn text_truncated_item_is_skipped_and_the_others_still_load() {
        let truncated = "1234567890ABCDEF1234567890ABCDEF.item";
        let text = fixture(&format!("manifests/{truncated}"));
        assert_eq!(parse_item(&text), None);

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.item"), fixture("valid.item")).unwrap();
        std::fs::write(dir.path().join("b.item"), &text).unwrap();
        std::fs::write(dir.path().join("c.item"), fixture("bom.item")).unwrap();
        std::fs::write(dir.path().join("d.item"), fixture("dlc.item")).unwrap();
        std::fs::write(dir.path().join("e.item"), fixture("engine.item")).unwrap();
        let ids: Vec<String> = scan(dir.path()).into_iter().map(|g| g.id).collect();
        assert_eq!(ids, vec!["epic:Fortnite", "epic:Sugar"]);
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
