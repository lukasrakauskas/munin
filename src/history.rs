//! Retained Markdown snapshots for a workspace, excluded from device sync.
use crate::{live, state::State, sync::store::META};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
};

const HISTORY: &str = "history";
pub const MAX_REVISIONS: usize = 25;
pub const MAX_REVISION_LIMIT: usize = 500;
pub const MAX_DELETED_LIMIT: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Retention {
    pub revisions: usize,
    pub deleted: usize,
}
impl Default for Retention {
    fn default() -> Self {
        Self {
            revisions: MAX_REVISIONS,
            deleted: 0,
        }
    }
}
impl Retention {
    fn valid(self) -> bool {
        (1..=MAX_REVISION_LIMIT).contains(&self.revisions) && self.deleted <= MAX_DELETED_LIMIT
    }
    pub fn parse(revisions: &str, deleted: &str) -> io::Result<Self> {
        let revisions = revisions
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|value| (1..=MAX_REVISION_LIMIT).contains(value))
            .ok_or_else(|| {
                io::Error::other(format!(
                    "Saved revisions per note must be from 1 to {MAX_REVISION_LIMIT}"
                ))
            })?;
        let deleted = deleted
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|value| *value <= MAX_DELETED_LIMIT)
            .ok_or_else(|| {
                io::Error::other(format!(
                    "Deleted notes to keep must be from 0 to {MAX_DELETED_LIMIT} (0 keeps all)"
                ))
            })?;
        Ok(Self { revisions, deleted })
    }
}

pub fn retention(root: &Path) -> Retention {
    let path = root.join(META).join("history.json");
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Retention>(&bytes).ok())
        .filter(|r| r.valid())
        .unwrap_or_default()
}

pub fn set_retention(root: &Path, retention: Retention) -> io::Result<()> {
    if !retention.valid() {
        return Err(io::Error::other("Invalid history retention"));
    }
    let meta = root.join(META);
    safe_dir(&meta, true)?;
    crate::sync::store::atomic(
        &meta.join("history.json"),
        &serde_json::to_vec(&retention).map_err(io::Error::other)?,
    )?;
    prune_versions(root, retention.revisions);
    if retention.deleted > 0 {
        prune_deleted(root, retention.deleted);
    }
    Ok(())
}

fn prune_versions(root: &Path, limit: usize) {
    let Ok(versions) = history_root(root, false) else {
        return;
    };
    let Ok(entries) = fs::read_dir(versions.join("versions")) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_type()
            .is_ok_and(|ty| ty.is_dir() && !ty.is_symlink())
        {
            continue;
        }
        let Ok(files) = fs::read_dir(entry.path()) else {
            continue;
        };
        let mut snapshots: Vec<_> = files
            .flatten()
            .filter_map(|file| {
                let path = file.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("snapshot")
                    || !file.file_type().is_ok_and(|ty| ty.is_file())
                {
                    return None;
                }
                read_entry(&path)
                    .ok()
                    .map(|(header, _)| (header.created, path))
            })
            .collect();
        snapshots.sort_unstable_by_key(|(created, _)| std::cmp::Reverse(*created));
        for (_, path) in snapshots.into_iter().skip(limit) {
            let _ = fs::remove_file(path);
        }
    }
}

fn prune_deleted(root: &Path, limit: usize) {
    let Ok(directory) = history_root(root, false) else {
        return;
    };
    let Ok(files) = fs::read_dir(directory.join("deleted")) else {
        return;
    };
    let mut snapshots: Vec<_> = files
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("snapshot")
                || !file.file_type().is_ok_and(|ty| ty.is_file())
            {
                return None;
            }
            read_entry(&path)
                .ok()
                .map(|(header, _)| (header.created, path))
        })
        .collect();
    snapshots.sort_unstable_by_key(|(created, _)| std::cmp::Reverse(*created));
    for (_, path) in snapshots.into_iter().skip(limit) {
        let _ = fs::remove_file(path);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Revision,
    Deleted,
}

#[derive(Deserialize, Serialize)]
struct Header {
    note: PathBuf,
    created: i64,
}

pub struct Entry {
    header: Header,
    path: PathBuf,
}

