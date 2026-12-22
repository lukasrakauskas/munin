//! Versioned workspace backup archives for local notes and managed images.
use crate::{
    attachments,
    dialog::{Dialog, start_dialog},
    fs as workspace_fs, history,
    state::State,
};
use rune::{FileDialogOptions, Tx};
use std::{
    fs,
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
};

pub const EXTENSION: &str = "munin-backup";
const MAGIC: &[u8] = b"MUNINBACKUP1\n";
const MAX_NOTE: usize = 8 * 1024 * 1024;
const MAX_NOTES_TOTAL: usize = 32 * 1024 * 1024;
const MAX_NOTES: usize = 10_000;
const MAX_ATTACHMENT: usize = attachments::MAX_BYTES;
const MAX_ATTACHMENTS_TOTAL: usize = attachments::WORKSPACE_BYTES;
const MAX_ATTACHMENTS: usize = attachments::MAX_FILES;

#[derive(Default)]
pub struct Plan {
    pub notes: Vec<(PathBuf, Vec<u8>)>,
    pub attachments: Vec<(String, Vec<u8>)>,
}

fn error(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn emit(
    out: &mut impl Write,
    hasher: &mut blake3::Hasher,
    kind: u8,
    name: &[u8],
    bytes: &[u8],
) -> io::Result<()> {
    let name_len = u32::try_from(name.len()).map_err(|_| error("Backup entry name is too long"))?;
    let bytes_len = u64::try_from(bytes.len()).map_err(|_| error("Backup entry is too large"))?;
    let header = [kind];
    out.write_all(&header)?;
    hasher.update(&header);
    let encoded = name_len.to_be_bytes();
    out.write_all(&encoded)?;
    hasher.update(&encoded);
    out.write_all(name)?;
    hasher.update(name);
    let encoded = bytes_len.to_be_bytes();
    out.write_all(&encoded)?;
    hasher.update(&encoded);
    out.write_all(bytes)?;
    hasher.update(bytes);
    Ok(())
}

fn valid_note_name(name: &str) -> io::Result<PathBuf> {
    let path = Path::new(name);
    if name.is_empty()
        || name.contains('\\')
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(segment) if segment != crate::sync::store::META && segment != attachments::DIR))
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err(error("Backup contains an unsafe note path"));
    }
    Ok(path.to_path_buf())
}

pub fn export(s: &mut State, destination: &Path) -> io::Result<()> {
    s.save()?;
    crate::sync::settle(s)?;
    let root = s
        .workspace
        .as_deref()
        .ok_or_else(|| error("Open a workspace first"))?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::new(temp.as_file_mut());
        let mut hasher = blake3::Hasher::new();
        writer.write_all(MAGIC)?;
        hasher.update(MAGIC);
        let notes = workspace_fs::scan_workspace_all(root)?;
        if notes.len() > MAX_NOTES {
            return Err(error("Workspace has too many notes for a backup"));
        }
        let mut total = 0usize;
        for note in notes {
            let bytes = workspace_fs::read_markdown(root, &note)?;
            let size = bytes.len();
            if size > MAX_NOTE || total.saturating_add(size) > MAX_NOTES_TOTAL {
                return Err(error("Workspace notes exceed the backup size limit"));
            }
            total += size;
            emit(
                &mut writer,
                &mut hasher,
                b'N',
                crate::state::path_id(&note).as_bytes(),
                bytes.as_bytes(),
            )?;
        }
        let directory = root.join(attachments::DIR);
        let mut keys = Vec::new();
        match fs::symlink_metadata(&directory) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                for entry in fs::read_dir(&directory)? {
                    let entry = entry?;
                    let key = entry.file_name().to_string_lossy().into_owned();
                    if attachments::valid_key(&key)
                        && entry.file_type()?.is_file()
                        && !entry.file_type()?.is_symlink()
                    {
                        keys.push(key);
                    }
                }
            }
            Ok(_) => return Err(error("Attachment folder must be a real directory")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        keys.sort();
        if keys.len() > MAX_ATTACHMENTS {
            return Err(error("Workspace has too many attachments for a backup"));
        }
        let mut total = 0usize;
        for key in keys {
            let path = directory.join(&key);
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_file()
                || meta.file_type().is_symlink()
                || meta.len() > MAX_ATTACHMENT as u64
            {
                return Err(error("Workspace attachment is unsafe or too large"));
            }
            let bytes = fs::read(&path)?;
            attachments::verify(&key, &bytes)?;
            if total.saturating_add(bytes.len()) > MAX_ATTACHMENTS_TOTAL {
                return Err(error("Workspace attachments exceed the backup size limit"));
            }
            total += bytes.len();
            emit(&mut writer, &mut hasher, b'A', key.as_bytes(), &bytes)?;
        }
        let trailer = hasher.finalize();
        writer.write_all(b"X")?;
        writer.write_all(trailer.as_bytes())?;
        writer.flush()?;
    }
    temp.as_file().sync_all()?;
    temp.persist(destination).map_err(|e| e.error)?;
    Ok(())
}

