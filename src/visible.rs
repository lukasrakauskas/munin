use crate::{decor::LINE, outline::Outline, state::State};
use rune::{ScrollPos, TextEdit, Tx};
use std::{
    ops::Range,
    time::{Duration, Instant},
};

const SMALL: usize = 8 * 1024;
const SETTLE: Duration = Duration::from_millis(150);
const MARGIN: f32 = 2.0;
const SHORT_FOLD: f32 = 400.0;
const RUN: usize = 2 * 1024;

pub struct Part {
    pub range: Range<usize>,
    pub lines: usize,
    pub fold: Option<f32>,
}

#[derive(Default)]
pub struct Visible {
    pub outline: Outline,
    pub images_ready: bool,
    pub revision: u64,
    width: f32,
    offset: f32,
    height: f32,
    anchor: f32,
    due: Option<Instant>,
}

struct Measured {
    run: Range<usize>,
    bytes: Range<usize>,
    skipped: f32,
    top: Option<f32>,
}

impl Visible {
    pub fn sync(&mut self, text: &str, width: f32) {
        self.outline.sync(text);
        if self.width != width {
            self.width = width;
            self.outline.forget_heights();
        }
    }

    fn shown(&self, edit: &TextEdit) -> Vec<bool> {
        let blocks = self.outline.blocks();
        if edit.text.len() < SMALL || self.height <= 0.0 {
            return vec![true; blocks.len()];
        }
        let mut tops = Vec::with_capacity(blocks.len() + 1);
        let mut starts = Vec::with_capacity(blocks.len() + 1);
        let (mut top, mut start) = (0.0, 0);
        for block in blocks {
            tops.push(top);
            starts.push(start);
            top += block.height.unwrap_or(block.lines as f32 * LINE);
            start += block.len;
        }
        tops.push(top);
        let near = |from: f32, to: f32| {
            let first = tops.partition_point(|top| *top < from).saturating_sub(1);
            let last = tops.partition_point(|top| *top <= to);
            first..last.min(blocks.len())
        };
        let mut shown: Vec<bool> = blocks.iter().map(|block| block.height.is_none()).collect();
        let reach = self.height * MARGIN;
        shown[near(self.anchor - reach, self.anchor + self.height + reach)].fill(true);
        for caret in edit.carets() {
            for byte in [caret.anchor, caret.focus] {
                let index = starts.partition_point(|start| *start <= byte) - 1;
                shown[near(tops[index] - self.height, tops[index + 1] + self.height)].fill(true);
            }
        }
        shown[0] = true;
        shown[blocks.len() - 1] = true;
        for index in (1..blocks.len()).rev() {
            shown[index - 1] |= shown[index] && blocks[index].joined;
        }
        for index in 1..blocks.len() {
            shown[index] |= shown[index - 1] && blocks[index].joined;
        }
        let mut index = 0;
        while index < blocks.len() {
            let first = index;
            while index < blocks.len() && !shown[index] {
                index += 1;
            }
            if tops[index] - tops[first] < SHORT_FOLD {
                shown[first..index].fill(true);
            }
            index = index.max(first + 1);
        }
        shown
    }

    pub fn parts(&self, edit: &TextEdit) -> Vec<Part> {
        let mut parts: Vec<Part> = Vec::new();
        let mut start = 0;
        for (block, shown) in self.outline.blocks().iter().zip(self.shown(edit)) {
            let end = start + block.len;
            let height = block.height.unwrap_or_default();
            match parts.last_mut() {
                Some(part) if part.fold.is_none() == shown => {
                    part.range.end = end;
                    part.lines += block.lines;
                    part.fold = part.fold.map(|fold| fold + height);
                }
                _ => parts.push(Part {
                    range: start..end,
                    lines: block.lines,
                    fold: (!shown).then_some(height),
                }),
            }
            start = end;
        }
        parts
    }

    fn unmeasured(&self) -> bool {
        self.outline
            .blocks()
            .iter()
            .filter(|block| block.height.is_none())
            .count()
            > 64
    }

    fn rows(&self, edit: &TextEdit) -> Vec<Measured> {
        let mut rows: Vec<Measured> = Vec::new();
        let (mut start, mut skipped, mut folded) = (0, 0.0, false);
        let blocks = self.outline.blocks();
        for (index, (block, shown)) in blocks.iter().zip(self.shown(edit)).enumerate() {
            let end = start + block.len;
            match rows.last_mut() {
                _ if !shown => skipped += block.height.unwrap_or_default(),
                Some(row)
                    if !folded
                        && index + 1 < blocks.len()
                        && (block.joined || row.bytes.len() < RUN) =>
                {
                    row.run.end = index + 1;
                    row.bytes.end = end;
                }
                _ => {
                    rows.push(Measured {
                        run: index..index + 1,
                        bytes: start..end,
                        skipped,
                        top: None,
                    });
                    skipped = 0.0;
                }
            }
            folded = !shown;
            start = end;
        }
        rows
    }

