use crate::{links::NoteNames, state::State};
use notify::{EventKind, RecursiveMode, Watcher};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
use rune::{Tx, Waker};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

const DEBOUNCE: Duration = Duration::from_millis(150);
const FALLBACK: Duration = Duration::from_secs(30);

#[derive(Clone, PartialEq, Eq)]
pub struct Note {
    pub text: Arc<str>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub notes: BTreeMap<PathBuf, Note>,
    pub folders: Vec<PathBuf>,
    pub unreadable: Vec<PathBuf>,
}

type Backlinks = BTreeMap<PathBuf, Vec<PathBuf>>;
type Tags = BTreeMap<String, TagEntry>;

#[derive(Clone)]
struct TagEntry {
    name: String,
    notes: Vec<PathBuf>,
}

#[derive(Default)]
struct Published {
    snapshot: Option<Arc<Snapshot>>,
    backlinks: Backlinks,
    tags: Tags,
    version: u64,
}

struct Shared {
    published: Mutex<Published>,
    waker: Mutex<Option<Waker>>,
    requested: AtomicU64,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            published: Mutex::new(Published::default()),
            waker: Mutex::new(None),
            requested: AtomicU64::new(0),
        }
    }
}

pub struct Index {
    shared: Arc<Shared>,
    sender: Option<Sender<Signal>>,
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            shared: Arc::new(Shared::default()),
            sender: None,
            thread: None,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Index {
    pub fn start(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let shared = Arc::new(Shared::default());
        let (sender, inbox) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let signal_sender = sender.clone();
        let worker_shared = Arc::clone(&shared);
        let worker_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("munin-workspace-index".into())
            .spawn(move || run(root, inbox, signal_sender, worker_shared, worker_stop))
            .ok();
        let sender = thread.is_some().then_some(sender);
        Self {
            shared,
            sender,
            thread,
            stop,
        }
    }

    pub fn setup(&self, waker: Waker) {
        *self.shared.waker.lock().unwrap() = Some(waker);
    }

    pub fn waker(&self) -> Option<Waker> {
        self.shared.waker.lock().unwrap().clone()
    }

    pub fn refresh(&self) -> u64 {
        let ticket = self.shared.requested.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(sender) = &self.sender {
            let _ = sender.send(Signal::Refresh);
        }
        ticket
    }

    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.shared.published.lock().unwrap().snapshot.clone()
    }

    pub fn snapshot_version(&self) -> u64 {
        self.shared.published.lock().unwrap().version
    }

    pub fn backlinks(&self, target: &Path) -> Vec<PathBuf> {
        let published = self.shared.published.lock().unwrap();
        published.backlinks.get(target).cloned().unwrap_or_default()
    }

    pub fn tags(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = {
            let published = self.shared.published.lock().unwrap();
            published
                .tags
                .values()
                .map(|entry| (entry.name.clone(), entry.notes.len()))
                .collect()
        };
        out.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });
        out
    }

    pub fn tagged(&self, tag: &str) -> Vec<PathBuf> {
        let query = tag.trim_start_matches('#').to_lowercase();
        let prefix = format!("{query}/");
        let published = self.shared.published.lock().unwrap();
        let mut notes = std::collections::BTreeSet::new();
        for (key, entry) in &published.tags {
            if key == &query || key.starts_with(&prefix) {
                notes.extend(entry.notes.iter().cloned());
            }
        }
        notes.into_iter().collect()
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Signal::Stop);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

enum Signal {
    Changed,
    Refresh,
    Stop,
}

struct Cached {
    modified: SystemTime,
    len: u64,
    text: Arc<str>,
    links: Vec<Target>,
    tags: Vec<String>,
}

#[derive(Clone)]
enum Target {
    Note(PathBuf),
    Wikilink(String),
}

