use super::*;
use rune::{Env, Runtime};
fn runtime(source: &str) -> (tempfile::TempDir, Runtime<State>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("note.md"), source).unwrap();
    let state = State::restore(Some(dir.path().into()), Some("note.md".into()));
    let mut rt = Runtime::new(
        state,
        view,
        (1100.0, 900.0),
        Env {
            system_dark: false,
            scale: 1.0,
        },
    );
    rt.frame(0.0);
    rt.frame(0.1);
    (dir, rt)
}
fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    rt.frame(0.1);
}
fn chord(rt: &mut Runtime<State>, c: char, shift: bool) {
    rt.key(rune::KeyEvent {
        key: rune::Key::Command(c),
        mods: rune::Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            shift,
            ..Default::default()
        },
    });
    rt.frame(0.0);
    rt.frame(0.1);
}
fn press(rt: &mut Runtime<State>, key: rune::Key, shift: bool) {
    rt.key(rune::KeyEvent {
        key,
        mods: rune::Mods {
            shift,
            ..Default::default()
        },
    });
    rt.frame(0.0);
    rt.frame(0.1);
}
fn write(rt: &mut Runtime<State>, text: &str) {
    rt.ime(rune::Ime::Commit(text.into()));
    rt.frame(0.0);
}
fn select(rt: &mut Runtime<State>, anchor: usize, focus: usize) {
    rt.update(|s, tx| {
        s.edit.set_selection(anchor, focus);
        crate::live::focus(s);
        tx.focus("input", false);
    });
    rt.frame(0.0);
    rt.frame(0.1);
}
fn input(rt: &Runtime<State>) -> rune::ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("input"))
        .unwrap()
}
fn has_role(rt: &Runtime<State>, role: &str) -> bool {
    rt.elements().iter().any(|e| e.role == role)
}
fn has_text(rt: &Runtime<State>, text: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| e.text.as_deref() == Some(text))
}
#[test]
fn revealing_markers_never_moves_the_text() {
    for source in [
        "Plain **bold** words after",
        "**Bold** at the start",
        "Some *soft* emphasis here",
        "Old ~~struck~~ words here",
        "Some `inline code` here",
        "# Heading one",
        "### Heading three with **bold**",
        "- **Bold** item text",
        "- [ ] Task with *emphasis* inside",
        "3. Third `item` text",
        "> Quote with **bold** inside",
    ] {
        let source = format!("{source}\nNext line\n");
        let end = source.find('\n').unwrap();
        let marker = source.find(['*', '~', '`', '#']).unwrap_or(0);
        let (_dir, mut rt) = runtime(&source);
        let idle = input(&rt).rect;
        select(&mut rt, end + 1, end + 1);
        let next_line = input(&rt).caret.unwrap();
        select(&mut rt, marker, end + 1);
        assert_eq!(input(&rt).caret.unwrap(), next_line, "{source}");
        assert_eq!(input(&rt).rect, idle, "{source}");
        if source.starts_with('#') || source.ends_with("inside\n") {
            continue;
        }
        select(&mut rt, end, end);
        let settled = input(&rt).caret.unwrap();
        select(&mut rt, marker + 1, end);
        assert_eq!(input(&rt).caret.unwrap(), settled, "{source}");
    }
}
#[test]
fn rendered_blocks_reveal_their_source_when_the_caret_enters() {
    let source = "Top\n\n| A | B |\n|---|---|\n| x | y |\n\nMiddle\n\n---\n\nEnd\n";
    let (_dir, mut rt) = runtime(source);
    assert!(has_role(&rt, "table"));
    let table = source.find('|').unwrap();
    let table_end = source.find("\n\nMiddle").unwrap();
    select(&mut rt, 0, 0);
    press(&mut rt, rune::Key::Down, false);
    press(&mut rt, rune::Key::Down, false);
    assert_eq!(rt.state.edit.focus, table);
    assert!(!has_role(&rt, "table"));
    for _ in 0..3 {
        press(&mut rt, rune::Key::Down, false);
    }
    assert!(has_role(&rt, "table"));
    select(&mut rt, table_end + 1, table_end + 1);
    press(&mut rt, rune::Key::Up, false);
    assert_eq!(rt.state.edit.focus, table_end);
    let rule = source.find("---\n\nEnd").unwrap();
    select(&mut rt, rule - 1, rule - 1);
    let idle = input(&rt).rect[3];
    press(&mut rt, rune::Key::Right, false);
    assert_eq!(rt.state.edit.focus, rule);
    assert!((input(&rt).rect[3] - idle).abs() < 0.5);
    assert_eq!(rt.state.edit.text, source);
}
#[test]
fn pressing_a_rendered_block_edits_its_source() {
    let source =
        "First\n\n| A | B |\n|---|---|\n| x | y |\n\n```mermaid\nflowchart LR\nA-->B\n```\n";
    let (_dir, mut rt) = runtime(source);
    let table = source.find('|').unwrap();
    click(&mut rt, &format!("embed-{table}"));
    assert!(source[rt.state.edit.focus..].starts_with("x | y |"));
    assert!(rt.state.edit.focused);
    let diagram = source.find("```mermaid").unwrap();
    click(&mut rt, &format!("embed-{diagram}"));
    assert_eq!(rt.state.edit.focus, diagram);
    assert!(has_role(&rt, "table"));
    assert!(
        rt.find(&format!("embed-{diagram}")).is_some(),
        "the diagram stays visible while its source is edited"
    );
    assert_eq!(rt.state.edit.text, source);
}
#[test]
fn document_clipboard_and_ime_preserve_source() {
    let (_dir, mut rt) = runtime("First\n\n**Žąsis**\n");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    select(&mut rt, 7, 7);
    rt.ime(rune::Ime::Preedit("漢".into(), Some((3, 3)), Vec::new()));
    rt.frame(0.0);
    assert_eq!(rt.state.edit.text, "First\n\n**Žąsis**\n");
    write(&mut rt, "漢");
    assert_eq!(rt.state.edit.text, "First\n\n漢**Žąsis**\n");
    chord(&mut rt, 'a', false);
    chord(&mut rt, 'c', false);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("First\n\n漢**Žąsis**\n")
    );
    press(&mut rt, rune::Key::Escape, false);
    assert!(!rt.state.edit.focused);
}
#[test]
fn undo_and_redo_keep_the_caret_unicode_and_separators() {
    let (_dir, mut rt) = runtime("First\n\nŽąsis\n");
    select(&mut rt, 1, 1);
    write(&mut rt, "X");
    chord(&mut rt, 'z', false);
    assert_eq!(rt.state.edit.focus, 1);
    select(&mut rt, 5, 5);
    write(&mut rt, " A");
    let end = rt.state.edit.text.len() - 1;
    select(&mut rt, end, end);
    write(&mut rt, " 🐦");
    chord(&mut rt, 'z', false);
    assert_eq!(rt.state.edit.text, "First A\n\nŽąsis\n");
    chord(&mut rt, 'z', false);
    assert_eq!(rt.state.edit.text, "First\n\nŽąsis\n");
    chord(&mut rt, 'z', true);
    assert_eq!(rt.state.edit.text, "First A\n\nŽąsis\n");
}
#[test]
fn enter_and_tab_shape_lists_in_the_editor() {
    let (_dir, mut rt) = runtime("- One\n\nTwo\n");
    select(&mut rt, 5, 5);
    press(&mut rt, rune::Key::Enter, false);
    press(&mut rt, rune::Key::Tab, false);
    write(&mut rt, "Nested");
    assert_eq!(rt.state.edit.text, "- One\n  - Nested\n\nTwo\n");
    press(&mut rt, rune::Key::Tab, true);
    press(&mut rt, rune::Key::Enter, false);
    press(&mut rt, rune::Key::Enter, false);
    assert_eq!(rt.state.edit.text, "- One\n- Nested\n\n\nTwo\n");
    assert!(rt.state.changed_at.is_some());
}
#[test]
fn document_navigation_reaches_the_end() {
    let (_dir, mut rt) = runtime("First\n\nSecond\n");
    select(&mut rt, 0, 0);
    let (key, mods) = if cfg!(target_os = "macos") {
        (
            rune::Key::Down,
            rune::Mods {
                cmd: true,
                logo: true,
                ..Default::default()
            },
        )
    } else {
        (
            rune::Key::End,
            rune::Mods {
                ctrl: true,
                cmd: true,
                ..Default::default()
            },
        )
    };
    rt.key(rune::KeyEvent { key, mods });
    rt.frame(0.0);
    assert!(rt.state.edit.focus >= 7);
}
#[test]
fn forward_delete_at_a_paragraph_end_removes_the_separator() {
    let (_dir, mut rt) = runtime("First\n\nSecond\n");
    select(&mut rt, 5, 5);
    press(&mut rt, rune::Key::Delete, false);
    assert_eq!(rt.state.edit.text, "First\nSecond\n");
    chord(&mut rt, 'z', false);
    assert_eq!(rt.state.edit.text, "First\n\nSecond\n");
}
#[test]
fn edits_preserve_crlf() {
    let (_dir, mut rt) = runtime("Žąsis\r\n\r\n| A |\r\n|---|\r\n| x |\r\n");
    assert!(has_role(&rt, "table"));
    select(&mut rt, 7, 7);
    write(&mut rt, "🐦");
    assert_eq!(
        rt.state.edit.text,
        "Žąsis🐦\r\n\r\n| A |\r\n|---|\r\n| x |\r\n"
    );
}
#[test]
fn front_matter_renders_properties_and_editing_undo_preserves_exact_bytes() {
    for newline in ["\n", "\r\n"] {
        let source =
            "---\ntitle: \"Hello\"\ntags: [one, \"#two\"]\n---\n\nBody\n".replace('\n', newline);
        let (_dir, mut rt) = runtime(&source);
        for label in ["title", "Hello", "one", "two"] {
            assert!(has_text(&rt, label), "missing {label}");
        }
        click(&mut rt, "embed-0");
        assert!(!has_text(&rt, "Hello"));
        let at = source.find("Hello").unwrap();
        select(&mut rt, at, at);
        write(&mut rt, "!");
        assert_eq!(rt.state.edit.text, source.replace("Hello", "!Hello"));
        chord(&mut rt, 'z', false);
        assert_eq!(rt.state.edit.text, source);
    }
}

