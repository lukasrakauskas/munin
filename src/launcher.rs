//! A RuneKit modal launcher for files, actions and content search.
use crate::{
    commands::{self, Action},
    live,
    search::{self, Hit, Search},
    state::State,
};
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, TextInput, glyphs};
use std::{ops::Range, path::PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Files,
    Actions,
    Find,
    Link,
    Backlinks,
    Outline,
    Workspace,
    Tasks,
    Replace,
    Tags,
    Tagged,
}
#[derive(Default)]
pub struct Launcher {
    pub open: bool,
    pub scope: Scope,
    pub query: TextEdit,
    pub active: usize,
    pub(crate) files: Option<Vec<PathBuf>>,
    pub tag: String,
    pub search: Search,
    pub replace: crate::replace::Replace,
}
#[derive(Clone)]
pub enum Target {
    File(PathBuf),
    Action(Action),
    Match(Range<usize>),
    Link(PathBuf),
    Heading(usize),
    Tag(String),
    WorkspaceMatch(Hit),
}
#[derive(Clone)]
pub struct ResultRow {
    pub title: String,
    pub detail: String,
    pub hint: String,
    pub target: Target,
    pub enabled: bool,
    score: i32,
}

pub fn open(s: &mut State, scope: Scope) {
    live::pause(s);
    s.context = None;
    s.dialog = None;
    s.dialog_target = None;
    s.cleanup = None;
    s.restore = None;
    s.input.focused = false;
    s.sync.name_input.focused = false;
    s.sync.pair_input.focused = false;
    let files = match scope {
        Scope::Backlinks | Scope::Tags | Scope::Tagged => None,
        Scope::All | Scope::Files | Scope::Link => Some(s.find_notes("")),
        _ => None,
    };
    let mut query = TextEdit::new("");
    query.focused = true;
    s.launcher = Launcher {
        open: true,
        scope,
        query,
        active: 0,
        files,
        tag: String::new(),
        search: Search::default(),
        replace: crate::replace::Replace::default(),
    };
    if scope == Scope::Replace {
        s.launcher.replace.set_find("");
    }
}
pub fn open_tag(s: &mut State, tag: &str) {
    open(s, Scope::Tagged);
    s.launcher.tag = tag.to_owned();
}
pub fn close(s: &mut State) {
    s.launcher.open = false;
    s.launcher.query.focused = false;
    s.launcher.query.cancel_composition();
    s.launcher.search = Search::default();
    s.launcher.replace = crate::replace::Replace::default();
    if !s.settings {
        live::focus(s);
    }
}
fn fuzzy(query: &str, value: &str) -> Option<i32> {
    let needle: Vec<char> = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if needle.is_empty() {
        return Some(0);
    }
    let mut index = 0;
    let mut score = 0;
    let mut consecutive = false;
    let mut boundary = true;
    for c in value.to_lowercase().chars() {
        if index < needle.len() && c == needle[index] {
            score += 10 + if consecutive { 12 } else { 0 } + if boundary { 8 } else { 0 };
            index += 1;
            consecutive = true;
        } else {
            score -= 1;
            consecutive = false;
        }
        boundary = !c.is_alphanumeric();
    }
    (index == needle.len()).then_some(score)
}
pub fn results(s: &State) -> Vec<ResultRow> {
    let raw = s.launcher.query.text.trim();
    if matches!(s.launcher.scope, Scope::Workspace | Scope::Tasks) {
        return s
            .launcher
            .search
            .results
            .hits
            .iter()
            .map(|hit| ResultRow {
                title: crate::state::path_id(&hit.path),
                detail: hit.snippet.clone(),
                hint: "↵".into(),
                target: Target::WorkspaceMatch(hit.clone()),
                enabled: true,
                score: 0,
            })
            .collect();
    }
    let (scope, query) = if matches!(s.launcher.scope, Scope::All | Scope::Files | Scope::Actions) {
        if let Some(q) = raw.strip_prefix('>') {
            (Scope::Actions, q.trim())
        } else if let Some(q) = raw.strip_prefix('/') {
            (Scope::Files, q.trim())
        } else {
            (s.launcher.scope, raw)
        }
    } else {
        (s.launcher.scope, raw)
    };
    if scope == Scope::Find {
        return search::insensitive_matches(&s.edit.text, query, search::RESULT_LIMIT)
            .into_iter()
            .map(|range| {
                let line = 1 + s.edit.text[..range.start]
                    .bytes()
                    .filter(|c| *c == b'\n')
                    .count();
                let start = s.edit.text[..range.start].rfind('\n').map_or(0, |n| n + 1);
                let end = s.edit.text[range.end..]
                    .find('\n')
                    .map_or(s.edit.text.len(), |n| range.end + n);
                ResultRow {
                    title: s.edit.text[start..end].into(),
                    detail: format!("Line {line}"),
                    hint: "↵".into(),
                    target: Target::Match(range),
                    enabled: true,
                    score: 0,
                }
            })
            .collect();
    }
    if scope == Scope::Outline {
        return crate::links::headings(&s.edit.text)
            .into_iter()
            .filter_map(|heading| {
                let score = fuzzy(query, &heading.title)?;
                let level = heading.level as usize;
                Some(ResultRow {
                    title: if heading.title.is_empty() {
                        "(Untitled heading)".into()
                    } else {
                        heading.title
                    },
                    detail: format!("Heading {level}"),
                    hint: format!("H{level}"),
                    target: Target::Heading(heading.start),
                    enabled: true,
                    score,
                })
            })
            .collect();
    }
    if scope == Scope::Tags {
        let mut rows: Vec<ResultRow> = s
            .index
            .tags()
            .into_iter()
            .filter_map(|(tag, count)| {
                let score = fuzzy(query, &tag)?;
                Some(ResultRow {
                    title: tag.clone(),
                    detail: format!("{count} note{}", if count == 1 { "" } else { "s" }),
                    hint: "↵".into(),
                    target: Target::Tag(tag),
                    enabled: true,
                    score,
                })
            })
            .collect();
        if !query.is_empty() {
            rows.sort_by_key(|row| std::cmp::Reverse(row.score));
        }
        rows.truncate(search::RESULT_LIMIT);
        return rows;
    }
    let mut out = Vec::new();
    if scope != Scope::Actions {
        let mut files = if scope == Scope::Backlinks {
            crate::links::backlinks(s)
        } else if scope == Scope::Tagged {
            s.index.tagged(&s.launcher.tag)
        } else {
            s.launcher.files.as_deref().unwrap_or_default().to_vec()
        };
        files.sort_by_key(|p| {
            (
                s.recents.iter().position(|r| r == p).unwrap_or(usize::MAX),
                p.clone(),
            )
        });
        for path in files {
            let name = path.to_string_lossy().into_owned();
            if let Some(score) = fuzzy(query, &name) {
                out.push(ResultRow {
                    title: name,
                    detail: match scope {
                        Scope::Backlinks => "Links to this note",
                        Scope::Tagged => "Tagged note",
                        Scope::Link => "Insert relative Markdown link",
                        _ => "Markdown note",
                    }
                    .into(),
                    hint: "↵".into(),
                    target: if scope == Scope::Link {
                        Target::Link(path)
                    } else {
                        Target::File(path)
                    },
                    enabled: true,
                    score,
                });
            }
        }
    }
    let mut actions = Vec::new();
    if matches!(scope, Scope::All | Scope::Actions) {
        for c in commands::registry() {
            if let Some(score) = fuzzy(query, c.title)
                .into_iter()
                .chain(fuzzy(query, c.keywords))
                .max()
            {
                actions.push(ResultRow {
                    title: c.title.into(),
                    detail: "Action".into(),
                    hint: c.shortcut.map(commands::hint).unwrap_or_default(),
                    target: Target::Action(c.action),
                    enabled: c.enabled(s),
                    score,
                });
            }
        }
    }
    if query.is_empty() && scope == Scope::All && out.len() > 8 {
        let rest = out.split_off(8);
        out.extend(actions);
        out.extend(rest);
    } else {
        out.extend(actions);
    }
    if !query.is_empty() {
        out.sort_by_key(|r| std::cmp::Reverse(r.score));
    }
    out.truncate(search::RESULT_LIMIT);
    out
}
pub fn choose(s: &mut State, index: usize, tx: &mut Tx) {
    let Some(row) = results(s).get(index).filter(|r| r.enabled).cloned() else {
        return;
    };
    choose_target(s, row.target, tx);
}
pub(crate) fn choose_target(s: &mut State, target: Target, tx: &mut Tx) {
    match target {
        Target::File(path) => {
            if s.current.as_ref() == Some(&path) {
                close(s);
                return;
            }
            if let Err(e) = s.open_file(&path) {
                s.error = Some(e.to_string());
                return;
            }
            s.launcher.open = false;
            s.launcher.query.focused = false;
            crate::report(s, Ok(()));
            live::at(s, 0);
            tx.scroll_to_y("editor-scroll", 0.0);
            tx.focus("input", false);
        }
        Target::Heading(at) => {
            if let Some(note) = s.current.clone() {
                s.navigation.record(note, s.edit.focus);
            }
            close(s);
            crate::links::reveal(s, at, tx);
        }
        Target::Link(path) => {
            let Some(source) = s.current.clone() else {
                return;
            };
            close(s);
            commands::mutate(s, tx, |doc| crate::links::insert(doc, &source, &path));
        }
        Target::Action(action) => {
            close(s);
            commands::dispatch(s, action, tx);
        }
        Target::Match(range) => jump(s, range, tx),
        Target::Tag(tag) => {
            s.launcher.scope = Scope::Tagged;
            s.launcher.tag = tag;
            s.launcher.query = TextEdit::new("");
            s.launcher.query.focused = true;
            s.launcher.active = 0;
            s.launcher.search = Search::default();
            tx.scroll_to_y("palette-results", 0.0);
        }
        Target::WorkspaceMatch(hit) => {
            if let Err(error) = open_hit(s, &hit) {
                s.error = Some(error.to_string());
                return;
            }
            if s.settings {
                crate::settings::close(s);
            }
            crate::report(s, Ok(()));
            jump(s, hit.range, tx);
        }
    }
}

