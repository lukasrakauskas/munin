//! Preview and apply literal replacements across selected Markdown matches.
use crate::{fs, launcher, search::Job, state::State};
use rune::{El, GrowthSpec, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, Dialog, Kit, TextInput};
use std::{
    io::{self, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::TryRecvError,
    },
    time::Duration,
};

const WORKER_POLL: Duration = Duration::from_millis(50);

#[derive(Default)]
pub struct Replace {
    pub find: TextEdit,
    pub with: TextEdit,
    phase: Phase,
    error: Option<String>,
    generation: usize,
}

#[derive(Default)]
enum Phase {
    #[default]
    Input,
    Loading(Job<io::Result<Preview>>),
    Preview(Preview),
    Finished(Vec<Outcome>),
}

#[derive(Default)]
struct Preview {
    files: Vec<FilePlan>,
    errors: Vec<Outcome>,
    rows: Vec<PreviewRow>,
    selected: usize,
}

#[derive(Clone, Copy)]
enum PreviewRow {
    File(usize),
    Match(usize, usize),
    Error(usize),
}

struct FilePlan {
    path: PathBuf,
    fingerprint: blake3::Hash,
    matches: Vec<MatchPlan>,
    selected: usize,
}

struct MatchPlan {
    range: Range<usize>,
    before: String,
    after: String,
    included: bool,
}

struct Outcome {
    path: PathBuf,
    state: OutcomeState,
}

enum OutcomeState {
    Changed(usize),
    Unchanged,
    Conflict(&'static str),
    Failed(io::Error),
}

impl Preview {
    fn toggle_file(&mut self, index: usize) {
        let file = &mut self.files[index];
        self.selected -= file.selected;
        let include = file.selected == 0;
        file.selected = if include { file.matches.len() } else { 0 };
        self.selected += file.selected;
        for item in &mut file.matches {
            item.included = include;
        }
    }

    fn toggle_match(&mut self, index: usize, match_index: usize) {
        let file = &mut self.files[index];
        let item = &mut file.matches[match_index];
        item.included = !item.included;
        if item.included {
            file.selected += 1;
            self.selected += 1;
        } else {
            file.selected -= 1;
            self.selected -= 1;
        }
    }
}

impl Replace {
    pub fn set_find(&mut self, text: impl Into<String>) {
        self.find = TextEdit::new(text);
        self.find.focused = true;
        self.find.anchor = 0;
    }

    fn invalidate(&mut self) {
        self.phase = Phase::Input;
        self.error = None;
    }
}

fn context(source: &str, range: &Range<usize>, matched: &str) -> String {
    let prefix = &source[..range.start];
    let start = prefix
        .char_indices()
        .rev()
        .take_while(|(_, ch)| *ch != '\n')
        .take(24)
        .last()
        .map_or(range.start, |(i, _)| i);
    let tail = &source[range.end..];
    let end = tail
        .char_indices()
        .take(25)
        .find_map(|(i, ch)| (ch == '\n').then_some(i))
        .unwrap_or_else(|| tail.char_indices().nth(24).map_or(tail.len(), |(i, _)| i));
    let mut out = String::new();
    if start > 0 && !source[..start].ends_with('\n') {
        out.push('…');
    }
    out.push_str(&source[start..range.start]);
    if let Some((cutoff, _)) = matched.char_indices().nth(100) {
        out.push_str(&matched[..cutoff]);
        out.push('…');
    } else {
        out.push_str(matched);
    }
    out.push_str(tail[..end].trim_end_matches('\r'));
    if end < tail.len() && !tail[end..].starts_with('\n') {
        out.push('…');
    }
    out.replace(['\n', '\r'], "↵")
}

fn build_preview(root: &Path, find: &str, with: &str, stop: &AtomicBool) -> io::Result<Preview> {
    let mut preview = Preview::default();
    if find.is_empty() {
        return Ok(preview);
    }
    for path in fs::scan_workspace_until(root, || stop.load(Ordering::Relaxed))? {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let source = match fs::read_markdown(root, &path) {
            Ok(source) => source,
            Err(error) => {
                preview.rows.push(PreviewRow::Error(preview.errors.len()));
                preview.errors.push(Outcome {
                    path,
                    state: OutcomeState::Failed(error),
                });
                continue;
            }
        };
        let matches: Vec<_> = source
            .match_indices(find)
            .take_while(|_| !stop.load(Ordering::Relaxed))
            .map(|(start, raw)| {
                let range = start..start + raw.len();
                MatchPlan {
                    before: context(&source, &range, raw),
                    after: context(&source, &range, with),
                    range,
                    included: true,
                }
            })
            .collect();
        if matches.is_empty() {
            continue;
        }
        let selected = matches.len();
        let index = preview.files.len();
        preview.selected += selected;
        preview.rows.push(PreviewRow::File(index));
        preview
            .rows
            .extend((0..selected).map(|i| PreviewRow::Match(index, i)));
        preview.files.push(FilePlan {
            path,
            fingerprint: blake3::hash(source.as_bytes()),
            selected,
            matches,
        });
    }
    Ok(preview)
}

fn start_preview(s: &mut State, tx: &mut Tx) {
    let replace = &mut s.launcher.replace;
    if replace.find.text.is_empty() || matches!(replace.phase, Phase::Loading(_)) {
        return;
    }
    let Some(root) = s.workspace.clone() else {
        return;
    };
    replace.invalidate();
    replace.generation = replace.generation.wrapping_add(1);
    let find = replace.find.text.clone();
    let with = replace.with.text.clone();
    match Job::start(move |stop| build_preview(&root, &find, &with, stop)) {
        Ok(job) => {
            replace.phase = Phase::Loading(job);
            tx.wake_after(WORKER_POLL);
            tx.scroll_to_y("replace-scroll", 0.0);
        }
        Err(error) => replace.error = Some(format!("Could not start preview: {error}")),
    }
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.launcher.open || s.launcher.scope != launcher::Scope::Replace {
        s.launcher.replace = Replace::default();
        return false;
    }
    let replace = &mut s.launcher.replace;
    let Phase::Loading(job) = &replace.phase else {
        return false;
    };
    let result = match job.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => {
            tx.wake_after(WORKER_POLL);
            return false;
        }
        Err(TryRecvError::Disconnected) => Err(io::Error::other("Preview worker stopped")),
    };
    match result {
        Ok(preview) => replace.phase = Phase::Preview(preview),
        Err(error) => {
            replace.phase = Phase::Input;
            replace.error = Some(format!("Could not preview replacements: {error}"));
        }
    }
    true
}