#[test]
fn links_cover_their_text_below_concealed_content() {
    let (_dir, mut rt) = runtime(
        "---\ntitle: Hello\n---\n\n**Žąsis** and #work/client here\n\n- [ ] task\n- [x] done\n\n[site](https://example.com)\n\n```rust\nlet a = 1;\n```\n",
    );
    let shown = |rt: &rune::Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref().is_some_and(|k| k.starts_with(key)))
            .and_then(|e| e.text)
            .unwrap_or_else(|| panic!("no {key} link"))
    };
    assert_eq!(shown(&rt, "tag:"), "#work/client");
    assert_eq!(shown(&rt, "https:"), "site");
    assert!(shown(&rt, "copy:").contains("Copy"));
    let tasks: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("task:")))
        .filter_map(|e| e.text)
        .collect();
    assert_eq!(tasks.len(), 2);
    assert!(
        tasks
            .iter()
            .all(|t| !t.contains("task") && !t.contains("done")),
        "{tasks:?}"
    );
    click(&mut rt, "tag:work/client");
    assert!(rt.state.launcher.open);
    assert_eq!(rt.state.launcher.tag, "work/client");
    assert!(!rt.state.edit.focused);
}

#[test]
fn rendered_blocks_keep_their_measured_height_when_they_change() {
    let (_dir, mut rt) = runtime("Top\n\n| A |\n| --- |\n| one |\n\nEnd\n");
    let block = |rt: &rune::Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("embed-5"))
            .unwrap()
            .rect[3]
    };
    let (height, field) = (block(&rt), input(&rt).rect[3]);
    assert!(height > 40.0);
    rt.frame(0.1);
    rt.frame(0.1);
    assert_eq!((block(&rt), input(&rt).rect[3]), (height, field));
    rt.update(|s, _| {
        let at = s.edit.text.find("\n\nEnd").unwrap();
        s.edit.text.insert_str(at, "\n| two |\n| three |");
    });
    for _ in 0..3 {
        rt.frame(0.1);
    }
    assert!(block(&rt) > height + 40.0);
    assert!((input(&rt).rect[3] - field - (block(&rt) - height)).abs() < 1.0);
}

