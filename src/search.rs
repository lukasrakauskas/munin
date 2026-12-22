//! Background, local-only workspace content search.
use crate::state::State;
use rune::Tx;
use std::{
    io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

pub const RESULT_LIMIT: usize = 200;
const DEBOUNCE: f64 = 0.15;
const REFRESH: f64 = 2.0;
const WORKER_POLL: Duration = Duration::from_millis(50);
const WORKER_POLL_SECS: f64 = 0.05;

#[derive(Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub range: Range<usize>,
    pub snippet: String,
    pub fingerprint: blake3::Hash,
}

#[derive(Default, PartialEq, Eq)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub skipped: usize,
    pub truncated: bool,
}

pub struct Job<T> {
    completed: Receiver<T>,
    cancelled: Arc<AtomicBool>,
}

impl<T: Send + 'static> Job<T> {
    pub fn start(work: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> io::Result<Self> {
        let (send, completed) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        thread::Builder::new()
            .name("munin-workspace-query".into())
            .spawn(move || {
                let value = work(&stop);
                let _ = send.send(value);
            })?;
        Ok(Self {
            completed,
            cancelled,
        })
    }

    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        self.completed.try_recv()
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Search {
    pub results: Results,
    pub error: Option<String>,
    pub loading: bool,
    next_scan: Option<f64>,
    worker: Option<Job<io::Result<Results>>>,
}

impl Search {
    pub fn schedule(&mut self, query: &str, tasks: bool, tx: &mut Tx) {
        *self = Self::default();
        if tasks || !query.is_empty() {
            self.loading = true;
            self.next_scan = Some(tx.clock() + DEBOUNCE);
            tx.wake_at(tx.clock() + DEBOUNCE);
        }
    }
}

pub fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let tasks = s.launcher.scope == crate::launcher::Scope::Tasks;
    if !s.launcher.open || (!tasks && s.launcher.scope != crate::launcher::Scope::Workspace) {
        s.launcher.search = Search::default();
        return false;
    }
    let search = &mut s.launcher.search;
    if let Some(worker) = &search.worker {
        let result = match worker.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                tx.wake_after(WORKER_POLL);
                return false;
            }
            Err(TryRecvError::Disconnected) => Err(io::Error::other("Search worker stopped")),
        };
        search.worker = None;
        search.next_scan = Some(clock + REFRESH);
        tx.wake_at(clock + REFRESH);
        let changed = std::mem::take(&mut search.loading);
        match result {
            Ok(results) => {
                let previous = search.results.hits.get(s.launcher.active);
                let selected = previous.and_then(|hit| {
                    results.hits.iter().position(|candidate| {
                        candidate.path == hit.path && candidate.range == hit.range
                    })
                });
                s.launcher.active = selected.unwrap_or(0);
                let cleared_error = search.error.take().is_some();
                let changed = changed || cleared_error || search.results != results;
                search.results = results;
                return changed;
            }
            Err(error) => {
                let message = format!("Could not search workspace: {error}");
                let changed = changed || search.error.as_ref() != Some(&message);
                search.error = Some(message);
                return changed;
            }
        }
    }
    let Some(due) = search.next_scan else {
        return false;
    };
    if clock < due {
        tx.wake_at(due);
        return false;
    }
    search.next_scan = None;
    let Some(snapshot) = s.index.snapshot() else {
        search.next_scan = Some(clock + WORKER_POLL_SECS);
        tx.wake_after(WORKER_POLL);
        return false;
    };
    let query = s.launcher.query.text.trim().to_owned();
    let buffer = dirty_buffer(s);
    let search = &mut s.launcher.search;
    match Job::start(move |stop| Ok(scan(&snapshot, &query, buffer, tasks, stop))) {
        Ok(worker) => {
            search.worker = Some(worker);
            tx.wake_after(WORKER_POLL);
            false
        }
        Err(error) => {
            search.loading = false;
            search.error = Some(format!("Could not start workspace search: {error}"));
            true
        }
    }
}

pub fn dirty_buffer(s: &State) -> Option<(PathBuf, String)> {
    s.current
        .as_ref()
        .filter(|_| s.edit.text != s.saved)
        .map(|path| (path.clone(), s.edit.text.clone()))
}

fn scan(
    snapshot: &crate::index::Snapshot,
    query: &str,
    buffer: Option<(PathBuf, String)>,
    tasks: bool,
    stop: &AtomicBool,
) -> Results {
    let mut results = Results {
        skipped: snapshot.unreadable.len(),
        ..Default::default()
    };
    if let Some((path, text)) = &buffer
        && !stop.load(Ordering::Relaxed)
        && add_hits(&mut results, path, text, query, tasks)
    {
        return results;
    }
    for (path, note) in &snapshot.notes {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if buffer.as_ref().is_some_and(|(current, _)| current == path) {
            continue;
        }
        if add_hits(&mut results, path, &note.text, query, tasks) {
            break;
        }
    }
    results
}

