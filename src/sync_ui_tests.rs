use super::*;
use rune::{Env, Runtime};
use std::fs;

fn runtime(width: f32) -> (tempfile::TempDir, Runtime<State>) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("note.md"), "middle").unwrap();
    let mut s = State::restore(Some(dir.path().to_owned()), None);
    s.open_file("note.md").unwrap();
    let mut rt = Runtime::new(
        s,
        view,
        (width, 700.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    rt.on_key = Some(key);
    rt.frame(0.0);
    (dir, rt)
}
fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    rt.frame(0.3);
}
fn scroll_click(rt: &mut Runtime<State>, key: &str) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    rt.frame(0.2);
    click(rt, key);
}
fn create_conflict(rt: &mut Runtime<State>) -> sync::store::Conflict {
    rt.update(|s, _| {
        s.sync.set_enabled(true).unwrap();
        s.sync.worker = None;
        sync::capture(s);
    });
    let remote_dir = tempfile::tempdir().unwrap();
    fs::write(remote_dir.path().join("note.md"), "remote version").unwrap();
    let mut remote = sync::store::Store::open(remote_dir.path()).unwrap();
    remote.scan().unwrap();
    remote.merge(rt.state.sync.snapshot()).unwrap();
    let snapshot = remote.snapshot();
    rt.state.sync.pending.push(snapshot);
    rt.state.save().unwrap();
    let conflicts = rt.state.sync.conflicts();
    assert_eq!(conflicts.len(), 1);
    conflicts[0].clone()
}
#[test]
fn long_invitation_selection_is_clipped_and_copy_and_revoke_remain_usable() {
    for width in [430.0, 1000.0] {
        let (_dir, mut rt) = runtime(width);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        let invitation = format!("munin1-{}", "abcdefgh01234567".repeat(400));
        rt.update(|s, _| {
            s.sync.set_enabled(true).unwrap();
            s.sync.invitation = Some((invitation.clone(), Instant::now()));
            settings::open(s);
        });
        rt.frame(0.3);
        rt.update(|_, tx| {
            tx.scroll_into_view("sync-copy-invite");
        });
        rt.frame(0.3);
        rt.frame(0.3);
        let viewport = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("sync-invitation-viewport"))
            .expect("invitation needs a bounded selection viewport");
        let code = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("sync-invitation-code"))
            .unwrap();
        let copy = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("sync-copy-invite"))
            .unwrap();
        let revoke = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("sync-revoke"))
            .unwrap();
        assert!(code.rect[3] > viewport.rect[3], "fixture must overflow");
        assert!(code.visible[1] >= viewport.visible[1] - 0.5);
        assert!(code.visible[1] + code.visible[3] <= viewport.rect[1] + viewport.rect[3] + 0.5);
        assert!(copy.rect[1] >= viewport.rect[1] + viewport.rect[3]);
        assert!(revoke.rect[1] >= viewport.rect[1] + viewport.rect[3]);
        assert!(revoke.rect[0] + revoke.rect[2] <= width);
        rt.update(|_, tx| tx.select_all_text("sync-invitation-code"));
        rt.frame(0.3);
        assert_eq!(rt.selected_text().as_deref(), Some(invitation.as_str()));
        let (x, y) = rt.find("sync-revoke").unwrap();
        assert!(
            !rt.contains("sync-invitation-code", x, y),
            "code selection must not reach Revoke"
        );
        click(&mut rt, "sync-copy-invite");
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some(invitation.as_str())
        );
        assert!(rt.state.sync.invitation.is_some(), "copy must not revoke");
        click(&mut rt, "sync-revoke");
        assert!(rt.state.sync.invitation.is_none());
        assert_eq!(rt.state.edit.text, "middle");
    }
}

