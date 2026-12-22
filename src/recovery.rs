//! App-local checkpoints for the active unsaved note.
use crate::{live, state::State, sync};
use rune::TextEdit;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::JoinHandle,
    time::{Duration, Instant},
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
    writer: Option<Writer>,
    waker: Option<rune::Waker>,
    last_error: Option<StoredError>,
    warning_changed: bool,
    cached_workspace: Option<(PathBuf, PathBuf)>,
}

#[derive(Clone)]
struct StoredError {
    kind: io::ErrorKind,
    message: String,
}

impl StoredError {
    fn new(error: &io::Error) -> Self {
        Self {
            kind: error.kind(),
            message: error.to_string(),
        }
    }

    fn io_error(&self) -> io::Error {
        io::Error::new(self.kind, self.message.clone())
    }
}

enum Job {
    Write(Checkpoint),
    Remove,
    Flush(mpsc::Sender<()>),
    Stop,
}

enum Event {
    Written(Result<(), StoredError>),
    Removed(Result<(), StoredError>),
}

enum Action {
    Write(Checkpoint),
    Remove,
}

struct Writer {
    jobs: Sender<Job>,
    events: Receiver<Event>,
    handle: JoinHandle<()>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub workspace: PathBuf,
    pub file: PathBuf,
    saved: String,
    text: String,
}

impl Recovery {
    fn set_warning(&mut self, warning: Option<String>) {
        if self.warning != warning {
            self.warning = warning;
            self.warning_changed = true;
        }
    }

    fn canonical_workspace(&mut self, root: &Path) -> io::Result<PathBuf> {
        if let Some((source, canonical)) = &self.cached_workspace
            && source == root
        {
            return Ok(canonical.clone());
        }
        let canonical = root.canonicalize()?;
        self.cached_workspace = Some((root.to_path_buf(), canonical.clone()));
        Ok(canonical)
    }

    fn ensure_writer(&mut self) -> io::Result<&Writer> {
        if self.writer.is_none() {
            let path = self
                .path
                .clone()
                .ok_or_else(|| io::Error::other("No recovery path"))?;
            let (jobs, jobs_rx) = mpsc::channel();
            let (events_tx, events) = mpsc::channel();
            let waker = self.waker.clone();
            let handle = std::thread::Builder::new()
                .name("recovery-writer".into())
                .spawn(move || {
                    writer_loop(
                        jobs_rx,
                        Reporter {
                            path,
                            events: events_tx,
                            waker,
                            failed: false,
                        },
                    )
                })?;
            self.writer = Some(Writer {
                jobs,
                events,
                handle,
            });
        }
        Ok(self.writer.as_ref().unwrap())
    }

    fn queue_write(&mut self, data: Checkpoint) -> io::Result<()> {
        let writer = self.ensure_writer()?;
        writer
            .jobs
            .send(Job::Write(data))
            .map_err(|_| io::Error::other("Recovery writer stopped"))?;
        self.checkpointed = true;
        Ok(())
    }

    fn queue_remove(&mut self) -> io::Result<()> {
        let writer = self.ensure_writer()?;
        writer
            .jobs
            .send(Job::Remove)
            .map_err(|_| io::Error::other("Recovery writer stopped"))?;
        self.checkpointed = false;
        Ok(())
    }

    fn stop_writer(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.jobs.send(Job::Stop);
            let _ = writer.handle.join();
        }
    }

    fn drain_events(&mut self) {
        loop {
            let event = match &self.writer {
                Some(writer) => writer.events.try_recv().ok(),
                None => None,
            };
            let Some(event) = event else {
                break;
            };
            self.apply_event(event);
        }
    }

    fn apply_event(&mut self, event: Event) {
        match event {
            Event::Written(Ok(())) | Event::Removed(Ok(())) => {
                self.last_error = None;
                self.set_warning(None);
            }
            Event::Written(Err(error)) => {
                self.set_warning(Some(format!(
                    "Could not checkpoint unsaved edits: {}",
                    error.message
                )));
                self.last_error = Some(error);
            }
            Event::Removed(Err(error)) => {
                self.checkpointed = true;
                self.set_warning(Some(format!(
                    "Could not remove the saved recovery checkpoint: {}",
                    error.message
                )));
                self.last_error = Some(error);
            }
        }
    }

    pub fn setup(&mut self, waker: rune::Waker) {
        self.waker = Some(waker);
    }

    pub fn poll(&mut self) -> bool {
        self.drain_events();
        std::mem::take(&mut self.warning_changed)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        let ack = if let Some(writer) = &self.writer {
            let (tx, rx) = mpsc::channel();
            writer.jobs.send(Job::Flush(tx)).ok().map(|()| rx)
        } else {
            None
        };
        if let Some(rx) = ack {
            let _ = rx.recv();
        }
        self.drain_events();
        match self.last_error.take() {
            Some(error) => Err(error.io_error()),
            None => Ok(()),
        }
    }
}

