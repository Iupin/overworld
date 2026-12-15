//! The user's order of the games in the sidebar (`games.position`).
//!
//! Until the user orders anything every position is NULL and the games come by name, as they
//! always did. The first order the user sets gives every game it names a position (0, 1, ...);
//! from then on a game seen for the first time goes to the bottom (one past the largest
//! position). A game row is never deleted, so a game whose last clip went away keeps its
//! position and comes back in its place; rescans, folder moves and imports only add clips
//! to games through [`upsert_game`], which never changes a known game's position.

use std::collections::HashSet;

use rusqlite::{params, Connection};

use super::db::Library;
use crate::error::{AppError, Result};

/// `ORDER BY` for games (`g`): the user's order, then (never ordered) by name.
pub(super) const GAME_ORDER: &str = "g.position IS NULL, g.position, g.name, g.id";

/// Adds game `id` (or renames it). A new game goes to the bottom once the user has ordered
/// the games; before that its position stays NULL (ordered by name).
pub(super) fn upsert_game(conn: &Connection, id: &str, name: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO games (id, name, position) VALUES (?1, ?2, (SELECT MAX(position) + 1 FROM games)) \
         ON CONFLICT(id) DO UPDATE SET name = excluded.name",
        params![id, name],
    )?;
    Ok(())
}

impl Library {
    /// Sets the sidebar's order in one go: the games `ids` names (the games shown, top to
    /// bottom) get positions 0, 1, ...; games already ordered that it leaves out (no clips at
    /// the moment) follow in their previous order, so the positions stay dense. Ids of games
    /// the library does not know are skipped (one may have gone meanwhile); a game named twice
    /// is invalid input and changes nothing.
    pub fn set_game_order(&self, ids: &[String]) -> Result<()> {
        let mut seen = HashSet::new();
        if let Some(twice) = ids.iter().find(|id| !seen.insert(id.as_str())) {
            return Err(AppError::InvalidInput(format!("game {twice} is named twice in the order")));
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let rest: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT id FROM games g WHERE position IS NOT NULL ORDER BY position, id")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            let ordered: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
            ordered.into_iter().filter(|id| !seen.contains(id.as_str())).collect()
        };
        let mut position = 0_i64;
        for id in ids.iter().chain(&rest) {
            if tx.execute("UPDATE games SET position = ?1 WHERE id = ?2", params![position, id])? > 0 {
                position += 1;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::library::NewClip;

    /// Creates `<dir>\<game>\<stem>.mp4` and a clip of `game` pointing at it.
    fn clip_of(dir: &Path, game: &str, stem: &str) -> NewClip {
        let folder = dir.join(game);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("{stem}.mp4"));
        fs::write(&path, b"video").unwrap();
        NewClip {
            path,
            game_id: id(game),
            game_name: game.into(),
            name: stem.into(),
            created_at: 1,
            duration_ms: 1000,
            size_bytes: 5,
            thumbnail_path: None,
            tracks: vec![],
        }
    }

    fn shown(lib: &Library) -> Vec<String> {
        lib.list_games().unwrap().into_iter().map(|g| g.game_name).collect()
    }

    fn positions(lib: &Library) -> Vec<(String, Option<i64>)> {
        let conn = lib.conn();
        let mut stmt = conn.prepare("SELECT name, position FROM games ORDER BY name").unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn id(game: &str) -> String {
        format!("test:{}", game.to_lowercase().replace(' ', "-"))
    }

    fn ids(games: &[&str]) -> Vec<String> {
        games.iter().map(|g| id(g)).collect()
    }

    /// Three games, never ordered.
    fn three(dir: &Path) -> Library {
        let lib = Library::open_in_memory().unwrap();
        for game in ["Moss Hollow", "Ember Run", "Tin Comet"] {
            lib.add_clip(clip_of(dir, game, &format!("{game} 1"))).unwrap();
        }
        lib
    }

    #[test]
    fn never_ordered_games_come_by_name_and_new_ones_join_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        assert_eq!(shown(&lib), ["Ember Run", "Moss Hollow", "Tin Comet"]);
        lib.add_clip(clip_of(dir.path(), "Glass Owl", "g")).unwrap();
        assert_eq!(shown(&lib), ["Ember Run", "Glass Owl", "Moss Hollow", "Tin Comet"]);
        assert!(positions(&lib).iter().all(|(_, p)| p.is_none()));
    }

    #[test]
    fn the_order_set_is_the_order_shown_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("library.db");
        {
            let lib = Library::open(&file).unwrap();
            for game in ["Moss Hollow", "Ember Run", "Tin Comet"] {
                lib.add_clip(clip_of(dir.path(), game, game)).unwrap();
            }
            lib.set_game_order(&ids(&["Tin Comet", "Ember Run", "Moss Hollow"])).unwrap();
            assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow"]);
        }
        let lib = Library::open(&file).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow"]);
    }

    #[test]
    fn a_game_seen_for_the_first_time_after_an_order_goes_to_the_bottom() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        lib.set_game_order(&ids(&["Tin Comet", "Ember Run", "Moss Hollow"])).unwrap();
        lib.add_clip(clip_of(dir.path(), "Glass Owl", "g")).unwrap();
        lib.add_clip(clip_of(dir.path(), "Amber Fox", "a")).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow", "Glass Owl", "Amber Fox"]);
        assert_eq!(
            positions(&lib),
            [
                ("Amber Fox".into(), Some(4)),
                ("Ember Run".into(), Some(1)),
                ("Glass Owl".into(), Some(3)),
                ("Moss Hollow".into(), Some(2)),
                ("Tin Comet".into(), Some(0)),
            ]
        );
    }