#[test]
fn desktop_settings_tabs_separate_content_and_use_two_sync_columns() {
    let (_dir, mut rt) = runtime(1200.0);
    click(&mut rt, "open-settings");
    let elements = rt.elements();
    let left = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("sync-overview"))
        .unwrap();
    let right = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("sync-connection"))
        .unwrap();
    assert!(
        right.rect[0] >= left.rect[0] + left.rect[2],
        "desktop sync must use horizontal columns"
    );
    let nearby = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("nearby-settings"))
        .unwrap();
    assert!(
        (nearby.rect[1] - left.rect[1]).abs() < 0.5,
        "desktop columns should align at the top"
    );
    click(&mut rt, "t-general");
    let choose = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("settings-open-workspace"))
        .unwrap();
    assert!(
        choose.rect[0] > 600.0 && choose.rect[2] < 300.0,
        "desktop actions belong beside the setting, not stretched across the page"
    );
    assert!(rt.find("general-settings").is_some());
    assert!(rt.find("sync-settings").is_none());
    assert!(rt.find("privacy-settings").is_none());
    click(&mut rt, "settings-theme-1");
    assert_eq!(rt.state.theme, 1);
    click(&mut rt, "t-privacy");
    assert!(rt.find("privacy-settings").is_some());
    assert!(rt.find("settings-theme-1").is_none());
    click(&mut rt, "t-sync");
    assert!(rt.find("sync-toggle").is_some());
    assert_eq!(rt.state.edit.text, "middle");
    assert!(rt.state.changed_at.is_none());
}

#[test]
fn theme_choices_fit_desktop_and_narrow_settings_without_changing_the_note() {
    for width in [430.0, 1200.0] {
        let (_dir, mut rt) = runtime(width);
        rt.update(|s, _| {
            settings::open(s);
            s.settings_tab = settings::Tab::General;
        });
        rt.frame(0.3);
        for id in 0..12 {
            let key = format!("settings-theme-{id}");
            let choice = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(&key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert!(choice.rect[0] >= 0.0 && choice.rect[0] + choice.rect[2] <= width);
            click(&mut rt, &key);
            assert_eq!(rt.state.theme, id);
            assert_eq!(rt.state.edit.text, "middle");
            assert!(rt.state.changed_at.is_none());
        }
    }
}

#[test]
fn theme_picker_supports_arrow_keys_and_activation() {
    let (_dir, mut rt) = runtime(1000.0);
    rt.update(|s, _| {
        settings::open(s);
        s.settings_tab = settings::Tab::General;
    });
    rt.frame(0.3);
    click(&mut rt, "settings-theme-0");
    rt.key(rune::KeyEvent {
        key: rune::Key::Right,
        mods: rune::Mods::default(),
    });
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.4);
    assert_eq!(rt.state.theme, 1);
    assert_eq!(rt.state.edit.text, "middle");
}

#[test]
fn appearance_command_and_sidebar_cycle_all_themes() {
    let (_dir, mut rt) = runtime(1000.0);
    for expected in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0] {
        rt.update(|s, tx| commands::dispatch(s, commands::Action::Theme, tx));
        rt.frame(0.3);
        assert_eq!(rt.state.theme, expected);
    }
    rt.update(|s, _| s.theme = 11);
    rt.frame(0.3);
    click(&mut rt, "theme-toggle");
    assert_eq!(rt.state.theme, 0);
}

#[test]
fn nearby_confirmation_ui_requires_explicit_accept_and_can_stop_discovery() {
    let (_dir, mut rt) = runtime(1200.0);
    rt.state.sync.set_enabled(true).unwrap();
    click(&mut rt, "open-settings");
    assert!(rt.find("sync-nearby-toggle").is_some());
    click(&mut rt, "sync-nearby-toggle");
    assert!(rt.state.sync.nearby);
    rt.update(|s, _| {
        let id = iroh::SecretKey::generate().public();
        s.sync.requests.insert(
            "test-session".into(),
            sync::Request {
                id: "test-session".into(),
                peer: sync::Peer {
                    addr: id.into(),
                    name: "Desktop".into(),
                },
                fingerprint: "1234 ABCD 5678".into(),
                outgoing: false,
                expires: Instant::now() + Duration::from_secs(90),
            },
        );
    });
    rt.frame(0.3);
    assert!(rt.find("nearby-accept-test-session").is_some());
    assert!(rt.find("nearby-decline-test-session").is_some());
    assert!(
        rt.state.sync.peers().is_empty(),
        "a discovered request isn't authorization"
    );
    click(&mut rt, "sync-nearby-toggle");
    assert!(!rt.state.sync.nearby);
    assert!(rt.state.sync.requests.is_empty());
    assert_eq!(rt.state.edit.text, "middle");
}