impl Drop for Recovery {
    fn drop(&mut self) {
        let _ = self.flush();
        self.stop_writer();
    }
}

fn writer_loop(jobs: Receiver<Job>, mut reporter: Reporter) {
    const WINDOW: Duration = Duration::from_millis(250);
    let mut pending: Option<Action> = None;
    let mut first_pending: Option<Instant> = None;
    loop {
        let job = if let Some(first) = first_pending {
            let deadline = first + WINDOW;
            let now = Instant::now();
            if now >= deadline {
                if let Some(action) = pending.take() {
                    reporter.run(action);
                }
                first_pending = None;
                continue;
            }
            match jobs.recv_timeout(deadline - now) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(action) = pending.take() {
                        reporter.run(action);
                    }
                    first_pending = None;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    if let Some(action) = pending.take() {
                        reporter.run(action);
                    }
                    break;
                }
            }
        } else {
            match jobs.recv() {
                Ok(job) => job,
                Err(_) => break,
            }
        };
        match job {
            Job::Write(data) => {
                pending = Some(Action::Write(data));
                if first_pending.is_none() {
                    first_pending = Some(Instant::now());
                }
            }
            Job::Remove => {
                pending = Some(Action::Remove);
                if first_pending.is_none() {
                    first_pending = Some(Instant::now());
                }
            }
            Job::Flush(ack) => {
                if let Some(action) = pending.take() {
                    reporter.run(action);
                }
                first_pending = None;
                let _ = ack.send(());
            }
            Job::Stop => {
                if let Some(action) = pending.take() {
                    reporter.run(action);
                }
                break;
            }
        }
    }
}

struct Reporter {
    path: PathBuf,
    events: Sender<Event>,
    waker: Option<rune::Waker>,
    failed: bool,
}

impl Reporter {
    fn run(&mut self, action: Action) {
        let (event, failed) = match action {
            Action::Write(data) => {
                let result = write_checkpoint(&self.path, &data).map_err(|e| StoredError::new(&e));
                let failed = result.is_err();
                (Event::Written(result), failed)
            }
            Action::Remove => {
                let result = remove_checkpoint_file(&self.path).map_err(|e| StoredError::new(&e));
                let failed = result.is_err();
                (Event::Removed(result), failed)
            }
        };
        let _ = self.events.send(event);
        if (failed || self.failed)
            && let Some(waker) = &self.waker
        {
            waker();
        }
        self.failed = failed;
    }
}

fn write_checkpoint(path: &Path, data: &Checkpoint) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("No recovery directory"))?;
    std::fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut tmp, data)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn remove_checkpoint_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

impl State {
    pub fn configure_recovery(&mut self, path: PathBuf) {
        if self.recovery.writer.is_some() {
            let _ = self.recovery.flush();
        }
        if self.recovery.path.as_deref() != Some(path.as_path()) {
            self.recovery.stop_writer();
            self.recovery.checkpointed = false;
        }
        self.recovery.path = Some(path);
        match self.read_checkpoint() {
            Ok(()) => self.recovery.set_warning(None),
            Err(e) => self
                .recovery
                .set_warning(Some(format!("Could not read the recovery checkpoint: {e}"))),
        }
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
        if self.current.is_none() || self.recovery.pending.is_some() || self.recovery.path.is_none()
        {
            return;
        }
        if self.edit.text == self.saved {
            if self.check_recovered_disk().is_ok() {
                self.finish_recovery();
            }
            return;
        }
        let Some((root, file)) = self.workspace.as_ref().zip(self.current.as_ref()) else {
            return;
        };
        let (root, file) = (root.clone(), file.clone());
        let workspace = match self.recovery.canonical_workspace(&root) {
            Ok(workspace) => workspace,
            Err(e) => {
                self.recovery
                    .set_warning(Some(format!("Could not checkpoint unsaved edits: {e}")));
                return;
            }
        };
        let data = Checkpoint {
            workspace,
            file,
            saved: self.saved.clone(),
            text: self.edit.text.clone(),
        };
        if let Err(e) = self.recovery.queue_write(data) {
            self.recovery
                .set_warning(Some(format!("Could not checkpoint unsaved edits: {e}")));
        }
    }

