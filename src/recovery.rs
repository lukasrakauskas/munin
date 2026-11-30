//! App-local checkpoints for the active unsaved note.
use crate::{live, state::State, sync};
use rune::TextEdit;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Recovery {
    path: Option<PathBuf>,
    pub pending: Option<Checkpoint>,
    checkpointed: bool,
    restored: bool,
    pub conflict: bool,
    pub review: Option<String>,
    pub warning: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub workspace: PathBuf,
    pub file: PathBuf,
    saved: String,
    text: String,
}

impl State {
    pub fn configure_recovery(&mut self, path: PathBuf) {
        self.recovery.path = Some(path);
        self.recovery.warning = match self.read_checkpoint() {
            Ok(()) => None,
            Err(e) => Some(format!("Could not read the recovery checkpoint: {e}")),
        };
    }

    fn read_checkpoint(&mut self) -> io::Result<()> {
        let file = match std::fs::File::open(self.recovery.path.as_ref().unwrap()) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let data: Checkpoint = serde_json::from_reader(file)?;
        if !data.workspace.is_absolute()
            || data.file.as_os_str().is_empty()
            || !data
                .file
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            || !data
                .file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            return Err(io::Error::other(
                "Invalid workspace or note in recovery checkpoint",
            ));
        }
        self.recovery.checkpointed = true;
        if disk_text(&data.workspace, &data.file).is_ok_and(|text| text == data.text) {
            return self.remove_checkpoint();
        }
        self.recovery.pending = Some(data);
        Ok(())
    }

    pub fn checkpoint(&mut self) {
        if self.current.is_none() || self.recovery.pending.is_some() {
            return;
        }
        if self.edit.text == self.saved {
            if self.check_recovered_disk().is_ok() {
                self.finish_recovery();
            }
            return;
        }
        self.recovery.warning = self
            .write_checkpoint()
            .err()
            .map(|e| format!("Could not checkpoint unsaved edits: {e}"));
    }

    fn write_checkpoint(&mut self) -> io::Result<()> {
        let Some(path) = &self.recovery.path else {
            return Ok(());
        };
        let Some((root, file)) = self.workspace.as_ref().zip(self.current.as_ref()) else {
            return Ok(());
        };
        let data = Checkpoint {
            workspace: root.canonicalize()?,
            file: file.clone(),
            saved: self.saved.clone(),
            text: self.edit.text.clone(),
        };
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("No recovery directory"))?;
        std::fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut tmp, &data)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        self.recovery.checkpointed = true;
        Ok(())
    }

    fn remove_checkpoint(&mut self) -> io::Result<()> {
        if self.recovery.checkpointed
            && let Some(path) = &self.recovery.path
        {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        self.recovery.checkpointed = false;
        Ok(())
    }

    pub fn finish_recovery(&mut self) {
        if self.recovery.pending.is_some() || self.edit.text != self.saved || self.recovery.conflict
        {
            return;
        }
        self.recovery.restored = false;
        self.recovery.review = None;
        if self.recovery.checkpointed {
            self.recovery.warning = self
                .remove_checkpoint()
                .err()
                .map(|e| format!("Could not remove the saved recovery checkpoint: {e}"));
        }
    }

    pub fn restore_checkpoint(&mut self) -> io::Result<()> {
        let data = self
            .recovery
            .pending
            .as_ref()
            .ok_or_else(|| io::Error::other("No recovery checkpoint"))?;
        if !data.workspace.is_dir() {
            return Err(io::Error::other(
                "Reconnect the recovery workspace before restoring these edits",
            ));
        }
        let disk = disk_text(&data.workspace, &data.file);
        let data = self.recovery.pending.take().unwrap();
        let same_workspace = self
            .workspace
            .as_ref()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|p| p == data.workspace);
        if !same_workspace {
            let mut reopened = State::restore(Some(data.workspace.clone()), None);
            reopened.theme = self.theme;
            reopened.sidebar = self.sidebar;
            reopened.recovery = std::mem::take(&mut self.recovery);
            *self = reopened;
        }
        self.recovery.restored = true;
        self.recovery.conflict = !disk.is_ok_and(|text| text == data.saved);
        self.select_active(&data.file);
        self.current = Some(data.file);
        self.saved = data.saved;
        self.edit = TextEdit::new(data.text);
        self.live = live::LiveEditor::default();
        sync::capture(self);
        Ok(())
    }

    pub fn discard_checkpoint(&mut self) -> io::Result<()> {
        if self.recovery.pending.is_some() {
            self.remove_checkpoint()?;
            self.recovery.pending = None;
            self.recovery.warning = None;
            return Ok(());
        }
        let path = self
            .current
            .clone()
            .ok_or_else(|| io::Error::other("No note selected"))?;
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let disk = match disk_text(root, &path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        self.remove_checkpoint()?;
        self.recovery.conflict = false;
        self.recovery.restored = false;
        self.recovery.review = None;
        self.recovery.warning = None;
        self.changed_at = None;
        self.live = live::LiveEditor::default();
        self.saved.clear();
        self.edit = TextEdit::new("");
        if let Some(text) = disk {
            self.edit = TextEdit::new(&text);
            self.saved = text;
        } else {
            self.current = None;
            self.files.clear_selection();
        }
        sync::capture(self);
        self.refresh()
    }

    pub fn review_disk(&mut self) {
        if let Some((root, path)) = self.workspace.as_ref().zip(self.current.as_ref()) {
            self.recovery.review = Some(match disk_text(root, path) {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    "The note is missing from disk.".into()
                }
                Err(e) => format!("The disk version could not be read: {e}"),
            });
        }
    }

    pub fn check_disk_before_save(&mut self) -> io::Result<()> {
        if let Some((root, path)) = self.workspace.as_ref().zip(self.current.as_ref()) {
            match disk_text(root, path) {
                Ok(text) if text == self.saved => self.recovery.conflict = false,
                disk => {
                    self.recovery.conflict = true;
                    let message = match disk {
                        Ok(_) => "The note changed on disk".into(),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            "The note is missing from disk".into()
                        }
                        Err(e) => format!("The disk version could not be read: {e}"),
                    };
                    return Err(io::Error::other(message));
                }
            }
        }
        Ok(())
    }

    pub fn check_recovered_disk(&mut self) -> io::Result<()> {
        if self.recovery.restored || self.recovery.conflict {
            self.check_disk_before_save()?;
        }
        Ok(())
    }

    pub fn save_recovery_copy(&mut self, name: &str) -> io::Result<()> {
        let relative = self.destination(name, true)?;
        let root = self.workspace.as_ref().unwrap();
        let target = root.join(&relative);
        let mut temp = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
        temp.write_all(self.edit.text.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&target).map_err(|e| e.error)?;
        self.saved = self.edit.text.clone();
        self.changed_at = None;
        self.current = None;
        sync::capture(self);
        self.recovery.conflict = false;
        self.finish_recovery();
        self.refresh()?;
        self.open_file(relative)
    }

    pub fn recovery_copy_name(&self) -> String {
        let Some(path) = &self.current else {
            return "Recovered.md".into();
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = format!("{stem} (recovered).md");
        if let Some((root, parent)) = self.workspace.as_ref().zip(path.parent())
            && root.join(parent).is_dir()
        {
            return crate::state::path_id(&parent.join(name));
        }
        name
    }
}

