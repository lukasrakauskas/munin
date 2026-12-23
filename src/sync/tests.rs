use super::store::Store;
use std::fs;

fn seed(dir: &tempfile::TempDir, text: &str) -> Store {
    fs::write(dir.path().join("note.md"), text).unwrap();
    let mut s = Store::open(dir.path()).unwrap();
    s.scan().unwrap();
    s.materialize().unwrap();
    s
}

#[test]
fn offline_unicode_edits_converge_and_survive_reload() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut left = seed(&a, "Žąsis\r\n");
    let mut right = Store::open(b.path()).unwrap();
    right.merge(&left.snapshot()).unwrap();
    right.materialize().unwrap();
    fs::write(a.path().join("note.md"), "Hello Žąsis\r\n").unwrap();
    fs::write(b.path().join("note.md"), "Žąsis 🐦\r\n").unwrap();
    left.scan().unwrap();
    right.scan().unwrap();
    left.merge(&right.snapshot()).unwrap();
    right.merge(&left.snapshot()).unwrap();
    left.materialize().unwrap();
    right.materialize().unwrap();
    assert_eq!(
        fs::read_to_string(a.path().join("note.md")).unwrap(),
        "Hello Žąsis 🐦\r\n"
    );
    assert_eq!(
        fs::read_to_string(b.path().join("note.md")).unwrap(),
        "Hello Žąsis 🐦\r\n"
    );
    drop(left);
    let mut reopened = Store::open(a.path()).unwrap();
    reopened.scan().unwrap();
    reopened.materialize().unwrap();
    assert_eq!(reopened.notes().unwrap().len(), 1);
    assert_eq!(
        fs::read_to_string(a.path().join("note.md")).unwrap(),
        "Hello Žąsis 🐦\r\n"
    );
}

#[test]
fn colliding_creations_preserve_both_notes() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut left = seed(&a, "left");
    let mut right = seed(&b, "right");
    left.merge(&right.snapshot()).unwrap();
    right.merge(&left.snapshot()).unwrap();
    left.materialize().unwrap();
    right.materialize().unwrap();
    let values: std::collections::BTreeSet<_> = left
        .notes()
        .unwrap()
        .into_values()
        .map(|n| n.text)
        .collect();
    assert_eq!(values, ["left".to_string(), "right".to_string()].into());
    assert_eq!(left.notes().unwrap(), right.notes().unwrap());
}

#[test]
fn renames_and_deletes_propagate_but_edit_delete_retains_concurrent_text() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut left = seed(&a, "base");
    let mut right = Store::open(b.path()).unwrap();
    right.merge(&left.snapshot()).unwrap();
    right.materialize().unwrap();
    fs::rename(a.path().join("note.md"), a.path().join("renamed.md")).unwrap();
    left.scan().unwrap();
    right.merge(&left.snapshot()).unwrap();
    right.materialize().unwrap();
    assert!(!b.path().join("note.md").exists());
    assert_eq!(
        fs::read_to_string(b.path().join("renamed.md")).unwrap(),
        "base"
    );
    left.materialize().unwrap();
    fs::remove_file(a.path().join("renamed.md")).unwrap();
    fs::write(b.path().join("renamed.md"), "edited offline").unwrap();
    left.scan().unwrap();
    right.scan().unwrap();
    left.merge(&right.snapshot()).unwrap();
    left.materialize().unwrap();
    assert_eq!(
        fs::read_to_string(a.path().join("renamed.md")).unwrap(),
        "edited offline"
    );
    right.merge(&left.snapshot()).unwrap();
    right.materialize().unwrap();
    fs::remove_file(a.path().join("renamed.md")).unwrap();
    left.scan().unwrap();
    right.merge(&left.snapshot()).unwrap();
    right.materialize().unwrap();
    assert!(!b.path().join("renamed.md").exists());
}

#[test]
fn pending_remote_materialization_survives_restart_without_becoming_local_deletion() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut left = seed(&a, "base");
    let mut right = Store::open(b.path()).unwrap();
    right.merge(&left.snapshot()).unwrap();
    right.materialize().unwrap();
    fs::write(a.path().join("new.md"), "remote new").unwrap();
    fs::write(a.path().join("note.md"), "remote edit").unwrap();
    left.scan().unwrap();
    right.merge(&left.snapshot()).unwrap();
    drop(right);
    let mut right = Store::open(b.path()).unwrap();
    right.scan().unwrap();
    right.materialize().unwrap();
    assert_eq!(
        fs::read_to_string(b.path().join("new.md")).unwrap(),
        "remote new"
    );
    assert_eq!(
        fs::read_to_string(b.path().join("note.md")).unwrap(),
        "remote edit"
    );
}