#[test]
fn settings_opens_from_button_and_shortcut_without_editing_note() {
    let (_dir, mut rt) = runtime(1000.0);
    click(&mut rt, "open-settings");
    assert!(rt.state.settings);
    assert!(rt.find("sync-settings").is_some());
    rt.ime(rune::Ime::Commit("not a note edit".into()));
    assert_eq!(rt.state.edit.text, "middle");
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: Default::default(),
    });
    rt.frame(0.0);
    assert!(!rt.state.settings);
    rt.key(rune::KeyEvent {
        key: rune::Key::Command(','),
        mods: rune::Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            ..Default::default()
        },
    });
    rt.frame(0.0);
    assert!(rt.state.settings);
    assert!(
        commands::registry()
            .into_iter()
            .any(|c| c.title == "Settings" && c.enabled(&rt.state))
    );
}
#[test]
fn settings_retention_saves_and_rejects_invalid_values() {
    let (dir, mut rt) = runtime(1000.0);
    rt.update(|s, _| {
        s.settings_tab = settings::Tab::Privacy;
        settings::open(s);
    });
    rt.frame(0.3);
    rt.update(|s, tx| {
        s.retention_revisions = rune::TextEdit::new("3");
        s.retention_deleted = rune::TextEdit::new("2");
        tx.scroll_to_bottom_instant("settings-scroll");
    });
    rt.frame(0.2);
    click(&mut rt, "retention-save");
    assert_eq!(
        crate::history::retention(dir.path()),
        crate::history::Retention {
            revisions: 3,
            deleted: 2
        }
    );
    assert!(rt.state.retention_error.is_none());

    rt.update(|s, tx| {
        s.retention_revisions = rune::TextEdit::new("0");
        tx.scroll_to_bottom_instant("settings-scroll");
    });
    rt.frame(0.2);
    click(&mut rt, "retention-save");
    assert!(rt.state.retention_error.is_some());
    assert_eq!(crate::history::retention(dir.path()).revisions, 3);
    assert_eq!(rt.state.edit.text, "middle");
}

#[test]
fn palette_actions_leave_settings_before_opening_a_note_dialog() {
    let (_dir, mut rt) = runtime(1000.0);
    click(&mut rt, "open-settings");
    rt.update(|s, _| launcher::open(s, launcher::Scope::Actions));
    rt.frame(0.3);
    rt.ime(rune::Ime::Commit("New folder".into()));
    rt.frame(0.1);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    rt.frame(0.3);
    assert!(!rt.state.settings);
    assert_eq!(rt.state.dialog, Some(crate::dialog::Dialog::NewFolder));
    assert_eq!(rt.state.edit.text, "middle");
}

#[test]
fn narrow_settings_has_no_sidebar_or_horizontal_overflow() {
    let (_dir, mut rt) = runtime(430.0);
    click(&mut rt, "open-settings");
    assert!(rt.find("sidebar").is_none());
    for key in ["settings-close", "sync-settings", "sync-toggle"] {
        let e = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        assert!(
            e.rect[0] >= 0.0 && e.rect[0] + e.rect[2] <= 430.5,
            "{key}: {:?}",
            e.rect
        );
    }
    click(&mut rt, "settings-close");
    assert!(!rt.state.settings);
}
#[test]
fn synced_save_merges_dirty_buffer_and_remote_text_then_pause_persists() {
    let (dir, mut rt) = runtime(1000.0);
    rt.state.sync.set_enabled(true).unwrap();
    sync::capture(&mut rt.state);
    let other_dir = tempfile::tempdir().unwrap();
    let mut other = sync::store::Store::open(other_dir.path()).unwrap();
    other.merge(rt.state.sync.snapshot()).unwrap();
    other.materialize().unwrap();
    fs::write(other_dir.path().join("note.md"), "before middle").unwrap();
    other.scan().unwrap();
    rt.state.edit.text = "middle after".into();
    rt.state.sync.pending.push(other.snapshot());
    rt.state.save().unwrap();
    assert_eq!(rt.state.edit.text, "before middle after");
    assert_eq!(rt.state.saved, "before middle after");
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "before middle after"
    );
    rt.state.sync.set_enabled(false).unwrap();
    assert!(!rt.state.sync.enabled());
    assert!(rt.state.sync.worker.is_none());
    drop(rt);
    let restored = State::restore(Some(dir.path().to_owned()), Some("note.md".into()));
    assert!(!restored.sync.enabled());
    assert_eq!(restored.edit.text, "before middle after");
}
#[cfg(unix)]
#[test]
fn retrying_a_blocked_merge_does_not_duplicate_buffer_insertions() {
    let (dir, mut rt) = runtime(1000.0);
    rt.state.sync.set_enabled(true).unwrap();
    sync::capture(&mut rt.state);
    let remote_dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut remote = sync::store::Store::open(remote_dir.path()).unwrap();
    remote.merge(rt.state.sync.snapshot()).unwrap();
    remote.materialize().unwrap();
    fs::create_dir(remote_dir.path().join("blocked")).unwrap();
    fs::write(remote_dir.path().join("blocked/new.md"), "remote").unwrap();
    remote.scan().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("blocked")).unwrap();
    rt.state.edit.text = "middle after".into();
    rt.state.sync.pending.push(remote.snapshot());
    assert!(rt.state.save().is_err());
    assert_eq!(rt.state.edit.text, "middle after");
    rt.state.edit.text = "middle after again".into();
    fs::remove_file(dir.path().join("blocked")).unwrap();
    rt.state.save().unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "middle after again"
    );
    assert_eq!(rt.state.edit.text, "middle after again");
}

