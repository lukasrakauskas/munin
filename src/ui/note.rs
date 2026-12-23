use super::banners::visible_error;
use super::{GUTTER, LOGO, PANEL, PLUS, RENAME, TRASH, action};
use crate::dialog::{Dialog, start_dialog};
use crate::{choose_folder, key, state::State};
use rune::{El, TextStyle, col, el, icon, row, text};
use rune_kit::{Button, Kit, glyphs};

pub(super) fn header(s: &State, k: &Kit, leading: f32, trailing: f32) -> El {
    let title = s
        .current
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Your writing space".into());
    let mut header = row()
        .key("note-header")
        .window_drag()
        .w_full()
        .h(56.0)
        .pl(if !s.sidebar && leading > 0.0 {
            leading + 12.0
        } else {
            GUTTER
        })
        .pr(GUTTER + trailing)
        .gap(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(
            action(&PANEL, "Toggle sidebar · Ctrl/Cmd+Backslash")
                .on_press(|s: &mut State| s.sidebar = !s.sidebar)
                .build(k)
                .key("toggle-sidebar"),
        )
        .child(
            text(title.clone())
                .key("note-path")
                .font(k.ty.ui_medium)
                .color(k.c.text_muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .help(title),
        );
    if !s.sidebar {
        header = header.child(
            action(&crate::settings::GEAR, "Settings · Ctrl/Cmd+,")
                .on_press(crate::settings::open)
                .build(k)
                .key("open-settings"),
        );
    }
    header = header.child(
        action(&glyphs::SEARCH, "Files and actions · Ctrl/Cmd+K")
            .on_press(|s: &mut State| crate::launcher::open(s, crate::launcher::Scope::All))
            .build(k)
            .key("command-trigger"),
    );
    if s.current.is_some() {
        header = header
            .child(
                action(&RENAME, "Rename note")
                    .on_press(|s: &mut State| start_dialog(s, Dialog::RenameNote))
                    .build(k)
                    .key("rename-note"),
            )
            .child(
                action(&TRASH, "Delete note")
                    .on_press(|s: &mut State| start_dialog(s, Dialog::DeleteNote))
                    .build(k)
                    .key("delete-note"),
            )
            .child(
                action(&glyphs::CLOSE, "Close note · Mod+W")
                    .on_press(|s: &mut State, tx: &mut rune::Tx| {
                        key(
                            s,
                            &rune::KeyEvent {
                                key: rune::Key::Command('w'),
                                mods: rune::Mods {
                                    cmd: true,
                                    ctrl: !cfg!(target_os = "macos"),
                                    logo: cfg!(target_os = "macos"),
                                    ..Default::default()
                                },
                            },
                            tx,
                        );
                    })
                    .build(k)
                    .key("close-note"),
            );
    }
    header
}

pub(super) fn status(s: &State, k: &Kit) -> El {
    let body = crate::frontmatter::range(&s.edit.text)
        .map_or(s.edit.text.as_str(), |range| &s.edit.text[range.end..]);
    let words = body.split_whitespace().count();
    let has_error = visible_error(s).is_some();
    let status = if has_error {
        "Needs attention"
    } else if s.edit.text != s.saved {
        "Unsaved changes"
    } else {
        "Saved"
    };
    row()
        .key("status-bar")
        .h(32.0)
        .px(GUTTER)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
        .child(el().w(5.0).h(5.0).radius(3.0).fill(if has_error {
            k.c.danger.fg
        } else if s.edit.text != s.saved {
            k.c.text_accent
        } else {
            k.c.success.fg
        }))
        .child(
            text(status)
                .key("save-status")
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
        .child(el().grow(1.0))
        .child(
            text(format!(
                "{words} {}",
                if words == 1 { "word" } else { "words" }
            ))
            .key("word-count")
            .font(k.ty.small)
            .color(k.c.text_muted),
        )
        .child(text("·  Markdown").font(k.ty.small).color(k.c.text_muted))
}

pub(super) fn empty(s: &State, k: &Kit) -> El {
    col()
        .key("empty-state")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .center()
        .padding(GUTTER)
        .gap(16.0)
        .child(
            col()
                .w(64.0)
                .h(64.0)
                .radius(18.0)
                .fill(rune::color::hex("#f5f5f8").unwrap())
                .center()
                .child(
                    icon(&LOGO, 64.0)
                        .key("welcome-logo")
                        .role("img")
                        .label("Munin raven"),
                ),
        )
        .child(
            text("Make room for a new idea.")
                .w_full()
                .wrap()
                .align(rune::Align::Center)
                .font(TextStyle::new(24.0, 550.0).lh(32.0))
                .color(k.c.text_base),
        )
        .child(
            text(if s.workspace.is_some() {
                "Choose a note, or start with a blank page."
            } else {
                "A quiet home for your notes. Just Markdown, just yours."
            })
            .w_full()
            .wrap()
            .align(rune::Align::Center)
            .font(k.ty.ui)
            .color(k.c.text_muted),
        )
        .child(if s.workspace.is_some() {
            Button::new("Create a note")
                .icon(&PLUS)
                .on_press(|s: &mut State| start_dialog(s, Dialog::NewNote))
                .build(k)
        } else {
            Button::new("Open a folder")
                .icon(&glyphs::FOLDER_OPEN)
                .on_press(|s: &mut State, tx: &mut rune::Tx| choose_folder(s, tx))
                .build(k)
        })
        .child(
            text(if cfg!(target_os = "macos") {
                "⌘O  Switch notes     ⌘K  Files & actions"
            } else {
                "Ctrl+O  Switch notes     Ctrl+K  Files & actions"
            })
            .w_full()
            .wrap()
            .align(rune::Align::Center)
            .font(k.ty.small)
            .color(k.c.text_muted),
        )
}
