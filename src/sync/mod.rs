//! Workspace-local sync lifecycle and the editor bridge to the network and disk workers.
#[cfg(test)]
mod authorization_tests;
pub(crate) mod diagnostics;
mod discovery;
#[cfg(test)]
mod discovery_tests;
mod images;
mod network;
#[cfg(test)]
mod network_tests;
mod pairing;
#[cfg(test)]
mod pairing_tests;
#[cfg(test)]
mod safety_tests;
pub mod store;
#[cfg(test)]
mod tests;
mod workspace;

use crate::{
    dialog::{Dialog, start_dialog},
    live,
    state::{State, path_id},
};
pub(crate) use network::Peer;
use network::{Command, Event, Ticket, Worker};
pub(crate) use pairing::Request;
pub(crate) use store::ConflictResolution;

static SUCCESS_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub struct Success {
    pub name: String,
    pub sequence: u64,
}
use rune::TextEdit;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use store::err;
use workspace::{BufferBase, BufferEdit, Completed, Reconcile, View, Workspace};

#[derive(Serialize, Deserialize)]
struct Config {
    enabled: bool,
    secret: [u8; 32],
    name: String,
    peers: Vec<Peer>,
}
#[derive(Default)]
pub struct Sync {
    root: Option<PathBuf>,
    config: Option<Config>,
    load_failed: bool,
    workspace: Option<Workspace>,
    view: Option<Arc<View>>,
    in_flight: Option<mpsc::Receiver<Completed>>,
    active_needs_update: bool,
    pub(super) worker: Option<Worker>,
    buffer: Option<BufferBase>,
    pub pending: Vec<Vec<u8>>,
    sent: Arc<[u8]>,
    pub ready: bool,
    pub error: Option<String>,
    pub file_error: Option<String>,
    pub peer_config_error: Option<String>,
    pub attachment_error: Option<String>,
    pub invitation: Option<(String, Instant)>,
    pub pairing: bool,
    pub requests: BTreeMap<String, Request>,
    pub nearby: bool,
    pub nearby_devices: BTreeMap<String, Peer>,
    pub accepted_requests: std::collections::BTreeSet<String>,
    pub success: Option<Success>,
    newly_paired: std::collections::BTreeSet<String>,
    pub peer_errors: BTreeMap<String, String>,
    pub last_seen: BTreeMap<String, Instant>,
    pub last_success: Option<Instant>,
    pub pair_input: TextEdit,
    pub name_input: TextEdit,
    pub diagnostics_status: Option<String>,
    pub(super) diagnostic_log: Vec<diagnostics::DiagnosticEntry>,
    last_poll: Option<Instant>,
    revision: u64,
}
impl Sync {
    pub fn load(root: Option<&Path>) -> Self {
        let mut this = Self {
            root: root.map(Path::to_path_buf),
            ..Self::default()
        };
        let result = (|| -> io::Result<()> {
            let Some(root) = root else {
                return Ok(());
            };
            let meta = root.join(store::META);
            if !meta.exists() {
                return Ok(());
            }
            if fs::symlink_metadata(&meta)?.file_type().is_symlink() {
                return Err(err("Sync metadata cannot be a symlink"));
            }
            let file = meta.join("device.json");
            if !file.exists() {
                return Ok(());
            }
            if fs::symlink_metadata(&file)?.file_type().is_symlink()
                || fs::metadata(&file)?.len() > 256 * 1024
            {
                return Err(err("Unsafe sync device configuration"));
            }
            let config: Config = serde_json::from_slice(&fs::read(file)?).map_err(err)?;
            if config.name.is_empty() || config.name.len() > 80 || config.peers.len() > 64 {
                return Err(err("Invalid sync device configuration"));
            }
            let enabled = config.enabled;
            this.name_input = TextEdit::new(&config.name);
            this.config = Some(config);
            if enabled {
                this.set_enabled(true)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            this.error = Some(e.to_string());
            this.load_failed = true;
        }
        this
    }
    pub fn enabled(&self) -> bool {
        self.config.as_ref().is_some_and(|c| c.enabled) && self.workspace.is_some()
    }
    pub fn peers(&self) -> &[Peer] {
        self.config.as_ref().map_or(&[], |c| c.peers.as_slice())
    }
    pub fn device_id(&self) -> Option<String> {
        self.config
            .as_ref()
            .map(|c| iroh::SecretKey::from_bytes(&c.secret).public().to_string())
    }
    pub fn conflicts(&self) -> &[store::Conflict] {
        self.view
            .as_ref()
            .map_or(&[], |view| view.conflicts.as_slice())
    }
    pub fn note_text(&self, path: &str) -> Option<&str> {
        self.view
            .as_ref()?
            .notes
            .get(path)
            .map(|note| note.text.as_str())
    }
    pub fn conflict_suggestion(&self, copy: &str) -> String {
        let path = Path::new(copy);
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        let file = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("note.md");
        let stem = file
            .strip_suffix(".md")
            .or_else(|| file.strip_suffix(".MD"))
            .unwrap_or(file);
        let base = conflict_base(stem);
        let base = if base.trim().is_empty() { "note" } else { base };
        let taken: std::collections::BTreeSet<String> = self
            .view
            .as_ref()
            .map(|view| view.notes.keys().map(|path| path.to_lowercase()).collect())
            .unwrap_or_default();
        let prefix = crate::state::path_id(parent);
        for n in 1..=1000 {
            let name = if n == 1 {
                format!("{base} (resolved).md")
            } else {
                format!("{base} (resolved {n}).md")
            };
            let candidate = if parent.as_os_str().is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if !taken.contains(&candidate.to_lowercase()) {
                return candidate;
            }
        }
        copy.to_owned()
    }
    fn save_config(&mut self) -> io::Result<()> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| err("Open a workspace first"))?;
        store::atomic(
            &root.join(store::META).join("device.json"),
            &serde_json::to_vec(
                self.config
                    .as_ref()
                    .ok_or_else(|| err("Sync not initialized"))?,
            )
            .map_err(err)?,
        )?;
        self.peer_config_error = None;
        Ok(())
    }
    fn save_peer_config(&mut self) -> io::Result<()> {
        self.save_config().map_err(|e| {
            let message = format!("Paired devices could not be saved; Munin will retry: {e}");
            self.peer_config_error = Some(message.clone());
            err(message)
        })
    }
    fn start_worker(&mut self) {
        self.worker = None;
        self.ready = false;
        self.invitation = None;
        self.pairing = false;
        self.nearby = false;
        self.nearby_devices.clear();
        self.requests.clear();
        self.accepted_requests.clear();
        if let (Some(config), Some(view)) = (&self.config, &self.view) {
            self.sent = view.snapshot.clone();
            self.worker = Some(Worker::start(
                config.secret,
                config.name.clone(),
                config.peers.clone(),
                self.sent.clone(),
                view.images.clone(),
            ));
        }
    }
    pub fn set_enabled(&mut self, enabled: bool) -> io::Result<()> {
        if self.load_failed {
            return Err(err(
                "Sync metadata could not be loaded. Back up .munin-sync before repairing it; no identity was reset.",
            ));
        }
        if enabled {
            let root = self
                .root
                .as_ref()
                .ok_or_else(|| err("Open a workspace before enabling sync"))?;
            if self.workspace.is_none() {
                let (worker, view) = Workspace::start(root.clone())?;
                self.workspace = Some(worker);
                self.view = Some(view);
            }
            if self.config.is_none() {
                let name = std::env::var("HOSTNAME")
                    .ok()
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| format!("{} device", std::env::consts::OS));
                let name: String = name.chars().take(64).collect();
                self.name_input = TextEdit::new(&name);
                self.config = Some(Config {
                    enabled: true,
                    secret: iroh::SecretKey::generate().to_bytes(),
                    name,
                    peers: Vec::new(),
                });
            }
            self.config.as_mut().unwrap().enabled = true;
            self.save_config()?;
            self.start_worker();
        } else {
            self.worker = None;
            self.workspace = None;
            self.view = None;
            self.in_flight = None;
            self.active_needs_update = false;
            self.buffer = None;
            self.ready = false;
            self.invitation = None;
            self.pairing = false;
            self.pending.clear();
            self.nearby = false;
            self.nearby_devices.clear();
            self.requests.clear();
            self.accepted_requests.clear();
            if let Some(config) = &mut self.config {
                config.enabled = false;
                self.save_config()?;
            }
        }
        self.error = None;
        self.file_error = None;
        self.attachment_error = None;
        Ok(())
    }
    pub fn rename_device(&mut self) -> io::Result<()> {
        let name = self.name_input.text.trim();
        if name.is_empty() || name.len() > 80 || name.chars().any(char::is_control) {
            return Err(err(
                "Use a device name of 1–80 bytes without control characters",
            ));
        }
        self.config
            .as_mut()
            .ok_or_else(|| err("Enable sync first"))?
            .name = name.to_owned();
        self.save_config()?;
        if self.enabled() {
            self.start_worker();
        }
        Ok(())
    }
    pub fn forget(&mut self, id: &str) -> io::Result<()> {
        // Revoke in-flight access before any fallible persistence step.
        self.worker = None;
        self.ready = false;
        self.invitation = None;
        self.pairing = false;
        self.nearby = false;
        self.nearby_devices.clear();
        self.requests.clear();
        self.accepted_requests.clear();
        self.success = None;
        if let Some(config) = &mut self.config {
            config.peers.retain(|p| p.addr.id.to_string() != id);
        }
        self.save_config().map_err(|e| err(format!("Device removal could not be saved; networking is stopped. Fix the storage error, then pause and re-enable sync to save this change before restarting Munin: {e}")))?;
        self.last_seen.remove(id);
        self.peer_errors.remove(id);
        if self.enabled() {
            self.start_worker();
        }
        Ok(())
    }
    pub fn set_nearby(&mut self, enabled: bool) -> io::Result<()> {
        if !self.enabled() {
            return Err(err("Enable workspace sync first"));
        }
        self.send(Command::Nearby(enabled))?;
        self.nearby = enabled;
        if !enabled {
            self.nearby_devices.clear();
            self.requests.clear();
            self.accepted_requests.clear();
            self.pairing = false;
        }
        self.error = None;
        Ok(())
    }
    pub fn connect_nearby(&mut self, id: &str) -> io::Result<()> {
        if !self.nearby {
            return Err(err("Enable nearby discovery first"));
        }
        let peer = self
            .nearby_devices
            .get(id)
            .ok_or_else(|| err("Nearby device expired; wait for discovery or use an invitation"))?;
        self.send(Command::NearbyConnect(peer.addr.clone()))?;
        self.pairing = true;
        self.error = None;
        Ok(())
    }
    pub fn decide(&mut self, id: &str, accept: bool) -> io::Result<()> {
        let request = self
            .requests
            .get(id)
            .ok_or_else(|| err("Pairing request no longer exists"))?;
        if request.expires <= Instant::now() || self.accepted_requests.contains(id) {
            return Err(err("Pairing request expired or already answered"));
        }
        self.send(Command::Decide(id.to_owned(), accept))?;
        if accept {
            self.accepted_requests.insert(id.to_owned());
        } else {
            self.requests.remove(id);
        }
        Ok(())
    }
    pub fn invite(&mut self) -> io::Result<()> {
        self.send(Command::Invite)
    }
    pub fn revoke(&mut self) -> io::Result<()> {
        self.invitation = None;
        self.send(Command::RevokeInvite)
    }
    fn send(&self, command: Command) -> io::Result<()> {
        self.worker
            .as_ref()
            .ok_or_else(|| err("Enable sync first"))?
            .commands
            .send(command)
            .map_err(|_| err("Sync worker stopped; pause and enable sync to retry"))
    }
    pub fn pair(&mut self) -> io::Result<()> {
        let ticket = Ticket::parse(&self.pair_input.text)?;
        self.send(Command::Pair(ticket))?;
        self.pairing = true;
        self.error = None;
        Ok(())
    }
    fn events(&mut self) -> io::Result<bool> {
        let mut changed = false;
        if self.peer_config_error.is_some() && self.save_peer_config().is_ok() {
            changed = true;
        }
        for _ in 0..64 {
            let Some(event) = self.worker.as_ref().and_then(|w| w.events.try_recv().ok()) else {
                break;
            };
            changed = true;
            self.handle_event(event)?;
        }
        let count = self.requests.len();
        self.requests.retain(|_, r| r.expires > Instant::now());
        self.accepted_requests
            .retain(|id| self.requests.contains_key(id));
        changed |= count != self.requests.len();
        if self
            .invitation
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(600))
        {
            self.invitation = None;
            changed = true;
        }
        Ok(changed)
    }
    fn handle_event(&mut self, event: Event) -> io::Result<()> {
        match event {
            Event::Nearby(peer) => {
                if self.nearby
                    && (self.nearby_devices.len() < 64
                        || self.nearby_devices.contains_key(&peer.addr.id.to_string()))
                {
                    self.nearby_devices.insert(peer.addr.id.to_string(), peer);
                }
            }
            Event::NearbyExpired(id) => {
                self.nearby_devices.remove(&id.to_string());
            }
            Event::NearbyState(enabled) => {
                self.nearby = enabled;
                if !enabled {
                    self.nearby_devices.clear();
                    self.requests.clear();
                    self.accepted_requests.clear();
                    self.pairing = false;
                }
            }
            Event::PairRequest(request) => {
                if self.nearby && request.expires > Instant::now() && self.requests.len() < 8 {
                    self.pairing = false;
                    self.requests.insert(request.id.clone(), request);
                }
            }
            Event::PairFinished { id, error } => {
                self.requests.remove(&id);
                self.accepted_requests.remove(&id);
                self.pairing = error.is_none();
                if let Some(error) = &error {
                    self.log_diagnostic("pairing", error.clone());
                }
                if error.is_some() {
                    self.error = error;
                }
            }
            Event::Ready => self.ready = true,
            Event::Invitation(code) => {
                self.invitation = Some((code, Instant::now()));
                self.error = None;
            }
            Event::Peer(peer) => {
                let config = self.config.as_mut().unwrap();
                let existing = config.peers.iter_mut().find(|p| p.addr.id == peer.addr.id);
                let changed = match existing {
                    Some(old) => {
                        let changed = old.addr != peer.addr || old.name != peer.name;
                        *old = peer;
                        changed
                    }
                    None => {
                        if config.peers.len() >= 64 {
                            return Err(err("At most 64 paired devices are supported"));
                        }
                        self.newly_paired.insert(peer.addr.id.to_string());
                        config.peers.push(peer);
                        self.invitation = None;
                        true
                    }
                };
                if changed {
                    self.save_peer_config()?;
                }
            }
            Event::Document(bytes) => self.pending.push(bytes),
            Event::Synced(id) => {
                if self.newly_paired.remove(&id.to_string())
                    && let Some(peer) = self.peers().iter().find(|p| p.addr.id == id)
                {
                    let name = peer.name.clone();
                    self.success = Some(Success {
                        name,
                        sequence: SUCCESS_SEQUENCE
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    });
                }
                self.last_seen.insert(id.to_string(), Instant::now());
                self.peer_errors.remove(&id.to_string());
                self.last_success = Some(Instant::now());
                self.pairing = false;
                self.pair_input = TextEdit::new("");
                self.error = None;
            }
            Event::Error(id, error) => {
                self.pairing = false;
                let context = if id.is_some() { "peer" } else { "sync" };
                self.log_diagnostic(context, error.clone());
                if let Some(id) = id.filter(|id| self.peers().iter().any(|p| p.addr.id == *id)) {
                    self.peer_errors.insert(id.to_string(), error);
                } else {
                    self.error = Some(error);
                }
            }
            Event::Diagnostic { context, detail } => {
                self.log_diagnostic(context, detail);
            }
            Event::Fatal(error) => {
                self.ready = false;
                self.log_diagnostic("worker", error.clone());
                self.error = Some(error);
                self.worker = None;
            }
        }
        Ok(())
    }
}