fn real_click(rt: &mut Runtime<State>, x: f32, y: f32) {
    rt.pointer_down(x, y);
    for _ in 0..3 {
        rt.frame(0.02);
    }
    rt.pointer_up(x, y);
    for _ in 0..4 {
        rt.frame(0.02);
    }
}

fn caret_y(rt: &Runtime<State>) -> f32 {
    let line = rt.text_line("input", rt.state.edit.focus).unwrap();
    line.rect[1] + line.rect[3] / 2.0
}

#[test]
fn clicking_a_checkbox_toggles_it_and_leaves_the_caret() {
    let source = "Top\n\n- [ ] first\n  - [x] second\n\n> - [ ] quoted\n\nEnd\n";
    let (_dir, mut rt) = runtime(source);
    for (index, key) in ["task:7", "task:21", "task:37"].into_iter().enumerate() {
        for focused in [false, true] {
            rt.update(move |s, _| {
                s.edit.set_caret(1);
                s.edit.focused = focused;
            });
            rt.frame(0.1);
            let checkbox = |rt: &Runtime<State>| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect
            };
            let [x, y, w, h] = checkbox(&rt);
            assert!(w >= 17.0, "{w}");
            for dx in [1.0, w / 2.0, w / 2.0, w / 2.0, w / 2.0, w - 1.0] {
                let before = rt.state.edit.text.clone();
                real_click(&mut rt, x + dx, y + h / 2.0);
                assert_ne!(rt.state.edit.text, before, "{index} {dx}");
                assert_eq!((rt.state.edit.anchor, rt.state.edit.focus), (1, 1));
                assert_eq!(rt.state.edit.focused, focused);
                assert_eq!(checkbox(&rt), [x, y, w, h]);
            }
        }
    }
    assert_eq!(rt.state.edit.text, source);
}