#[test]
fn buffer_branch_merges_with_external_edits_instead_of_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = seed(&dir, "middle");
    let base = s.snapshot();
    fs::write(dir.path().join("note.md"), "before middle").unwrap();
    s.scan().unwrap();
    s.edit_from(&base, "note.md", "middle after").unwrap();
    s.materialize().unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "before middle after"
    );
}

#[test]
fn forgetting_a_device_is_persistent_without_resetting_identity() {
    let dir = tempfile::tempdir().unwrap();
    let peer = iroh::SecretKey::generate().public();
    let mut sync = super::Sync::load(Some(dir.path()));
    sync.set_enabled(true).unwrap();
    let identity = sync.device_id().unwrap();
    sync.config
        .as_mut()
        .unwrap()
        .peers
        .push(super::network::Peer {
            addr: peer.into(),
            name: "Other device".into(),
        });
    sync.save_config().unwrap();
    sync.set_enabled(false).unwrap();
    drop(sync);
    let mut sync = super::Sync::load(Some(dir.path()));
    assert_eq!(sync.peers().len(), 1);
    sync.forget(&peer.to_string()).unwrap();
    drop(sync);
    let sync = super::Sync::load(Some(dir.path()));
    assert!(sync.peers().is_empty());
    assert_eq!(sync.device_id().unwrap(), identity);
}

#[test]
fn failed_device_removal_stops_networking_instead_of_hiding_live_authorization() {
    let dir = tempfile::tempdir().unwrap();
    let peer = iroh::SecretKey::generate().public();
    let mut sync = super::Sync::load(Some(dir.path()));
    sync.set_enabled(true).unwrap();
    sync.config
        .as_mut()
        .unwrap()
        .peers
        .push(super::network::Peer {
            addr: peer.into(),
            name: "Other device".into(),
        });
    sync.set_enabled(true).unwrap();
    let file = dir.path().join(".munin-sync/device.json");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    sync.nearby = true;
    assert!(sync.forget(&peer.to_string()).is_err());
    assert!(
        !sync.nearby,
        "stopped networking must also clear nearby UI state"
    );
    assert!(
        sync.worker.is_none(),
        "failed persistence must not leave a hidden authorized network session"
    );
}

#[test]
fn peer_settings_failure_keeps_following_events_and_retries_persistence() {
    use super::network::{Event, Peer, Worker};

    let dir = tempfile::tempdir().unwrap();
    let mut sync = super::Sync::load(Some(dir.path()));
    sync.set_enabled(true).unwrap();
    let (worker, events) = Worker::for_events();
    sync.worker = Some(worker);

    let file = dir.path().join(".munin-sync/device.json");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let id = iroh::SecretKey::generate().public();
    events
        .send(Event::Peer(Peer {
            addr: id.into(),
            name: "Laptop".into(),
        }))
        .ok()
        .unwrap();
    events.send(Event::Document(vec![1, 2, 3])).ok().unwrap();
    events.send(Event::Synced(id)).ok().unwrap();

    assert!(sync.events().is_err());
    assert!(sync.peer_config_error.is_some());
    assert_eq!(sync.peers().len(), 1);
    assert!(sync.pending.is_empty());
    assert!(sync.last_success.is_none());

    assert!(sync.events().unwrap());
    assert_eq!(sync.pending, [vec![1, 2, 3]]);
    assert!(sync.last_success.is_some());
    assert!(sync.peer_config_error.is_some());

    fs::remove_dir(&file).unwrap();
    assert!(sync.events().unwrap());
    assert!(sync.peer_config_error.is_none());
    assert_eq!(sync.peers().len(), 1);
    let persisted: super::Config = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(persisted.peers.len(), 1);
    assert_eq!(persisted.peers[0].addr.id, id);
}

