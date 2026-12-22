use crate::{frontmatter, live, search, state::State};
use pulldown_cmark::{Event, Options, Parser};
use rune::Tx;
use std::{ops::Range, path::Path};

pub fn open_markers(source: &str, path: &Path, query: &str, limit: usize) -> Vec<Range<usize>> {
    let query = query.to_lowercase();
    let path_matches = path.to_string_lossy().to_lowercase().contains(&query);
    let offset = frontmatter::range(source).map_or(0, |range| range.end);
    Parser::new_ext(
        &source[offset..],
        Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES,
    )
    .into_offset_iter()
    .filter_map(|(event, range)| {
        matches!(event, Event::TaskListMarker(false))
            .then_some(range.start + offset..range.end + offset)
    })
    .filter(|range| {
        path_matches
            || search::snippet(source, range)
                .to_lowercase()
                .contains(&query)
    })
    .take(limit)
    .collect()
}

pub fn toggle(
    s: &mut State,
    note: &Path,
    block: Range<usize>,
    rendered: blake3::Hash,
    offset: usize,
    checked: bool,
    tx: &mut Tx,
) {
    if s.current.as_deref() != Some(note)
        || !s
            .edit
            .text
            .get(block.clone())
            .is_some_and(|text| blake3::hash(text.as_bytes()) == rendered)
    {
        s.error = Some("This note changed. Use the updated checkbox to try again.".into());
        return;
    }
    let start = block.start + offset;
    let marker = s.edit.text.get(start..start + 3);
    let expected = if checked {
        marker == Some("[ ]")
    } else {
        matches!(marker, Some("[x]" | "[X]"))
    };
    if !expected {
        s.error = Some("The Markdown task marker could not be updated.".into());
        return;
    }
    live::blur(s);
    let (anchor, caret) = (s.edit.anchor, s.edit.focus);
    s.edit.undo_group(|doc| {
        doc.set_selection(start + 1, start + 2);
        doc.insert(if checked { "x" } else { " " });
        doc.set_selection(anchor, caret);
    });
    s.error = None;
    live::changed(s, tx);
}

pub fn marker_at(source: &str, byte: usize) -> Option<usize> {
    Parser::new_ext(source, crate::decor::options())
        .into_offset_iter()
        .find(|(event, range)| matches!(event, Event::TaskListMarker(_)) && range.contains(&byte))
        .map(|(_, range)| range.start)
}

pub fn toggle_at(s: &mut State, start: usize, tx: &mut Tx) {
    let mark = match s.edit.text.get(start..start + 3) {
        Some("[ ]") => "x",
        Some("[x]" | "[X]") => " ",
        _ => {
            s.error = Some("The Markdown task marker could not be updated.".into());
            return;
        }
    };
    let (anchor, caret) = (s.edit.anchor, s.edit.focus);
    s.edit.undo_group(|doc| {
        doc.set_selection(start + 1, start + 2);
        doc.insert(mark);
        doc.set_selection(anchor, caret);
    });
    s.error = None;
    live::changed(s, tx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn rendered_task_updates_only_its_marker_and_is_undoable() {
        let root = tempfile::tempdir().unwrap();
        let original = "- [ ] first 🐦\r\n  - [ ] second\r\n";
        std::fs::write(root.path().join("note.md"), original).unwrap();
        let state = State::restore(Some(root.path().into()), Some("note.md".into()));
        let mut rt = Runtime::new(
            state,
            crate::view,
            (1000.0, 700.0),
            Env {
                scale: 1.0,
                system_dark: false,
            },
        );
        rt.frame(0.0);
        let checkbox = rt
            .elements()
            .into_iter()
            .rfind(|element| element.role == "checkbox")
            .unwrap();
        let [x, y, w, h] = checkbox.rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.1);
        assert_eq!(rt.state.edit.text, "- [ ] first 🐦\r\n  - [x] second\r\n");
        assert!(!rt.state.edit.focused);
        rt.update(|s, tx| live::history(s, false, tx));
        assert_eq!(rt.state.edit.text, original);
    }

    #[test]
    fn jumping_to_a_task_in_a_tall_block_reveals_its_exact_line() {
        let root = tempfile::tempdir().unwrap();
        let source = (0..90)
            .map(|i| format!("- [ ] Task {i}\n"))
            .collect::<String>();
        std::fs::write(root.path().join("note.md"), &source).unwrap();
        let state = State::restore(Some(root.path().into()), Some("note.md".into()));
        let mut rt = Runtime::new(
            state,
            crate::view,
            (1000.0, 700.0),
            Env {
                scale: 1.0,
                system_dark: false,
            },
        );
        rt.frame(0.0);
        let start = source.rfind("[ ]").unwrap();
        rt.update(|s, tx| {
            crate::launcher::choose_target(
                s,
                crate::launcher::Target::WorkspaceMatch(search::Hit {
                    path: "note.md".into(),
                    snippet: "Task 89".into(),
                    range: start..start + 3,
                    fingerprint: blake3::hash(source.as_bytes()),
                }),
                tx,
            );
        });
        rt.frame(0.1);
        let (_, y) = rt.find("editor-selection").unwrap();
        assert!((56.0..660.0).contains(&y), "task line rendered at y={y}");
        assert_eq!(rt.state.edit.range(), (start, start + 3));
    }

    #[test]
    fn task_scan_ignores_front_matter() {
        let source =
            "---\ntags:\n  - [ ] not a task\nother: '- [ ] also not'\n---\n\n- [ ] real task\n";
        let ranges = open_markers(source, Path::new("folder/note.md"), "", 20);
        let start = source.rfind("[ ]").unwrap();
        assert_eq!(ranges, vec![start..start + 3]);
    }
    #[test]
    fn task_scan_uses_exact_marker_offsets_and_ignores_code_and_completed_items() {
        let source =
            "🐦\r\n\r\n> - [ ] quoted\r\n\r\n- [x] complete\r\n\r\n```md\r\n- [ ] code\r\n```\r\n";
        let ranges = open_markers(source, Path::new("folder/note.md"), "", 20);
        assert_eq!(
            ranges,
            vec![source.find("[ ]").unwrap()..source.find("[ ]").unwrap() + 3]
        );
        assert!(open_markers(source, Path::new("folder/note.md"), "complete", 20).is_empty());
        assert_eq!(
            open_markers(source, Path::new("folder/note.md"), "folder", 20),
            ranges
        );
    }
}