    fn remove_checkpoint(&mut self) -> io::Result<()> {
        if self.recovery.path.is_some() {
            self.recovery.queue_remove()?;
            self.recovery.flush()?;
        }
        Ok(())
    }

    pub fn finish_recovery(&mut self) {
        if self.recovery.pending.is_some() || self.edit.text != self.saved || self.recovery.conflict
        {
            return;
        }
        self.recovery.restored = false;
        self.recovery.review = None;
        if self.recovery.checkpointed
            && let Err(e) = self.recovery.queue_remove()
        {
            self.recovery.set_warning(Some(format!(
                "Could not remove the saved recovery checkpoint: {e}"
            )));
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
        self.recovery.flush()?;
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
            self.recovery.set_warning(None);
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
        self.recovery.set_warning(None);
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
        state.recovery.flush().unwrap();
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
        resumed.recovery.flush().unwrap();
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
            resumed.recovery.flush().unwrap();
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

    #[test]
    fn many_quick_changes_write_newest_text() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.md"), "original").unwrap();
        let checkpoint = dir.path().join("recovery.json");
        let mut state = State::restore(Some(dir.path().to_path_buf()), Some("note.md".into()));
        state.configure_recovery(checkpoint.clone());
        for i in 0..50 {
            state.edit.text = format!("draft {i}");
            live::changed(&mut state, &mut rune::Tx::default());
        }
        state.recovery.flush().unwrap();
        let data: Checkpoint =
            serde_json::from_str(&std::fs::read_to_string(&checkpoint).unwrap()).unwrap();
        assert_eq!(data.text, "draft 49");
    }

    #[test]
    fn write_then_remove_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.md"), "original").unwrap();
        let checkpoint = dir.path().join("recovery.json");
        let mut state = State::restore(Some(dir.path().to_path_buf()), Some("note.md".into()));
        state.configure_recovery(checkpoint.clone());
        state.edit.text = "unsaved".into();
        live::changed(&mut state, &mut rune::Tx::default());
        state.save().unwrap();
        state.recovery.flush().unwrap();
        assert!(!checkpoint.exists());
    }

    #[test]
    fn unwritable_directory_gives_warning_and_success_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.md"), "original").unwrap();
        let read_only = dir.path().join("read-only");
        std::fs::create_dir(&read_only).unwrap();
        let mut permissions = std::fs::metadata(&read_only).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o555);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(true);
        std::fs::set_permissions(&read_only, permissions).unwrap();
        let checkpoint = read_only.join("recovery.json");
        let mut state = State::restore(Some(dir.path().to_path_buf()), Some("note.md".into()));
        state.configure_recovery(checkpoint);
        state.edit.text = "unsaved".into();
        live::changed(&mut state, &mut rune::Tx::default());
        assert!(state.recovery.flush().is_err());
        assert!(state.recovery.poll());
        assert!(
            state
                .recovery
                .warning
                .as_deref()
                .is_some_and(|warning| warning.starts_with("Could not checkpoint unsaved edits:"))
        );
        let mut permissions = std::fs::metadata(&read_only).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o755);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(false);
        std::fs::set_permissions(&read_only, permissions).unwrap();
        state.edit.text = "newer".into();
        live::changed(&mut state, &mut rune::Tx::default());
        state.recovery.flush().unwrap();
        assert!(state.recovery.poll());
        assert!(state.recovery.warning.is_none());
    }

    #[test]
    fn drop_flushes_pending_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.md"), "original").unwrap();
        let checkpoint = dir.path().join("recovery.json");
        {
            let mut state = State::restore(Some(dir.path().to_path_buf()), Some("note.md".into()));
            state.configure_recovery(checkpoint.clone());
            state.edit.text = "dropped".into();
            live::changed(&mut state, &mut rune::Tx::default());
        }
        let data: Checkpoint =
            serde_json::from_str(&std::fs::read_to_string(&checkpoint).unwrap()).unwrap();
        assert_eq!(data.text, "dropped");
    }
}