#[test]
fn new_pairing_celebrates_only_after_first_successful_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let mut sync = super::Sync::load(Some(dir.path()));
    sync.set_enabled(true).unwrap();
    let id = iroh::SecretKey::generate().public();
    let peer = super::network::Peer {
        addr: id.into(),
        name: "Laptop".into(),
    };
    sync.handle_event(super::network::Event::Peer(peer.clone()))
        .unwrap();
    assert!(
        sync.success.is_none(),
        "grant alone is not a completed sync"
    );
    sync.handle_event(super::network::Event::Error(Some(id), "offline".into()))
        .unwrap();
    assert!(sync.success.is_none());
    sync.handle_event(super::network::Event::Synced(id))
        .unwrap();
    let seq = sync.success.as_ref().unwrap().sequence;
    assert_eq!(sync.success.as_ref().unwrap().name, "Laptop");
    sync.handle_event(super::network::Event::Peer(peer))
        .unwrap();
    sync.handle_event(super::network::Event::Synced(id))
        .unwrap();
    assert_eq!(
        sync.success.as_ref().unwrap().sequence,
        seq,
        "ordinary autosync must not replay success FX"
    );
}

#[test]
fn nearby_candidates_are_bounded_expire_and_disappear_on_pause() {
    let dir = tempfile::tempdir().unwrap();
    let mut sync = super::Sync::load(Some(dir.path()));
    sync.set_enabled(true).unwrap();
    sync.nearby = true;
    for n in 0..70 {
        sync.handle_event(super::network::Event::Nearby(super::network::Peer {
            addr: iroh::SecretKey::generate().public().into(),
            name: format!("Device {n}"),
        }))
        .unwrap();
    }
    assert_eq!(sync.nearby_devices.len(), 64);
    let peer = sync.nearby_devices.values().next().unwrap().addr.id;
    sync.handle_event(super::network::Event::NearbyExpired(peer))
        .unwrap();
    assert_eq!(sync.nearby_devices.len(), 63);
    sync.set_enabled(false).unwrap();
    assert!(!sync.nearby && sync.nearby_devices.is_empty());
}

#[test]
fn stopped_nearby_does_not_resurrect_a_queued_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut sync = super::Sync::load(Some(dir.path()));
    sync.set_enabled(true).unwrap();
    sync.nearby = false;
    sync.handle_event(super::network::Event::PairRequest(super::Request {
        id: "stale".into(),
        peer: super::Peer {
            addr: iroh::SecretKey::generate().public().into(),
            name: "Other".into(),
        },
        fingerprint: "ABCD EFGH IJKL".into(),
        outgoing: false,
        expires: std::time::Instant::now() + std::time::Duration::from_secs(90),
    }))
    .unwrap();
    assert!(
        sync.requests.is_empty(),
        "stopping discovery must not reopen old prompts"
    );
}

#[test]
fn pairing_success_ids_are_unique_across_workspaces() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut left = super::Sync::load(Some(a.path()));
    let mut right = super::Sync::load(Some(b.path()));
    left.set_enabled(true).unwrap();
    right.set_enabled(true).unwrap();
    let id = iroh::SecretKey::generate().public();
    let peer = super::Peer {
        addr: id.into(),
        name: "Laptop".into(),
    };
    left.handle_event(super::network::Event::Peer(peer.clone()))
        .unwrap();
    right
        .handle_event(super::network::Event::Peer(peer))
        .unwrap();
    left.handle_event(super::network::Event::Synced(id))
        .unwrap();
    right
        .handle_event(super::network::Event::Synced(id))
        .unwrap();
    assert_ne!(
        left.success.unwrap().sequence,
        right.success.unwrap().sequence,
        "the compositor survives workspace switches, so a new pairing needs a distinct one-shot key"
    );
}

