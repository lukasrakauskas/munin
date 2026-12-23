use crate::state::State;
use rune::{TextEdit, Tx};
use std::time::{Duration, Instant};

pub fn focus(s: &mut State) {
    s.edit.focused = s.current.is_some();
}

pub fn blur(s: &mut State) {
    s.edit.focused = false;
}

pub fn toggle(s: &mut State) {
    if s.edit.focused {
        blur(s);
    } else {
        focus(s);
    }
}

pub fn scroll_targets(edit: &TextEdit) -> Vec<rune::TextHighlight> {
    let (start, end) = edit.range();
    let line = edit.line_range(edit.line_of_byte(start));
    let next = edit.text[end..].chars().next().map_or(0, char::len_utf8);
    [
        ("editor-selection", start..end),
        ("editor-line", line),
        ("editor-caret", end..end + next),
    ]
    .into_iter()
    .filter(|(_, range)| !range.is_empty())
    .map(|(key, range)| rune::TextHighlight::new(range, rune::Color::TRANSPARENT).key(key))
    .collect()
}

pub fn changed(s: &mut State, tx: &mut Tx) {
    s.checkpoint();
    s.changed_at = Some(Instant::now());
    tx.wake_after(Duration::from_millis(700));
}

pub fn history(s: &mut State, redo: bool, tx: &mut Tx) {
    if redo {
        s.edit.redo();
    } else {
        s.edit.undo();
    }
    focus(s);
    changed(s, tx);
    tx.scroll_into_view("input");
}