fn watch(root: &Path, sender: Sender<Signal>) -> Option<notify::RecommendedWatcher> {
    let root = root.canonicalize().ok()?;
    let metadata = root.join(crate::sync::store::META);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let relevant = match event {
            Ok(event) => {
                !matches!(event.kind, EventKind::Access(_))
                    && (event.paths.is_empty()
                        || event.paths.iter().any(|path| !path.starts_with(&metadata)))
            }
            Err(_) => true,
        };
        if relevant {
            let _ = sender.send(Signal::Changed);
        }
    })
    .ok()?;
    watcher.watch(&root, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

fn run(
    root: PathBuf,
    inbox: mpsc::Receiver<Signal>,
    signal_sender: Sender<Signal>,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
) {
    let _watcher = watch(&root, signal_sender);
    let mut cache = BTreeMap::new();
    if !scan_and_publish(&root, &mut cache, &shared, &stop) {
        return;
    }
    let mut debounce: Option<Instant> = None;
    let mut fallback = Instant::now() + FALLBACK;
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        let deadline = debounce.map_or(fallback, |due| due.min(fallback));
        let wait = deadline.saturating_duration_since(now);
        match inbox.recv_timeout(wait) {
            Ok(Signal::Stop) => break,
            Ok(Signal::Changed) => debounce = Some(Instant::now() + DEBOUNCE),
            Ok(Signal::Refresh) => {
                debounce = None;
                if !scan_and_publish(&root, &mut cache, &shared, &stop) {
                    break;
                }
                fallback = Instant::now() + FALLBACK;
            }
            Err(RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                let due_debounce = debounce.is_some_and(|due| now >= due);
                let due_fallback = now >= fallback;
                if !due_debounce && !due_fallback {
                    continue;
                }
                if due_debounce {
                    debounce = None;
                }
                if due_fallback {
                    fallback = now + FALLBACK;
                }
                if !scan_and_publish(&root, &mut cache, &shared, &stop) {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn scan_and_publish(
    root: &Path,
    cache: &mut BTreeMap<PathBuf, Cached>,
    shared: &Shared,
    stop: &AtomicBool,
) -> bool {
    let version = shared.requested.load(Ordering::Acquire);
    let built = match build_snapshot(root, cache, stop) {
        Ok(built) => Some(built),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => return false,
        Err(_) => None,
    };
    let wake = {
        let mut published = shared.published.lock().unwrap();
        let (snapshot, backlinks, tags) = match (built, published.snapshot.as_deref()) {
            (Some(built), _) => built,
            (None, Some(last)) => (
                last.clone(),
                published.backlinks.clone(),
                published.tags.clone(),
            ),
            (None, None) => Default::default(),
        };
        if published.snapshot.as_deref() == Some(&snapshot) {
            let changed = published.version != version;
            published.version = version;
            changed
        } else {
            published.snapshot = Some(Arc::new(snapshot));
            published.backlinks = backlinks;
            published.tags = tags;
            published.version = version;
            true
        }
    };
    if wake && let Some(waker) = shared.waker.lock().unwrap().as_ref() {
        waker();
    }
    true
}

fn build_snapshot(
    root: &Path,
    cache: &mut BTreeMap<PathBuf, Cached>,
    stop: &AtomicBool,
) -> io::Result<(Snapshot, Backlinks, Tags)> {
    let files = crate::fs::scan_workspace_until(root, || stop.load(Ordering::Relaxed))?;
    let mut folders = Vec::new();
    collect_folders(root, Path::new(""), &mut folders, stop);
    let mut notes = BTreeMap::new();
    let mut links = Vec::new();
    let mut tags: Tags = Tags::new();
    let mut unreadable = Vec::new();
    for path in files {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let full = root.join(&path);
        let meta = match std::fs::metadata(&full) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                unreadable.push(path);
                continue;
            }
        };
        let modified = meta.modified().ok();
        let len = meta.len();
        let cached = modified.and_then(|modified| {
            cache
                .get(&path)
                .filter(|cached| cached.modified == modified && cached.len == len)
                .map(|cached| {
                    (
                        cached.text.clone(),
                        cached.links.clone(),
                        cached.tags.clone(),
                    )
                })
        });
        let (text, out_links, note_tags) = if let Some(cached) = cached {
            cached
        } else {
            let text = match std::fs::read_to_string(&full) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    cache.remove(&path);
                    unreadable.push(path);
                    continue;
                }
            };
            let text: Arc<str> = text.into();
            let out_links = outgoing_links(&path, &text);
            let note_tags = crate::tags::all(&text);
            if let Some(modified) = modified {
                cache.insert(
                    path.clone(),
                    Cached {
                        modified,
                        len,
                        text: text.clone(),
                        links: out_links.clone(),
                        tags: note_tags.clone(),
                    },
                );
            } else {
                cache.remove(&path);
            }
            (text, out_links, note_tags)
        };
        notes.insert(path.clone(), Note { text });
        links.push((path.clone(), out_links));
        for tag in note_tags {
            let entry = tags.entry(tag.to_lowercase()).or_insert_with(|| TagEntry {
                name: tag.clone(),
                notes: Vec::new(),
            });
            if entry.notes.last() != Some(&path) {
                entry.notes.push(path.clone());
            }
        }
    }
    cache.retain(|path, _| notes.contains_key(path));
    folders.sort();
    unreadable.sort();
    unreadable.dedup();
    let names = NoteNames::new(notes.keys().chain(&unreadable));
    let mut backlinks = Backlinks::new();
    for (source, targets) in links {
        for target in targets {
            let target = match target {
                Target::Note(note) => Some(note),
                Target::Wikilink(name) => names.resolve(&name, &source).map(|(note, _)| note),
            };
            let Some(target) = target.filter(|target| *target != source) else {
                continue;
            };
            let sources = backlinks.entry(target).or_default();
            if sources.last() != Some(&source) {
                sources.push(source.clone());
            }
        }
    }
    Ok((
        Snapshot {
            notes,
            folders,
            unreadable,
        },
        backlinks,
        tags,
    ))
}

fn collect_folders(root: &Path, relative: &Path, out: &mut Vec<PathBuf>, stop: &AtomicBool) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root.join(relative)) else {
        return;
    };
    for entry in entries {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        if name == crate::sync::store::META || name == crate::attachments::DIR {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() || crate::fs::ignored(&name, true) {
            continue;
        }
        let path = relative.join(&name);
        out.push(path.clone());
        collect_folders(root, &path, out, stop);
    }
}

