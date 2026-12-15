use crate::state::State;
use std::{fs, path::Path};

#[test]
fn renaming_folder_containing_active_note_updates_path_and_saves_edits() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("folder")).unwrap();
    fs::write(dir.path().join("folder/note.md"), "old").unwrap();
    let mut s = State::restore(Some(dir.path().into()), Some("folder/note.md".into()));
    s.edit.text = "new".into();
    s.rename_entry(Path::new("folder"), "renamed").unwrap();
    assert_eq!(s.current.as_deref(), Some(Path::new("renamed/note.md")));
    assert_eq!(
        fs::read_to_string(dir.path().join("renamed/note.md")).unwrap(),
        "new"
    );
    assert!(!dir.path().join("folder").exists());
    assert_eq!(
        s.recents.first().map(|p| p.as_path()),
        Some(Path::new("renamed/note.md"))
    );
}

#[test]
fn entry_mutations_reject_collisions_traversal_and_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("note.md"), "note").unwrap();
    fs::write(dir.path().join("other.md"), "other").unwrap();
    let mut s = State::restore(Some(dir.path().into()), Some("note.md".into()));
    assert!(s.rename_entry(Path::new("note.md"), "other").is_err());
    assert!(s.rename_entry(Path::new("note.md"), "../outside").is_err());
    assert!(s.delete_entry(Path::new("../outside.md")).is_err());
    assert!(s.delete_entry(Path::new("")).is_err());
    s.edit.text = "dirty".into();
    fs::write(dir.path().join("note.md"), "external").unwrap();
    assert!(s.rename_entry(Path::new("note.md"), "renamed").is_err());
    assert!(s.delete_entry(Path::new("note.md")).is_err());
    assert_eq!(s.edit.text, "dirty");
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "external"
    );
}

#[test]
fn deleting_inactive_note_preserves_active_dirty_buffer_and_moves_folders_to_history() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("note.md"), "active").unwrap();
    fs::write(dir.path().join("other.md"), "other").unwrap();
    fs::create_dir(dir.path().join("empty")).unwrap();
    let mut s = State::restore(Some(dir.path().into()), Some("note.md".into()));
    s.edit.text = "dirty".into();
    s.delete_entry(Path::new("other.md")).unwrap();
    s.delete_entry(Path::new("empty")).unwrap();
    assert_eq!(s.current.as_deref(), Some(Path::new("note.md")));
    assert_eq!(s.edit.text, "dirty");
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "active"
    );
    fs::create_dir(dir.path().join("full")).unwrap();
    fs::write(dir.path().join("full/keep.txt"), "keep").unwrap();
    s.delete_entry(Path::new("full")).unwrap();
    assert!(!dir.path().join("full").exists());
    s.open_history(crate::history::Kind::Deleted).unwrap();
    let index = s
        .history
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|entry| entry.note() == Path::new("full"))
        .unwrap();
    assert!(s.history.as_ref().unwrap().entries[index].is_folder());
    s.preview_history(index).unwrap();
    assert_eq!(s.deleted_restore_path().unwrap(), "full");
    s.restore_deleted("full").unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("full/keep.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn deleting_folder_with_active_note_saves_and_restores_whole_tree() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/sub")).unwrap();
    fs::write(dir.path().join("docs/note.md"), "old").unwrap();
    fs::write(dir.path().join("docs/sub/data.txt"), "keep").unwrap();
    let mut s = State::restore(Some(dir.path().into()), Some("docs/note.md".into()));
    s.edit.text = "new".into();
    s.delete_entry(Path::new("docs")).unwrap();
    assert!(s.current.is_none());
    assert!(!dir.path().join("docs").exists());
    assert!(s.edit.text.is_empty());

    fs::create_dir(dir.path().join("docs")).unwrap();
    fs::write(dir.path().join("docs/note.md"), "replacement").unwrap();
    s.open_history(crate::history::Kind::Deleted).unwrap();
    assert!(s.deleted_restore_path().unwrap() == "docs (restored)");
    s.restore_deleted("docs (restored)").unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("docs (restored)/note.md")).unwrap(),
        "new"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("docs (restored)/sub/data.txt")).unwrap(),
        "keep"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/note.md")).unwrap(),
        "replacement"
    );
    assert!(s.history.as_ref().unwrap().entries.is_empty());
}

#[test]
fn folder_retention_prunes_archived_folder_directories() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["first", "second"] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("note.md"), name).unwrap();
        crate::history::archive_folder(dir.path(), Path::new(name), &dir.path().join(name))
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let mut s = State::restore(Some(dir.path().into()), None);
    s.apply_retention(crate::history::Retention {
        revisions: 25,
        deleted: 1,
    })
    .unwrap();
    s.open_history(crate::history::Kind::Deleted).unwrap();
    let entries = &s.history.as_ref().unwrap().entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].note(), Path::new("second"));
    assert!(entries[0].is_folder());
}

#[cfg(unix)]
#[test]
fn entry_mutations_refuse_symlinks_and_symlink_parents() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("note.md"), "outside").unwrap();
    std::os::unix::fs::symlink(outside.path().join("note.md"), dir.path().join("link.md")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("alias")).unwrap();
    let mut s = State::restore(Some(dir.path().into()), None);
    assert!(s.rename_entry(Path::new("link.md"), "new").is_err());
    assert!(s.delete_entry(Path::new("link.md")).is_err());
    assert!(s.delete_entry(Path::new("alias")).is_err());
    assert!(s.rename_entry(Path::new("alias/note.md"), "new").is_err());
    assert!(s.delete_entry(Path::new("alias/note.md")).is_err());
    assert_eq!(
        fs::read_to_string(outside.path().join("note.md")).unwrap(),
        "outside"
    );
}