fn apply_file(root: &Path, file: &FilePlan, with: &str) -> io::Result<OutcomeState> {
    let changed = || OutcomeState::Conflict("File changed after the preview. Preview again.");
    let full = match fs::markdown_file(root, &file.path) {
        Ok(full) => full,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(changed()),
        Err(error) => return Err(error),
    };
    let source = std::fs::read(&full)?;
    if blake3::hash(&source) != file.fingerprint {
        return Ok(changed());
    }
    let mut output = Vec::with_capacity(source.len());
    let mut previous = 0;
    for item in file.matches.iter().filter(|item| item.included) {
        output.extend_from_slice(&source[previous..item.range.start]);
        output.extend_from_slice(with.as_bytes());
        previous = item.range.end;
    }
    output.extend_from_slice(&source[previous..]);
    if output == source {
        return Ok(OutcomeState::Unchanged);
    }

    let mut temp = tempfile::NamedTempFile::new_in(full.parent().unwrap())?;
    temp.as_file()
        .set_permissions(std::fs::metadata(&full)?.permissions())?;
    temp.write_all(&output)?;
    temp.as_file().sync_all()?;
    let written = crate::history::retain_before(
        root,
        crate::history::Kind::Revision,
        &file.path,
        &source,
        || {
            if fs::markdown_file(root, &file.path).and_then(std::fs::read)? != source {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "File changed after preview",
                ));
            }
            temp.persist(full).map_err(|error| error.error)?;
            Ok(())
        },
    );
    if let Err(error) = &written
        && error.kind() == io::ErrorKind::WouldBlock
    {
        return Ok(changed());
    }
    written?;
    Ok(OutcomeState::Changed(file.selected))
}

fn apply(s: &mut State, tx: &mut Tx) {
    let Some(root) = s.workspace.clone() else {
        return;
    };
    if !matches!(&s.launcher.replace.phase, Phase::Preview(preview) if preview.selected > 0) {
        return;
    }
    let dirty = s.current.clone().filter(|_| s.edit.text != s.saved);
    if s.sync.enabled()
        && let Err(error) = s.save()
    {
        s.launcher.replace.error = Some(format!("Could not prepare device sync: {error}"));
        return;
    }
    let Phase::Preview(preview) = std::mem::take(&mut s.launcher.replace.phase) else {
        unreachable!("a preview is required");
    };
    let mut outcomes = preview.errors;
    let mut changed_current = false;
    let mut any_changed = false;
    for file in preview.files.into_iter().filter(|file| file.selected > 0) {
        let state = if dirty.as_ref() == Some(&file.path) {
            OutcomeState::Conflict("The open note has unsaved edits. Save it and preview again.")
        } else {
            match apply_file(&root, &file, &s.launcher.replace.with.text) {
                Ok(state) => state,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    OutcomeState::Conflict("File was moved or deleted. Preview again.")
                }
                Err(error) => OutcomeState::Failed(error),
            }
        };
        if matches!(state, OutcomeState::Changed(_)) {
            any_changed = true;
            changed_current |= s.current.as_ref() == Some(&file.path);
        }
        outcomes.push(Outcome {
            path: file.path,
            state,
        });
    }
    let refresh = if s.sync.enabled() && any_changed {
        s.save()
    } else if changed_current && let Some(path) = s.current.clone() {
        s.open_file(path)
    } else {
        Ok(())
    };
    s.launcher.replace.error = refresh
        .err()
        .map(|error| format!("Changes were written. Could not refresh the workspace: {error}"));
    s.launcher.replace.phase = Phase::Finished(outcomes);
    tx.scroll_to_y("replace-scroll", 0.0);
}

