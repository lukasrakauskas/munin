//! Owns the sync store and serializes disk, editor, and remote changes off the UI thread.
use super::store::{Conflict, Note, ResolveConflict, Store, err};
use crate::attachments::{self, Images};
use notify::{EventKind, RecursiveMode, Watcher};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const AUDIT_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(super) struct View {
    pub notes: Arc<BTreeMap<String, Note>>,
    pub conflicts: Arc<Vec<Conflict>>,
    pub images: Arc<Images>,
    pub snapshot: Arc<[u8]>,
    heads: Vec<automerge::ChangeHash>,
}

impl View {
    fn read(store: &mut Store, images: Arc<Images>) -> io::Result<Arc<Self>> {
        let (notes, conflicts) = store.resolved()?;
        Ok(Arc::new(Self {
            notes: Arc::new(notes),
            conflicts: Arc::new(conflicts),
            images,
            snapshot: store.snapshot().into(),
            heads: store.heads(),
        }))
    }
}

#[derive(Clone)]
pub(super) struct BufferBase {
    pub path: String,
    pub id: String,
    pub snapshot: Arc<[u8]>,
    pub applied: Option<String>,
}

pub(super) struct BufferEdit {
    pub text: String,
    pub base: Option<BufferBase>,
}

pub(super) struct Reconcile {
    // Explicit actions probe the disk even if their change notification has not arrived.
    pub explicit: bool,
    pub edit: Option<BufferEdit>,
    pub remote: Vec<Vec<u8>>,
    pub images: Images,
    pub conflict: Option<ResolveConflict>,
}

pub(super) struct Completed {
    pub view: Arc<View>,
    pub edit: Option<BufferEdit>,
    pub result: io::Result<()>,
    pub attachment_error: Option<String>,
}

struct Request {
    input: Reconcile,
    reply: mpsc::Sender<Completed>,
}

pub(super) struct Workspace {
    requests: Option<mpsc::Sender<Request>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Workspace {
    pub fn start(root: PathBuf) -> io::Result<(Self, Arc<View>)> {
        let (requests, inbox) = mpsc::channel::<Request>();
        let (started, initial) = mpsc::sync_channel::<io::Result<Arc<View>>>(0);
        let thread = thread::Builder::new().name("munin-workspace-sync".into()).spawn(move || {
            let changed = Arc::new(AtomicBool::new(false));
            let watcher = watch(&root, changed.clone());
            let prepared = (|| {
                let mut store = Store::open(&root)?;
                store.scan()?;
                store.materialize()?;
                let mut view = View::read(&mut store, Arc::new(Images::new()))?;
                let images = attachments::local_images(&root, &attachments::referenced(&view.notes));
                Arc::make_mut(&mut view).images = Arc::new(images);
                Ok((store, view))
            })();
            let (mut store, mut view) = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    let _ = started.send(Err(error));
                    return;
                }
            };
            if started.send(Ok(view.clone())).is_err() {
                return;
            }
            let mut last_audit = Instant::now();
            let mut retry = false;
            let mut pending = VecDeque::new();
            let mut attachment_error = None;
            while let Ok(Request { mut input, reply }) = inbox.recv() {
                pending.extend(input.remote);
                let audit = last_audit.elapsed() >= AUDIT_INTERVAL;
                let notified = changed.swap(false, Ordering::AcqRel);
                let force = audit
                    || retry
                    || input.edit.is_some()
                    || input.conflict.is_some()
                    || !pending.is_empty();
                let result = if force || notified || watcher.is_none() || input.explicit {
                    (|| {
                        let disk_changed = store.scan_cached(audit || retry)?;
                        if disk_changed || force {
                            if let Some(edit) = &mut input.edit {
                                let base = edit.base.as_mut().ok_or_else(|| {
                                    err("No sync baseline for this buffer; your edits remain in the editor")
                                })?;
                                if base.applied.as_deref() != Some(&edit.text) {
                                    base.snapshot = store
                                        .edit_from(&base.snapshot, &base.path, &edit.text)?
                                        .into();
                                    base.applied = Some(edit.text.clone());
                                }
                            }
                            while let Some(bytes) = pending.front() {
                                store.merge(bytes)?;
                                pending.pop_front();
                            }
                            if let Some(action) = &input.conflict {
                                store.resolve_conflict(action)?;
                            }
                            store.materialize_cached()?;
                            if view.heads != store.heads() {
                                view = View::read(&mut store, view.images.clone())?;
                            }
                        }
                        Ok(())
                    })()
                } else {
                    Ok(())
                };
                if !input.images.is_empty() {
                    attachment_error = None;
                    for (key, bytes) in &input.images {
                        if let Err(error) = attachments::install(&root, key, bytes) {
                            attachment_error = Some(format!("Could not save a synced image: {error}"));
                        }
                    }
                }
                if force || notified || watcher.is_none() || input.explicit || !input.images.is_empty() {
                    let images = attachments::local_images(&root, &attachments::referenced(&view.notes));
                    if images.keys().ne(view.images.keys()) {
                        Arc::make_mut(&mut view).images = Arc::new(images);
                    }
                }
                retry = result.is_err();
                if audit && !retry {
                    last_audit = Instant::now();
                }
                let _ = reply.send(Completed { view: view.clone(), edit: input.edit, result, attachment_error: attachment_error.clone() });
            }
        })?;
        let worker = Self {
            requests: Some(requests),
            thread: Some(thread),
        };
        let view = initial.recv().map_err(|_| stopped())??;
        Ok((worker, view))
    }

    pub fn request(&self, input: Reconcile) -> io::Result<mpsc::Receiver<Completed>> {
        let (reply, response) = mpsc::channel();
        self.requests
            .as_ref()
            .unwrap()
            .send(Request { input, reply })
            .map_err(|_| stopped())?;
        Ok(response)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) fn stopped() -> io::Error {
    err("Workspace sync worker stopped; pause and re-enable sync to retry")
}

fn watch(root: &Path, changed: Arc<AtomicBool>) -> Option<notify::RecommendedWatcher> {
    let root = root.canonicalize().ok()?;
    let metadata = root.join(super::store::META);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_err()
            || event.is_ok_and(|event| {
                !matches!(event.kind, EventKind::Access(_))
                    && (event.paths.is_empty()
                        || event.paths.iter().any(|path| !path.starts_with(&metadata)))
            })
        {
            changed.store(true, Ordering::Release);
        }
    })
    .ok()?;
    watcher.watch(&root, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}