impl Sync {
    fn request(
        &mut self,
        s: &State,
        explicit: bool,
        conflict: Option<store::ResolveConflict>,
    ) -> io::Result<mpsc::Receiver<Completed>> {
        let workspace = self.workspace.as_ref().ok_or_else(workspace::stopped)?;
        // A previous request may have committed a branch before a materialization error.
        // Use that branch as the retry baseline, even if the user has since undone the edit.
        let applied = self
            .buffer
            .as_ref()
            .and_then(|base| base.applied.as_deref());
        let edit = (s.current.is_some()
            && (s.edit.text != s.saved || applied.is_some_and(|text| text != s.edit.text)))
        .then(|| BufferEdit {
            text: s.edit.text.clone(),
            base: self.buffer.clone(),
        });
        workspace.request(Reconcile {
            explicit,
            edit,
            remote: std::mem::take(&mut self.pending),
            images: self
                .worker
                .as_ref()
                .map_or_else(Default::default, Worker::take_images),
            conflict,
        })
    }

    fn resolve_conflict(
        &mut self,
        s: &mut State,
        conflict: store::ResolveConflict,
    ) -> io::Result<()> {
        if let Some(in_flight) = self.in_flight.take() {
            let done = in_flight.recv().map_err(|_| workspace::stopped())?;
            let _ = self.apply(s, done);
        }
        self.drain_events()?;
        let completed = self
            .request(s, true, Some(conflict))?
            .recv()
            .map_err(|_| workspace::stopped())?;
        self.apply(s, completed)
    }

