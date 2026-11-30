//! Owns the sync store and serializes disk, editor, and remote changes off the UI thread.
use super::store::{Note, Store, err};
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

pub(super) struct View {
    pub notes: BTreeMap<String, Note>,
    pub snapshot: Arc<[u8]>,
    heads: Vec<automerge::ChangeHash>,
}

impl View {
    fn read(store: &mut Store) -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            notes: store.notes()?,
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
}

pub(super) struct Completed {
    pub view: Arc<View>,
    pub edit: Option<BufferEdit>,
    pub result: io::Result<()>,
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
                let view = View::read(&mut store)?;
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
            while let Ok(Request { mut input, reply }) = inbox.recv() {
                pending.extend(input.remote);
                let audit = last_audit.elapsed() >= AUDIT_INTERVAL;
                let notified = changed.swap(false, Ordering::AcqRel);
                let force = audit || retry || input.edit.is_some() || !pending.is_empty();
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
                            store.materialize_cached()?;
                            if view.heads != store.heads() {
                                view = View::read(&mut store)?;
                            }
                        }
                        Ok(())
                    })()
                } else {
                    Ok(())
                };
                retry = result.is_err();
                if audit && !retry {
                    last_audit = Instant::now();
                }
                let _ = reply.send(Completed { view: view.clone(), edit: input.edit, result });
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
