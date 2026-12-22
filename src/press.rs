use crate::{outline, state::State, tables};
use rune::{InputPress, TextEdit, Tx};
use std::{ops::Range, rc::Rc};

const HEAD: &str = "rendered-note/b0/scroll/#0/th";
const PADDING: f32 = 10.5;

#[derive(Clone, Copy, Default, Hash, PartialEq)]
pub struct Place {
    pub anchor: usize,
    pub focus: usize,
    pub focused: bool,
}

impl Place {
    fn of(edit: &TextEdit) -> Self {
        Self {
            anchor: edit.anchor,
            focus: edit.focus,
            focused: edit.focused,
        }
    }

    pub fn selection(self) -> Option<Range<usize>> {
        self.focused
            .then(|| self.anchor.min(self.focus)..self.anchor.max(self.focus))
    }
}

#[derive(Default)]
pub struct Press {
    held: bool,
    shown: Place,
    pub top: f32,
}

impl Press {
    pub fn show(&mut self, edit: &TextEdit) -> Place {
        if !self.held {
            self.shown = Place::of(edit);
        }
        self.shown
    }
}

pub fn changed(s: &mut State, held: bool, tx: &mut Tx) {
    let press = s.press.get_mut();
    press.held = held;
    let before = press.shown;
    if held || !before.focused || s.edit.anchor != s.edit.focus {
        return;
    }
    let at = before.focus.min(s.edit.text.len());
    let near = s.near(at..at);
    let start = near.start;
    let closes = outline::embeds(&s.edit.text[near])
        .any(|embed| (embed.start + start..=embed.end + start).contains(&before.focus));
    if closes {
        tx.text_line("input", s.edit.focus, |s: &mut State, line, tx| {
            if let Some(line) = line {
                hold(s, line.rect[1] + line.rect[3] / 2.0, tx);
            }
        });
    }
}

fn hold(s: &mut State, y: f32, tx: &mut Tx) {
    tx.scroll_key_center_at("editor-caret", y - s.press.get_mut().top);
}

pub fn started(s: &mut State, press: &InputPress, tx: &mut Tx) -> bool {
    let Some(at) = press.glyph_offset() else {
        return false;
    };
    let near = s.near(at..at);
    let start = near.start;
    let Some(check) = crate::tasks::marker_at(&s.edit.text[near], at - start) else {
        return false;
    };
    crate::tasks::toggle_at(s, start + check, tx);
    true
}

pub fn edit_block(s: &mut State, block: Range<usize>, tx: &mut Tx) {
    edit_at(s, block.start, tx);
    let Some(point) = tx.press_point() else {
        return;
    };
    let (x, y) = (point.window_x, point.window_y);
    let key = format!("embed-{}", block.start);
    let column = Rc::new(std::cell::Cell::new(None));
    let head = column.clone();
    tx.text_at_in(
        format!("{key}/{HEAD}"),
        x,
        y,
        true,
        move |_: &mut State, hit, _| {
            head.set(hit.and_then(|hit| tables::cell_of(hit.path())));
        },
    );
    tx.text_at_in(key, x, y, true, move |s: &mut State, hit, tx| {
        let Some(hit) = hit else {
            return;
        };
        let Some(mut cell) = tables::cell_of(hit.path()) else {
            return;
        };
        let [left, _, width, _] = hit.rect();
        if !(left - PADDING..=left + width + PADDING).contains(&x) {
            cell.column = match column.get() {
                Some(head) => head.column,
                None if x > left => cell.column + 1,
                None => cell.column.saturating_sub(1),
            };
        }
        let source = s.edit.text.get(block.clone()).unwrap_or_default();
        if let Some(caret) = tables::caret(source, cell, hit.offset()) {
            s.edit.set_caret(block.start + caret);
            hold(s, y, tx);
        }
    });
}

pub fn edit_at(s: &mut State, byte: usize, tx: &mut Tx) {
    s.edit.set_caret(byte);
    s.edit.focused = true;
    tx.focus("input", false);
}