fn status_text(label: impl Into<String>, k: &Kit) -> El {
    text(label)
        .w_full()
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
}

fn outcome_row(outcome: &Outcome, k: &Kit) -> El {
    let message = match &outcome.state {
        OutcomeState::Changed(count) => format!("Changed · {count} replacements"),
        OutcomeState::Unchanged => "Already matches the proposed text".to_owned(),
        OutcomeState::Conflict(reason) => format!("Conflict · {reason}"),
        OutcomeState::Failed(error) => format!("Failed · {error}"),
    };
    col()
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(2.0)
        .child(
            text(crate::state::path_id(&outcome.path))
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        )
        .child(status_text(message, k))
}

fn preview_row(s: &State, index: usize, k: &Kit) -> El {
    let Phase::Preview(preview) = &s.launcher.replace.phase else {
        return el();
    };
    match preview.rows[index] {
        PreviewRow::Error(index) => outcome_row(&preview.errors[index], k),
        PreviewRow::File(index) => {
            let file = &preview.files[index];
            let path = crate::state::path_id(&file.path);
            row()
                .w_full()
                .h(42.0)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .fill(k.c.hover)
                .child(
                    Checkbox::new(file.selected == file.matches.len())
                        .indeterminate(file.selected > 0 && file.selected < file.matches.len())
                        .label(format!("Include all matches in {path}"))
                        .hide_label()
                        .on_toggle(move |s: &mut State| {
                            if let Phase::Preview(preview) = &mut s.launcher.replace.phase {
                                preview.toggle_file(index);
                            }
                        })
                        .build(k)
                        .key(format!("replace-file-{index}")),
                )
                .child(
                    text(path)
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    text(format!("{}/{} included", file.selected, file.matches.len()))
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                )
        }
        PreviewRow::Match(index, match_index) => {
            let item = &preview.files[index].matches[match_index];
            row()
                .w_full()
                .px(10.0)
                .py(7.0)
                .gap(10.0)
                .center_y()
                .child(
                    Checkbox::new(item.included)
                        .label(format!(
                            "Include match {} in {}",
                            match_index + 1,
                            preview.files[index].path.display()
                        ))
                        .hide_label()
                        .on_toggle(move |s: &mut State| {
                            if let Phase::Preview(preview) = &mut s.launcher.replace.phase {
                                preview.toggle_match(index, match_index);
                            }
                        })
                        .build(k)
                        .key(format!("replace-match-{index}-{match_index}")),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(status_text(format!("Before  {}", item.before), k))
                        .child(status_text(format!("After    {}", item.after), k)),
                )
        }
    }
}

fn results(s: &State, k: &Kit) -> El {
    let replace = &s.launcher.replace;
    let list = col()
        .key("replace-scroll")
        .min_h(0.0)
        .w_full()
        .grow(1.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    match &replace.phase {
        Phase::Input => list,
        Phase::Loading(_) => list.child(status_text("Searching workspace…", k).padding(10.0)),
        Phase::Preview(preview) if preview.rows.is_empty() => {
            list.child(status_text("No matching text in the workspace", k).padding(10.0))
        }
        Phase::Preview(preview) => {
            let row_kit = k.clone();
            list.child(
                col()
                    .key("replace-preview-rows")
                    .w_full()
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        preview.rows.len(),
                        54.0,
                        |_: &State, i| format!("preview-row-{i}").into(),
                        move |s: &State, i| preview_row(s, i, &row_kit),
                    )
                    .virtual_rows_version(replace.generation),
            )
        }
        Phase::Finished(outcomes) => {
            let row_kit = k.clone();
            list.child(
                col()
                    .key("replace-outcome-rows")
                    .w_full()
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        outcomes.len(),
                        50.0,
                        |_: &State, i| format!("outcome-row-{i}").into(),
                        move |s: &State, i| {
                            let Phase::Finished(outcomes) = &s.launcher.replace.phase else {
                                return el();
                            };
                            outcome_row(&outcomes[i], &row_kit)
                        },
                    )
                    .virtual_rows_version(replace.generation),
            )
        }
    }
}