    fn apply(&mut self, edit: &TextEdit, rows: &[Measured]) {
        let carets = edit.carets();
        for pair in rows.windows(2) {
            let (Some(top), Some(next)) = (pair[0].top, pair[1].top) else {
                continue;
            };
            let Range { start, end } = pair[0].bytes;
            let editing = edit.focused
                && carets.iter().any(|caret| {
                    let (from, to) = caret.range();
                    from <= end && to >= start
                });
            let blocks = &self.outline.blocks()[pair[0].run.clone()];
            let ready = self.images_ready || blocks.iter().all(|block| !block.images);
            let measured = next - top - pair[1].skipped;
            let known: Option<f32> = blocks.iter().map(|block| block.height).sum();
            let height = known
                .filter(|known| (known - measured).abs() <= 1.0)
                .unwrap_or(measured);
            self.outline
                .set_height(pair[0].run.clone(), (ready && !editing).then_some(height));
        }
        self.anchor = self.offset;
        self.revision += 1;
    }
}

pub fn schedule(s: &mut State, tx: &mut Tx) {
    let visible = s.visible.get_mut();
    if s.edit.text.len() >= SMALL && visible.unmeasured() {
        visible.due = Some(Instant::now() + SETTLE);
        tx.wake_after(SETTLE);
    }
}

pub fn poll(s: &mut State, tx: &mut Tx) {
    let Some(due) = s.visible.get_mut().due else {
        return;
    };
    let left = due.saturating_duration_since(Instant::now());
    if left.is_zero() {
        measure(s, tx);
    } else {
        tx.wake_after(left);
    }
}

pub fn measure(s: &mut State, tx: &mut Tx) {
    let visible = s.visible.get_mut();
    visible.due = None;
    if s.edit.text.len() < SMALL || s.edit.is_composing() {
        return;
    }
    let rows = visible.rows(&s.edit);
    let revision = visible.outline.revision;
    let count = rows.len();
    let bytes: Vec<usize> = rows.iter().map(|row| row.bytes.start).collect();
    let rows = std::rc::Rc::new(std::cell::RefCell::new(rows));
    for (index, byte) in bytes.into_iter().enumerate() {
        let rows = rows.clone();
        tx.text_line("input", byte, move |s: &mut State, line, tx| {
            rows.borrow_mut()[index].top = line.map(|line| line.rect[1]);
            let visible = s.visible.get_mut();
            if index + 1 == count && visible.outline.revision == revision {
                visible.apply(&s.edit, &rows.borrow());
            } else {
                tx.live_only();
            }
        });
    }
}

