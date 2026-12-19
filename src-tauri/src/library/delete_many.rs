//! Deleting several clips at once (the library's selection, a game's "Delete all clips"):
//! each clip by the single-delete rules, with an outcome per clip.

use super::Library;
use crate::error::{AppError, Result};
use crate::types::{Clip, ClipDeleteOutcome, DeleteSkipReason};

impl Library {
    /// Deletes the clips `ids` (each once, in the given order). A clip no longer in the
    /// library is skipped as `NotFound`; one that `refuse` gives a reason for is skipped with
    /// it; the others go through `delete` (the single delete: file to the Recycle Bin first,
    /// then the row, so a clip is either wholly deleted or left as it was), and one it fails
    /// for is skipped as `NotRemoved` with the error. Never stops early.
    pub fn delete_clips_by(
        &self,
        ids: &[i64],
        mut refuse: impl FnMut(&Clip) -> Option<DeleteSkipReason>,
        mut delete: impl FnMut(i64) -> Result<()>,
    ) -> Vec<ClipDeleteOutcome> {
        let mut seen = std::collections::HashSet::new();
        ids.iter()
            .filter(|id| seen.insert(**id))
            .map(|&id| {
                let skipped = |reason, detail| ClipDeleteOutcome { clip_id: id, deleted: false, reason: Some(reason), detail };
                let clip = match self.get(id) {
                    Ok(clip) => clip,
                    Err(AppError::InvalidInput(_)) => return skipped(DeleteSkipReason::NotFound, None),
                    Err(e) => return skipped(DeleteSkipReason::NotRemoved, Some(e.message())),
                };
                if let Some(reason) = refuse(&clip) {
                    return skipped(reason, None);
                }
                match delete(id) {
                    Ok(()) => ClipDeleteOutcome { clip_id: id, deleted: true, reason: None, detail: None },
                    Err(e) => skipped(DeleteSkipReason::NotRemoved, Some(skip_detail(&e))),
                }
            })
            .collect()
    }

    /// [`Library::delete_clips_by`] with [`Library::delete_clip_with`] as the delete, the
    /// file-removal step supplied (the tests; the app goes through `clips_move::delete_clip`).
    #[cfg(test)]
    pub(crate) fn delete_clips_with(
        &self,
        ids: &[i64],
        refuse: impl FnMut(&Clip) -> Option<DeleteSkipReason>,
        remove_file: impl Fn(&std::path::Path) -> Result<()>,
    ) -> Vec<ClipDeleteOutcome> {
        self.delete_clips_by(ids, refuse, |id| self.delete_clip_with(id, &remove_file))
    }
}

