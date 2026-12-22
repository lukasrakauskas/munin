//! Workspace chrome and the full-pane writing surface. Editing and persistence stay in State.
use super::{choose_folder, key, remember, report, start_dialog, state::State, submit};
use rune::{Cx, El, Icon, ScrollSpec, TextStyle, col, el, icon, row, text, text_input};
use rune_kit::{
    Button, ButtonVariant, ControlSize, FileNode, IconButton, IconButtonVariant, Kit, TextInput,
    Tree, TreeStyle, glyphs,
};

const GUTTER: f32 = 28.0;
static LOGO: Icon = Icon {
    name: "munin-raven",
    view: 1254.0,
    body: include_str!("../assets/munin-logo.svg"),
};
static PANEL: Icon = Icon {
    name: "munin-panel",
    view: 24.0,
    body: r#"<rect x="3" y="4" width="18" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M9 4v16" stroke="currentColor" stroke-width="1.5"/>"#,
};
static PLUS: Icon = Icon {
    name: "munin-plus",
    view: 24.0,
    body: r#"<path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};
static RENAME: Icon = Icon {
    name: "munin-rename",
    view: 24.0,
    body: r#"<path d="m15 4 5 5-11 11H4v-5L15 4Zm-2 2 5 5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#,
};
static TRASH: Icon = Icon {
    name: "munin-trash",
    view: 24.0,
    body: r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn action(glyph: &'static Icon, label: &str) -> IconButton {
    IconButton::new(glyph)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Large)
        .help(label)
}

fn label(n: &FileNode<()>) -> &str {
    &n.name
}

fn pinned(s: &State, k: &Kit) -> El {
    let mut list = col().gap(2.0);
    for (index, path) in s.pins.iter().enumerate() {
        let open_path = path.clone();
        let caption = super::state::path_id(path);
        let unpin_path = path.clone();
        list = list.child(
            row()
                .gap(4.0)
                .center_y()
                .child(
                    Button::new(caption.clone())
                        .label_with(move |font, color| {
                            text(caption).font(font).color(color).min_w(0.0).truncate()
                        })
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(move |s: &mut State| {
                            let result = s.open_file(&open_path);
                            report(s, result);
                        })
                        .build(k)
                        .key(format!("pinned-note-{index}"))
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    IconButton::new(&TRASH)
                        .variant(IconButtonVariant::GhostMuted)
                        .help(format!("Unpin {}", path.display()))
                        .on_press(move |s: &mut State| crate::pins::toggle(s, &unpin_path))
                        .build(k)
                        .key(format!("unpin-note-{index}")),
                ),
        );
    }
    col()
        .px(12.0)
        .mt(12.0)
        .gap(4.0)
        .child(
            text("Pinned")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .ml(6.0),
        )
        .child(
            col()
                .max_h(144.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

fn sidebar(s: &State, k: &Kit, controls_height: f32) -> El {
    let workspace = s
        .workspace
        .as_deref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Your workspace".into());
    let mut side = col()
        .key("sidebar")
        .on_secondary_press(|s: &mut State, point, _| super::context::open(s, point, None))
        .w(248.0)
        .h_full()
        .min_h(0.0)
        .fill(k.c.layer_01)
        .border_sides([0.0, 1.0, 0.0, 0.0], k.c.border_muted)
        .child(
            el().key("sidebar-titlebar")
                .w_full()
                .h(controls_height)
                .window_drag(),
        )
        .child(
            row()
                .h(72.0)
                .px(20.0)
                .gap(10.0)
                .center_y()
                .child(
                    col()
                        .w(32.0)
                        .h(32.0)
                        .radius(9.0)
                        .fill(rune::color::hex("#f5f5f8").unwrap())
                        .center()
                        .child(
                            icon(&LOGO, 32.0)
                                .key("sidebar-logo")
                                .role("img")
                                .label("Munin raven"),
                        ),
                )
                .child(
                    col()
                        .gap(2.0)
                        .child(
                            text("Munin")
                                .font(TextStyle::new(15.0, 600.0))
                                .color(k.c.text_base),
                        )
                        .child(
                            text("A place for your thoughts")
                                .font(k.ty.small)
                                .color(k.c.text_muted),
                        ),
                ),
        )
        .child(
            row()
                .px(16.0)
                .gap(8.0)
                .center_y()
                .child(icon(&glyphs::FOLDER_OPEN, 16.0).color(k.c.icon_muted))
                .child(
                    text(workspace)
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    action(&glyphs::FOLDER, "Open workspace folder")
                        .on_press_tx(|s: &mut State, tx| choose_folder(s, tx))
                        .build(k)
                        .key("open-workspace"),
                ),
        );
    if s.workspace.is_some() {
        let mut tree_style = TreeStyle::from_kit(k)
            .radius(6.0)
            .gap(7.0)
            .fade_long_labels(16.0);
        tree_style.row_height = 30.0;
        side = side.child(
            Button::new("Find a note…")
                .icon(&glyphs::SEARCH)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut State| super::launcher::open(s, super::launcher::Scope::Files))
                .build(k)
                .key("quick-open")
                .mx(12.0)
                .mt(12.0)
                .w(224.0)
                .help("Quick switcher · Ctrl/Cmd+O"),
        );
        if !s.pins.is_empty() {
            side = side.child(pinned(s, k));
        }
        side = side
            .child(
                row()
                    .px(18.0)
                    .mt(20.0)
                    .mb(6.0)
                    .center_y()
                    .child(
                        text("NOTES")
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .grow(1.0),
                    )
                    .child(
                        action(&PLUS, "New note · Mod+N")
                            .on_press(|s: &mut State| start_dialog(s, "New note"))
                            .build(k)
                            .key("new-note"),
                    )
                    .child(
                        action(&glyphs::FOLDER, "New folder")
                            .on_press(|s: &mut State| start_dialog(s, "New folder"))
                            .build(k)
                            .key("new-folder"),
                    ),
            )
            .child(
                col().px(10.0).grow(1.0).min_h(0.0).child(
                    Tree::new(|s: &State| &s.files, |s: &mut State| &mut s.files, label)
                        .name("Workspace files")
                        .row(super::context::tree_item)
                        .style(tree_style)
                        .on_select(|s: &mut State, id, _| {
                            if s.files.get(id).is_some_and(|n| !n.dir) {
                                let r = s.open_file(id);
                                if r.is_err()
                                    && let Some(path) = &s.current
                                {
                                    s.files.select(&super::state::path_id(path));
                                }
                                report(s, r);
                            }
                        })
                        .build(s, k)
                        .grow(1.0)
                        .min_h(0.0),
                ),
            );
    } else {
        side = side.child(
            col()
                .px(20.0)
                .py(24.0)
                .gap(10.0)
                .grow(1.0)
                .child(
                    text("Your notes, on your device.")
                        .w_full()
                        .wrap()
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base),
                )
                .child(
                    text("Open a folder to bring your Markdown files together.")
                        .w_full()
                        .wrap()
                        .font(k.ty.ui)
                        .color(k.c.text_muted),
                ),
        );
    }
    side.child(
        col()
            .px(16.0)
            .py(14.0)
            .gap(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
            .child(
                Button::new(format!("Appearance: {}", crate::theme::get(s.theme).name))
                    .variant(ButtonVariant::GhostMuted)
                    .on_press(|s: &mut State| {
                        s.theme = crate::theme::next(s.theme);
                        remember(s);
                    })
                    .build(k)
                    .key("theme-toggle"),
            )
            .child(
                Button::new("Settings & device sync")
                    .variant(ButtonVariant::GhostMuted)
                    .on_press(super::settings::open)
                    .build(k)
                    .key("open-settings"),
            )
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(icon(&glyphs::LOCK, 12.0).color(k.c.icon_muted))
                    .child(
                        text("Local files. No cloud required.")
                            .font(k.ty.small)
                            .color(k.c.text_muted),
                    ),
            ),
    )
}

fn header(s: &State, k: &Kit, leading: f32, trailing: f32) -> El {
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
            action(&super::settings::GEAR, "Settings · Ctrl/Cmd+,")
                .on_press(super::settings::open)
                .build(k)
                .key("open-settings"),
        );
    }
    header = header.child(
        action(&glyphs::SEARCH, "Files and actions · Ctrl/Cmd+K")
            .on_press(|s: &mut State| super::launcher::open(s, super::launcher::Scope::All))
            .build(k)
            .key("command-trigger"),
    );
    if s.current.is_some() {
        header = header
            .child(
                action(&RENAME, "Rename note")
                    .on_press(|s: &mut State| start_dialog(s, "Rename note"))
                    .build(k)
                    .key("rename-note"),
            )
            .child(
                action(&TRASH, "Delete note")
                    .on_press(|s: &mut State| start_dialog(s, "Delete note"))
                    .build(k)
                    .key("delete-note"),
            )
            .child(
                action(&glyphs::CLOSE, "Close note · Mod+W")
                    .on_press_tx(|s: &mut State, tx| {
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

pub(super) fn editor(s: &State, k: &Kit) -> El {
    // One bounded viewport, with gutters INSIDE its content. No auto-growing form shell:
    // both the painted surface and scroll hit area fill the available pane.
    let viewport = col()
        .key("editor-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(k.c.page)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(24.0)
        .on_press_tx(|s: &mut State, tx| {
            if s.dialog.is_none() {
                s.live.full = true;
                tx.focus("input", false);
            }
        })
        .role("group")
        .label("Writing area")
        .child(
            col().w_full().px(GUTTER).py(24.0).child(
                text_input(&s.edit, TextStyle::new(15.0, 400.0).lh(24.0))
                    .key("input")
                    .label("Markdown note")
                    .w_full()
                    .min_w(0.0)
                    .min_h(24.0)
                    .color(k.c.text_base)
                    .caret(k.c.text_accent, k.selection())
                    .placeholder("Let your thoughts take shape…", k.c.text_muted)
                    .wrap_anywhere()
                    .decorations(super::markdown::source_spans(&s.edit.text, k))
                    .text_highlights(super::live::selection_target(&s.edit))
                    .on_edit(|s: &mut State| &mut s.edit)
                    .on_input_paste(crate::attachments::paste)
                    .on_input_key(|s: &mut State, ev, tx| {
                        if ev.key == rune::Key::Escape && s.dialog.is_none() {
                            super::live::blur(s);
                            return true;
                        }
                        if ev.key == rune::Key::Enter && ev.mods == rune::Mods::default() {
                            s.edit.key(
                                &rune::KeyEvent {
                                    key: rune::Key::Enter,
                                    mods: rune::Mods {
                                        shift: true,
                                        ..Default::default()
                                    },
                                },
                                None,
                            );
                            super::live::changed(s, tx);
                            true
                        } else {
                            false
                        }
                    })
                    .on_input_change(super::live::changed),
            ),
        );
    s.navigation.watch_scroll(viewport)
}

fn visible_error(s: &State) -> Option<&String> {
    s.error.as_ref().or_else(|| {
        if s.edit.text != s.saved {
            s.sync.file_error.as_ref()
        } else {
            None
        }
    })
}

fn status(s: &State, k: &Kit) -> El {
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

fn empty(s: &State, k: &Kit) -> El {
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
                .on_press(|s: &mut State| start_dialog(s, "New note"))
                .build(k)
        } else {
            Button::new("Open a folder")
                .icon(&glyphs::FOLDER_OPEN)
                .on_press_tx(|s: &mut State, tx| choose_folder(s, tx))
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

fn bytes_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} bytes")
    }
}

fn dialog(s: &State, mode: &str, k: &Kit) -> El {
    let mut d = col()
        .key("note-dialog")
        .w_full()
        .gap(12.0)
        .px(GUTTER)
        .py(20.0)
        .max_h(320.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .fill(k.c.layer_01)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(text(mode).font(k.ty.body_medium).color(k.c.text_base));
    if mode == "Clean unused attachments" {
        let cleanup = s.cleanup.as_ref();
        let count = cleanup.map_or(0, |c| c.files.len());
        let bytes = cleanup.map_or(0, |c| c.bytes);
        if count == 0 {
            d = d.child(
                text("There are no unused image attachments in this workspace.")
                    .w_full()
                    .wrap()
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            );
        } else {
            d = d.child(
                text(format!(
                    "Move {count} unused {} ({}) to workspace history? Notes do not reference these images. Clear workspace history permanently removes them.",
                    if count == 1 { "image" } else { "images" },
                    bytes_label(bytes)
                ))
                .w_full()
                .wrap()
                .font(k.ty.ui)
                .color(k.c.text_muted),
            );
            let mut list = col().key("cleanup-files").w_full().gap(2.0);
            for (key, size) in &cleanup.unwrap().files {
                list = list.child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            text(key.clone())
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate()
                                .font(k.ty.mono)
                                .color(k.c.text_base),
                        )
                        .child(
                            text(bytes_label(*size))
                                .font(k.ty.small)
                                .color(k.c.text_muted),
                        ),
                );
            }
            d = d.child(
                col()
                    .w_full()
                    .max_h(120.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(list),
            );
        }
        return d.child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Clean attachments")
                        .variant(ButtonVariant::Neutral)
                        .disabled(count == 0)
                        .on_press(|s: &mut State| submit(s))
                        .build(k)
                        .key("confirm-dialog"),
                )
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| super::dismiss_dialog(s))
                        .build(k)
                        .key("cancel-dialog"),
                ),
        );
    }
    if mode == "Restore workspace backup" {
        let plan = s.restore.as_ref();
        let notes = plan.map_or(0, |p| p.notes.len());
        let images = plan.map_or(0, |p| p.attachments.len());
        if plan.is_none() {
            d = d.child(
                text("No backup is selected.")
                    .w_full()
                    .wrap()
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            );
        } else {
            d = d.child(
                text(format!(
                    "Restore {notes} {} and {images} {} from this backup? Notes with the same path are replaced; their previous text stays in Note history. Notes not in the backup stay in the workspace.",
                    if notes == 1 { "note" } else { "notes" },
                    if images == 1 { "image" } else { "images" },
                ))
                .w_full()
                .wrap()
                .font(k.ty.ui)
                .color(k.c.text_muted),
            );
        }
        return d.child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Restore backup")
                        .variant(ButtonVariant::Neutral)
                        .disabled(plan.is_none())
                        .on_press(|s: &mut State| submit(s))
                        .build(k)
                        .key("confirm-dialog"),
                )
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| super::dismiss_dialog(s))
                        .build(k)
                        .key("cancel-dialog"),
                ),
        );
    }
    if mode == "Resolve sync conflict" {
        let copy = s.conflict_selected.clone().or_else(|| {
            s.sync
                .conflicts()
                .first()
                .map(|conflict| conflict.copy.clone())
        });
        let conflict = copy
            .as_deref()
            .and_then(|copy| {
                s.sync
                    .conflicts()
                    .iter()
                    .find(|conflict| conflict.copy == copy)
            })
            .cloned();
        let Some(conflict) = conflict else {
            d = d.child(
                text("This sync conflict was already resolved.")
                    .w_full()
                    .wrap()
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            );
            return d.child(
                Button::new("Close")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| super::dismiss_dialog(s))
                    .build(k)
                    .key("cancel-dialog"),
            );
        };
        let original_text = s.sync.note_text(&conflict.original).unwrap_or("");
        let copy_text = s.sync.note_text(&conflict.copy).unwrap_or("");
        let preview = |key: &str, label: String, source: &str| {
            col()
                .key(key)
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .max_h(110.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    text(label)
                        .w_full()
                        .wrap_anywhere()
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base),
                )
                .child(
                    text(source.to_owned())
                        .w_full()
                        .wrap_anywhere()
                        .font(k.ty.ui)
                        .color(k.c.text_muted),
                )
        };
        let original_path = conflict.original.clone();
        let copy_path = conflict.copy.clone();
        let keep_copy = copy_path.clone();
        let use_copy = copy_path.clone();
        let merge_copy = copy_path.clone();
        let rename_copy = copy_path.clone();
        d = d
            .child(
                text("Munin kept both versions instead of overwriting either one. Choose what to keep. The original note stays at its path unless you use the copy or merge.")
                    .w_full()
                    .wrap()
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            )
            .child(preview(
                "conflict-original-preview",
                format!("Original · {original_path}"),
                original_text,
            ))
            .child(preview(
                "conflict-copy-preview",
                format!("Conflict copy · {copy_path}"),
                copy_text,
            ))
            .child(
                col()
                    .w_full()
                    .gap(8.0)
                    .child(
                        Button::new("Use conflict copy")
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |s: &mut State| {
                                resolve_sync_conflict(
                                    s,
                                    &use_copy,
                                    crate::sync::ConflictResolution::UseCopy,
                                );
                            })
                            .build(k)
                            .key("conflict-use-copy"),
                    )
                    .child(
                        Button::new("Merge both versions")
                            .variant(ButtonVariant::Submit)
                            .on_press(move |s: &mut State| {
                                resolve_sync_conflict(
                                    s,
                                    &merge_copy,
                                    crate::sync::ConflictResolution::Merge,
                                );
                            })
                            .build(k)
                            .key("conflict-merge"),
                    )
                    .child(
                        Button::new("Rename copy…")
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |s: &mut State| {
                                let suggestion = s.sync.conflict_suggestion(&rename_copy);
                                start_dialog(s, "Rename conflict copy");
                                s.dialog_target = Some(std::path::PathBuf::from(&rename_copy));
                                s.input = rune::TextEdit::new(suggestion);
                                s.input.focused = true;
                                s.input.anchor = 0;
                            })
                            .build(k)
                            .key("conflict-rename"),
                    )
                    .child(
                        Button::new("Keep original and remove copy")
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |s: &mut State| {
                                resolve_sync_conflict(
                                    s,
                                    &keep_copy,
                                    crate::sync::ConflictResolution::KeepOriginal,
                                );
                            })
                            .build(k)
                            .key("conflict-keep-original"),
                    )
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut State| super::dismiss_dialog(s))
                            .build(k)
                            .key("cancel-dialog"),
                    ),
            );
        return d;
    }
    if mode == "New note from template" {
        match crate::capture::templates(s) {
            Ok(templates) if templates.is_empty() => {
                d = d.child(
                    text("Add Markdown files to the Templates folder to use them here.")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .w_full()
                        .wrap(),
                );
            }
            Ok(templates) => {
                for template in templates {
                    d = d.child(
                        Button::new(template.display().to_string())
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut State| {
                                start_dialog(s, "Name the new note");
                                s.dialog_target = Some(template.clone());
                            })
                            .build(k),
                    );
                }
            }
            Err(err) => {
                d = d.child(
                    text(err.to_string())
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .w_full()
                        .wrap(),
                )
            }
        }
        return d.child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| super::dismiss_dialog(s))
                .build(k),
        );
    }
    if mode == "Clear workspace history" {
        d = d.child(
            text("Permanently remove all saved revisions and deleted-note copies for this workspace from this device?")
                .w_full().wrap().font(k.ty.ui).color(k.c.text_muted),
        );
    } else if mode == "Discard unsaved edits" {
        d = d.child(
            text("Discard the edits in the editor and use the version on disk?")
                .w_full()
                .wrap()
                .font(k.ty.ui)
                .color(k.c.text_muted),
        );
    } else if mode.starts_with("Delete ") {
        let target = s
            .dialog_target
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new(""));
        let folder = mode == "Delete entry"
            && s.workspace
                .as_ref()
                .is_some_and(|root| root.join(target).is_dir());
        d = d.child(
            text(if mode == "Delete entry" && folder {
                format!(
                    "Delete folder {}? The folder and all of its contents move to Recently deleted and can be restored later.",
                    target.display()
                )
            } else if mode == "Delete entry" {
                format!(
                    "Delete {}? You can recover it from Recently deleted.",
                    target.display()
                )
            } else {
                "Delete the current note? You can recover it from Recently deleted.".into()
            })
            .w_full()
            .wrap_anywhere()
            .font(k.ty.ui)
            .color(k.c.text_muted),
        );
    } else {
        d = d.child(
            TextInput::new(&s.input)
                .width(None)
                .placeholder(if mode == "Quick open" {
                    "Search notes by path…"
                } else if mode == "Daily notes folder" {
                    "Workspace-relative folder (blank for workspace root)"
                } else if mode == "Restore deleted folder" {
                    "Folder path"
                } else if mode == "Rename conflict copy" {
                    "Workspace-relative path for the copy"
                } else {
                    "Name or folder/name"
                })
                .on_edit(|s: &mut State| &mut s.input)
                .on_key(|s: &mut State, ev, tx| {
                    if ev.key == rune::Key::Escape {
                        key(s, ev, tx)
                    } else {
                        false
                    }
                })
                .on_submit(|s: &mut State, _| submit(s))
                .build(k)
                .key("dialog-field"),
        );
    }
    if mode == "Quick open" {
        let notes = s.find_notes(s.input.text.trim());
        if notes.is_empty() {
            d = d.child(
                text("No matching notes")
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            );
        }
        for path in notes.into_iter().take(12) {
            let caption = path.to_string_lossy().into_owned();
            d = d.child(
                Button::new(caption.clone())
                    .label_with(move |font, color| {
                        text(caption)
                            .font(font)
                            .color(color)
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                    })
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut State| {
                        let r = s.open_file(&path);
                        if r.is_ok() {
                            super::dismiss_dialog(s);
                        }
                        report(s, r);
                    })
                    .build(k),
            );
        }
    }
    d.child(
        row()
            .gap(8.0)
            .child(
                Button::new(if mode.starts_with("Delete ") {
                    "Delete"
                } else if mode == "Clear workspace history" {
                    "Clear history"
                } else if mode == "Restore deleted note" {
                    "Restore note"
                } else if mode == "Restore deleted folder" {
                    "Restore folder"
                } else if mode == "Restore workspace backup" {
                    "Restore backup"
                } else if mode == "Discard unsaved edits" {
                    "Discard edits"
                } else if mode == "Save a copy" {
                    "Save copy"
                } else if mode == "Quick open" {
                    "Open note"
                } else if mode == "Rename conflict copy" {
                    "Rename copy"
                } else {
                    "Confirm"
                })
                .variant(
                    if mode.starts_with("Delete ") || mode == "Discard unsaved edits" {
                        ButtonVariant::Danger
                    } else {
                        ButtonVariant::Neutral
                    },
                )
                .on_press(|s: &mut State| submit(s))
                .build(k)
                .key("confirm-dialog"),
            )
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| super::dismiss_dialog(s))
                    .build(k)
                    .key("cancel-dialog"),
            ),
    )
}