fn disk_text(root: &Path, path: &Path) -> io::Result<String> {
    let full = root.join(path);
    if std::fs::symlink_metadata(&full)?.file_type().is_symlink()
        || !full.canonicalize()?.starts_with(root.canonicalize()?)
    {
        return Err(io::Error::other(
            "File is outside workspace or is a symlink",
        ));
    }
    std::fs::read_to_string(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint_note(root: &Path, checkpoint: &Path) {
        std::fs::write(root.join("note.md"), "original").unwrap();
        let mut state = State::restore(Some(root.to_path_buf()), Some("note.md".into()));
        state.configure_recovery(checkpoint.to_path_buf());
        state.edit.text = "unsaved 🐦".into();
        live::changed(&mut state, &mut rune::Tx::default());
        assert!(checkpoint.is_file());
        assert_eq!(
            std::fs::read_to_string(root.join("note.md")).unwrap(),
            "original"
        );
    }

    #[test]
    fn interrupted_edit_prompts_then_restores_and_cleans_up_after_save() {
        let dir = tempfile::tempdir().unwrap();
        let checkpoint = dir.path().join("recovery.json");
        checkpoint_note(dir.path(), &checkpoint);
        let mut resumed = State::restore(Some(dir.path().to_path_buf()), None);
        resumed.configure_recovery(checkpoint.clone());
        assert!(resumed.recovery.pending.is_some());
        assert!(resumed.current.is_none());
        resumed.restore_checkpoint().unwrap();
        assert_eq!(resumed.edit.text, "unsaved 🐦");
        assert!(checkpoint.is_file());
        resumed.save().unwrap();
        assert!(!checkpoint.exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("note.md")).unwrap(),
            "unsaved 🐦"
        );
    }

    #[test]
    fn conflicts_allow_a_new_copy_without_overwriting_either_disk_version() {
        for disk in [Some("external"), None] {
            let dir = tempfile::tempdir().unwrap();
            let note = dir.path().join("note.md");
            let checkpoint = dir.path().join("recovery.json");
            checkpoint_note(dir.path(), &checkpoint);
            if let Some(disk) = disk {
                std::fs::write(&note, disk).unwrap();
            } else {
                std::fs::remove_file(&note).unwrap();
            }
            std::fs::write(dir.path().join("occupied.md"), "occupied").unwrap();
            let mut resumed = State::restore(None, None);
            resumed.configure_recovery(checkpoint.clone());
            resumed.restore_checkpoint().unwrap();
            assert!(resumed.recovery.conflict && resumed.save().is_err());
            resumed.review_disk();
            assert!(resumed.recovery.review.is_some());
            assert!(resumed.save_recovery_copy("occupied.md").is_err());
            assert!(checkpoint.is_file());
            resumed.save_recovery_copy("recovered.md").unwrap();
            assert_eq!(resumed.current, Some("recovered.md".into()));
            assert_eq!(resumed.edit.text, "unsaved 🐦");
            assert_eq!(std::fs::read_to_string(&note).ok().as_deref(), disk);
            assert_eq!(
                std::fs::read_to_string(dir.path().join("occupied.md")).unwrap(),
                "occupied"
            );
            assert!(!checkpoint.exists());
        }
    }

    #[test]
    fn explicit_discard_keeps_the_disk_version() {
        let dir = tempfile::tempdir().unwrap();
        let checkpoint = dir.path().join("recovery.json");
        checkpoint_note(dir.path(), &checkpoint);
        let mut resumed = State::restore(Some(dir.path().to_path_buf()), Some("note.md".into()));
        resumed.configure_recovery(checkpoint.clone());
        resumed.discard_checkpoint().unwrap();
        assert_eq!(resumed.edit.text, "original");
        assert!(!checkpoint.exists());
    }
}