#[test]
fn unsafe_paths_and_symlink_parents_are_rejected_and_metadata_is_hidden() {
    for path in [
        "../escape.md",
        "/escape.md",
        "a/../../b.md",
        "a\\evil.md",
        "C:/evil.md",
        ".munin-sync/leak.md",
        "CON.md",
        "bad. /x.md",
    ] {
        assert!(super::store::validate_path(path).is_err(), "{path}");
    }
    let dir = tempfile::tempdir().unwrap();
    let mut store = seed(&dir, "safe");
    assert!(
        Store::open(dir.path()).is_err(),
        "second writer must not acquire workspace"
    );
    fs::write(dir.path().join(".munin-sync/secret.md"), "secret").unwrap();
    store.scan().unwrap();
    assert_eq!(store.notes().unwrap().len(), 1);
    assert_eq!(crate::fs::scan_workspace(dir.path()).unwrap().len(), 1);
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        fs::create_dir(source.path().join("nested")).unwrap();
        fs::write(source.path().join("nested/attack.md"), "remote").unwrap();
        let mut remote = Store::open(source.path()).unwrap();
        remote.scan().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("nested")).unwrap();
        store.merge(&remote.snapshot()).unwrap();
        assert!(store.materialize().is_err());
        assert!(!outside.path().join("attack.md").exists());
    }
}

#[test]
fn editor_changes_during_background_reconciliation_survive_and_merge() {
    use crate::state::State;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("note.md"), "middle").unwrap();
    let mut state = State::restore(Some(dir.path().into()), Some("note.md".into()));
    state.sync.set_enabled(true).unwrap();
    state.sync.worker = None;
    super::capture(&mut state);

    let remote_dir = tempfile::tempdir().unwrap();
    let mut remote = Store::open(remote_dir.path()).unwrap();
    remote.merge(state.sync.snapshot()).unwrap();
    remote.materialize().unwrap();
    fs::write(remote_dir.path().join("note.md"), "before middle").unwrap();
    remote.scan().unwrap();
    state.sync.pending.push(remote.snapshot());

    state.edit.text = "middle after".into();
    super::poll(&mut state, &mut rune::Tx::default());
    assert!(state.sync.in_flight.is_some());
    state.edit.text.push_str(" again");
    super::settle(&mut state).unwrap();
    assert_eq!(state.edit.text, "middle after again");
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "before middle after"
    );

    state.save().unwrap();
    assert_eq!(state.saved, "before middle after again");
    assert_eq!(state.edit.text, state.saved);
    assert_eq!(
        fs::read_to_string(dir.path().join("note.md")).unwrap(),
        state.saved
    );
}

#[test]
fn background_reconciliation_picks_up_external_file_changes() {
    use crate::state::State;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("note.md"), "base").unwrap();
    let mut state = State::restore(Some(dir.path().into()), Some("note.md".into()));
    state.sync.set_enabled(true).unwrap();
    state.sync.worker = None;
    super::capture(&mut state);

    fs::write(dir.path().join("note.md"), "changed externally").unwrap();
    fs::write(dir.path().join("new.md"), "added externally").unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while state.edit.text != "changed externally" && Instant::now() < deadline {
        state.sync.last_poll = None;
        super::poll(&mut state, &mut rune::Tx::default());
        super::settle(&mut state).unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(state.edit.text, "changed externally");
    assert!(state.files.get("new.md").is_some());
}

#[test]
#[ignore = "large generated workspace; run with --ignored --nocapture to measure"]
fn sync_timing_sample() {
    use crate::state::State;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    for index in 0..1000 {
        fs::write(
            dir.path().join(format!("{index:04}.md")),
            format!(
                "# Note {index}\n\n{}",
                "A line of workspace text.\n".repeat(20)
            ),
        )
        .unwrap();
    }
    let mut state = State::restore(Some(dir.path().into()), Some("0000.md".into()));
    state.sync.set_enabled(true).unwrap();
    state.sync.worker = None;
    super::capture(&mut state);

    let mut idle = Vec::new();
    let mut typing = Vec::new();
    let mut reconcile = Vec::new();
    let original = state.edit.text.clone();
    for edit in [false, true] {
        for i in 0..8 {
            if edit {
                state.edit.text = format!("{original}\nEdit {i}");
            }
            state.sync.last_poll = None;
            let started = Instant::now();
            super::poll(&mut state, &mut rune::Tx::default());
            let dispatch = started.elapsed();
            super::settle(&mut state).unwrap();
            if edit {
                typing.push(dispatch);
                reconcile.push(started.elapsed());
            } else {
                idle.push(dispatch);
            }
        }
    }

    fn print(name: &str, values: &mut [Duration]) {
        values.sort();
        println!(
            "{name}: median {:.3} ms, max {:.3} ms",
            values[4].as_secs_f64() * 1000.0,
            values[7].as_secs_f64() * 1000.0
        );
    }
    print("idle UI tick", &mut idle);
    print("typing UI tick", &mut typing);
    print("dirty reconciliation", &mut reconcile);
}