fn outgoing_links(source: &Path, text: &str) -> Vec<Target> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    Parser::new_ext(text, options)
        .filter_map(|event| match event {
            Event::Start(
                Tag::Link {
                    link_type: LinkType::WikiLink { .. },
                    dest_url,
                    ..
                }
                | Tag::Image {
                    link_type: LinkType::WikiLink { .. },
                    dest_url,
                    ..
                },
            ) => Some(Target::Wikilink(dest_url.into_string())),
            Event::Start(Tag::Link { dest_url, .. }) => {
                crate::links::resolve(source, &dest_url).map(|(note, _)| Target::Note(note))
            }
            _ => None,
        })
        .collect()
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let version = s.index.snapshot_version();
    let Some(snapshot) = s.index.snapshot() else {
        return false;
    };
    if s.applied_snapshot
        .as_ref()
        .is_some_and(|previous| Arc::ptr_eq(previous, &snapshot))
        || version < s.min_index_version
    {
        return false;
    }
    s.applied_snapshot = Some(snapshot.clone());
    s.update_tree_from_snapshot(&snapshot);
    if s.sync.enabled() {
        return true;
    }
    let (Some(root), Some(current)) = (s.workspace.clone(), s.current.clone()) else {
        return true;
    };
    let disk = match crate::fs::read_markdown(&root, &current) {
        Ok(text) => Some(text),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && !snapshot.notes.contains_key(&current) =>
        {
            None
        }
        Err(_) => return true,
    };
    if disk
        .as_ref()
        .is_some_and(|text| *text == s.edit.text || *text == s.saved)
    {
        return true;
    }
    if s.edit.text != s.saved {
        s.recovery.conflict = true;
    } else if let Some(text) = disk {
        reload_open(s, text, tx);
    } else {
        close_missing(s);
    }
    true
}

fn reload_open(s: &mut State, text: String, tx: &mut Tx) {
    let anchor = boundary(&text, s.edit.anchor);
    let focus = boundary(&text, s.edit.focus);
    let was_full = s.live.full;
    let was_editing = s.live.range.is_some();
    let focused = s.edit.focused || s.live.edit.focused;
    let offset = s.navigation.offset();
    s.edit = rune::TextEdit::new(&text);
    s.edit.set_selection(anchor, focus);
    s.edit.focused = focused && !s.settings;
    s.live = crate::live::LiveEditor::default();
    s.live.full = was_full;
    if was_editing && focused && !s.settings && !s.launcher.open && s.dialog.is_none() {
        crate::live::at(s, focus);
    }
    s.saved = text;
    s.changed_at = None;
    crate::sync::capture(s);
    tx.scroll_to_y("editor-scroll", offset);
}

fn close_missing(s: &mut State) {
    s.current = None;
    s.history = None;
    s.files.clear_selection();
    s.edit = rune::TextEdit::new("");
    s.live = crate::live::LiveEditor::default();
    s.saved.clear();
    s.changed_at = None;
    crate::sync::capture(s);
    crate::remember(s);
}