pub fn mount(s: &State, k: &Kit, base: El) -> El {
    let replace = &s.launcher.replace;
    let field = |label, input, key, getter: fn(&mut State) -> &mut TextEdit| {
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(3.0)
            .child(status_text(label, k))
            .child(
                TextInput::new(input)
                    .label(label)
                    .width(None)
                    .height(34.0)
                    .on_edit(getter)
                    .on_change(|s: &mut State, _| s.launcher.replace.invalidate())
                    .on_submit(start_preview)
                    .build(k)
                    .key(key),
            )
    };
    let fields = row()
        .w_full()
        .gap(12.0)
        .child(field(
            "Find (case sensitive)",
            &replace.find,
            "replace-find",
            |s| &mut s.launcher.replace.find,
        ))
        .child(field("Replace with", &replace.with, "replace-with", |s| {
            &mut s.launcher.replace.with
        }));
    let selected = match &replace.phase {
        Phase::Preview(preview) => preview.selected,
        _ => 0,
    };
    let summary = match &replace.phase {
        Phase::Preview(_) => format!("{selected} matches selected"),
        Phase::Finished(outcomes) => {
            let changed = outcomes
                .iter()
                .filter(|outcome| matches!(outcome.state, OutcomeState::Changed(_)))
                .count();
            let failed = outcomes
                .iter()
                .filter(|outcome| {
                    matches!(
                        outcome.state,
                        OutcomeState::Conflict(_) | OutcomeState::Failed(_)
                    )
                })
                .count();
            format!("{changed} files changed · {failed} conflicts or failures")
        }
        _ => String::new(),
    };
    let cap = (s.viewport.1 - 110.0).clamp(140.0, 560.0);
    let mut body = col()
        .w_full()
        .h(cap)
        .px(14.0)
        .py(10.0)
        .gap(8.0)
        .child(fields)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    Button::new("Preview")
                        .disabled(
                            replace.find.text.is_empty()
                                || matches!(replace.phase, Phase::Loading(_)),
                        )
                        .on_press_tx(start_preview)
                        .build(k)
                        .key("replace-preview"),
                )
                .child(
                    Button::new("Apply selected")
                        .variant(ButtonVariant::Neutral)
                        .disabled(selected == 0)
                        .on_press_tx(apply)
                        .build(k)
                        .key("replace-apply"),
                )
                .child(el().grow(1.0)),
        );
    if !summary.is_empty() {
        body = body.child(status_text(summary, k));
    }
    if let Some(error) = &replace.error {
        body = body.child(
            text(error.clone())
                .w_full()
                .wrap_anywhere()
                .font(k.ty.small)
                .color(k.c.danger.fg),
        );
    }
    body = body.child(results(s, k));
    let mut overlays = Vec::new();
    Dialog::new("workspace-replace", "Find and replace in workspace")
        .open(true)
        .width(740.0)
        .fit()
        .on_close(launcher::close)
        .child(body)
        .build(k, &mut overlays);
    rune_kit::root(base, overlays)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_replacements_preserve_unrelated_bytes_and_file_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("a.md");
        let other = root.join("b.md");
        let original = b"\xef\xbb\xbf# Heading\r\nfoo Foo\r\n\tfoo   \nend";
        std::fs::write(&path, original).unwrap();
        std::fs::write(&other, "foo twice foo").unwrap();
        let mut preview = build_preview(root, "foo", "žąsis", &AtomicBool::new(false)).unwrap();
        assert_eq!(preview.selected, 4);
        assert!(preview.files[0].matches[1].after.contains("žąsis"));
        preview.toggle_match(0, 1);
        preview.toggle_file(1);
        assert_eq!(preview.selected, 1);
        assert!(matches!(
            apply_file(root, &preview.files[0], "žąsis").unwrap(),
            OutcomeState::Changed(1)
        ));
        assert_eq!(
            std::fs::read(path).unwrap(),
            "\u{feff}# Heading\r\nžąsis Foo\r\n\tfoo   \nend".as_bytes()
        );
        assert_eq!(std::fs::read_to_string(other).unwrap(), "foo twice foo");
    }

    #[test]
    fn files_edited_or_deleted_after_preview_are_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = root.join("a.md");
        let b = root.join("b.md");
        std::fs::write(&a, "old text").unwrap();
        std::fs::write(&b, "also old").unwrap();
        let preview = build_preview(root, "old", "", &AtomicBool::new(false)).unwrap();
        std::fs::write(&a, "new text").unwrap();
        std::fs::remove_file(&b).unwrap();
        for file in preview.files {
            assert!(matches!(
                apply_file(root, &file, "").unwrap(),
                OutcomeState::Conflict(_)
            ));
        }
        assert_eq!(std::fs::read_to_string(a).unwrap(), "new text");
        assert!(!b.exists());
    }
}