pub fn scrolled(s: &mut State, position: ScrollPos, tx: &mut Tx) {
    let visible = s.visible.get_mut();
    visible.offset = position.offset[1];
    let resized = visible.height != position.viewport[1];
    visible.height = position.viewport[1];
    if visible.unmeasured() {
        visible.anchor = visible.offset;
        schedule(s, tx);
    } else if resized || (visible.offset - visible.anchor).abs() > visible.height {
        measure(s, tx);
    }
    tx.live_only();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime};

    const FRAME: f64 = 1.0 / 120.0;

    fn note() -> String {
        (0..90)
            .map(|i| {
                format!(
                    "## Section {i}\n\nSome **bold** text with a [link](https://example.com/{i}) and `code`. Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor.\n\n- item **{i}**\n- [ ] task {i}\n\n> quote {i}\n\n| a | b |\n|---|---|\n| {i} | 2 |\n\n```rust\nfn main() {{}}\n```\n\n"
                )
            })
            .collect()
    }

    fn open() -> (tempfile::TempDir, Runtime<State>) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.md"), note()).unwrap();
        let mut state = State::restore(Some(dir.path().into()), Some("note.md".into()));
        state.edit.focused = true;
        state.edit.set_caret(3);
        let env = Env {
            system_dark: false,
            scale: 2.0,
        };
        let mut runtime = Runtime::new(state, crate::view, (1000.0, 700.0), env);
        settle(&mut runtime);
        (dir, runtime)
    }

    fn settle(runtime: &mut Runtime<State>) {
        for _ in 0..40 {
            runtime.frame(FRAME);
        }
    }

    fn fold(runtime: &mut Runtime<State>) {
        runtime.update(measure);
        settle(runtime);
    }

    fn unfold(runtime: &mut Runtime<State>) {
        runtime.update(|s, _| {
            let visible = s.visible.get_mut();
            visible.outline.forget_heights();
            visible.revision += 1;
        });
        settle(runtime);
    }

    fn folds(runtime: &Runtime<State>) -> usize {
        let parts = runtime.state.visible.borrow().parts(&runtime.state.edit);
        parts.iter().filter(|part| part.fold.is_some()).count()
    }

    fn height(runtime: &Runtime<State>) -> f32 {
        runtime.presented("input").unwrap().0[3]
    }

    fn line(runtime: &Runtime<State>, text: &str) -> f32 {
        let at = runtime.state.edit.text.find(text).unwrap();
        runtime.text_line("input", at).unwrap().rect[1]
    }

    #[test]
    fn folding_text_outside_the_view_moves_nothing() {
        let (_dir, mut runtime) = open();
        assert_eq!(folds(&runtime), 0);
        let whole = height(&runtime);
        fold(&mut runtime);
        assert_eq!(folds(&runtime), 1);
        assert!((height(&runtime) - whole).abs() <= 1.0);
        for section in [30, 31, 60, 89, 0] {
            let y = 32.0 + whole * section as f32 / 91.0;
            runtime.update(move |_, tx| tx.scroll_to_instant("editor-scroll", 0.0, y));
            settle(&mut runtime);
            assert!((1..=2).contains(&folds(&runtime)));
            assert!((height(&runtime) - whole).abs() <= 1.0);
            let heading = format!("Section {section}\n");
            let folded = line(&runtime, &heading);
            unfold(&mut runtime);
            assert!((line(&runtime, &heading) - folded).abs() <= 1.0);
            fold(&mut runtime);
        }
    }

    #[test]
    fn typing_and_moving_far_away_keep_the_caret_in_view() {
        let (_dir, mut runtime) = open();
        fold(&mut runtime);
        let mac = cfg!(target_os = "macos");
        runtime.key(KeyEvent {
            key: if mac { Key::Down } else { Key::End },
            mods: Mods {
                cmd: true,
                ctrl: !mac,
                logo: mac,
                ..Default::default()
            },
        });
        settle(&mut runtime);
        let end = runtime.state.edit.text.len();
        assert_eq!(runtime.state.edit.focus, end);
        runtime.ime(Ime::Commit("last words".into()));
        settle(&mut runtime);
        assert!(runtime.state.edit.text.ends_with("last words"));
        let caret = line(&runtime, "last words");
        assert!((56.0..700.0).contains(&caret), "{caret}");
        runtime.update(|s, tx| {
            let at = s.edit.text.find("Section 50").unwrap();
            crate::links::reveal(s, at, tx);
        });
        settle(&mut runtime);
        let caret = line(&runtime, "Section 50");
        assert!((56.0..700.0).contains(&caret), "{caret}");
        for _ in 0..60 {
            runtime.key(KeyEvent {
                key: Key::Up,
                mods: Default::default(),
            });
            runtime.frame(FRAME);
        }
        runtime.ime(Ime::Commit("here".into()));
        settle(&mut runtime);
        let caret = line(&runtime, "here");
        assert!((56.0..700.0).contains(&caret), "{caret}");
        fold(&mut runtime);
        let folded = height(&runtime);
        unfold(&mut runtime);
        assert!((height(&runtime) - folded).abs() <= 1.0);
    }

    #[test]
    fn selecting_and_undoing_use_the_whole_note() {
        let (_dir, mut runtime) = open();
        fold(&mut runtime);
        let original = runtime.state.edit.text.clone();
        runtime.update(|s, _| {
            let end = s.edit.text.len();
            s.edit.set_selection(0, end);
        });
        settle(&mut runtime);
        assert_eq!(runtime.state.edit.selected(), original);
        runtime.ime(Ime::Commit("gone".into()));
        settle(&mut runtime);
        assert_eq!(runtime.state.edit.text, "gone");
        runtime.update(|s, tx| crate::live::history(s, false, tx));
        settle(&mut runtime);
        assert_eq!(runtime.state.edit.text, original);
    }

    #[test]
    fn edits_anywhere_keep_folded_heights_right() {
        let (_dir, mut runtime) = open();
        fold(&mut runtime);
        let mut random = crate::outline::tests::Random(0x0f0f_1234_5678_9abd);
        for round in 0..8 {
            for _ in 0..6 {
                let at = random.below(runtime.state.edit.text.len());
                let count = random.below(4);
                let piece = random.text(count);
                let length = random.below(40);
                runtime.update(move |s, tx| {
                    let start = s.edit.text.floor_char_boundary(at);
                    let end = (start + length).min(s.edit.text.len());
                    let end = s.edit.text.floor_char_boundary(end);
                    s.edit.set_selection(start, end);
                    s.edit.insert(&piece);
                    crate::live::changed(s, tx);
                });
                for _ in 0..3 {
                    runtime.frame(FRAME);
                }
            }
            settle(&mut runtime);
            fold(&mut runtime);
            assert!(folds(&runtime) > 0);
            let folded = height(&runtime);
            unfold(&mut runtime);
            let whole = height(&runtime);
            assert!((whole - folded).abs() <= 2.0, "{round}: {folded} {whole}");
            fold(&mut runtime);
        }
    }

    #[test]
    fn a_large_jump_unfolds_the_text_it_reaches() {
        let (_dir, mut runtime) = open();
        fold(&mut runtime);
        runtime.wheel(600.0, 400.0, -20_000.0);
        runtime.frame(FRAME);
        runtime.frame(FRAME);
        let visible = runtime.state.visible.borrow();
        assert_eq!(visible.offset, 20_000.0);
        let mut top = 0.0;
        for (block, shown) in visible
            .outline
            .blocks()
            .iter()
            .zip(visible.shown(&runtime.state.edit))
        {
            let bottom = top + block.height.unwrap_or(block.lines as f32 * LINE);
            assert!(shown || bottom < visible.offset || top > visible.offset + visible.height);
            top = bottom;
        }
    }
}