fn read_exact_hashed(
    reader: &mut impl Read,
    hasher: &mut blake3::Hasher,
    buffer: &mut [u8],
) -> io::Result<()> {
    reader.read_exact(buffer)?;
    hasher.update(buffer);
    Ok(())
}

fn read_u32(reader: &mut impl Read, hasher: &mut blake3::Hasher) -> io::Result<u32> {
    let mut bytes = [0u8; 4];
    read_exact_hashed(reader, hasher, &mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}

fn read_u64(reader: &mut impl Read, hasher: &mut blake3::Hasher) -> io::Result<u64> {
    let mut bytes = [0u8; 8];
    read_exact_hashed(reader, hasher, &mut bytes)?;
    Ok(u64::from_be_bytes(bytes))
}

pub fn read(path: &Path) -> io::Result<Plan> {
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(error("Backup must be a regular file"));
    }
    let mut reader = BufReader::new(file);
    let mut hasher = blake3::Hasher::new();
    let mut magic = [0u8; MAGIC.len()];
    read_exact_hashed(&mut reader, &mut hasher, &mut magic)?;
    if magic != MAGIC {
        return Err(error("This is not a Munin backup"));
    }
    let mut plan = Plan::default();
    let mut seen_notes = std::collections::BTreeSet::new();
    let mut seen_attachments = std::collections::BTreeSet::new();
    let mut notes_total = 0usize;
    let mut attachments_total = 0usize;
    loop {
        let mut kind = [0u8; 1];
        reader.read_exact(&mut kind)?;
        if kind[0] == b'X' {
            let mut expected = [0u8; 32];
            reader.read_exact(&mut expected)?;
            if hasher.finalize().as_bytes() != &expected {
                return Err(error("Backup checksum does not match"));
            }
            let mut trailing = [0u8; 1];
            if reader.read(&mut trailing)? != 0 {
                return Err(error("Backup has trailing data"));
            }
            break;
        }
        if !matches!(kind[0], b'N' | b'A') {
            return Err(error("Backup contains an unknown entry"));
        }
        hasher.update(&kind);
        let name_len = read_u32(&mut reader, &mut hasher)? as usize;
        if name_len == 0 || name_len > 4096 {
            return Err(error("Backup entry name is invalid"));
        }
        let mut name = vec![0u8; name_len];
        read_exact_hashed(&mut reader, &mut hasher, &mut name)?;
        let name = String::from_utf8(name).map_err(|_| error("Backup entry name is not UTF-8"))?;
        let length = usize::try_from(read_u64(&mut reader, &mut hasher)?)
            .map_err(|_| error("Backup entry is too large"))?;
        if kind[0] == b'N' {
            if plan.notes.len() >= MAX_NOTES
                || length > MAX_NOTE
                || notes_total.saturating_add(length) > MAX_NOTES_TOTAL
            {
                return Err(error("Backup notes exceed the size limit"));
            }
            notes_total += length;
            let note = valid_note_name(&name)?;
            if !seen_notes.insert(note.clone()) {
                return Err(error("Backup contains duplicate notes"));
            }
            let mut bytes = vec![0u8; length];
            read_exact_hashed(&mut reader, &mut hasher, &mut bytes)?;
            plan.notes.push((note, bytes));
        } else {
            if plan.attachments.len() >= MAX_ATTACHMENTS
                || length > MAX_ATTACHMENT
                || attachments_total.saturating_add(length) > MAX_ATTACHMENTS_TOTAL
            {
                return Err(error("Backup images exceed the size limit"));
            }
            attachments_total += length;
            if !attachments::valid_key(&name) {
                return Err(error("Backup contains an invalid attachment name"));
            }
            if !seen_attachments.insert(name.clone()) {
                return Err(error("Backup contains duplicate attachments"));
            }
            let mut bytes = vec![0u8; length];
            read_exact_hashed(&mut reader, &mut hasher, &mut bytes)?;
            attachments::verify(&name, &bytes)?;
            plan.attachments.push((name, bytes));
        }
    }
    Ok(plan)
}