fn recovery_prompt(s: &State, k: &Kit) -> El {
    let checkpoint = s.recovery.pending.as_ref().unwrap();
    let mut panel = col()
        .w_full()
        .max_w(640.0)
        .padding(GUTTER)
        .gap(12.0)
        .child(
            text("Recover unsaved edits?")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(
            text(format!(
                "{} · {}",
                checkpoint.workspace.display(),
                checkpoint.file.display()
            ))
            .w_full()
            .wrap_anywhere()
            .font(k.ty.ui)
            .color(k.c.text_muted),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Restore edits")
                        .on_press(|s: &mut State| {
                            let result = s.restore_checkpoint();
                            report(s, result);
                        })
                        .build(k)
                        .key("restore-checkpoint"),
                )
                .child(
                    Button::new("Discard checkpoint")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| {
                            let result = s.discard_checkpoint();
                            report(s, result);
                        })
                        .build(k)
                        .key("discard-checkpoint"),
                ),
        );
    if let Some(error) = &s.error {
        panel = panel.child(
            text(error.clone())
                .w_full()
                .wrap()
                .font(k.ty.ui)
                .color(k.c.danger.fg),
        );
    }
    col().w_full().h_full().center().fill(k.c.page).child(panel)
}

fn conflict_banner(s: &State, k: &Kit) -> El {
    let mut banner = col()
        .w_full()
        .gap(10.0)
        .px(GUTTER)
        .py(12.0)
        .fill(k.c.danger.bg)
        .child(
            text("This note changed or disappeared on disk. Your edits are still in the editor.")
                .w_full()
                .wrap()
                .font(k.ty.ui)
                .color(k.c.danger.fg),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if s.recovery.review.is_some() {
                        "Hide disk changes"
                    } else {
                        "Review disk changes"
                    })
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| {
                        if s.recovery.review.is_some() {
                            s.recovery.review = None;
                        } else {
                            s.review_disk();
                        }
                    })
                    .build(k)
                    .key("review-disk-changes"),
                )
                .child(
                    Button::new("Save a copy")
                        .on_press(|s: &mut State| {
                            start_dialog(s, "Save a copy");
                            s.input = rune::TextEdit::new(s.recovery_copy_name());
                            s.input.focused = true;
                            s.input.anchor = 0;
                        })
                        .build(k)
                        .key("save-recovery-copy"),
                )
                .child(
                    Button::new("Discard edits…")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| start_dialog(s, "Discard unsaved edits"))
                        .build(k)
                        .key("discard-conflicting-edits"),
                ),
        );
    if let Some(disk) = &s.recovery.review {
        let preview = |label: &str, source: &str| {
            col()
                .w_full()
                .min_w(0.0)
                .grow(1.0)
                .gap(6.0)
                .max_h(160.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(text(label).font(k.ty.ui_medium).color(k.c.text_base))
                .child(
                    text(source.to_owned())
                        .w_full()
                        .wrap_anywhere()
                        .font(k.ty.ui)
                        .color(k.c.text_base),
                )
        };
        banner = banner.child(
            row()
                .w_full()
                .gap(16.0)
                .child(preview("Before your edits", &s.saved))
                .child(preview("On disk", disk)),
        );
    }
    banner
}