#[cfg(unix)]
#[test]
fn pause_remains_available_when_remote_materialization_is_blocked() {
    let (dir, mut rt) = runtime(1000.0);
    click(&mut rt, "open-settings");
    click(&mut rt, "sync-toggle");
    let outside = tempfile::tempdir().unwrap();
    fs::remove_file(dir.path().join("note.md")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("note.md")).unwrap();
    click(&mut rt, "sync-toggle");
    assert!(
        !rt.state.sync.enabled(),
        "filesystem errors must not trap a user in enabled sync"
    );
    assert!(rt.state.sync.worker.is_none());
    assert_eq!(rt.state.edit.text, "middle");
}

#[test]
fn pending_remote_update_is_retained_when_metadata_write_fails() {
    let (dir, mut rt) = runtime(1000.0);
    rt.state.sync.set_enabled(true).unwrap();
    sync::capture(&mut rt.state);
    let remote_dir = tempfile::tempdir().unwrap();
    let mut remote = sync::store::Store::open(remote_dir.path()).unwrap();
    remote.merge(rt.state.sync.snapshot()).unwrap();
    remote.materialize().unwrap();
    fs::write(remote_dir.path().join("note.md"), "remote middle").unwrap();
    remote.scan().unwrap();
    rt.state.sync.pending.push(remote.snapshot());
    let file = dir.path().join(".munin-sync/workspace.json");
    let backup = file.with_extension("backup");
    fs::rename(&file, &backup).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(rt.state.save().is_err());
    fs::remove_dir(&file).unwrap();
    fs::rename(&backup, &file).unwrap();
    rt.state.save().unwrap();
    assert_eq!(rt.state.edit.text, "remote middle");
}

#[test]
fn enabled_identity_and_trust_survive_restart_and_workspace_switch_is_local() {
    let (dir, mut rt) = runtime(1000.0);
    rt.state.sync.set_enabled(true).unwrap();
    let id = rt.state.sync.device_id().unwrap();
    drop(rt);
    let mut s = State::restore(Some(dir.path().to_owned()), Some("note.md".into()));
    assert!(s.sync.enabled(), "{:?}", s.sync.error);
    assert_eq!(s.sync.device_id().unwrap(), id);
    s.sync.set_enabled(false).unwrap();
    fs::write(dir.path().join("note.md"), "edited while paused").unwrap();
    s.sync.set_enabled(true).unwrap();
    sync::capture(&mut s);
    s.save().unwrap();
    assert_eq!(s.edit.text, "edited while paused");
    let another = tempfile::tempdir().unwrap();
    let other = State::restore(Some(another.path().to_owned()), None);
    assert!(!other.sync.enabled());
    assert!(other.sync.device_id().is_none());
}

#[test]
fn choosing_the_current_workspace_does_not_lose_its_sync_lock() {
    let (dir, mut rt) = runtime(1000.0);
    rt.state.sync.set_enabled(true).unwrap();
    sync::capture(&mut rt.state);
    let identity = rt.state.sync.device_id();
    rt.update(choose_folder);
    rt.resolve_file_dialog(Some(dir.path().to_owned())).unwrap();
    rt.frame(0.3);
    assert!(rt.state.sync.enabled(), "{:?}", rt.state.sync.error);
    assert_eq!(rt.state.sync.device_id(), identity);
}