impl Entry {
    pub fn note(&self) -> &Path {
        &self.header.note
    }

    pub fn date(&self) -> String {
        DateTime::from_timestamp_micros(self.header.created)
            .map(|time| {
                time.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| "Unknown date".into())
    }

    fn preview(&self, root: &Path, kind: Kind) -> io::Result<String> {
        Ok(String::from_utf8_lossy(&self.bytes(root, kind)?).into_owned())
    }

    fn bytes(&self, root: &Path, kind: Kind) -> io::Result<Vec<u8>> {
        let directory = entries_dir(root, kind, self.note(), false)?;
        if self.path.parent() != Some(&directory) {
            return Err(io::Error::other(
                "History entry no longer belongs to this workspace",
            ));
        }
        let (_, mut reader) = read_entry(&self.path)?;
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

pub struct Panel {
    pub kind: Kind,
    pub entries: Vec<Entry>,
    pub selected: Option<(usize, String)>,
}

fn safe_dir(path: &Path, create: bool) -> io::Result<()> {
    if create {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::other(
            "History must be stored in a real directory",
        ));
    }
    Ok(())
}

fn validate_note(path: &Path) -> io::Result<()> {
    if !path
        .components()
        .all(|part| matches!(part, Component::Normal(name) if name != META))
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err(io::Error::other("Invalid history note path"));
    }
    Ok(())
}

fn history_root(root: &Path, create: bool) -> io::Result<PathBuf> {
    let meta = root.join(META);
    safe_dir(&meta, create)?;
    let path = meta.join(HISTORY);
    safe_dir(&path, create)?;
    Ok(path)
}

fn entries_dir(root: &Path, kind: Kind, note: &Path, create: bool) -> io::Result<PathBuf> {
    let mut directory = history_root(root, create)?;
    directory.push(match kind {
        Kind::Revision => "versions",
        Kind::Deleted => "deleted",
    });
    safe_dir(&directory, create)?;
    if kind == Kind::Revision {
        let key = blake3::hash(crate::state::path_id(note).as_bytes()).to_hex();
        directory.push(key.as_str());
        safe_dir(&directory, create)?;
    }
    Ok(directory)
}

fn record(root: &Path, kind: Kind, note: &Path, source: &[u8]) -> io::Result<PathBuf> {
    validate_note(note)?;
    let directory = entries_dir(root, kind, note, true)?;
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    serde_json::to_writer(
        &mut file,
        &Header {
            note: note.to_path_buf(),
            created: Utc::now().timestamp_micros(),
        },
    )?;
    file.write_all(b"\n")?;
    file.write_all(source)?;
    file.as_file().sync_all()?;
    let path = directory.join(format!("{}.snapshot", uuid::Uuid::new_v4()));
    file.persist_noclobber(&path).map_err(|e| e.error)?;
    Ok(path)
}

pub fn archive_attachment(root: &Path, key: &str, bytes: &[u8]) -> io::Result<()> {
    if !crate::attachments::valid_key(key) {
        return Err(io::Error::other("Invalid attachment filename"));
    }
    let directory = history_root(root, true)?.join("attachments");
    safe_dir(&directory, true)?;
    let path = directory.join(key);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
            return (fs::read(&path)? == bytes)
                .then_some(())
                .ok_or_else(|| io::Error::other("Attachment history path is blocked"));
        }
        Ok(_) => return Err(io::Error::other("Attachment history path is blocked")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(&path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => (fs::read(&path)?
            == bytes)
            .then_some(())
            .ok_or_else(|| io::Error::other("Attachment history path is blocked")),
        Err(error) => Err(error.error),
    }
}

pub fn retain_before(
    root: &Path,
    kind: Kind,
    note: &Path,
    source: impl AsRef<[u8]>,
    change: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let entry = record(root, kind, note, source.as_ref())?;
    let result = change();
    if result.is_err() {
        let _ = fs::remove_file(entry);
    } else {
        let limits = retention(root);
        if kind == Kind::Revision {
            // Once the note is saved, housekeeping errors must never make it appear unsaved.
            if let Ok(entries) = list(root, kind, note) {
                for entry in entries.into_iter().skip(limits.revisions) {
                    let _ = fs::remove_file(entry.path);
                }
            }
        } else if limits.deleted > 0 {
            prune_deleted(root, limits.deleted);
        }
    }
    result
}

fn read_entry(path: &Path) -> io::Result<(Header, BufReader<fs::File>)> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("History entry must be a regular file"));
    }
    let mut reader = BufReader::new(fs::File::open(path)?);
    let mut header = String::new();
    reader.by_ref().take(64 * 1024).read_line(&mut header)?;
    if !header.ends_with('\n') {
        return Err(io::Error::other("Invalid history entry header"));
    }
    let header: Header = serde_json::from_str(&header)?;
    validate_note(&header.note)?;
    Ok((header, reader))
}

