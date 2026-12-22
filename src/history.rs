//! Retained Markdown snapshots for a workspace, excluded from device sync.
use crate::{live, state::State, sync::store::META};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
};

const HISTORY: &str = "history";
const DAY_US: i64 = 86_400_000_000;
const TEN_MINUTES_US: i64 = 600_000_000;
pub const MAX_REVISIONS: usize = 100;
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
        let created: Vec<_> = snapshots.iter().map(|(created, _)| *created).collect();
        let keep = keep_revisions(&created, Utc::now().timestamp_micros(), limit);
        for ((_, path), keep) in snapshots.into_iter().zip(keep) {
            if !keep {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn keep_revisions(created: &[i64], now: i64, limit: usize) -> Vec<bool> {
    let mut keep = vec![false; created.len()];
    let mut recent = HashSet::new();
    let mut days = HashSet::new();
    let mut kept = 0;
    for (index, &at) in created.iter().enumerate() {
        if kept >= limit {
            break;
        }
        let selected = if index < 5 {
            true
        } else if now.saturating_sub(at) < DAY_US {
            recent.insert(at.div_euclid(TEN_MINUTES_US))
        } else {
            days.insert(at.div_euclid(DAY_US))
        };
        if selected {
            keep[index] = true;
            kept += 1;
        }
    }
    keep
}

fn remove_entry(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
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
            let kind = file.file_type().ok()?;
            if kind.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("snapshot") {
                let (header, _) = read_entry(&path).ok()?;
                (!header.folder).then_some((header.created, path))
            } else if kind.is_dir()
                && path.extension().and_then(|ext| ext.to_str()) == Some("folder")
            {
                let (header, _) = read_entry(&path.join(FOLDER_HEADER)).ok()?;
                header.folder.then_some((header.created, path))
            } else {
                None
            }
        })
        .collect();
    snapshots.sort_unstable_by_key(|(created, _)| std::cmp::Reverse(*created));
    for (_, path) in snapshots.into_iter().skip(limit) {
        let _ = remove_entry(&path);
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
    #[serde(default)]
    folder: bool,
}

pub struct Entry {
    header: Header,
    path: PathBuf,
}

impl Entry {
    pub fn note(&self) -> &Path {
        &self.header.note
    }

    pub fn is_folder(&self) -> bool {
        self.header.folder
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
        if self.header.folder {
            return Ok(
                "Deleted folder. Restore to recover the folder and all its contents.".into(),
            );
        }
        Ok(String::from_utf8_lossy(&self.bytes(root, kind)?).into_owned())
    }

    fn bytes(&self, root: &Path, kind: Kind) -> io::Result<Vec<u8>> {
        if self.header.folder {
            return Err(io::Error::other("Folder history entry has no note text"));
        }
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

fn validate_folder(path: &Path) -> io::Result<()> {
    let mut parts = path.components();
    let Some(Component::Normal(first)) = parts.next() else {
        return Err(io::Error::other("Invalid history folder path"));
    };
    if first == META
        || first == crate::attachments::DIR
        || !parts.all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(io::Error::other("Invalid history folder path"));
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

pub fn relocate(root: &Path, from: &Path, to: &Path) -> io::Result<()> {
    validate_note(from)?;
    validate_note(to)?;
    if from == to {
        return Ok(());
    }
    let source = match entries_dir(root, Kind::Revision, from, false) {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let destination = entries_dir(root, Kind::Revision, to, true)?;
    if source == destination {
        return Ok(());
    }
    for entry in fs::read_dir(&source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if fs::symlink_metadata(&target).is_ok() {
            remove_entry(&entry.path())?;
        } else {
            fs::rename(entry.path(), &target)?;
        }
    }
    fs::remove_dir(source)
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
            folder: false,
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

const FOLDER_HEADER: &str = "header.json";
const FOLDER_CONTENT: &str = "content";

pub fn archive_folder(root: &Path, relative: &Path, full: &Path) -> io::Result<()> {
    validate_folder(relative)?;
    let metadata = fs::symlink_metadata(full)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::other("Only real folders can be archived"));
    }
    let directory = entries_dir(root, Kind::Deleted, Path::new(""), true)?;
    let entry = directory.join(format!("{}.folder", uuid::Uuid::new_v4()));
    fs::create_dir(&entry)?;
    let result = (|| {
        let mut header = fs::File::create(entry.join(FOLDER_HEADER))?;
        serde_json::to_writer(
            &mut header,
            &Header {
                note: relative.to_path_buf(),
                created: Utc::now().timestamp_micros(),
                folder: true,
            },
        )?;
        header.write_all(b"\n")?;
        header.sync_all()?;
        fs::rename(full, entry.join(FOLDER_CONTENT))
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&entry);
        return Err(error);
    }
    let limits = retention(root);
    if limits.deleted > 0 {
        prune_deleted(root, limits.deleted);
    }
    Ok(())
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
                let created: Vec<_> = entries.iter().map(|entry| entry.header.created).collect();
                let keep =
                    keep_revisions(&created, Utc::now().timestamp_micros(), limits.revisions);
                for (entry, keep) in entries.into_iter().zip(keep) {
                    if !keep {
                        let _ = fs::remove_file(entry.path);
                    }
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
    if header.folder {
        validate_folder(&header.note)?;
    } else {
        validate_note(&header.note)?;
    }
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
        let kind_of = entry.file_type()?;
        if kind_of.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("snapshot") {
            let (mut header, _) = read_entry(&path)?;
            if header.folder {
                continue;
            }
            if kind == Kind::Revision {
                header.note = note.to_path_buf();
            }
            entries.push(Entry { header, path });
        } else if kind == Kind::Deleted
            && kind_of.is_dir()
            && path.extension().and_then(|ext| ext.to_str()) == Some("folder")
        {
            let Ok((header, _)) = read_entry(&path.join(FOLDER_HEADER)) else {
                continue;
            };
            let content = path.join(FOLDER_CONTENT);
            if !header.folder
                || !fs::symlink_metadata(&content)
                    .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
            {
                continue;
            }
            entries.push(Entry { header, path });
        }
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
        let entry = self.selected_deletion()?;
        let path = entry.note();
        let folder = entry.is_folder();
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
        let file_name = path
            .file_name()
            .ok_or_else(|| io::Error::other("Invalid deleted path"))?;
        let original = parent.join(file_name);
        let (stem, extension) = if folder {
            (file_name.to_string_lossy().into_owned(), String::new())
        } else {
            (
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                path.extension()
                    .map(|ext| format!(".{}", ext.to_string_lossy()))
                    .unwrap_or_else(|| ".md".into()),
            )
        };
        let alternatives = (1..=1000).map(|n| {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!(" {n}")
            };
            parent.join(format!("{stem} (restored{suffix}){extension}"))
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
        Err(io::Error::other(if folder {
            "Choose a different path for this deleted folder"
        } else {
            "Choose a different path for this deleted note"
        }))
    }

    pub fn restore_deleted(&mut self, name: &str) -> io::Result<()> {
        let root = self
            .workspace
            .clone()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let (folder, archive, bytes) = {
            let entry = self.selected_deletion()?;
            let folder = entry.is_folder();
            let archive = entry.path.clone();
            let bytes = if folder {
                let content = archive.join(FOLDER_CONTENT);
                let metadata = fs::symlink_metadata(&content)?;
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(io::Error::other("Deleted folder archive is damaged"));
                }
                None
            } else {
                Some(entry.bytes(&root, Kind::Deleted)?)
            };
            (folder, archive, bytes)
        };
        self.save()?;
        let relative = self.destination(name, !folder)?;
        if folder {
            validate_folder(&relative)?;
        } else {
            validate_note(&relative)?;
        }
        let mut cursor = root.clone();
        if let Some(parent) = relative.parent() {
            for component in parent.components() {
                cursor.push(component);
                if fs::symlink_metadata(&cursor)?.file_type().is_symlink() {
                    return Err(io::Error::other("Restore path cannot use a symlink parent"));
                }
            }
        }
        let path = root.join(&relative);
        if fs::symlink_metadata(&path).is_ok() {
            return Err(io::Error::other("Restore destination already exists"));
        }
        if folder {
            let content = archive.join(FOLDER_CONTENT);
            fs::rename(&content, &path)?;
            let _ = fs::remove_dir_all(&archive);
            self.refresh()?;
            self.open_history(Kind::Deleted)?;
            return Ok(());
        }
        let bytes = bytes.unwrap();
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
    fn renaming_note_keeps_history_previewable_and_restorable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("note.md"), "First").unwrap();
        let mut state = State::restore(Some(root.to_path_buf()), Some("note.md".into()));
        state.edit = TextEdit::new("Second");
        state.save().unwrap();
        state.edit = TextEdit::new("Third");
        state.save().unwrap();
        state
            .rename_entry(Path::new("note.md"), "renamed.md")
            .unwrap();
        state.rename_current("moved.md").unwrap();
        assert_eq!(state.current.as_deref(), Some(Path::new("moved.md")));
        state.open_history(Kind::Revision).unwrap();
        let panel = state.history.as_ref().unwrap();
        assert_eq!(panel.entries.len(), 2);
        assert_eq!(panel.selected.as_ref().unwrap().1, "Second");
        state.preview_history(1).unwrap();
        assert_eq!(
            state.history.as_ref().unwrap().selected.as_ref().unwrap().1,
            "First"
        );
        state.restore_revision().unwrap();
        assert_eq!(fs::read_to_string(root.join("moved.md")).unwrap(), "First");
        assert!(!root.join("note.md").exists());
        assert!(!root.join("renamed.md").exists());
    }

    #[test]
    fn renaming_folder_keeps_nested_note_history_previewable_and_restorable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join("folder/note.md"), "One").unwrap();
        fs::write(root.join("other.md"), "[Note](folder/note.md)").unwrap();
        let mut state = State::restore(Some(root.to_path_buf()), Some("folder/note.md".into()));
        state.edit = TextEdit::new("Two");
        state.save().unwrap();
        state.edit = TextEdit::new("Three");
        state.save().unwrap();
        state.rename_entry(Path::new("folder"), "renamed").unwrap();
        assert_eq!(state.current.as_deref(), Some(Path::new("renamed/note.md")));
        assert!(
            list(root, Kind::Revision, Path::new("folder/note.md"))
                .unwrap()
                .is_empty()
        );
        state.open_history(Kind::Revision).unwrap();
        let panel = state.history.as_ref().unwrap();
        assert_eq!(panel.entries.len(), 2);
        assert_eq!(panel.selected.as_ref().unwrap().1, "Two");
        state.preview_history(1).unwrap();
        assert_eq!(
            state.history.as_ref().unwrap().selected.as_ref().unwrap().1,
            "One"
        );
        state.restore_revision().unwrap();
        assert_eq!(
            fs::read_to_string(root.join("renamed/note.md")).unwrap(),
            "One"
        );
    }

    #[test]
    fn synced_rename_keeps_history_previewable_and_restorable() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let note = Path::new("note.md");
        let renamed = Path::new("renamed.md");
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

        fs::rename(a.path().join(note), a.path().join(renamed)).unwrap();
        left.scan().unwrap();
        right.merge(&left.snapshot()).unwrap();
        right.materialize().unwrap();
        drop(right);

        assert!(!b.path().join(note).exists());
        assert_eq!(
            fs::read_to_string(b.path().join(renamed)).unwrap(),
            "updated"
        );
        let mut state = State::restore(Some(b.path().to_path_buf()), Some(renamed.to_path_buf()));
        state.open_history(Kind::Revision).unwrap();
        let panel = state.history.as_ref().unwrap();
        assert_eq!(panel.entries.len(), 1);
        assert_eq!(panel.selected.as_ref().unwrap().1, "original");
        state.restore_revision().unwrap();
        assert_eq!(
            fs::read_to_string(b.path().join(renamed)).unwrap(),
            "original"
        );
    }

    #[test]
    fn relocate_merges_into_an_existing_destination_and_ignores_missing_history() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let from = Path::new("old.md");
        let to = Path::new("new.md");
        retain_before(root, Kind::Revision, from, "a", || Ok(())).unwrap();
        retain_before(root, Kind::Revision, from, "b", || Ok(())).unwrap();
        retain_before(root, Kind::Revision, to, "c", || Ok(())).unwrap();
        relocate(root, from, to).unwrap();
        relocate(root, from, to).unwrap();
        assert!(list(root, Kind::Revision, from).unwrap().is_empty());
        let versions = list(root, Kind::Revision, to).unwrap();
        assert_eq!(versions.len(), 3);
        assert!(versions.iter().all(|entry| entry.note() == to));
        let mut texts: Vec<_> = versions
            .iter()
            .map(|entry| entry.preview(root, Kind::Revision).unwrap())
            .collect();
        texts.sort();
        assert_eq!(
            texts,
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        relocate(root, Path::new("missing.md"), Path::new("other.md")).unwrap();
    }

    #[test]
    fn revision_retention_keeps_only_the_most_recent_copies() {
        let dir = tempfile::tempdir().unwrap();
        let note = Path::new("note.md");
        let last = MAX_REVISIONS + 1;
        for n in 0..=last {
            retain_before(dir.path(), Kind::Revision, note, n.to_string(), || Ok(())).unwrap();
        }
        let versions = list(dir.path(), Kind::Revision, note).unwrap();
        assert!(versions.len() >= 5);
        assert!(versions.len() < MAX_REVISIONS);
        for (entry, expected) in versions.iter().take(5).zip((last - 4..=last).rev()) {
            assert_eq!(
                entry.preview(dir.path(), Kind::Revision).unwrap(),
                expected.to_string()
            );
        }
        assert!(
            versions
                .iter()
                .all(|entry| entry.preview(dir.path(), Kind::Revision).unwrap() != "0")
        );
    }

    #[test]
    fn revision_retention_spans_hours_at_one_minute_saves_and_is_stable() {
        let now = 1_800_000_000_000_000;
        let created: Vec<_> = (0..200).map(|n| now - n * 60_000_000).collect();
        let keep = keep_revisions(&created, now, MAX_REVISIONS);
        let kept: Vec<_> = created
            .iter()
            .zip(&keep)
            .filter_map(|(&at, &keep)| keep.then_some(at))
            .collect();
        assert!(kept.len() <= MAX_REVISIONS);
        assert_eq!(&kept[..5], &created[..5]);
        assert!(kept[0] - kept.last().unwrap() > 3_600_000_000);
        let again = keep_revisions(&kept, now, MAX_REVISIONS);
        assert!(again.into_iter().all(|keep| keep));
    }

    #[test]
    fn old_revisions_keep_one_per_utc_day_and_future_values_are_safe() {
        let day = DAY_US;
        let hour = 3_600_000_000;
        let now = 20_000 * day + 12 * hour;
        let created = vec![
            now - hour,
            now - 2 * hour,
            now - 3 * hour,
            now - 4 * hour,
            now - 5 * hour,
            now - 2 * day,
            now - 2 * day - hour,
            now - 3 * day,
            now - 3 * day - 2 * hour,
            now - 4 * day,
            now - 4 * day - 3 * hour,
        ];
        let keep = keep_revisions(&created, now, MAX_REVISIONS);
        assert_eq!(
            keep,
            vec![
                true, true, true, true, true, true, false, true, false, true, false
            ]
        );
        let kept: Vec<_> = created
            .into_iter()
            .zip(keep)
            .filter_map(|(at, keep)| keep.then_some(at))
            .collect();
        let again = keep_revisions(&kept, now, MAX_REVISIONS);
        assert!(again.into_iter().all(|keep| keep));

        let future: Vec<_> = (0..10).map(|n| now + day - n * 60_000_000).collect();
        let keep = keep_revisions(&future, now, MAX_REVISIONS);
        let kept: Vec<_> = future
            .into_iter()
            .zip(keep)
            .filter_map(|(at, keep)| keep.then_some(at))
            .collect();
        assert!(kept.len() < 10);
        let again = keep_revisions(&kept, now, MAX_REVISIONS);
        assert!(again.into_iter().all(|keep| keep));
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