/// Why a clip's file was not removed, for the result's toast: an I/O error's own text (the
/// Recycle Bin's refusals are plain sentences, see `recycle_bin`) without the kind's label;
/// any other error's message.
pub(super) fn skip_detail(e: &AppError) -> String {
    match e {
        AppError::Io(io) => io.to_string(),
        other => other.message(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::library::db::tests::new_clip;

    fn deleted(id: i64) -> ClipDeleteOutcome {
        ClipDeleteOutcome { clip_id: id, deleted: true, reason: None, detail: None }
    }

    fn skipped(id: i64, reason: DeleteSkipReason) -> ClipDeleteOutcome {
        ClipDeleteOutcome { clip_id: id, deleted: false, reason: Some(reason), detail: None }
    }

    fn remove(path: &Path) -> Result<()> {
        fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn every_clip_is_deleted_with_its_file_thumbnail_and_row() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let thumb = dir.path().join("a.jpg");
        fs::write(&thumb, b"jpg").unwrap();
        let mut a = new_clip(dir.path(), "a", 1);
        a.thumbnail_path = Some(thumb.clone());
        let a = lib.add_clip(a).unwrap();
        let b = lib.add_clip(new_clip(dir.path(), "b", 2)).unwrap();
        let kept = lib.add_clip(new_clip(dir.path(), "kept", 3)).unwrap();
        lib.set_favourite(b.id, true).unwrap();
        lib.set_tags(a.id, &["boss".to_string()]).unwrap();

        let removed = RefCell::new(Vec::<PathBuf>::new());
        let outcomes = lib.delete_clips_with(&[a.id, b.id, a.id], |_| None, |p| {
            removed.borrow_mut().push(p.to_path_buf());
            remove(p)
        });

        assert_eq!(outcomes, vec![deleted(a.id), deleted(b.id)], "each clip once, favourites too");
        assert_eq!(*removed.borrow(), vec![a.path.clone(), b.path.clone()]);
        assert!(!a.path.exists() && !b.path.exists() && !thumb.exists());
        assert_eq!(lib.list_clips().unwrap(), vec![kept.clone()]);
        assert!(lib.list_tags().unwrap().is_empty());
        assert!(kept.path.exists());
    }

    #[test]
    fn a_refused_clip_is_skipped_with_its_reason_and_left_whole() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let open = lib.add_clip(new_clip(dir.path(), "open", 1)).unwrap();
        let exporting = lib.add_clip(new_clip(dir.path(), "exporting", 2)).unwrap();
        let free = lib.add_clip(new_clip(dir.path(), "free", 3)).unwrap();
        let outcomes = lib.delete_clips_with(
            &[open.id, exporting.id, free.id, 999],
            |c| match c.name.as_str() {
                "open" => Some(DeleteSkipReason::Open),
                "exporting" => Some(DeleteSkipReason::Exporting),
                _ => None,
            },
            remove,
        );
        assert_eq!(
            outcomes,
            vec![
                skipped(open.id, DeleteSkipReason::Open),
                skipped(exporting.id, DeleteSkipReason::Exporting),
                deleted(free.id),
                skipped(999, DeleteSkipReason::NotFound),
            ]
        );
        assert_eq!(lib.list_clips().unwrap(), vec![exporting.clone(), open.clone()]);
        assert!(open.path.exists() && exporting.path.exists());
    }

    #[test]
    fn a_file_the_recycle_bin_refuses_keeps_its_clip_and_the_others_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let thumb = dir.path().join("locked.jpg");
        fs::write(&thumb, b"jpg").unwrap();
        let mut locked = new_clip(dir.path(), "locked", 1);
        locked.thumbnail_path = Some(thumb.clone());
        let locked = lib.add_clip(locked).unwrap();
        lib.set_favourite(locked.id, true).unwrap();
        let other = lib.add_clip(new_clip(dir.path(), "other", 2)).unwrap();
        let outcomes = lib.delete_clips_with(&[locked.id, other.id], |_| None, |p| {
            if p.ends_with("locked.mp4") {
                Err(AppError::Io(std::io::Error::other("the file is used by another program")))
            } else {
                remove(p)
            }
        });
        assert_eq!(outcomes[1], deleted(other.id));
        assert_eq!(outcomes[0].reason, Some(DeleteSkipReason::NotRemoved));
        assert!(!outcomes[0].deleted);
        // The reason as it is, a plain sentence (the Recycle Bin's; see `recycle_bin`), without the
        // kind's "I/O error: " label.
        assert_eq!(outcomes[0].detail.as_deref(), Some("the file is used by another program"));
        // Nothing of it is gone: row, favourite, file, thumbnail.
        let still = lib.get(locked.id).unwrap();
        assert!(still.favourite);
        assert!(locked.path.exists() && thumb.exists());
    }

    #[test]
    fn a_clip_whose_file_is_already_gone_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let a = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        fs::remove_file(&a.path).unwrap();
        let outcomes = lib.delete_clips_with(&[a.id], |_| None, |_| panic!("no file to remove"));
        assert_eq!(outcomes, vec![deleted(a.id)]);
        assert!(lib.list_clips().unwrap().is_empty());
    }

    #[test]
    fn nothing_to_delete_is_no_outcome() {
        let lib = Library::open_in_memory().unwrap();
        assert!(lib.delete_clips_with(&[], |_| None, |_| panic!()).is_empty());
    }
}
