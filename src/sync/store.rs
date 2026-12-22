//! Durable CRDT and the strictly workspace-relative Markdown materialization boundary.
use crate::history::{self, Kind};
use automerge::{
    AutoCommit, ObjId, ObjType, ROOT, ReadDoc, ScalarValue, Value, transaction::Transactable,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

pub const META: &str = ".munin-sync";
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_NOTE: usize = 8 * 1024 * 1024;
const MAX_NOTES: usize = 10_000;
pub fn err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub text: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub original: String,
    pub copy: String,
    pub copy_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictResolution {
    Rename(String),
    KeepOriginal,
    UseCopy,
    Merge,
}
#[derive(Clone, Debug)]
pub struct ResolveConflict {
    pub copy: String,
    pub resolution: ConflictResolution,
}
#[derive(Default, Serialize, Deserialize)]
struct DiskState {
    document: Vec<u8>,
    base: Vec<u8>,
    manifest: BTreeMap<String, Note>,
}
pub struct Store {
    root: PathBuf,
    doc: AutoCommit,
    base: Vec<u8>,
    materialized_heads: Vec<automerge::ChangeHash>,
    manifest: BTreeMap<String, Note>,
    observed: Option<DiskContents>,
    disk_cache: BTreeMap<String, CachedFile>,
    _lock: fs::File,
}

type DiskContents = BTreeMap<String, Arc<str>>;

#[derive(PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(windows)]
    created: u64,
}

impl FileStamp {
    fn read(meta: &fs::Metadata) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;

        Ok(Self {
            modified: meta.modified()?,
            len: meta.len(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
            #[cfg(windows)]
            created: meta.creation_time(),
        })
    }
}

struct CachedFile {
    stamp: FileStamp,
    text: Arc<str>,
}

pub fn validate_path(path: &str) -> io::Result<()> {
    let p = Path::new(path);
    if path.is_empty()
        || path.len() > 1024
        || path.contains(['\\', ':', '\0', '<', '>', '"', '|', '?', '*'])
        || !p.components().all(|c| matches!(c, Component::Normal(_)))
        || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"))
    {
        return Err(err("Sync received an unsafe Markdown path"));
    }
    for part in path.split('/') {
        let stem = part.split('.').next().unwrap().to_ascii_uppercase();
        if part.is_empty()
            || part == META
            || part == crate::attachments::DIR
            || part.ends_with(['.', ' '])
            || part.chars().any(char::is_control)
            || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        {
            return Err(err("Sync path is not portable or targets private metadata"));
        }
    }
    Ok(())
}

pub fn atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or_else(|| err("No parent directory"))?)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(err("Refusing to replace a symlink or non-file"));
        }
        tmp.as_file().set_permissions(meta.permissions())?;
    }
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

