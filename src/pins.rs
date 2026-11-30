use std::{
    io,
    path::{Path, PathBuf},
};

pub fn storage(workspace: &Path) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    let root = workspace.canonicalize().ok()?;
    let id = blake3::hash(root.as_os_str().as_encoded_bytes()).to_hex();
    Some(
        crate::prefs_path()?
            .with_file_name("pins")
            .join(format!("{id}.json")),
    )
}

pub fn load(path: &Path) -> io::Result<Vec<PathBuf>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

pub fn save(path: &Path, pins: &[PathBuf]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("No pins directory"))?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, pins)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|err| err.error)?;
    Ok(())
}

pub fn toggle(state: &mut crate::state::State, path: &Path) {
    let result = state.toggle_pin(path);
    crate::report(state, result);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;

    #[test]
    fn pins_survive_save_and_follow_folder_renames() {
        let workspace = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let path = config.path().join("pins.json");
        std::fs::create_dir(workspace.path().join("old")).unwrap();
        std::fs::write(workspace.path().join("old/note.md"), "note").unwrap();
        let mut state = State::restore(Some(workspace.path().into()), None);
        state.pin_path = Some(path.clone());

        state.toggle_pin(Path::new("old/note.md")).unwrap();
        assert_eq!(load(&path).unwrap(), vec![PathBuf::from("old/note.md")]);
        state.rename_entry(Path::new("old"), "new").unwrap();
        assert_eq!(load(&path).unwrap(), vec![PathBuf::from("new/note.md")]);

        std::fs::remove_file(workspace.path().join("new/note.md")).unwrap();
        state.toggle_pin(Path::new("new/note.md")).unwrap();
        assert!(load(&path).unwrap().is_empty());
        assert!(state.pins.is_empty());
    }
}