#[test]
fn the_keyboard_edits_a_checkbox_and_a_click_still_toggles_it() {
    let (_dir, mut rt) = runtime("- [ ] first\n");
    let end = 11;
    select(&mut rt, end, end);
    assert!(!input(&rt).text.unwrap().contains("- [ ]"));
    for _ in 0..6 {
        press(&mut rt, rune::Key::Left, false);
    }
    assert!(input(&rt).text.unwrap().contains("- [ ]"));
    let caret = rt.state.edit.focus;
    let (x, y) = rt.find("task:2").unwrap();
    real_click(&mut rt, x, y);
    assert_eq!(rt.state.edit.text, "- [x] first\n");
    assert_eq!(rt.state.edit.focus, caret);
}

#[test]
fn real_clicks_open_links_in_the_text() {
    let (_dir, mut rt) = runtime("Top\n\nSee #work now, #home **later** #last\n");
    for round in 0..12 {
        let tag = ["work", "home", "last"][round % 3];
        rt.update(move |s, _| {
            s.launcher.open = false;
            s.edit.set_caret(round % 5);
            s.edit.focused = round % 2 == 0;
        });
        for _ in 0..1 + round % 4 {
            rt.frame(0.1);
        }
        let (x, y) = rt.find(&format!("tag:{tag}")).unwrap();
        real_click(&mut rt, x, y);
        assert!(rt.state.launcher.open, "{round}");
        assert_eq!(rt.state.launcher.tag, tag, "{round}");
    }
}