fn list(root: &Path, kind: Kind, note: &Path) -> io::Result<Vec<Entry>> {
    let path = match entries_dir(root, kind, note, false) {
        Ok(directory) => directory,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("snapshot")
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let (header, _) = read_entry(&path)?;
        entries.push(Entry { header, path });
    }
    entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.header.created));
    Ok(entries)
}

fn purge(root: &Path) -> io::Result<()> {
    match history_root(root, false) {
        Ok(directory) => fs::remove_dir_all(directory),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

impl State {
    pub fn open_history(&mut self, kind: Kind) -> io::Result<()> {
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let note = match kind {
            Kind::Revision => self
                .current
                .as_deref()
                .ok_or_else(|| io::Error::other("No note selected"))?,
            Kind::Deleted => Path::new(""),
        };
        let entries = list(root, kind, note)?;
        let selected = entries
            .first()
            .map(|entry| entry.preview(root, kind).map(|text| (0, text)))
            .transpose()?;
        self.history = Some(Panel {
            kind,
            entries,
            selected,
        });
        live::pause(self);
        Ok(())
    }

    pub fn preview_history(&mut self, index: usize) -> io::Result<()> {
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let panel = self
            .history
            .as_mut()
            .ok_or_else(|| io::Error::other("History is closed"))?;
        let entry = panel
            .entries
            .get(index)
            .ok_or_else(|| io::Error::other("No history entry selected"))?;
        panel.selected = Some((index, entry.preview(root, panel.kind)?));
        Ok(())
    }

    pub fn restore_revision(&mut self) -> io::Result<()> {
        let panel = self
            .history
            .as_ref()
            .filter(|p| p.kind == Kind::Revision)
            .ok_or_else(|| io::Error::other("Note history is closed"))?;
        let (index, text) = panel
            .selected
            .as_ref()
            .ok_or_else(|| io::Error::other("No revision selected"))?;
        let target = panel.entries[*index].note().to_path_buf();
        if self.current.as_deref() != Some(&target) {
            return Err(io::Error::other(
                "Open the revision's note before restoring it",
            ));
        }
        let text = text.clone();
        self.save()?;
        if self.current.as_deref() != Some(&target) {
            return Err(io::Error::other(
                "The note moved or disappeared while saving",
            ));
        }
        live::blur(self);
        self.edit.undo_group(|doc| {
            doc.set_selection(0, doc.text.len());
            doc.insert(&text);
        });
        self.checkpoint();
        self.save()?;
        self.history = None;
        Ok(())
    }

    fn selected_deletion(&self) -> io::Result<&Entry> {
        self.history
            .as_ref()
            .filter(|p| p.kind == Kind::Deleted)
            .and_then(|panel| {
                panel
                    .selected
                    .as_ref()
                    .and_then(|(i, _)| panel.entries.get(*i))
            })
            .ok_or_else(|| io::Error::other("No deleted note selected"))
    }

    pub fn deleted_restore_path(&self) -> io::Result<String> {
        let path = self.selected_deletion()?.note();
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        let parent = if root.join(parent).is_dir() {
            parent
        } else {
            Path::new("")
        };
        let original = parent.join(path.file_name().unwrap());
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let alternatives = (1..=1000).map(|n| {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!(" {n}")
            };
            parent.join(format!("{stem} (restored{suffix}).md"))
        });
        for candidate in std::iter::once(original).chain(alternatives) {
            match fs::symlink_metadata(root.join(&candidate)) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Ok(crate::state::path_id(&candidate));
                }
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other(
            "Choose a different path for this deleted note",
        ))
    }

    pub fn restore_deleted(&mut self, name: &str) -> io::Result<()> {
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let entry = self.selected_deletion()?;
        let bytes = entry.bytes(root, Kind::Deleted)?;
        let archive = entry.path.clone();
        self.save()?;
        let relative = self.destination(name, true)?;
        validate_note(&relative)?;
        let root = self.workspace.as_ref().unwrap();
        let path = root.join(&relative);
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&path).map_err(|e| e.error)?;
        fs::remove_file(archive)?;
        self.refresh()?;
        if std::str::from_utf8(&bytes).is_ok() {
            self.open_file(relative)?;
        } else {
            self.history = None;
        }
        Ok(())
    }

    pub fn apply_retention(&mut self, retention: Retention) -> io::Result<()> {
        crate::sync::settle(self)?;
        let root = self
            .workspace
            .clone()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        set_retention(&root, retention)?;
        self.retention_error = None;
        if self
            .history
            .as_ref()
            .is_some_and(|panel| panel.kind == Kind::Deleted)
        {
            let _ = self.open_history(Kind::Deleted);
        }
        Ok(())
    }

    pub fn purge_history(&mut self) -> io::Result<()> {
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        purge(root)?;
        self.history = None;
        Ok(())
    }

    pub fn close_history(&mut self) {
        self.history = None;
        live::focus(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::store::Store;
    use rune::TextEdit;

    #[test]
    fn saved_revisions_survive_restart_and_restore_as_a_regular_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("note.md"), "First\r\n🐦").unwrap();
        let mut state = State::restore(Some(root.to_path_buf()), Some("note.md".into()));
        state.edit = TextEdit::new("Second");
        state.save().unwrap();
        state.edit = TextEdit::new("Third");
        state.save().unwrap();
        drop(state);

        let mut resumed = State::restore(Some(root.to_path_buf()), Some("note.md".into()));
        resumed.open_history(Kind::Revision).unwrap();
        assert_eq!(resumed.history.as_ref().unwrap().entries.len(), 2);
        assert_eq!(
            resumed
                .history
                .as_ref()
                .unwrap()
                .selected
                .as_ref()
                .unwrap()
                .1,
            "Second"
        );
        resumed.preview_history(1).unwrap();
        resumed.restore_revision().unwrap();
        assert_eq!(
            fs::read_to_string(root.join("note.md")).unwrap(),
            "First\r\n🐦"
        );
        resumed.open_history(Kind::Revision).unwrap();
        assert_eq!(
            resumed
                .history
                .as_ref()
                .unwrap()
                .selected
                .as_ref()
                .unwrap()
                .1,
            "Third"
        );
    }

    #[test]
    fn deleted_note_restores_to_an_unoccupied_path_and_history_can_be_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let note = Path::new("note.md");
        fs::write(root.join(note), "original").unwrap();
        let mut state = State::restore(Some(root.to_path_buf()), None);
        state.open_file(note).unwrap();
        state.edit = TextEdit::new("deleted");
        state.save().unwrap();
        state.delete_current().unwrap();
        fs::write(root.join(note), "replacement").unwrap();

        state.open_history(Kind::Deleted).unwrap();
        assert!(state.restore_deleted("note.md").is_err());
        let alternate = state.deleted_restore_path().unwrap();
        assert_eq!(alternate, "note (restored).md");
        state.restore_deleted(&alternate).unwrap();
        assert_eq!(
            fs::read_to_string(root.join(&alternate)).unwrap(),
            "deleted"
        );
        assert_eq!(fs::read_to_string(root.join(note)).unwrap(), "replacement");
        state.open_history(Kind::Deleted).unwrap();
        assert!(state.history.as_ref().unwrap().entries.is_empty());
        state.purge_history().unwrap();
        assert!(!root.join(META).join(HISTORY).exists());
        assert!(root.join(&alternate).exists());
    }

    #[test]
    fn synced_overwrite_and_deletion_preserve_previous_disk_content() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let note = Path::new("note.md");
        fs::write(a.path().join(note), "original").unwrap();
        let mut left = Store::open(a.path()).unwrap();
        let mut right = Store::open(b.path()).unwrap();
        left.scan().unwrap();
        left.materialize().unwrap();
        right.merge(&left.snapshot()).unwrap();
        right.materialize().unwrap();

        fs::write(a.path().join(note), "updated").unwrap();
        left.scan().unwrap();
        left.materialize().unwrap();
        right.merge(&left.snapshot()).unwrap();
        right.materialize().unwrap();
        let versions = list(b.path(), Kind::Revision, note).unwrap();
        assert_eq!(
            versions[0].preview(b.path(), Kind::Revision).unwrap(),
            "original"
        );

        fs::remove_file(a.path().join(note)).unwrap();
        left.scan().unwrap();
        left.materialize().unwrap();
        right.merge(&left.snapshot()).unwrap();
        right.materialize().unwrap();
        let mut state = State::restore(Some(b.path().to_path_buf()), None);
        state.open_history(Kind::Deleted).unwrap();
        assert_eq!(
            state.history.as_ref().unwrap().selected.as_ref().unwrap().1,
            "updated"
        );
        state.restore_deleted("note.md").unwrap();
        right.scan().unwrap();
        right.materialize().unwrap();
        left.merge(&right.snapshot()).unwrap();
        left.materialize().unwrap();
        assert_eq!(fs::read_to_string(a.path().join(note)).unwrap(), "updated");
    }

    #[test]
    fn revision_retention_keeps_only_the_most_recent_copies() {
        let dir = tempfile::tempdir().unwrap();
        let note = Path::new("note.md");
        for n in 0..MAX_REVISIONS + 2 {
            retain_before(dir.path(), Kind::Revision, note, n.to_string(), || Ok(())).unwrap();
        }
        let versions = list(dir.path(), Kind::Revision, note).unwrap();
        assert_eq!(versions.len(), MAX_REVISIONS);
        assert_eq!(
            versions
                .last()
                .unwrap()
                .preview(dir.path(), Kind::Revision)
                .unwrap(),
            "2"
        );
    }

    #[test]
    fn configurable_retention_prunes_revisions_and_deleted_notes() {
        let dir = tempfile::tempdir().unwrap();
        let note = Path::new("note.md");
        for n in 0..5 {
            retain_before(dir.path(), Kind::Revision, note, n.to_string(), || Ok(())).unwrap();
        }
        for n in 0..4 {
            retain_before(
                dir.path(),
                Kind::Deleted,
                Path::new(&format!("removed-{n}.md")),
                n.to_string(),
                || Ok(()),
            )
            .unwrap();
        }
        set_retention(
            dir.path(),
            Retention {
                revisions: 2,
                deleted: 2,
            },
        )
        .unwrap();
        assert_eq!(
            retention(dir.path()),
            Retention {
                revisions: 2,
                deleted: 2
            }
        );
        assert_eq!(list(dir.path(), Kind::Revision, note).unwrap().len(), 2);
        assert_eq!(
            list(dir.path(), Kind::Deleted, Path::new(""))
                .unwrap()
                .len(),
            2
        );

        for n in 0..4 {
            retain_before(
                dir.path(),
                Kind::Deleted,
                Path::new(&format!("later-{n}.md")),
                n.to_string(),
                || Ok(()),
            )
            .unwrap();
        }
        assert_eq!(
            list(dir.path(), Kind::Deleted, Path::new(""))
                .unwrap()
                .len(),
            2
        );

        assert!(
            set_retention(
                dir.path(),
                Retention {
                    revisions: 0,
                    deleted: 0
                }
            )
            .is_err()
        );
        assert!(
            set_retention(
                dir.path(),
                Retention {
                    revisions: MAX_REVISION_LIMIT + 1,
                    deleted: 0
                }
            )
            .is_err()
        );
        assert!(
            set_retention(
                dir.path(),
                Retention {
                    revisions: 1,
                    deleted: MAX_DELETED_LIMIT + 1
                }
            )
            .is_err()
        );
        assert!(Retention::parse("x", "0").is_err());
        assert!(Retention::parse("1", "-1").is_err());
        assert!(
            Retention::parse(" 3 ", " 0 ").unwrap()
                == Retention {
                    revisions: 3,
                    deleted: 0
                }
        );
    }
}
