use crate::state::State;
use rune::{El, Live, Tx};
use std::path::{Path, PathBuf};

#[derive(Clone)]
struct Visit {
    note: PathBuf,
    offset: f32,
    caret: usize,
}

pub const BACK: &str = "mod+alt+left";
pub const FORWARD: &str = "mod+alt+right";

pub struct Navigation {
    back: Vec<Visit>,
    forward: Vec<Visit>,
    offset: Live<f32>,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
            offset: Live::new(0.0),
        }
    }
}

impl Navigation {
    pub fn can_go(&self, forward: bool) -> bool {
        !self.history(forward).is_empty()
    }

    fn history(&self, forward: bool) -> &[Visit] {
        if forward { &self.forward } else { &self.back }
    }

    fn history_mut(&mut self, forward: bool) -> &mut Vec<Visit> {
        if forward {
            &mut self.forward
        } else {
            &mut self.back
        }
    }

    fn push(&mut self, forward: bool, visit: Visit) {
        let history = self.history_mut(forward);
        if history.len() >= 100 {
            history.remove(0);
        }
        history.push(visit);
    }

    pub fn record(&mut self, note: PathBuf, caret: usize) {
        self.push(
            false,
            Visit {
                note,
                offset: self.offset.get(),
                caret,
            },
        );
        self.forward.clear();
    }

    pub fn reset_offset(&mut self) {
        self.offset = Live::new(0.0);
    }

    pub fn offset(&self) -> f32 {
        self.offset.get()
    }

    pub fn watch_scroll(&self, viewport: El) -> El {
        let offset = self.offset.clone();
        viewport.on_scroll_offset(move |position| {
            offset.set(position.offset[1]);
        })
    }

    pub fn rename(&mut self, source: &Path, destination: &Path) {
        for item in self.back.iter_mut().chain(&mut self.forward) {
            if let Ok(suffix) = item.note.strip_prefix(source) {
                item.note = if suffix.as_os_str().is_empty() {
                    destination.to_path_buf()
                } else {
                    destination.join(suffix)
                };
            }
        }
    }
}

pub fn step(s: &mut State, forward: bool, tx: &mut Tx) {
    let Some(destination) = s.navigation.history(forward).last().cloned() else {
        return;
    };
    let origin = s.current.clone().map(|note| Visit {
        note,
        offset: s.navigation.offset.get(),
        caret: s.edit.focus,
    });
    let result = s.save().and_then(|()| {
        if s.current.as_ref() != Some(&destination.note) {
            s.load_note(&destination.note)?;
        }
        Ok(())
    });
    if result.is_ok() {
        s.navigation.history_mut(forward).pop();
        if let Some(origin) = origin {
            s.navigation.push(!forward, origin);
        }
        crate::live::blur(s);
        let mut caret = destination.caret.min(s.edit.text.len());
        while !s.edit.text.is_char_boundary(caret) {
            caret -= 1;
        }
        s.edit.set_caret(caret);
        tx.scroll_to_y("editor-scroll", destination.offset);
    }
    crate::report(s, result);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn back_and_forward_restore_scroll_and_preserve_history_on_conflict() {
        let root = tempfile::tempdir().unwrap();
        let text = (0..100)
            .map(|i| format!("# Section {i}\n\nText.\n\n"))
            .collect::<String>();
        for name in ["a", "b"] {
            std::fs::write(root.path().join(format!("{name}.md")), &text).unwrap();
        }
        let state = State::restore(Some(root.path().into()), Some("a.md".into()));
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
        rt.update(|_, tx| tx.scroll_to_y("editor-scroll", 620.0));
        rt.frame(0.1);
        assert_eq!(rt.state.navigation.offset.get(), 620.0);

        rt.update(|s, tx| {
            s.open_file("b.md").unwrap();
            tx.scroll_to_y("editor-scroll", 140.0);
        });
        rt.frame(0.2);
        rt.update(|s, tx| step(s, false, tx));
        rt.frame(0.3);
        assert_eq!(rt.state.current.as_deref(), Some(Path::new("a.md")));
        assert_eq!(rt.state.navigation.offset.get(), 620.0);
        rt.update(|s, tx| step(s, true, tx));
        rt.frame(0.4);
        assert_eq!(rt.state.current.as_deref(), Some(Path::new("b.md")));
        assert_eq!(rt.state.navigation.offset.get(), 140.0);

        std::fs::write(root.path().join("b.md"), "external").unwrap();
        rt.update(|s, tx| {
            s.edit.text.push_str("local");
            step(s, false, tx);
        });
        assert!(rt.state.navigation.can_go(false));
        assert_eq!(rt.state.current.as_deref(), Some(Path::new("b.md")));
        assert!(rt.state.edit.text.ends_with("local"));
    }
}