fn resolve_sync_conflict(s: &mut State, copy: &str, resolution: crate::sync::ConflictResolution) {
    let result = crate::sync::resolve_conflict(s, copy, resolution);
    if let Err(error) = result {
        report(s, Err(error));
        return;
    }
    if let Some(next) = s
        .sync
        .conflicts()
        .first()
        .map(|conflict| conflict.copy.clone())
    {
        start_dialog(s, "Resolve sync conflict");
        s.conflict_selected = Some(next);
    } else {
        super::dismiss_dialog(s);
    }
}

fn sync_conflict_banner(s: &State, k: &Kit) -> El {
    let conflicts = s.sync.conflicts();
    let count = conflicts.len();
    let detail = conflicts
        .first()
        .map(|conflict| format!("{} and {}", conflict.original, conflict.copy))
        .unwrap_or_default();
    col()
        .key("sync-conflict-banner")
        .w_full()
        .gap(10.0)
        .px(GUTTER)
        .py(12.0)
        .fill(k.c.layer_02)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_focus)
        .child(
            text(format!(
                "{count} sync {} to review. Munin kept both versions so no text is lost: {detail}",
                if count == 1 {
                    "conflict needs"
                } else {
                    "conflicts need"
                }
            ))
            .w_full()
            .wrap_anywhere()
            .font(k.ty.ui)
            .color(k.c.text_base),
        )
        .child(
            Button::new(if count == 1 {
                "Review conflict"
            } else {
                "Review conflicts"
            })
            .variant(ButtonVariant::Neutral)
            .on_press(|s: &mut State| crate::sync::open_conflict_review(s))
            .build(k)
            .key("review-sync-conflicts"),
        )
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = crate::theme::kit(s.theme, cx.system_dark());
    if s.recovery.pending.is_some() {
        return recovery_prompt(s, &k);
    }
    let chrome = cx.chrome_insets();
    let leading = cx.titlebar_inset().max(chrome.leading);
    if s.settings {
        return super::launcher::mount(
            s,
            &k,
            rune_kit::root(
                super::settings::view(s, &k, leading, chrome.trailing),
                Vec::new(),
            )
            .on_key(key),
        );
    }
    let controls_height = if leading > 0.0 {
        chrome.height.max(40.0)
    } else {
        0.0
    };
    let mut pane = col()
        .key("writing-surface")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .fill(k.c.page)
        .child(header(s, &k, leading, chrome.trailing));
    if !s.sync.conflicts().is_empty() {
        pane = pane.child(sync_conflict_banner(s, &k));
    }
    if s.recovery.conflict {
        pane = pane.child(conflict_banner(s, &k));
    }
    if let Some(error) = visible_error(s).or(s.recovery.warning.as_ref()) {
        pane = pane.child(
            col()
                .key("error-banner")
                .w_full()
                .max_h(100.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(GUTTER)
                .py(12.0)
                .fill(k.c.danger.bg)
                .child(
                    text(error.clone())
                        .w_full()
                        .wrap_anywhere()
                        .font(k.ty.ui)
                        .color(k.c.danger.fg),
                ),
        );
    }
    if let Some(mode) = s.dialog {
        pane = pane.child(dialog(s, mode, &k));
    }
    pane = if s.history.is_some() {
        pane.child(super::history_ui::view(s, &k))
    } else if s.current.is_some() {
        pane.child(super::live::view(s, &k, cx))
            .child(status(s, &k))
    } else {
        pane.child(empty(s, &k))
    };
    let mut body =
        row()
            .w_full()
            .h_full()
            .fill(k.c.page)
            .on_layout_tx(|s: &mut State, rect, tx| {
                let size = (rect[2], rect[3]);
                if s.viewport != size {
                    s.viewport = size;
                } else {
                    tx.live_only();
                }
            });
    if s.sidebar {
        body = body.child(sidebar(s, &k, controls_height));
    }
    let base = super::context::menu(s, &k, body.on_key(key).child(pane));
    super::launcher::mount(s, &k, base).on_paste_content(|s, content, tx| {
        crate::attachments::paste(s, content, tx);
    })
}