pub fn begin_export(s: &mut State, tx: &mut Tx) {
    if s.workspace.is_none() {
        s.error = Some("Open a workspace first".into());
        return;
    }
    if let Err(error) = s.save() {
        s.error = Some(error.to_string());
        return;
    }
    let directory = Some(s.workspace.clone().unwrap());
    tx.save_file(
        FileDialogOptions {
            title: "Export workspace backup".into(),
            directory,
            file_name: Some(format!("workspace.{EXTENSION}")),
            ..Default::default()
        }
        .filter("Munin backup", &[EXTENSION]),
        |s, answer, _| match answer {
            Ok(Some(path)) => match export(s, &path) {
                Ok(()) => s.error = None,
                Err(error) => s.error = Some(error.to_string()),
            },
            Ok(None) => {}
            Err(error) => s.error = Some(error.to_string()),
        },
    );
}

pub fn begin_restore(s: &mut State, tx: &mut Tx) {
    if s.workspace.is_none() {
        s.error = Some("Open a workspace first".into());
        return;
    }
    tx.open_file(
        FileDialogOptions {
            title: "Restore workspace backup".into(),
            ..Default::default()
        }
        .filter("Munin backup", &[EXTENSION]),
        |s, answer, _| match answer {
            Ok(Some(path)) => match read(&path) {
                Ok(plan) => {
                    start_dialog(s, Dialog::RestoreWorkspaceBackup);
                    s.restore = Some(plan);
                }
                Err(error) => s.error = Some(error.to_string()),
            },
            Ok(None) => {}
            Err(error) => s.error = Some(error.to_string()),
        },
    );
}