#[test]
fn settings_enable_and_pause_keep_plain_files_and_exclude_private_metadata() {
    let (dir, mut rt) = runtime(1000.0);
    click(&mut rt, "open-settings");
    click(&mut rt, "sync-toggle");
    assert!(rt.state.sync.enabled(), "{:?}", rt.state.sync.error);
    assert!(rt.find("sync-invite").is_some());
    assert!(rt.state.files.get(".munin-sync").is_none());
    click(&mut rt, "sync-toggle");
    assert!(!rt.state.sync.enabled());
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "middle"
    );
}

#[test]
fn sync_conflict_banner_reviews_and_merges_both_versions() {
    let (dir, mut rt) = runtime(1000.0);
    let conflict = create_conflict(&mut rt);
    rt.frame(0.3);
    assert!(rt.find("review-sync-conflicts").is_some());
    let original_text = rt
        .state
        .sync
        .note_text(&conflict.original)
        .unwrap()
        .to_owned();
    let copy_text = rt.state.sync.note_text(&conflict.copy).unwrap().to_owned();
    assert_ne!(original_text, copy_text);
    scroll_click(&mut rt, "review-sync-conflicts");
    assert_eq!(
        rt.state.dialog,
        Some(crate::dialog::Dialog::ResolveSyncConflict)
    );
    assert_eq!(
        rt.state.conflict_selected.as_deref(),
        Some(conflict.copy.as_str())
    );
    assert!(rt.find("conflict-original-preview").is_some());
    assert!(rt.find("conflict-copy-preview").is_some());
    scroll_click(&mut rt, "conflict-merge");
    rt.frame(0.2);
    assert_eq!(rt.state.dialog, None);
    assert!(rt.state.sync.conflicts().is_empty());
    let merged = fs::read_to_string(dir.path().join(&conflict.original)).unwrap();
    assert!(merged.contains(&original_text));
    assert!(merged.contains(&copy_text));
    assert!(merged.contains("---"));
    assert!(!dir.path().join(&conflict.copy).exists());
}

#[test]
fn settings_conflict_review_opens_rename_dialog_and_renames_copy() {
    let (dir, mut rt) = runtime(1000.0);
    let conflict = create_conflict(&mut rt);
    rt.frame(0.3);
    let original_text = rt
        .state
        .sync
        .note_text(&conflict.original)
        .unwrap()
        .to_owned();
    let copy_text = rt.state.sync.note_text(&conflict.copy).unwrap().to_owned();
    click(&mut rt, "open-settings");
    scroll_click(&mut rt, "sync-review-conflicts");
    assert!(!rt.state.settings);
    assert_eq!(
        rt.state.dialog,
        Some(crate::dialog::Dialog::ResolveSyncConflict)
    );
    scroll_click(&mut rt, "conflict-rename");
    assert_eq!(
        rt.state.dialog,
        Some(crate::dialog::Dialog::RenameConflictCopy)
    );
    assert_eq!(rt.state.input.text, "note (resolved).md");
    scroll_click(&mut rt, "confirm-dialog");
    rt.frame(0.2);
    assert_eq!(rt.state.dialog, None);
    assert!(rt.state.sync.conflicts().is_empty());
    assert_eq!(
        fs::read_to_string(dir.path().join(&conflict.original)).unwrap(),
        original_text
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("note (resolved).md")).unwrap(),
        copy_text
    );
    assert!(!dir.path().join(&conflict.copy).exists());
}

#[test]
fn sync_now_button_is_available_and_diagnostics_export_writes_safe_json() {
    let (dir, mut rt) = runtime(1000.0);
    click(&mut rt, "open-settings");
    click(&mut rt, "sync-toggle");
    assert!(rt.state.sync.enabled(), "{:?}", rt.state.sync.error);
    click(&mut rt, "sync-now");
    assert!(rt.state.sync.error.is_none(), "{:?}", rt.state.sync.error);
    rt.update(|_, tx| tx.scroll_to_bottom_instant("settings-scroll"));
    rt.frame(0.2);
    let destination = dir.path().join("diagnostics.json");
    click(&mut rt, "sync-export-diagnostics");
    rt.resolve_file_dialog(Some(destination.clone())).unwrap();
    rt.frame(0.2);
    rt.frame(0.2);
    assert_eq!(
        rt.state.sync.diagnostics_status.as_deref(),
        Some("Diagnostics saved.")
    );
    let bytes = fs::read(&destination).unwrap();
    let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["schema"], sync::diagnostics::SCHEMA);
    assert_eq!(report["workspace"]["notes"], 1);
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("middle"));
    assert!(!text.contains(&dir.path().display().to_string()));
}