fn collision_pair() -> (tempfile::TempDir, Store, super::store::Conflict) {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut left = seed(&a, "left");
    let mut right = seed(&b, "right");
    left.merge(&right.snapshot()).unwrap();
    right.merge(&left.snapshot()).unwrap();
    left.materialize().unwrap();
    right.materialize().unwrap();
    let conflicts = left.conflicts().unwrap();
    assert_eq!(conflicts.len(), 1);
    (a, left, conflicts[0].clone())
}

fn resolve(
    left: &mut Store,
    conflict: &super::store::Conflict,
    resolution: super::store::ConflictResolution,
) -> std::io::Result<()> {
    left.resolve_conflict(&super::store::ResolveConflict {
        copy: conflict.copy.clone(),
        resolution,
    })?;
    left.materialize()
}

#[test]
fn colliding_creations_record_conflict_and_keep_original_resolution_survives_reload() {
    let (a, mut left, conflict) = collision_pair();
    let notes = left.notes().unwrap();
    assert_eq!(conflict.original, "note.md");
    assert!(conflict.copy.starts_with("note (conflict "));
    assert_eq!(notes[&conflict.copy].id, conflict.copy_id);
    assert_ne!(notes[&conflict.original].id, conflict.copy_id);
    let original_text = notes[&conflict.original].text.clone();
    let copy_text = notes[&conflict.copy].text.clone();
    assert_ne!(original_text, copy_text);
    assert_eq!(
        fs::read_to_string(a.path().join(&conflict.copy)).unwrap(),
        copy_text
    );

    resolve(
        &mut left,
        &conflict,
        super::store::ConflictResolution::KeepOriginal,
    )
    .unwrap();
    assert!(left.conflicts().unwrap().is_empty());
    let after = left.notes().unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[&conflict.original].text, original_text);
    assert_eq!(
        fs::read_to_string(a.path().join(&conflict.original)).unwrap(),
        original_text
    );
    assert!(!a.path().join(&conflict.copy).exists());
    drop(left);
    let mut reopened = Store::open(a.path()).unwrap();
    reopened.scan().unwrap();
    reopened.materialize().unwrap();
    assert!(reopened.conflicts().unwrap().is_empty());
    assert_eq!(reopened.notes().unwrap().len(), 1);
}

#[test]
fn conflict_resolution_use_copy_and_merge_replace_original_and_remove_copy() {
    let (a, mut left, conflict) = collision_pair();
    let notes = left.notes().unwrap();
    let original_text = notes[&conflict.original].text.clone();
    let copy_text = notes[&conflict.copy].text.clone();
    let expected = format!(
        "{}\n\n---\n\n{}",
        original_text.trim_end_matches(['\r', '\n']),
        copy_text.trim_start_matches(['\r', '\n'])
    );
    resolve(
        &mut left,
        &conflict,
        super::store::ConflictResolution::Merge,
    )
    .unwrap();
    assert!(left.conflicts().unwrap().is_empty());
    let after = left.notes().unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[&conflict.original].text, expected);
    assert_eq!(
        fs::read_to_string(a.path().join(&conflict.original)).unwrap(),
        expected
    );
    assert!(!a.path().join(&conflict.copy).exists());

    let (a2, mut left2, conflict2) = collision_pair();
    let notes2 = left2.notes().unwrap();
    let copy_text2 = notes2[&conflict2.copy].text.clone();
    resolve(
        &mut left2,
        &conflict2,
        super::store::ConflictResolution::UseCopy,
    )
    .unwrap();
    assert!(left2.conflicts().unwrap().is_empty());
    let after2 = left2.notes().unwrap();
    assert_eq!(after2.len(), 1);
    assert_eq!(after2[&conflict2.original].text, copy_text2);
    assert_eq!(
        fs::read_to_string(a2.path().join(&conflict2.original)).unwrap(),
        copy_text2
    );
    assert!(!a2.path().join(&conflict2.copy).exists());
}