#[test]
fn clicking_a_large_table_edits_the_clicked_cell_in_place() {
    let mut source = "Top\n\n| Name | Note | Empty |\n|---|---|---|\n".to_owned();
    for row in 0..90 {
        source.push_str(&format!("| name{row} | some **bold{row}** text | |\n"));
    }
    source.push_str(&"\nText below\n".repeat(40));
    let (_dir, mut rt) = runtime(&source);
    let cell = |rt: &Runtime<State>, text: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(text))
            .unwrap()
            .rect
    };
    for (row, scroll) in [(4, 0.0), (45, 1500.0), (80, 2900.0)] {
        rt.update(move |s, tx| {
            crate::live::blur(s);
            tx.scroll_to_instant("editor-scroll", 0.0, scroll);
        });
        for _ in 0..4 {
            rt.frame(0.1);
        }
        let [x, y, w, h] = cell(&rt, &format!("some bold{row} text"));
        let y = y + h / 2.0;
        assert!((60.0..860.0).contains(&y), "{row} {y}");
        real_click(&mut rt, x + 60.0, y);
        assert!(rt.state.edit.focused);
        let caret = rt.state.edit.focus;
        let line = rt.state.edit.line_range(rt.state.edit.line_of_byte(caret));
        let bold = rt.state.edit.text[line.clone()].find("bold").unwrap() + line.start;
        assert!(rt.state.edit.text[line].contains(&format!("name{row} ")));
        assert!((bold - 2..=bold + 8).contains(&caret));
        let moved = caret_y(&rt) - y;
        assert!(moved.abs() <= 4.0 || scroll == 0.0, "{row} {moved}");

        rt.update(move |s, tx| {
            crate::live::blur(s);
            tx.scroll_to_instant("editor-scroll", 0.0, scroll);
        });
        for _ in 0..4 {
            rt.frame(0.1);
        }
        real_click(&mut rt, x + w + 60.0, y);
        let caret = rt.state.edit.focus;
        let line = rt.state.edit.line_range(rt.state.edit.line_of_byte(caret));
        assert!(rt.state.edit.text[line].contains(&format!("name{row} ")));
        assert!(rt.state.edit.text[..caret].ends_with("text | "), "{row}");
    }
}

#[test]
fn clicking_out_of_a_large_table_keeps_the_clicked_line_in_place() {
    let mut source = "Top\n\n| Name | Note |\n|---|---|\n".to_owned();
    for row in 0..60 {
        source.push_str(&format!("| name{row} | text |\n"));
    }
    source.push('\n');
    for line in 0..60 {
        source.push_str(&format!("Paragraph {line} here\n\n"));
    }
    let (_dir, mut rt) = runtime(&source);
    let row = source.find("name59").unwrap();
    rt.update(move |s, tx| crate::links::reveal(s, row, tx));
    for _ in 0..4 {
        rt.frame(0.1);
    }
    let at = source.find("Paragraph 5 ").unwrap() + 3;
    let line = rt.text_line("input", at).unwrap().rect;
    let y = line[1] + line[3] / 2.0;
    real_click(&mut rt, 330.0, y);
    let caret = rt.state.edit.focus;
    let range = rt.state.edit.line_range(rt.state.edit.line_of_byte(caret));
    assert_eq!(&rt.state.edit.text[range], "Paragraph 5 here");
    assert!((caret_y(&rt) - y).abs() <= 4.0, "{} {y}", caret_y(&rt));
}
