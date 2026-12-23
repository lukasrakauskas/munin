//! Lossless source typography and native Markdown / Mermaid reading view.
use rune::{El, TextStyle, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Markdown, MarkdownStyle, glyphs};

pub fn reading(
    source: &str,
    k: &Kit,
    width: f32,
    note: std::path::PathBuf,
    block: std::ops::Range<usize>,
    images: std::rc::Rc<std::collections::BTreeMap<String, rune::Image>>,
) -> El {
    if block.start == 0 && crate::frontmatter::range(source).is_some() {
        return frontmatter_view(source, k);
    }
    let rendered = blake3::hash(source.as_bytes());
    let style = MarkdownStyle::from_kit(k)
        .body_font(TextStyle::new(15.0, 400.0).lh(25.0))
        .heading_font(1, TextStyle::new(30.0, 650.0).lh(38.0))
        .heading_font(2, TextStyle::new(24.0, 600.0).lh(32.0))
        .heading_font(3, TextStyle::new(20.0, 600.0).lh(28.0))
        .strong_weight(700.0)
        .text_width(width.max(1.0))
        .table_full_width(true)
        .diagram_max_width(width.max(1.0))
        .diagram(k.c.layer_01, k.c.border_focus, k.c.text_accent);
    let code_kit = k.clone();
    Markdown::new(source)
        .images(move |url| images.get(url).cloned())
        .code_frame(move |card, frame| {
            code_frame(card, frame.source, frame.language, frame.index, &code_kit)
        })
        .style(style)
        .scroll_wide(true)
        .on_task_tx(
            move |state: &mut crate::state::State, _, offset, checked, tx| {
                crate::tasks::toggle(state, &note, block.clone(), rendered, offset, checked, tx);
            },
        )
        .selectable(false)
        .on_link_tx(crate::links::follow)
        .build(k)
        .key("rendered-note")
        .w_full()
        .min_w(0.0)
}

fn code_frame(card: El, source: &str, language: Option<&str>, index: usize, k: &Kit) -> El {
    let source = source.to_owned();
    col()
        .w_full()
        .min_w(0.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .px(8.0)
                .py(4.0)
                .gap(8.0)
                .center_y()
                .child(
                    text(language.unwrap_or("Code").to_owned())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                )
                .child(
                    Button::new("Copy")
                        .icon(&glyphs::COPY)
                        .help("Copy code to clipboard")
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(move |_: &mut crate::state::State, tx: &mut rune::Tx| {
                            tx.copy(source.clone())
                        })
                        .build(k)
                        .key(format!("copy-code-{index}")),
                ),
        )
        .child(card)
}

fn frontmatter_view(source: &str, k: &Kit) -> El {
    let properties = crate::frontmatter::properties(source);
    let tags = crate::frontmatter::tags(source);
    let mut tags_shown = false;
    let mut list = col()
        .key("frontmatter-properties")
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .py(2.0);
    for (key, values) in properties {
        let is_tags = key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag");
        let values = if is_tags && !tags_shown {
            tags_shown = true;
            tags.clone()
        } else {
            values
        };
        let mut line = row().w_full().min_w(0.0).gap(10.0).items_start().child(
            text(key)
                .w(96.0)
                .truncate()
                .font(TextStyle::new(13.0, 400.0).lh(20.0))
                .color(k.c.text_muted),
        );
        if is_tags {
            for tag in values {
                let pressed = tag.clone();
                line = line.child(
                    row()
                        .px(7.0)
                        .py(2.0)
                        .radius(6.0)
                        .fill(k.alpha(k.c.text_base, 0.07))
                        .role("button")
                        .label(format!("Find notes tagged {tag}"))
                        .on_press(move |s: &mut crate::state::State| {
                            crate::launcher::open_tag(s, &pressed)
                        })
                        .child(text(tag).font(k.ty.small).color(k.c.text_base)),
                );
            }
        } else if !values.is_empty() {
            line = line.child(
                text(values.join(", "))
                    .font(TextStyle::new(13.0, 400.0).lh(20.0))
                    .color(k.c.text_base)
                    .wrap()
                    .min_w(0.0)
                    .grow(1.0),
            );
        }
        list = list.child(line);
    }
    list
}

#[cfg(test)]
mod tests {
    #[test]
    fn front_matter_tag_chip_opens_tagged_launcher_without_editing() {
        use rune::{Env, Runtime};
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("note.md"),
            "---\ntags: [one, \"#two\"]\n---\n\nBody\n",
        )
        .unwrap();
        let state = crate::state::State::restore(Some(dir.path().into()), Some("note.md".into()));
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
        let button = rt
            .elements()
            .into_iter()
            .find(|e| e.role == "button" && e.label.as_deref() == Some("Find notes tagged one"))
            .expect("tag chip button");
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.label.as_deref() == Some("Find notes tagged two"))
        );
        let x = button.rect[0] + button.rect[2] / 2.0;
        let y = button.rect[1] + button.rect[3] / 2.0;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.frame(0.1);
        assert!(rt.state.launcher.open);
        assert_eq!(rt.state.launcher.scope, crate::launcher::Scope::Tagged);
        assert_eq!(rt.state.launcher.tag, "one");
        assert!(!rt.state.edit.focused);
    }
}