#[test]
fn conflict_resolution_rename_moves_copy_and_rejects_collisions() {
    let (a, mut left, conflict) = collision_pair();
    let notes = left.notes().unwrap();
    let original_text = notes[&conflict.original].text.clone();
    let copy_text = notes[&conflict.copy].text.clone();
    let collision = resolve(
        &mut left,
        &conflict,
        super::store::ConflictResolution::Rename(conflict.original.clone()),
    )
    .unwrap_err();
    assert!(collision.to_string().contains("already uses that path"));
    assert_eq!(left.conflicts().unwrap().len(), 1);
    let missing = left
        .resolve_conflict(&super::store::ResolveConflict {
            copy: "missing.md".into(),
            resolution: super::store::ConflictResolution::KeepOriginal,
        })
        .unwrap_err();
    assert!(missing.to_string().contains("already resolved or changed"));

    resolve(
        &mut left,
        &conflict,
        super::store::ConflictResolution::Rename("folder/resolved.md".into()),
    )
    .unwrap();
    assert!(left.conflicts().unwrap().is_empty());
    let after = left.notes().unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(after[&conflict.original].text, original_text);
    assert_eq!(after["folder/resolved.md"].text, copy_text);
    assert_eq!(
        fs::read_to_string(a.path().join(&conflict.original)).unwrap(),
        original_text
    );
    assert_eq!(
        fs::read_to_string(a.path().join("folder/resolved.md")).unwrap(),
        copy_text
    );
    assert!(!a.path().join(&conflict.copy).exists());
}

#[test]
fn sync_now_clears_errors_flushes_and_requests_immediate_dial() {
    use super::network::{Command, Worker};
    use crate::state::State;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("note.md"), "base").unwrap();
    let mut state = State::restore(Some(dir.path().into()), Some("note.md".into()));
    assert!(super::sync_now(&mut state).is_err());
    state.sync.set_enabled(true).unwrap();
    let (worker, mut commands) = Worker::for_commands();
    state.sync.worker = Some(worker);
    state.sync.error = Some("old sync error".into());
    state
        .sync
        .peer_errors
        .insert("peer".into(), "old peer error".into());
    state.sync.last_poll = None;

    super::sync_now(&mut state).unwrap();
    assert!(state.sync.error.is_none());
    assert!(state.sync.peer_errors.is_empty());
    assert!(state.sync.last_poll.is_some());
    let mut requested = false;
    while let Ok(command) = commands.try_recv() {
        if matches!(command, Command::SyncNow) {
            requested = true;
        }
    }
    assert!(
        requested,
        "Sync now must ask the worker to dial all trusted peers"
    );
}

#[test]
fn diagnostic_events_are_logged_without_replacing_the_visible_error() {
    use super::network::{Event, Worker};

    let dir = tempfile::tempdir().unwrap();
    let mut sync = super::Sync::load(Some(dir.path()));
    sync.set_enabled(true).unwrap();
    let (worker, events) = Worker::for_events();
    sync.worker = Some(worker);
    events
        .send(Event::Diagnostic {
            context: "connect".into(),
            detail: "dial failed to 192.0.2.1:443".into(),
        })
        .unwrap();
    assert!(sync.events().unwrap());
    assert_eq!(sync.diagnostic_log.last().unwrap().context, "connect");
    assert_eq!(
        sync.diagnostic_log.last().unwrap().detail,
        "dial failed to 192.0.2.1:443"
    );
    assert!(sync.error.is_none());
    events
        .send(Event::Error(None, "Sync exchange failed: test".into()))
        .unwrap();
    assert!(sync.events().unwrap());
    assert_eq!(sync.error.as_deref(), Some("Sync exchange failed: test"));
    assert_eq!(sync.diagnostic_log.len(), 2);
}

#[test]
fn scan_and_materialize_keep_tracked_notes_in_hidden_folders() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".hidden")).unwrap();
    fs::write(dir.path().join(".hidden/note.md"), "tracked").unwrap();
    fs::write(dir.path().join("visible.md"), "visible").unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store.scan().unwrap();
    assert!(
        store.notes().unwrap().contains_key(".hidden/note.md"),
        "sync must track notes in hidden folders"
    );
    store.materialize().unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join(".hidden/note.md")).unwrap(),
        "tracked"
    );
    fs::write(dir.path().join(".hidden/note.md"), "edited").unwrap();
    store.scan().unwrap();
    store.materialize().unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join(".hidden/note.md")).unwrap(),
        "edited"
    );
}