    #[test]
    fn a_saved_clip_completing_a_rescanned_row_of_a_new_game_puts_that_game_at_the_bottom() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        lib.set_game_order(&ids(&["Tin Comet", "Ember Run", "Moss Hollow"])).unwrap();
        // The rescan found the file first, under a folder game; the save then names the game.
        let saved = clip_of(dir.path(), "Glass Owl", "g");
        lib.rescan(dir.path(), |_| Some(1000)).unwrap();
        lib.complete_saved_clip(&saved).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow", "Glass Owl"]);
    }

    #[test]
    fn a_rename_keeps_the_games_place() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        lib.set_game_order(&ids(&["Tin Comet", "Ember Run", "Moss Hollow"])).unwrap();
        let mut renamed = clip_of(dir.path(), "Ember Run", "e2");
        renamed.game_name = "Ember Run Remastered".into();
        lib.add_clip(renamed).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run Remastered", "Moss Hollow"]);
    }

    #[test]
    fn a_game_whose_clips_went_away_comes_back_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        lib.set_game_order(&ids(&["Tin Comet", "Ember Run", "Moss Hollow"])).unwrap();
        let ember = lib.list_clips().unwrap().into_iter().find(|c| c.game_name == "Ember Run").unwrap();
        lib.delete_clip_with(ember.id, |p| Ok(fs::remove_file(p)?)).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Moss Hollow"]);
        lib.add_clip(clip_of(dir.path(), "Ember Run", "again")).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow"]);
    }

    #[test]
    fn games_left_out_of_an_order_follow_it_and_positions_stay_dense() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        lib.set_game_order(&ids(&["Tin Comet", "Ember Run", "Moss Hollow"])).unwrap();
        let ember = lib.list_clips().unwrap().into_iter().find(|c| c.game_name == "Ember Run").unwrap();
        lib.delete_clip_with(ember.id, |p| Ok(fs::remove_file(p)?)).unwrap();
        // Reordered while Ember Run has no clips (so it is not shown).
        lib.set_game_order(&ids(&["Moss Hollow", "Tin Comet"])).unwrap();
        assert_eq!(
            positions(&lib),
            [
                ("Ember Run".into(), Some(2)),
                ("Moss Hollow".into(), Some(0)),
                ("Tin Comet".into(), Some(1)),
            ]
        );
        lib.add_clip(clip_of(dir.path(), "Glass Owl", "g")).unwrap();
        lib.add_clip(clip_of(dir.path(), "Ember Run", "again")).unwrap();
        assert_eq!(shown(&lib), ["Moss Hollow", "Tin Comet", "Ember Run", "Glass Owl"]);
    }

    #[test]
    fn the_first_order_after_never_ordered_games_names_every_shown_game() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        // A game with no clips that was never ordered stays unordered.
        lib.conn().execute("INSERT INTO games (id, name) VALUES ('test:old', 'Old Game')", []).unwrap();
        lib.set_game_order(&ids(&["Ember Run", "Tin Comet", "Moss Hollow"])).unwrap();
        assert_eq!(
            positions(&lib),
            [
                ("Ember Run".into(), Some(0)),
                ("Moss Hollow".into(), Some(2)),
                ("Old Game".into(), None),
                ("Tin Comet".into(), Some(1)),
            ]
        );
    }

    #[test]
    fn unknown_games_are_skipped_and_a_game_named_twice_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        lib.set_game_order(&ids(&["Tin Comet", "Gone Game", "Ember Run", "Moss Hollow"])).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow"]);
        assert!(positions(&lib).iter().all(|(_, p)| p.is_some_and(|p| p < 3)));

        let twice = lib.set_game_order(&ids(&["Moss Hollow", "Moss Hollow"]));
        assert!(matches!(twice, Err(AppError::InvalidInput(_))));
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow"]);
    }

    #[test]
    fn a_rescan_and_a_folder_move_keep_the_order() {
        let dir = tempfile::tempdir().unwrap();
        let lib = three(dir.path());
        lib.set_game_order(&ids(&["Tin Comet", "Ember Run", "Moss Hollow"])).unwrap();
        // The rescan drops a row whose file is gone and adds it again once it is back.
        let moss = lib.list_clips().unwrap().into_iter().find(|c| c.game_name == "Moss Hollow").unwrap();
        let kept = dir.path().join("kept.mp4");
        fs::rename(&moss.path, &kept).unwrap();
        lib.rescan(dir.path(), |_| Some(1000)).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run"]);
        fs::rename(&kept, &moss.path).unwrap();
        lib.rescan(dir.path(), |_| Some(1000)).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow"]);

        let moved = tempfile::tempdir().unwrap();
        lib.repoint(dir.path(), moved.path()).unwrap();
        assert_eq!(shown(&lib), ["Tin Comet", "Ember Run", "Moss Hollow"]);
    }
}
