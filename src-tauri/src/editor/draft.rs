//! Drafts: the unexported edit of a clip, one JSON file per clip in `<data>/editor-drafts/`,
//! written atomically (temp file, then rename). A draft is checked for shape when saved and
//! against the clip when loaded (`Editor::open`).

use std::path::{Path, PathBuf};

use super::model::{self, EditProject};
use crate::error::{AppError, Result};

pub struct Drafts {
    dir: PathBuf,
}

impl Drafts {
    pub fn new(dir: PathBuf) -> Self {
        Drafts { dir }
    }

    fn path(&self, clip_id: i64) -> PathBuf {
        self.dir.join(format!("{clip_id}.json"))
    }

    /// Saves `project` as its clip's draft, replacing any earlier one.
    pub fn save(&self, project: &EditProject) -> Result<()> {
        model::check_shape(project).map_err(AppError::InvalidInput)?;
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(project.clip_id);
        let temp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec(project).map_err(|e| AppError::Io(std::io::Error::other(e)))?;
        std::fs::write(&temp, bytes)?;
        std::fs::rename(&temp, &path)?;
        Ok(())
    }

    /// The clip's draft, if there is a readable one (an unreadable one is removed).
    pub fn load(&self, clip_id: i64) -> Option<EditProject> {
        let path = self.path(clip_id);
        let text = std::fs::read_to_string(&path).ok()?;
        match serde_json::from_str::<EditProject>(&text) {
            Ok(p) if p.clip_id == clip_id => Some(p),
            _ => {
                remove(&path);
                None
            }
        }
    }

    /// Removes the drafts of clips for which `exists` is false (clips a rescan dropped).
    pub fn prune(&self, exists: impl Fn(i64) -> bool) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let id = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"))
                .and_then(|n| n.parse::<i64>().ok());
            if id.is_some_and(|id| !exists(id)) {
                remove(&path);
            }
        }
    }

    /// Removes the clip's draft, if any.
    pub fn discard(&self, clip_id: i64) {
        remove(&self.path(clip_id));
    }
}

fn remove(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => crate::applog::warn(&format!("editor: could not remove draft {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::model::tests::{project, seg};

    #[test]
    fn saves_loads_replaces_and_discards() {
        let dir = tempfile::tempdir().unwrap();
        let drafts = Drafts::new(dir.path().join("editor-drafts"));
        assert_eq!(drafts.load(7), None);
        let mut p = project(vec![seg(0.0, 2.0, 1.0)]);
        drafts.save(&p).unwrap();
        assert_eq!(drafts.load(7), Some(p.clone()));
        p.segments[0].end = 3.0;
        drafts.save(&p).unwrap();
        assert_eq!(drafts.load(7), Some(p.clone()));
        let names: Vec<_> = std::fs::read_dir(dir.path().join("editor-drafts"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["7.json"], "no temp file left");
        drafts.discard(7);
        assert_eq!(drafts.load(7), None);
        drafts.discard(7); // already gone: fine
    }

    #[test]
    fn pruning_keeps_only_drafts_of_existing_clips() {
        let dir = tempfile::tempdir().unwrap();
        let drafts = Drafts::new(dir.path().to_path_buf());
        for id in [7, 8] {
            let mut p = project(vec![seg(0.0, 2.0, 1.0)]);
            p.clip_id = id;
            drafts.save(&p).unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        drafts.prune(|id| id == 8);
        assert_eq!(drafts.load(7), None);
        assert!(drafts.load(8).is_some());
        assert!(dir.path().join("notes.txt").exists(), "only drafts are touched");
        Drafts::new(dir.path().join("missing")).prune(|_| false);
    }

    #[test]
    fn a_malformed_project_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let drafts = Drafts::new(dir.path().to_path_buf());
        let mut p = project(vec![seg(0.0, 2.0, 1.0)]);
        p.version = 99;
        assert!(matches!(drafts.save(&p), Err(AppError::InvalidInput(_))));
        assert_eq!(drafts.load(7), None);
    }

    #[test]
    fn an_unreadable_or_misfiled_draft_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let drafts = Drafts::new(dir.path().to_path_buf());
        std::fs::write(dir.path().join("7.json"), "{not json").unwrap();
        assert_eq!(drafts.load(7), None);
        assert!(!dir.path().join("7.json").exists());
        // A draft of clip 7 filed as clip 8's.
        let p = project(vec![seg(0.0, 2.0, 1.0)]);
        std::fs::write(dir.path().join("8.json"), serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(drafts.load(8), None);
        assert!(!dir.path().join("8.json").exists());
    }
}