fn open_hit(s: &mut State, hit: &Hit) -> std::io::Result<()> {
    if s.current.as_ref() != Some(&hit.path) {
        s.open_file(&hit.path)?;
    } else if s.edit.text == s.saved {
        let root = s
            .workspace
            .as_deref()
            .ok_or_else(|| std::io::Error::other("No workspace"))?;
        if crate::fs::read_markdown(root, &hit.path)? != s.edit.text {
            s.open_file(&hit.path)?;
        }
    }
    if blake3::hash(s.edit.text.as_bytes()) != hit.fingerprint {
        return Err(std::io::Error::other(
            "This note changed after the search. Wait for the results to refresh.",
        ));
    }
    Ok(())
}

fn jump(s: &mut State, range: Range<usize>, tx: &mut Tx) {
    close(s);
    s.edit.set_selection(range.start, range.end);
    live::restore_selection(s);
    tx.scroll_key_to("editor-selection", 48.0);
    tx.focus("input", false);
}
fn field_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.launcher.query.is_composing() {
        return false;
    }
    if ev.key == Key::Escape {
        close(s);
        return true;
    }
    if ev.mods.cmd || ev.mods.alt || ev.mods.logo {
        return false;
    }
    let direction = match ev.key {
        Key::Down => 1isize,
        Key::Up => -1,
        Key::PageDown => 6,
        Key::PageUp => -6,
        _ => return false,
    };
    let rows = results(s);
    if rows.is_empty() {
        return true;
    }
    let mut index =
        (s.launcher.active as isize + direction).rem_euclid(rows.len() as isize) as usize;
    for _ in 0..rows.len() {
        if rows[index].enabled {
            break;
        }
        index = (index as isize + direction.signum()).rem_euclid(rows.len() as isize) as usize;
    }
    s.launcher.active = index;
    tx.scroll_into_view(format!("palette-option-{index}"));
    true
}
pub fn mount(s: &State, k: &Kit, base: El) -> El {
    let mut overlays = Vec::new();
    if !s.launcher.open {
        return base;
    }
    if s.launcher.scope == Scope::Replace {
        return crate::replace::mount(s, k, base);
    }
    let rows = results(s);
    let active = s.launcher.active.min(rows.len().saturating_sub(1));
    let (title, placeholder) = match s.launcher.scope {
        Scope::Find => ("Find in note", "Find in this note…"),
        Scope::Link => ("Insert link to note", "Search notes to link…"),
        Scope::Backlinks => ("Backlinks", "Filter linking notes…"),
        Scope::Outline => ("Note outline", "Filter headings…"),
        Scope::Workspace => ("Search workspace", "Search text across notes…"),
        Scope::Tasks => ("Workspace tasks", "Filter open tasks by text or path…"),
        Scope::Tags => ("Tags", "Filter tags…"),
        Scope::Tagged => ("Tagged notes", "Filter tagged notes…"),
        _ => (
            "Jump to anything",
            "Search notes or actions…  > commands  / files",
        ),
    };
    let mut body = col()
        .w_full()
        .h((s.viewport.1 - 112.0).clamp(80.0, 400.0))
        .min_h(0.0)
        .child(
            TextInput::new(&s.launcher.query)
                .width(None)
                .plain()
                .height(44.0)
                .leading_icon(&glyphs::SEARCH)
                .label(title)
                .placeholder(placeholder)
                .active_descendant((!rows.is_empty()).then(|| format!("palette-option-{active}")))
                .on_edit(|s: &mut State| &mut s.launcher.query)
                .on_change(|s: &mut State, tx| {
                    s.launcher.active = 0;
                    if matches!(s.launcher.scope, Scope::Workspace | Scope::Tasks) {
                        s.launcher.search.schedule(
                            s.launcher.query.text.trim(),
                            s.launcher.scope == Scope::Tasks,
                            tx,
                        );
                    }
                    tx.scroll_to_y("palette-results", 0.0);
                })
                .on_key(field_key)
                .on_submit(|s: &mut State, tx| choose(s, s.launcher.active, tx))
                .build(k)
                .key("palette-search"),
        );
    if matches!(
        s.launcher.scope,
        Scope::All | Scope::Files | Scope::Actions | Scope::Workspace
    ) {
        let mut tabs = row().px(12.0).gap(4.0).h(36.0).center_y();
        for (scope, label) in [
            (Scope::All, "All"),
            (Scope::Files, "Files"),
            (Scope::Actions, "Actions"),
            (Scope::Workspace, "Content"),
        ] {
            tabs = tabs.child(
                Button::new(label)
                    .variant(if s.launcher.scope == scope {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::GhostMuted
                    })
                    .disabled(scope == Scope::Workspace && s.workspace.is_none())
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if s.launcher.scope == scope {
                            return;
                        }
                        s.launcher.scope = scope;
                        s.launcher.active = 0;
                        s.launcher.query.focused = true;
                        s.launcher.search = Search::default();
                        if scope == Scope::Workspace {
                            s.launcher
                                .search
                                .schedule(s.launcher.query.text.trim(), false, tx);
                        } else if s.launcher.files.is_none() {
                            s.launcher.files = Some(s.find_notes(""));
                        }
                        tx.scroll_to_y("palette-results", 0.0);
                    })
                    .build(k)
                    .key(format!("palette-scope-{label}")),
            );
        }
        if s.launcher.scope == Scope::Workspace {
            tabs = tabs.child(el().grow(1.0)).child(
                Button::new("Find and replace")
                    .variant(ButtonVariant::GhostMuted)
                    .on_press(|s: &mut State| {
                        let query = s.launcher.query.text.trim().to_owned();
                        open(s, Scope::Replace);
                        s.launcher.replace.set_find(query);
                    })
                    .build(k)
                    .key("workspace-replace-action"),
            );
        }
        body = body.child(tabs);
    }
    let mut list = col()
        .key("palette-results")
        .role("listbox")
        .label("Search results")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .padding(6.0)
        .gap(2.0);
    if rows.is_empty() {
        list = list.child(
            text(match s.launcher.scope {
                Scope::Find if s.launcher.query.text.trim().is_empty() => {
                    "Type to find text in this note"
                }
                Scope::Find => "No matches in this note",
                Scope::Workspace if s.launcher.query.text.trim().is_empty() => {
                    "Type to search the workspace"
                }
                Scope::Workspace if s.launcher.search.loading => "Searching…",
                Scope::Workspace if s.launcher.search.error.is_some() => "Search unavailable",
                Scope::Workspace => "No matches in the workspace",
                Scope::Tasks if s.launcher.search.loading => "Finding open tasks…",
                Scope::Tasks if s.launcher.search.error.is_some() => "Tasks unavailable",
                Scope::Tasks => "No matching open tasks",
                Scope::Backlinks if s.index.snapshot().is_none() => "Finding backlinks…",
                Scope::Backlinks => "No matching backlinks",
                Scope::Tags if s.index.snapshot().is_none() => "Finding tags…",
                Scope::Tags => "No matching tags",
                Scope::Tagged if s.index.snapshot().is_none() => "Finding tagged notes…",
                Scope::Tagged => "No notes with this tag",
                Scope::Link => "No matching notes",
                Scope::Outline => "No matching headings",
                _ => "No matching files or actions",
            })
            .w_full()
            .wrap()
            .padding(16.0)
            .font(k.ty.ui)
            .color(k.c.text_muted),
        );
    }
    for (index, result) in rows.into_iter().enumerate() {
        let glyph = if matches!(result.target, Target::File(_) | Target::WorkspaceMatch(_)) {
            &glyphs::FILE_TEXT
        } else {
            &glyphs::ARROW_RIGHT
        };
        let label = if matches!(result.target, Target::WorkspaceMatch(_)) {
            format!("{} — {}", result.title, result.detail)
        } else {
            result.title.clone()
        };
        let mut item = row()
            .key(format!("palette-option-{index}"))
            .role("option")
            .label(label)
            .focus_selected(index == active)
            .w_full()
            .min_w(0.0)
            .h(46.0)
            .px(12.0)
            .gap(12.0)
            .center_y()
            .radius(6.0)
            .fill(if index == active {
                k.alpha(k.c.text_accent, 0.15)
            } else {
                rune::Color::TRANSPARENT
            })
            .hover(k.c.hover)
            .child(icon(glyph, 16.0).color(if index == active {
                k.c.text_accent
            } else {
                k.c.icon_muted
            }))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(result.title)
                            .font(k.ty.ui_medium)
                            .color(k.c.text_base)
                            .w_full()
                            .truncate(),
                    )
                    .child(
                        text(result.detail)
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .w_full()
                            .truncate(),
                    ),
            )
            .child(text(result.hint).font(k.ty.small).color(k.c.text_muted));
        if result.enabled {
            item = item
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    choose_target(s, result.target.clone(), tx)
                })
                .role("option");
        } else {
            item = item.disabled(true).layer_opacity(0.45);
        }
        list = list.child(item);
    }
    body = body.child(list);
    if matches!(s.launcher.scope, Scope::Workspace | Scope::Tasks) {
        let mut notes = Vec::new();
        let search = &s.launcher.search;
        if search.results.truncated {
            notes.push(format!(
                "Showing the first {} matches",
                search::RESULT_LIMIT
            ));
        }
        if search.results.skipped > 0 {
            notes.push(format!(
                "Notes that could not be read: {}",
                search.results.skipped
            ));
        }
        if let Some(error) = &search.error {
            notes.push(error.clone());
        }
        if !notes.is_empty() {
            body = body.child(
                text(notes.join(" · "))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .w_full()
                    .wrap_anywhere()
                    .max_h(48.0)
                    .px(16.0),
            );
        }
    }
    if let Some(error) = &s.error {
        body = body.child(
            text(error.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .w_full()
                .wrap_anywhere()
                .max_h(48.0)
                .px(16.0),
        );
    }
    body = body.child(
        row()
            .h(30.0)
            .px(16.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
            .child(
                text("↑ ↓ navigate    ↵ open / run")
                    .font(k.ty.small)
                    .color(k.c.text_muted),
            )
            .child(el().grow(1.0))
            .child(text("esc to close").font(k.ty.small).color(k.c.text_muted)),
    );
    Dialog::new("command-palette", title)
        .open(true)
        .width(640.0)
        .fit()
        .on_close(close)
        .child(body)
        .build(k, &mut overlays);
    rune_kit::root(base, overlays)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_subsequence_and_unicode_search_ranges() {
        assert!(fuzzy("prjr", "Project Journal.md").is_some());
        assert!(fuzzy("xyz", "Project Journal.md").is_none());
        assert_eq!(
            search::insensitive_matches("Žąsis ŽĄSIS", "žąsis", 20),
            vec![0..7, 8..15]
        );
        assert_eq!(search::insensitive_matches("İdea", "i", 20), vec![0..2]);
    }

    #[test]
    fn tag_launcher_filters_lists_tagged_notes_and_opens_a_note() {
        use rune::{Env, Runtime};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.md"), "---\ntags: [work, alpha]\n---\n\nBody\n").unwrap();
        std::fs::write(root.join("b.md"), "#work #work/client\n").unwrap();
        std::fs::write(root.join("c.md"), "plain\n").unwrap();
        let state = State::restore(Some(root.into()), Some("c.md".into()));
        let mut rt = Runtime::new(
            state,
            crate::view,
            (1000.0, 700.0),
            Env {
                system_dark: false,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        rt.frame(0.1);
        for _ in 0..400 {
            if rt.state.index.tags().len() == 3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.frame(0.05);
        }
        assert_eq!(
            rt.state.index.tags(),
            vec![
                ("work".into(), 2),
                ("alpha".into(), 1),
                ("work/client".into(), 1),
            ]
        );
        rt.update(|s, _| open(s, Scope::Tags));
        rt.frame(0.0);
        rt.update(|s, _| {
            s.launcher.query = TextEdit::new("wrk");
            s.launcher.query.focused = true;
            s.launcher.active = 0;
        });
        rt.frame(0.0);
        let rows = results(&rt.state);
        assert_eq!(
            rows.iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            vec!["work", "work/client"]
        );
        rt.update(|s, _| {
            s.launcher.query = TextEdit::new("");
            s.launcher.query.focused = true;
            s.launcher.active = 0;
        });
        rt.frame(0.1);
        rt.update(|s, tx| choose(s, 0, tx));
        rt.frame(0.0);
        assert_eq!(rt.state.launcher.scope, Scope::Tagged);
        assert_eq!(rt.state.launcher.tag, "work");
        assert_eq!(
            results(&rt.state)
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            vec!["a.md", "b.md"]
        );
        rt.update(|s, tx| choose(s, 0, tx));
        rt.frame(0.0);
        assert!(!rt.state.launcher.open);
        assert_eq!(
            rt.state.current.as_deref(),
            Some(std::path::Path::new("a.md"))
        );
        rt.update(|s, _| open_tag(s, "work/client"));
        rt.frame(0.0);
        assert!(rt.state.launcher.open);
        assert_eq!(rt.state.launcher.scope, Scope::Tagged);
        assert_eq!(
            results(&rt.state)
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            vec!["b.md"]
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.0);
        assert!(!rt.state.launcher.open);
    }
}