    fn apply(&mut self, s: &mut State, completed: Completed) -> io::Result<()> {
        let Completed {
            view,
            edit,
            result,
            attachment_error,
        } = completed;
        if self.attachment_error != attachment_error {
            self.attachment_error = attachment_error;
            self.revision = self.revision.wrapping_add(1);
        }
        let applied = edit.as_ref().is_some_and(|edit| {
            edit.base.as_ref().and_then(|base| base.applied.as_deref()) == Some(&edit.text)
        });
        let submitted = edit
            .as_ref()
            .map_or(s.saved.as_str(), |edit| edit.text.as_str());
        let advanced = s.edit.text != submitted;
        if applied {
            let edit = edit.unwrap();
            if result.is_ok() && advanced {
                // Edits made while the worker ran descend from this submitted text.
                s.saved = edit.text;
            }
            self.buffer = edit.base;
        }
        result?;
        let changed = self
            .view
            .as_ref()
            .is_none_or(|previous| !Arc::ptr_eq(&previous.snapshot, &view.snapshot));
        let images_changed = self
            .view
            .as_ref()
            .is_none_or(|previous| !Arc::ptr_eq(&previous.images, &view.images));
        let files_changed = self
            .view
            .as_ref()
            .is_some_and(|previous| changed && previous.notes.keys().ne(view.notes.keys()));
        self.view = Some(view.clone());

        self.active_needs_update |= changed || applied;
        if !advanced && self.active_needs_update {
            self.apply_active(s, &view);
            self.active_needs_update = false;
            self.revision = self.revision.wrapping_add(1);
        }
        if files_changed {
            s.refresh()?;
        }
        if !Arc::ptr_eq(&self.sent, &view.snapshot) {
            if let Some(worker) = &self.worker {
                worker
                    .commands
                    .send(Command::Snapshot(view.snapshot.clone()))
                    .map_err(|_| err("Sync worker stopped; pause and re-enable to retry"))?;
            }
            self.sent = view.snapshot.clone();
        }
        if images_changed {
            if let Some(worker) = &self.worker {
                worker
                    .commands
                    .send(Command::Images(view.images.clone()))
                    .map_err(|_| err("Sync worker stopped; pause and re-enable to retry"))?;
            }
            self.revision = self.revision.wrapping_add(1);
        }
        if files_changed {
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    fn apply_active(&mut self, s: &mut State, view: &View) {
        let Some(current) = &s.current else {
            self.buffer = None;
            return;
        };
        let active = self
            .buffer
            .as_ref()
            .and_then(|base| view.notes.iter().find(|(_, note)| note.id == base.id))
            .or_else(|| view.notes.get_key_value(&path_id(current)));
        if let Some((path, note)) = active {
            s.current = Some(PathBuf::from(path));
            if s.edit.text != note.text {
                let anchor = boundary(&note.text, s.edit.anchor);
                let focus = boundary(&note.text, s.edit.focus);
                let was_editing = s.live.range.is_some();
                let focused = s.edit.focused || s.live.edit.focused;
                s.edit = TextEdit::new(&note.text);
                s.edit.set_selection(anchor, focus);
                s.edit.focused = focused && !s.settings;
                s.live = live::LiveEditor::default();
                if was_editing && focused && !s.settings && !s.launcher.open && s.dialog.is_none() {
                    live::at(s, focus);
                }
            }
            s.saved = note.text.clone();
            self.buffer = Some(BufferBase {
                path: path.clone(),
                id: note.id.clone(),
                snapshot: view.snapshot.clone(),
                applied: None,
            });
        } else {
            s.current = None;
            s.edit = TextEdit::new("");
            s.live = live::LiveEditor::default();
            s.saved.clear();
            self.buffer = None;
        }
        s.changed_at = None;
    }

    fn drain_events(&mut self) -> io::Result<()> {
        if self.events()? {
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> &[u8] {
        &self.view.as_ref().unwrap().snapshot
    }
}

pub fn capture(s: &mut State) {
    s.sync.active_needs_update = false;
    s.sync.buffer = s
        .current
        .as_ref()
        .zip(s.sync.view.as_ref())
        .and_then(|(path, view)| {
            let path = path_id(path);
            let note = view.notes.get(&path)?;
            s.sync.active_needs_update = note.text != s.saved;
            Some(BufferBase {
                path,
                id: note.id.clone(),
                snapshot: view.snapshot.clone(),
                applied: None,
            })
        });
}

fn boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

/// Wait for a background operation before an in-app filesystem mutation.
pub fn settle(s: &mut State) -> io::Result<()> {
    if s.sync.in_flight.is_none() {
        return Ok(());
    }
    with_sync(s, |s, sync| {
        if let Some(in_flight) = sync.in_flight.take() {
            let done = in_flight.recv().map_err(|_| workspace::stopped())?;
            sync.apply(s, done)?;
        }
        Ok(())
    })
}

/// Explicit saves and note switches wait for the ordered disk worker.
pub fn flush(s: &mut State) -> io::Result<()> {
    with_sync(s, |s, sync| {
        // Retry a failed periodic request through this explicit save. The worker
        // retains remote histories and apply() retains any committed buffer branch.
        if let Some(in_flight) = sync.in_flight.take() {
            let done = in_flight.recv().map_err(|_| workspace::stopped())?;
            let _ = sync.apply(s, done);
        }
        sync.drain_events()?;
        if sync.workspace.is_some() {
            let completed = sync
                .request(s, true, None)?
                .recv()
                .map_err(|_| workspace::stopped())?;
            sync.apply(s, completed)?;
        }
        Ok(())
    })
}

/// Open the conflict review dialog for the first unresolved conflict copy.
pub fn open_conflict_review(s: &mut State) {
    let Some(copy) = s
        .sync
        .conflicts()
        .first()
        .map(|conflict| conflict.copy.clone())
    else {
        s.conflict_selected = None;
        return;
    };
    start_dialog(s, Dialog::ResolveSyncConflict);
    s.conflict_selected = Some(copy);
}

/// Flush local changes and ask the network worker to contact paired devices now.
pub fn sync_now(s: &mut State) -> io::Result<()> {
    if !s.sync.enabled() {
        return Err(err("Enable sync first"));
    }
    s.sync.peer_errors.clear();
    s.sync.error = None;
    let result = flush(s);
    if result.is_ok() {
        s.sync.send(Command::SyncNow)?;
    }
    s.sync.last_poll = Some(Instant::now());
    result
}

/// Resolve one conflict copy and let the disk worker materialize the result.
pub fn resolve_conflict(
    s: &mut State,
    copy: &str,
    resolution: ConflictResolution,
) -> io::Result<()> {
    if !s.sync.enabled() {
        return Err(err("Enable sync first"));
    }
    s.save()?;
    let result = with_sync(s, |s, sync| {
        sync.resolve_conflict(
            s,
            store::ResolveConflict {
                copy: copy.to_owned(),
                resolution,
            },
        )
    });
    if result.is_ok() && s.conflict_selected.as_deref() == Some(copy) {
        s.conflict_selected = None;
    }
    result
}

fn conflict_base(stem: &str) -> &str {
    if let Some(pos) = stem.rfind(" (conflict ") {
        let suffix = &stem[pos + 11..];
        if let Some(id) = suffix.strip_suffix(')') {
            let id = id.split('-').next().unwrap_or(id);
            if id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return &stem[..pos];
            }
        }
    }
    stem
}

fn with_sync(
    s: &mut State,
    operation: impl FnOnce(&mut State, &mut Sync) -> io::Result<()>,
) -> io::Result<()> {
    let mut sync = std::mem::take(&mut s.sync);
    let result = operation(s, &mut sync);
    sync.file_error = result.as_ref().err().map(ToString::to_string);
    s.sync = sync;
    result
}

pub fn poll(s: &mut State, tx: &mut rune::Tx) -> bool {
    if !s.sync.enabled() {
        return false;
    }
    let before = s.sync.revision;
    let errors = (
        s.sync.file_error.clone(),
        s.sync.peer_config_error.clone(),
        s.sync.error.clone(),
    );
    let previous_success = s.sync.success.as_ref().map(|v| v.sequence);
    let completed = s.sync.in_flight.as_ref().and_then(|r| match r.try_recv() {
        Ok(done) => Some(Ok(done)),
        Err(mpsc::TryRecvError::Disconnected) => Some(Err(workspace::stopped())),
        Err(mpsc::TryRecvError::Empty) => None,
    });
    if let Some(completed) = completed {
        s.sync.in_flight = None;
        let _ = with_sync(s, |s, sync| sync.apply(s, completed?));
    }
    const POLL_INTERVAL: Duration = Duration::from_millis(500);
    let elapsed = s.sync.last_poll.map_or(POLL_INTERVAL, |t| t.elapsed());
    if elapsed >= POLL_INTERVAL && s.sync.in_flight.is_none() {
        s.sync.last_poll = Some(Instant::now());
        let mut sync = std::mem::take(&mut s.sync);
        match sync
            .drain_events()
            .and_then(|()| sync.request(s, false, None))
        {
            Ok(receiver) => sync.in_flight = Some(receiver),
            Err(error) => sync.file_error = Some(error.to_string()),
        }
        s.sync = sync;
    }
    tx.wake_after(if s.sync.in_flight.is_some() {
        Duration::from_millis(25)
    } else {
        POLL_INTERVAL.saturating_sub(elapsed)
    });
    if s.settings
        && s.settings_tab == crate::settings::Tab::Sync
        && previous_success != s.sync.success.as_ref().map(|v| v.sequence)
    {
        tx.scroll_to_y("settings-scroll", 0.0);
    }
    (s.settings && !s.sync.requests.is_empty())
        || before != s.sync.revision
        || errors
            != (
                s.sync.file_error.clone(),
                s.sync.peer_config_error.clone(),
                s.sync.error.clone(),
            )
}