fn boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for index");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn text(index: &Index, path: &str) -> Option<String> {
        index
            .snapshot()?
            .notes
            .get(Path::new(path))
            .map(|note| note.text.to_string())
    }

    #[test]
    fn external_create_edit_rename_and_delete_appear_without_sync() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.md"), "one").unwrap();
        let index = Index::start(root);
        wait_until(|| text(&index, "a.md").as_deref() == Some("one"));
        std::fs::write(root.join("b.md"), "new").unwrap();
        wait_until(|| text(&index, "b.md").as_deref() == Some("new"));
        std::fs::write(root.join("a.md"), "two").unwrap();
        wait_until(|| text(&index, "a.md").as_deref() == Some("two"));
        std::fs::rename(root.join("a.md"), root.join("c.md")).unwrap();
        wait_until(|| {
            text(&index, "c.md").as_deref() == Some("two") && text(&index, "a.md").is_none()
        });
        std::fs::remove_file(root.join("c.md")).unwrap();
        wait_until(|| text(&index, "c.md").is_none());
        let started = Instant::now();
        drop(index);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn ignored_files_and_folders_stay_out_of_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for path in [
            ".hidden/secret.md",
            ".secret.md",
            "node_modules/a.md",
            "target/b.md",
            "vendor/c.md",
        ] {
            let full = root.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, "ignored").unwrap();
        }
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/keep.md"), "keep").unwrap();
        let index = Index::start(root);
        wait_until(|| index.snapshot().is_some());
        let snapshot = index.snapshot().unwrap();
        assert_eq!(
            snapshot
                .notes
                .keys()
                .map(|p| p.as_path())
                .collect::<Vec<_>>(),
            vec![Path::new("notes/keep.md")]
        );
        assert_eq!(snapshot.folders, vec![PathBuf::from("notes")]);
    }

    #[test]
    fn backlinks_include_wikilinks_without_metadata_or_code_links() {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in [
            ("target.md", "# Target [[target]]\n"),
            ("a.md", "[[TARGET#Target|label]] [[target]]\n"),
            ("b.md", "[Target](target.md)\n"),
            ("c.md", "---\nref: [[target]]\n---\n`[[target]]`\n"),
        ] {
            std::fs::write(dir.path().join(path), text).unwrap();
        }
        let index = Index::start(dir.path());
        wait_until(|| index.snapshot().is_some());
        assert_eq!(
            index.backlinks(Path::new("target.md")),
            vec![PathBuf::from("a.md"), PathBuf::from("b.md")]
        );
    }

    #[test]
    fn tags_merge_case_insensitively_and_lookup_nested_tags() {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in [
            ("a.md", "#work\n"),
            ("b.md", "#work/client\n"),
            ("c.md", "#Work/Client/Deep\n"),
            ("d.md", "#workshop\n"),
            ("e.md", "---\ntags: [WORK, Tag]\n---\n\n#tag\n"),
        ] {
            std::fs::write(dir.path().join(path), text).unwrap();
        }
        let index = Index::start(dir.path());
        wait_until(|| !index.tags().is_empty());
        assert_eq!(
            index.tags(),
            vec![
                ("work".into(), 2),
                ("Tag".into(), 1),
                ("work/client".into(), 1),
                ("Work/Client/Deep".into(), 1),
                ("workshop".into(), 1),
            ]
        );
        assert_eq!(
            index.tagged("WORK"),
            vec![
                PathBuf::from("a.md"),
                PathBuf::from("b.md"),
                PathBuf::from("c.md"),
                PathBuf::from("e.md"),
            ]
        );
        assert_eq!(
            index.tagged("work/client"),
            vec![PathBuf::from("b.md"), PathBuf::from("c.md")]
        );
        assert_eq!(index.tagged("missing"), Vec::<PathBuf>::new());
    }

    #[test]
    fn unavailable_workspace_keeps_the_last_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("notes");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.md"), "one").unwrap();
        let index = Index::start(&root);
        wait_until(|| text(&index, "a.md").is_some());
        std::fs::rename(&root, dir.path().join("away")).unwrap();
        let ticket = index.refresh();
        wait_until(|| index.snapshot_version() >= ticket);
        assert_eq!(text(&index, "a.md").as_deref(), Some("one"));
    }

    #[test]
    fn clean_open_note_reloads_keeping_caret() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("note.md"), "line one\nline two\n").unwrap();
        let mut s = State::restore(Some(root.into()), Some("note.md".into()));
        wait_until(|| text(&s.index, "note.md").as_deref() == Some("line one\nline two\n"));
        s.edit.set_selection(2, 4);
        std::fs::write(root.join("note.md"), "external line one\nline two\n").unwrap();
        wait_until(|| {
            text(&s.index, "note.md").as_deref() == Some("external line one\nline two\n")
        });
        assert!(poll(&mut s, &mut Tx::default()));
        assert_eq!(s.edit.text, "external line one\nline two\n");
        assert_eq!(s.saved, s.edit.text);
        assert_eq!(s.edit.range(), (2, 4));
        assert!(!s.recovery.conflict);
    }

    #[test]
    fn dirty_open_note_sets_recovery_conflict_without_replacing_buffer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("note.md"), "original").unwrap();
        let mut s = State::restore(Some(root.into()), Some("note.md".into()));
        wait_until(|| text(&s.index, "note.md").as_deref() == Some("original"));
        s.edit.text = "local edits".into();
        std::fs::write(root.join("note.md"), "external").unwrap();
        wait_until(|| text(&s.index, "note.md").as_deref() == Some("external"));
        assert!(poll(&mut s, &mut Tx::default()));
        assert!(s.recovery.conflict);
        assert_eq!(s.edit.text, "local edits");
        assert_eq!(s.saved, "original");
    }

    #[test]
    fn own_save_with_stale_snapshot_gives_no_conflict_or_reload() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("note.md"), "original").unwrap();
        let mut s = State::restore(Some(root.into()), Some("note.md".into()));
        wait_until(|| text(&s.index, "note.md").as_deref() == Some("original"));
        s.edit.text = "my save".into();
        s.save().unwrap();
        assert!(poll(&mut s, &mut Tx::default()));
        assert!(!s.recovery.conflict);
        assert_eq!(s.edit.text, "my save");
        assert_eq!(s.saved, "my save");
    }

    #[test]
    fn clean_removed_open_note_closes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("note.md"), "original").unwrap();
        let mut s = State::restore(Some(root.into()), Some("note.md".into()));
        wait_until(|| text(&s.index, "note.md").as_deref() == Some("original"));
        std::fs::remove_file(root.join("note.md")).unwrap();
        wait_until(|| s.index.snapshot().is_some_and(|snap| snap.notes.is_empty()));
        assert!(poll(&mut s, &mut Tx::default()));
        assert!(s.current.is_none());
        assert!(s.edit.text.is_empty());
        assert!(s.saved.is_empty());
    }

    #[test]
    fn snapshot_tree_update_keeps_expansion_and_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("a/one.md"), "one").unwrap();
        std::fs::write(root.join("b/two.md"), "two").unwrap();
        let mut s = State::restore(Some(root.into()), Some("b/two.md".into()));
        wait_until(|| s.index.snapshot().is_some());
        s.files.set_expanded("a", true);
        std::fs::write(root.join("b/three.md"), "three").unwrap();
        wait_until(|| {
            s.index
                .snapshot()
                .is_some_and(|snap| snap.notes.contains_key(Path::new("b/three.md")))
        });
        assert!(poll(&mut s, &mut Tx::default()));
        assert!(s.files.get("b/three.md").is_some());
        assert!(s.files.is_expanded("a"));
        assert!(s.files.is_expanded("b"));
        assert!(s.files.selected().any(|id| id == "b/two.md"));
    }

    #[test]
    fn clean_open_note_reload_preserves_scroll_and_caret() {
        use rune::{Env, Runtime};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old: String = (0..80)
            .map(|i| format!("# Section {i}\n\nText.\n\n"))
            .collect();
        let new: String = (0..80)
            .map(|i| {
                if i == 0 {
                    "# External section 0\n\nText.\n\n".to_owned()
                } else {
                    format!("# Section {i}\n\nText.\n\n")
                }
            })
            .collect();
        std::fs::write(root.join("note.md"), &old).unwrap();
        let state = State::restore(Some(root.into()), Some("note.md".into()));
        let mut rt = Runtime::new(state, crate::view, (1000.0, 700.0), Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        rt.frame(0.0);
        rt.frame(0.1);
        wait_until(|| text(&rt.state.index, "note.md").as_deref() == Some(old.as_str()));
        rt.update(|s, _| s.edit.set_selection(10, 20));
        rt.update(|_, tx| tx.scroll_to_y("editor-scroll", 620.0));
        rt.frame(0.1);
        let offset = rt.state.navigation.offset();
        assert!(offset > 100.0);
        std::fs::write(root.join("note.md"), &new).unwrap();
        wait_until(|| {
            for _ in 0..100 {
                if rt.state.edit.text == new {
                    return true;
                }
                thread::sleep(Duration::from_millis(10));
                rt.frame(0.05);
            }
            false
        });
        assert_eq!(rt.state.edit.range(), (10, 20));
        assert!((rt.state.navigation.offset() - offset).abs() < 1.0);
    }
}