fn add_hits(results: &mut Results, path: &Path, text: &str, query: &str, tasks: bool) -> bool {
    let remaining = RESULT_LIMIT - results.hits.len();
    let ranges = if tasks {
        crate::tasks::open_markers(text, path, query, remaining + 1)
    } else {
        insensitive_matches(text, query, remaining + 1)
    };
    if ranges.is_empty() {
        return false;
    }
    results.truncated = ranges.len() > remaining;
    let fingerprint = blake3::hash(text.as_bytes());
    for range in ranges.into_iter().take(remaining) {
        results.hits.push(Hit {
            path: path.to_path_buf(),
            snippet: snippet(text, &range),
            range,
            fingerprint,
        });
    }
    results.truncated
}

pub fn insensitive_matches(source: &str, query: &str, limit: usize) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    if source.is_ascii() && query.is_ascii() {
        return source
            .to_ascii_lowercase()
            .match_indices(&query.to_ascii_lowercase())
            .take(limit)
            .map(|(i, value)| i..i + value.len())
            .collect();
    }

    // Lowercase expansion can change UTF-8 lengths (e.g. İ); retain original byte boundaries.
    let mut folded = String::new();
    let mut positions = Vec::new();
    for (start, c) in source.char_indices() {
        for lower in c.to_lowercase() {
            let before = folded.len();
            folded.push(lower);
            positions.extend(std::iter::repeat_n(
                (start, start + c.len_utf8()),
                folded.len() - before,
            ));
        }
    }
    let query: String = query.chars().flat_map(char::to_lowercase).collect();
    let mut end = 0;
    folded
        .match_indices(&query)
        .filter_map(|(i, _)| {
            let range = positions[i].0..positions[i + query.len() - 1].1;
            (range.start >= end).then(|| {
                end = range.end;
                range
            })
        })
        .take(limit)
        .collect()
}

pub fn snippet(text: &str, range: &Range<usize>) -> String {
    let before = &text[..range.start];
    let start = before
        .char_indices()
        .rev()
        .take(55)
        .take_while(|(_, c)| *c != '\n')
        .last()
        .map_or(range.start, |(i, _)| i);
    let mut after = text[start..].char_indices();
    let end = after
        .by_ref()
        .take(120)
        .find_map(|(i, c)| (c == '\n' && start + i >= range.end).then_some(start + i))
        .unwrap_or_else(|| after.next().map_or(text.len(), |(i, _)| start + i));
    let prefix = if start > 0 && !text[..start].ends_with('\n') {
        "…"
    } else {
        ""
    };
    let suffix = if end < text.len() && !text[end..].starts_with('\n') {
        "…"
    } else {
        ""
    };
    let snippet = text[start..end]
        .trim_end_matches('\r')
        .replace(['\n', '\r'], " ");
    format!("{prefix}{snippet}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_unsaved_notes_and_sees_external_rename_edit_and_delete() {
        fn snapshot(entries: &[(&str, &str)]) -> crate::index::Snapshot {
            crate::index::Snapshot {
                notes: entries
                    .iter()
                    .map(|(path, text)| {
                        (
                            PathBuf::from(path),
                            crate::index::Note {
                                text: Arc::from(*text),
                            },
                        )
                    })
                    .collect(),
                folders: Vec::new(),
                unreadable: Vec::new(),
            }
        }
        let stop = AtomicBool::new(false);
        let buffer = Some(("current.md".into(), "Needle 🐦 unsaved".into()));
        let found = scan(
            &snapshot(&[("old.md", "Needle one"), ("current.md", "only on disk")]),
            "needle",
            buffer.clone(),
            false,
            &stop,
        );
        assert_eq!(found.hits[0].path, Path::new("current.md"));
        assert_eq!(found.hits[0].snippet, "Needle 🐦 unsaved");
        assert_eq!(found.hits[1].path, Path::new("old.md"));

        assert_eq!(
            scan(
                &snapshot(&[("new.md", "Needle one")]),
                "needle",
                None,
                false,
                &stop,
            )
            .hits[0]
                .path,
            Path::new("new.md")
        );
        let edited = scan(
            &snapshot(&[("current.md", "only on disk"), ("new.md", "new text")]),
            "needle",
            buffer,
            false,
            &stop,
        );
        assert_eq!(edited.hits.len(), 1);
        assert!(
            scan(
                &snapshot(&[("current.md", "only on disk")]),
                "new text",
                None,
                false,
                &stop,
            )
            .hits
            .is_empty()
        );
    }

    #[test]
    fn snippet_shows_match_context_even_on_long_unicode_lines() {
        let prefix = "🐦".repeat(500);
        let source = format!("{prefix} Needle {}\nNext", "ö".repeat(500));
        let range = prefix.len() + 1..prefix.len() + 7;
        let context = snippet(&source, &range);
        assert!(context.contains(" Needle "));
        assert!(context.starts_with('…') && context.ends_with('…'));
        assert!(!context.contains("Next"));
    }
}