fn ensure_parent(root: &Path, note: &Path) -> io::Result<()> {
    let mut relative = PathBuf::new();
    for component in note.parent().unwrap_or_else(|| Path::new("")).components() {
        relative.push(component);
        let full = root.join(&relative);
        match fs::symlink_metadata(&full) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => return Err(error("Backup note path is blocked by a file or symlink")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&full)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn preflight(root: &Path, plan: &Plan) -> io::Result<()> {
    for (note, _) in &plan.notes {
        let mut relative = PathBuf::new();
        let components: Vec<_> = note.components().collect();
        for (index, component) in components.iter().enumerate() {
            relative.push(component);
            let full = root.join(&relative);
            match fs::symlink_metadata(&full) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(error("Backup note path is blocked by a symlink"));
                }
                Ok(meta) if index + 1 < components.len() && !meta.is_dir() => {
                    return Err(error("Backup note path is blocked by a file"));
                }
                Ok(meta) if index + 1 == components.len() && !meta.is_file() => {
                    return Err(error("Backup note path is blocked by a folder"));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(e),
            }
        }
    }
    if !plan.attachments.is_empty() {
        let directory = root.join(attachments::DIR);
        match fs::symlink_metadata(&directory) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                for (key, _) in &plan.attachments {
                    match fs::symlink_metadata(directory.join(key)) {
                        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
                        Ok(_) => {
                            return Err(error(
                                "Backup image path is blocked by a folder or symlink",
                            ));
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            Ok(_) => return Err(error("Attachment folder must be a real directory")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn apply_plan(s: &mut State, plan: &Plan) -> io::Result<()> {
    s.save()?;
    crate::sync::settle(s)?;
    let root = s
        .workspace
        .as_deref()
        .ok_or_else(|| error("Open a workspace first"))?;
    preflight(root, plan)?;
    for (note, bytes) in &plan.notes {
        ensure_parent(root, note)?;
        let full = root.join(note);
        match fs::symlink_metadata(&full) {
            Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
                let previous = fs::read(&full)?;
                let mut temp = tempfile::NamedTempFile::new_in(full.parent().unwrap())?;
                temp.as_file().set_permissions(meta.permissions())?;
                temp.write_all(bytes)?;
                temp.as_file().sync_all()?;
                history::retain_before(root, history::Kind::Revision, note, &previous, || {
                    if workspace_fs::markdown_file(root, note).and_then(fs::read)? != previous {
                        return Err(io::Error::other("The note changed on disk"));
                    }
                    temp.persist(&full).map(|_| ()).map_err(|e| e.error)
                })?;
            }
            Ok(_) => return Err(error("Backup note path is blocked by a symlink or folder")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut temp = tempfile::NamedTempFile::new_in(full.parent().unwrap())?;
                temp.write_all(bytes)?;
                temp.as_file().sync_all()?;
                temp.persist_noclobber(&full).map_err(|e| e.error)?;
            }
            Err(e) => return Err(e),
        }
    }
    for (key, bytes) in &plan.attachments {
        attachments::install(root, key, bytes)?;
    }
    if s.sync.enabled() {
        crate::sync::flush(s)?;
    }
    s.refresh()?;
    if let Some(current) = s.current.clone()
        && plan.notes.iter().any(|(note, _)| note == &current)
    {
        s.load_note(&current)?;
    }
    Ok(())
}

pub fn apply(s: &mut State) -> io::Result<()> {
    let plan = s
        .restore
        .take()
        .ok_or_else(|| error("Choose a backup first"))?;
    let result = apply_plan(s, &plan);
    if result.is_err() {
        s.restore = Some(plan);
    } else {
        s.cleanup = None;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as stdfs;

    fn backup_workspace() -> (tempfile::TempDir, State) {
        let dir = tempfile::tempdir().unwrap();
        stdfs::create_dir(dir.path().join("nested")).unwrap();
        stdfs::write(dir.path().join("note.md"), "hello\r\n").unwrap();
        stdfs::write(dir.path().join("nested/other.md"), "other").unwrap();
        let (key, bytes) = attachments::test_png(33);
        attachments::install(dir.path(), &key, &bytes).unwrap();
        stdfs::write(
            dir.path().join("note.md"),
            format!("![Image]({}/{key})", attachments::DIR),
        )
        .unwrap();
        let state = State::restore(Some(dir.path().to_path_buf()), Some("note.md".into()));
        (dir, state)
    }

    #[test]
    fn export_and_restore_round_trip_preserves_notes_attachments_and_history() {
        let (dir, mut state) = backup_workspace();
        let target = dir.path().join(format!("copy.{EXTENSION}"));
        export(&mut state, &target).unwrap();
        let plan = read(&target).unwrap();
        assert_eq!(plan.notes.len(), 2);
        assert_eq!(plan.attachments.len(), 1);
        stdfs::write(dir.path().join("note.md"), "changed").unwrap();
        stdfs::write(dir.path().join("new.md"), "new").unwrap();
        stdfs::remove_dir_all(dir.path().join(attachments::DIR)).unwrap();
        state.restore = Some(plan);
        apply(&mut state).unwrap();
        let (key, bytes) = attachments::test_png(33);
        assert_eq!(
            stdfs::read(dir.path().join("note.md")).unwrap(),
            format!("![Image]({}/{key})", attachments::DIR).as_bytes()
        );
        assert_eq!(
            stdfs::read(dir.path().join("nested/other.md")).unwrap(),
            b"other"
        );
        assert_eq!(stdfs::read(dir.path().join("new.md")).unwrap(), b"new");
        assert_eq!(
            stdfs::read(dir.path().join(attachments::DIR).join(&key)).unwrap(),
            bytes
        );
        assert_eq!(
            state.edit.text,
            format!("![Image]({}/{key})", attachments::DIR)
        );
        state.open_file("note.md").unwrap();
        state.open_history(history::Kind::Revision).unwrap();
        assert_eq!(
            state.history.as_ref().unwrap().selected.as_ref().unwrap().1,
            "changed"
        );
    }

    #[test]
    fn tampered_and_unsafe_backups_are_rejected() {
        let (dir, mut state) = backup_workspace();
        let target = dir.path().join(format!("copy.{EXTENSION}"));
        export(&mut state, &target).unwrap();
        let mut bytes = stdfs::read(&target).unwrap();
        let last = bytes.len() - 40;
        bytes[last] ^= 1;
        stdfs::write(&target, bytes).unwrap();
        assert!(read(&target).is_err());

        let mut unsafe_name = Vec::new();
        let mut hasher = blake3::Hasher::new();
        unsafe_name.extend_from_slice(MAGIC);
        hasher.update(MAGIC);
        emit(&mut unsafe_name, &mut hasher, b'N', b"../escape.md", b"x").unwrap();
        unsafe_name.push(b'X');
        unsafe_name.extend_from_slice(hasher.finalize().as_bytes());
        stdfs::write(&target, unsafe_name).unwrap();
        assert!(read(&target).is_err());
    }
}