impl Store {
    pub fn open(root: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let meta = root.join(META);
        match fs::symlink_metadata(&meta) {
            Ok(m) if !m.is_dir() || m.file_type().is_symlink() => {
                return Err(err("Sync metadata must be a real directory"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&meta)?,
            Err(e) => return Err(e),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&meta, fs::Permissions::from_mode(0o700))?;
        }
        let lock_path = meta.join("lock");
        if fs::symlink_metadata(&lock_path)
            .is_ok_and(|m| !m.is_file() || m.file_type().is_symlink())
        {
            return Err(err("Unsafe sync lock"));
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        lock.try_lock_exclusive()
            .map_err(|_| err("This workspace is already syncing in another Munin process"))?;
        let path = meta.join("workspace.json");
        let state: DiskState = if path.exists() {
            if fs::symlink_metadata(&path)?.file_type().is_symlink() {
                return Err(err("Unsafe sync metadata"));
            }
            if fs::metadata(&path)?.len() > (MAX_BYTES * 10) as u64 {
                return Err(err("Sync metadata exceeds the safety limit"));
            }
            serde_json::from_slice(&fs::read(path)?).map_err(err)?
        } else {
            DiskState::default()
        };
        let doc = if state.document.is_empty() {
            AutoCommit::new()
        } else {
            AutoCommit::load(&state.document).map_err(err)?.fork()
        };
        let materialized_heads = if state.base.is_empty() {
            Vec::new()
        } else {
            AutoCommit::load(&state.base).map_err(err)?.get_heads()
        };
        let store = Self {
            root,
            doc,
            base: state.base,
            materialized_heads,
            manifest: state.manifest,
            observed: None,
            disk_cache: BTreeMap::new(),
            _lock: lock,
        };
        store.notes()?;
        for path in store.manifest.keys() {
            validate_path(path)?;
        }
        Ok(store)
    }
    pub fn snapshot(&mut self) -> Vec<u8> {
        self.doc.save()
    }
    pub(super) fn heads(&mut self) -> Vec<automerge::ChangeHash> {
        self.doc.get_heads()
    }
    fn persist(&mut self) -> io::Result<()> {
        let state = DiskState {
            document: self.snapshot(),
            base: self.base.clone(),
            manifest: self.manifest.clone(),
        };
        atomic(
            &self.root.join(META).join("workspace.json"),
            &serde_json::to_vec(&state).map_err(err)?,
        )
    }
    pub fn merge(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MAX_BYTES {
            return Err(err("Workspace sync exceeds 32 MiB"));
        }
        let mut incoming = AutoCommit::load(bytes).map_err(err)?;
        let mut candidate = self.doc.clone();
        candidate.merge(&mut incoming).map_err(err)?;
        self.commit(candidate)
    }
    fn commit(&mut self, mut candidate: AutoCommit) -> io::Result<()> {
        notes(&candidate)?;
        if self.doc.get_heads() == candidate.get_heads() {
            return Ok(());
        }
        if candidate.save().len() > MAX_BYTES {
            return Err(err("Sync history exceeds 32 MiB"));
        }
        let previous = std::mem::replace(&mut self.doc, candidate);
        if let Err(e) = self.persist() {
            self.doc = previous;
            return Err(e);
        }
        Ok(())
    }
    pub fn notes(&self) -> io::Result<BTreeMap<String, Note>> {
        notes(&self.doc)
    }
    #[cfg(test)]
    pub fn conflicts(&self) -> io::Result<Vec<Conflict>> {
        Ok(resolved_notes(&self.doc)?.conflicts)
    }
    pub(super) fn resolved(&self) -> io::Result<(BTreeMap<String, Note>, Vec<Conflict>)> {
        let resolved = resolved_notes(&self.doc)?;
        Ok((resolved.notes, resolved.conflicts))
    }
    pub fn resolve_conflict(&mut self, action: &ResolveConflict) -> io::Result<String> {
        let resolved = resolved_notes(&self.doc)?;
        let conflict = resolved
            .conflicts
            .iter()
            .find(|conflict| conflict.copy == action.copy)
            .cloned()
            .ok_or_else(|| err("This conflict copy was already resolved or changed"))?;
        let original = resolved
            .notes
            .get(&conflict.original)
            .ok_or_else(|| err("The original note for this conflict is missing"))?;
        let copy = resolved
            .notes
            .get(&conflict.copy)
            .ok_or_else(|| err("The conflict copy is missing"))?;
        let mut candidate = self.doc.clone();
        match &action.resolution {
            ConflictResolution::Rename(new_path) => {
                validate_path(new_path)?;
                let normalized = new_path.to_lowercase();
                if resolved
                    .notes
                    .keys()
                    .any(|path| path.to_lowercase() == normalized)
                {
                    return Err(err("A note already uses that path; choose another name"));
                }
                let obj = object(&candidate, &copy.id)?;
                candidate
                    .put(&obj, "path", new_path.as_str())
                    .map_err(err)?;
                set_alive(&mut candidate, &obj)?;
            }
            ConflictResolution::KeepOriginal => tombstone(&mut candidate, &copy.id)?,
            ConflictResolution::UseCopy => {
                edit(&mut candidate, &original.id, &copy.text)?;
                tombstone(&mut candidate, &copy.id)?;
            }
            ConflictResolution::Merge => {
                let merged = merge_text(&original.text, &copy.text);
                edit(&mut candidate, &original.id, &merged)?;
                tombstone(&mut candidate, &copy.id)?;
            }
        }
        self.commit(candidate)?;
        Ok(conflict.original)
    }
    fn branch(&self) -> io::Result<AutoCommit> {
        if self.base.is_empty() {
            Ok(AutoCommit::new())
        } else {
            Ok(AutoCommit::load(&self.base).map_err(err)?.fork())
        }
    }
    fn read_disk(&mut self, reread: bool) -> io::Result<DiskContents> {
        let files = crate::fs::scan_workspace_all(&self.root)?;
        if files.len() > MAX_NOTES {
            return Err(err("Sync supports at most 10,000 Markdown notes"));
        }
        let mut result = BTreeMap::new();
        let mut total = 0;
        for path in files {
            let path = path
                .to_str()
                .ok_or_else(|| err("Sync filenames must be Unicode"))?;
            let path = if cfg!(windows) {
                path.replace('\\', "/")
            } else {
                path.to_owned()
            };
            let full = self.safe_path(&path, false)?;
            let stamp = FileStamp::read(&fs::metadata(&full)?)?;
            if stamp.len > MAX_NOTE as u64 {
                return Err(err("A note exceeds the 8 MiB sync limit"));
            }
            let text = match self.disk_cache.get(&path) {
                Some(cached) if !reread && cached.stamp == stamp => cached.text.clone(),
                _ => {
                    let text: Arc<str> = fs::read_to_string(&full)?.into();
                    if FileStamp::read(&fs::metadata(&full)?)? != stamp {
                        return Err(err(
                            "Files changed during sync; retrying without overwriting them",
                        ));
                    }
                    self.disk_cache.insert(
                        path.clone(),
                        CachedFile {
                            stamp,
                            text: text.clone(),
                        },
                    );
                    text
                }
            };
            total += text.len();
            if total > MAX_BYTES {
                return Err(err("Workspace text exceeds the 32 MiB sync limit"));
            }
            result.insert(path, text);
        }
        self.disk_cache.retain(|path, _| result.contains_key(path));
        Ok(result)
    }
    pub fn scan(&mut self) -> io::Result<()> {
        self.scan_cached(true).map(|_| ())
    }
    pub(super) fn scan_cached(&mut self, reread: bool) -> io::Result<bool> {
        let disk = self.read_disk(reread)?;
        if self.manifest.len() == disk.len()
            && self.manifest.iter().all(|(path, note)| {
                disk.get(path)
                    .is_some_and(|text| text.as_ref() == note.text)
            })
        {
            self.observed = Some(disk);
            return Ok(false);
        }
        let mut candidate = self.doc.clone();
        let desired = self.notes()?;
        for path in self.manifest.keys().chain(desired.keys()) {
            self.safe_path(path, false)?;
        }
        let mut branch = self.branch()?;
        let mut renamed = BTreeSet::new();
        for (path, old) in &self.manifest {
            if let Some(text) = disk.get(path) {
                if text.as_ref() != old.text
                    && desired.get(path).is_none_or(|n| n.text != text.as_ref())
                {
                    edit(&mut branch, &old.id, text)?;
                }
            } else {
                let candidates: Vec<_> = disk
                    .iter()
                    .filter(|(p, text)| {
                        !self.manifest.contains_key(*p)
                            && !desired.contains_key(*p)
                            && text.as_ref() == old.text
                            && !renamed.contains(*p)
                    })
                    .collect();
                if candidates.len() == 1 {
                    let (new, _) = candidates[0];
                    let obj = object(&branch, &old.id)?;
                    branch.put(&obj, "path", new.as_str()).map_err(err)?;
                    branch.delete(&obj, "deleted").map_err(err)?;
                    branch.put(&obj, "deleted", false).map_err(err)?;
                    renamed.insert(new.clone());
                } else {
                    let obj = object(&branch, &old.id)?;
                    branch.put(&obj, "deleted", true).map_err(err)?;
                }
            }
        }
        for (path, text) in &disk {
            if self.manifest.contains_key(path) || renamed.contains(path) {
                continue;
            }
            if let Some(existing) = desired.get(path) {
                if existing.text != text.as_ref() {
                    edit(&mut candidate, &existing.id, text)?;
                }
                continue;
            }
            let id = uuid::Uuid::new_v4().simple().to_string();
            let obj = branch.put_object(ROOT, &id, ObjType::Map).map_err(err)?;
            branch.put(&obj, "path", path.as_str()).map_err(err)?;
            branch.put(&obj, "deleted", false).map_err(err)?;
            let txt = branch
                .put_object(&obj, "text", ObjType::Text)
                .map_err(err)?;
            branch.update_text(&txt, text).map_err(err)?;
        }
        candidate.merge(&mut branch).map_err(err)?;
        self.commit(candidate)?;
        self.observed = Some(disk);
        Ok(true)
    }
    pub fn edit_from(&mut self, base: &[u8], path: &str, text: &str) -> io::Result<Vec<u8>> {
        let mut branch = AutoCommit::load(base).map_err(err)?.fork();
        let note = notes(&branch)?
            .remove(path)
            .ok_or_else(|| err("The edited note is not in the sync baseline"))?;
        if note.text != text {
            edit(&mut branch, &note.id, text)?;
        }
        let mut candidate = self.doc.clone();
        candidate.merge(&mut branch).map_err(err)?;
        self.commit(candidate)?;
        Ok(branch.save())
    }
    fn safe_path(&self, path: &str, create: bool) -> io::Result<PathBuf> {
        validate_path(path)?;
        let mut full = self.root.clone();
        let parts: Vec<_> = path.split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            full.push(part);
            match fs::symlink_metadata(&full) {
                Ok(m) if m.file_type().is_symlink() => return Err(err("Sync refuses symlinks")),
                Ok(m) if i + 1 < parts.len() && !m.is_dir() => {
                    return Err(err("Sync path is blocked by a file"));
                }
                Ok(m) if i + 1 == parts.len() && !m.is_file() => {
                    return Err(err("Sync note is blocked by a directory"));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if create && i + 1 < parts.len() {
                        fs::create_dir(&full)?;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(full)
    }
    pub fn materialize(&mut self) -> io::Result<()> {
        self.materialize_disk(true)
    }
    pub(super) fn materialize_cached(&mut self) -> io::Result<()> {
        self.materialize_disk(false)
    }
    fn materialize_disk(&mut self, reread: bool) -> io::Result<()> {
        let desired = self.notes()?;
        let disk = self.read_disk(reread)?;
        if let Some(observed) = &self.observed
            && observed != &disk
        {
            return Err(err(
                "Files changed during sync; retrying without overwriting them",
            ));
        }
        if self.observed.is_none() {
            for (path, old) in &self.manifest {
                if disk.get(path).map(AsRef::as_ref) != Some(old.text.as_str())
                    && disk.get(path).map(AsRef::as_ref)
                        != desired.get(path).map(|n| n.text.as_str())
                {
                    return Err(err(
                        "Local changes need scanning before remote materialization",
                    ));
                }
            }
        }
        // Validate the whole plan before touching any file, including symlink parents.
        for path in desired.keys().chain(self.manifest.keys()) {
            self.safe_path(path, false)?;
        }
        let heads = self.doc.get_heads();
        if self.manifest == desired && self.materialized_heads == heads {
            self.observed = None;
            return Ok(());
        }
        for (path, note) in &desired {
            if disk.get(path).map(AsRef::as_ref) == Some(note.text.as_str()) {
                continue;
            }
            if !self.manifest.contains_key(path) && disk.contains_key(path) {
                return Err(err(
                    "A local note blocks a synced note; refresh to preserve both",
                ));
            }
            let full = self.safe_path(path, true)?;
            if let Some(previous) = disk.get(path) {
                history::retain_before(
                    &self.root,
                    Kind::Revision,
                    Path::new(path),
                    previous.as_bytes(),
                    || {
                        verify_before_write(&full, Some(previous))?;
                        atomic(&full, note.text.as_bytes())
                    },
                )?;
            } else {
                verify_before_write(&full, None)?;
                let mut file = tempfile::NamedTempFile::new_in(full.parent().unwrap())?;
                file.write_all(note.text.as_bytes())?;
                file.as_file().sync_all()?;
                file.persist_noclobber(&full).map_err(|e| e.error)?;
            }
        }
        let mut relocated = Vec::new();
        for (path, old) in &self.manifest {
            if desired.contains_key(path) {
                continue;
            }
            let moved_to = desired
                .iter()
                .find_map(|(new, note)| (note.id == old.id).then_some(new.as_str()));
            if let Some(previous) = disk.get(path) {
                let full = self.safe_path(path, false)?;
                if moved_to.is_some() {
                    verify_before_write(&full, Some(previous))?;
                    fs::remove_file(full)?;
                } else {
                    history::retain_before(
                        &self.root,
                        Kind::Deleted,
                        Path::new(path),
                        previous.as_bytes(),
                        || {
                            verify_before_write(&full, Some(previous))?;
                            fs::remove_file(full)
                        },
                    )?;
                }
            }
            if let Some(new_path) = moved_to {
                relocated.push((path.clone(), new_path.to_owned()));
            }
        }
        let next_base = self.snapshot();
        let previous_base = std::mem::replace(&mut self.base, next_base);
        let previous_manifest = std::mem::replace(&mut self.manifest, desired);
        if let Err(error) = self.persist() {
            self.base = previous_base;
            self.manifest = previous_manifest;
            return Err(error);
        }
        for (from, to) in relocated {
            let _ = history::relocate(&self.root, Path::new(&from), Path::new(&to));
        }
        self.materialized_heads = heads;
        self.observed = None;
        Ok(())
    }
}

fn verify_before_write(path: &Path, expected: Option<&str>) -> io::Result<()> {
    let unchanged = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_NOTE as u64 => {
            expected.is_some_and(|old| fs::read(path).is_ok_and(|bytes| bytes == old.as_bytes()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => expected.is_none(),
        _ => false,
    };
    if unchanged {
        Ok(())
    } else {
        Err(err(
            "Files changed during sync; retrying without overwriting them",
        ))
    }
}

fn object(doc: &AutoCommit, id: &str) -> io::Result<ObjId> {
    match doc.get(ROOT, id).map_err(err)? {
        Some((Value::Object(ObjType::Map), obj)) => Ok(obj),
        _ => Err(err("Invalid synced note record")),
    }
}
fn set_alive(doc: &mut AutoCommit, obj: &ObjId) -> io::Result<()> {
    // Force a causal live-state write even if the previous value was false.
    // Automerge optimizes identical puts away; that would let a concurrent delete win.
    doc.delete(obj, "deleted").map_err(err)?;
    doc.put(obj, "deleted", false).map_err(err)?;
    Ok(())
}
fn tombstone(doc: &mut AutoCommit, id: &str) -> io::Result<()> {
    let obj = object(doc, id)?;
    doc.delete(&obj, "deleted").map_err(err)?;
    doc.put(&obj, "deleted", true).map_err(err)?;
    Ok(())
}
fn edit(doc: &mut AutoCommit, id: &str, value: &str) -> io::Result<()> {
    if value.len() > MAX_NOTE {
        return Err(err("Note exceeds the 8 MiB sync limit"));
    }
    let obj = object(doc, id)?;
    let (_, txt) = doc
        .get(&obj, "text")
        .map_err(err)?
        .ok_or_else(|| err("Missing note text"))?;
    doc.update_text(&txt, value).map_err(err)?;
    set_alive(doc, &obj)
}
fn merge_text(original: &str, copy: &str) -> String {
    if original.trim().is_empty() {
        return copy.to_owned();
    }
    if copy.trim().is_empty() {
        return original.to_owned();
    }
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut merged = original.trim_end_matches(['\r', '\n']).to_owned();
    merged.push_str(newline);
    merged.push_str(newline);
    merged.push_str("---");
    merged.push_str(newline);
    merged.push_str(newline);
    merged.push_str(copy.trim_start_matches(['\r', '\n']));
    merged
}
fn string(doc: &AutoCommit, obj: &ObjId, key: &str) -> io::Result<String> {
    match doc.get(obj, key).map_err(err)? {
        Some((Value::Scalar(v), _)) => v
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| err("Invalid note property")),
        _ => Err(err("Missing note property")),
    }
}
pub(super) fn document_notes(doc: &AutoCommit) -> io::Result<BTreeMap<String, Note>> {
    notes(doc)
}
struct ResolvedNotes {
    notes: BTreeMap<String, Note>,
    conflicts: Vec<Conflict>,
}
fn resolved_notes(doc: &AutoCommit) -> io::Result<ResolvedNotes> {
    let mut result = BTreeMap::new();
    let mut total = 0;
    let keys: Vec<_> = doc.keys(ROOT).collect();
    if keys.len() > MAX_NOTES {
        return Err(err("Sync history exceeds 10,000 note records"));
    }
    // Reserve all original paths so conflict names cannot shadow naturally named notes.
    let mut records = Vec::new();
    let mut reserved = BTreeSet::new();
    for id in keys {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err("Invalid synced note identity"));
        }
        let obj = object(doc, &id)?;
        let path = string(doc, &obj, "path")?;
        validate_path(&path)?;
        let (_, txt) = doc
            .get(&obj, "text")
            .map_err(err)?
            .filter(|(v, _)| matches!(v, Value::Object(ObjType::Text)))
            .ok_or_else(|| err("Invalid synced text"))?;
        let text = doc.text(txt).map_err(err)?;
        total += text.len();
        if text.len() > MAX_NOTE || total > MAX_BYTES {
            return Err(err("Synced text exceeds safety limits"));
        }
        let deleted = doc.get_all(&obj, "deleted").map_err(err)?;
        if deleted.is_empty() || deleted.iter().any(|(v, _)| !matches!(v, Value::Scalar(s) if matches!(s.as_ref(), ScalarValue::Boolean(_)))) { return Err(err("Invalid note deletion state")); }
        // A concurrent edit writes false and wins over a concurrent tombstone.
        if deleted.iter().all(
            |(v, _)| matches!(v, Value::Scalar(s) if s.as_ref() == &ScalarValue::Boolean(true)),
        ) {
            continue;
        }
        reserved.insert(path.to_lowercase());
        records.push((path, Note { id, text }));
    }
    let mut assigned: BTreeMap<String, String> = BTreeMap::new();
    let mut conflicts = Vec::new();
    for (mut path, note) in records {
        let lower = path.to_lowercase();
        if let Some(original) = assigned.get(&lower).cloned() {
            let p = Path::new(&path);
            let stem = p.file_stem().unwrap().to_str().unwrap();
            let parent = p.parent().unwrap();
            let mut n = 0;
            loop {
                let suffix = if n == 0 {
                    String::new()
                } else {
                    format!("-{n}")
                };
                let candidate =
                    parent.join(format!("{stem} (conflict {}{suffix}).md", &note.id[..8]));
                let candidate = candidate
                    .to_str()
                    .unwrap()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                let candidate_lower = candidate.to_lowercase();
                if !reserved.contains(&candidate_lower) && !assigned.contains_key(&candidate_lower)
                {
                    path = candidate;
                    assigned.insert(candidate_lower, path.clone());
                    conflicts.push(Conflict {
                        original,
                        copy: path.clone(),
                        copy_id: note.id.clone(),
                    });
                    break;
                }
                n += 1;
            }
        } else {
            assigned.insert(lower, path.clone());
        }
        result.insert(path, note);
    }
    Ok(ResolvedNotes {
        notes: result,
        conflicts,
    })
}
fn notes(doc: &AutoCommit) -> io::Result<BTreeMap<String, Note>> {
    Ok(resolved_notes(doc)?.notes)
}
