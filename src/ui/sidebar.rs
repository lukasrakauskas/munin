use super::{LOGO, PLUS, TRASH, action};
use crate::{
    choose_folder,
    dialog::{Dialog, start_dialog},
    remember, report,
    state::State,
};
use rune::{El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, FileNode, IconButton, IconButtonVariant, Kit, Tree, TreeStyle, glyphs,
};

fn label(n: &FileNode<()>) -> &str {
    &n.name
}

fn pinned(s: &State, k: &Kit) -> El {
    let mut list = col().gap(2.0);
    for (index, path) in s.pins.iter().enumerate() {
        let open_path = path.clone();
        let caption = crate::state::path_id(path);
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

pub(super) fn sidebar(s: &State, k: &Kit, controls_height: f32) -> El {
    let workspace = s
        .workspace
        .as_deref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Your workspace".into());
    let mut side = col()
        .key("sidebar")
        .on_secondary_press(|s: &mut State, point, _| crate::context::open(s, point, None))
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
                        .on_press(|s: &mut State, tx: &mut rune::Tx| choose_folder(s, tx))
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
                .on_press(|s: &mut State| crate::launcher::open(s, crate::launcher::Scope::Files))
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
                            .on_press(|s: &mut State| start_dialog(s, Dialog::NewNote))
                            .build(k)
                            .key("new-note"),
                    )
                    .child(
                        action(&glyphs::FOLDER, "New folder")
                            .on_press(|s: &mut State| start_dialog(s, Dialog::NewFolder))
                            .build(k)
                            .key("new-folder"),
                    ),
            )
            .child(
                col().px(10.0).grow(1.0).min_h(0.0).child(
                    Tree::new(|s: &State| &s.files, |s: &mut State| &mut s.files, label)
                        .name("Workspace files")
                        .row(crate::context::tree_item)
                        .style(tree_style)
                        .on_select(|s: &mut State, id, _| {
                            if s.files.get(id).is_some_and(|n| !n.dir) {
                                let r = s.open_file(id);
                                if r.is_err()
                                    && let Some(path) = &s.current
                                {
                                    s.files.select(&crate::state::path_id(path));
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
                    .on_press(crate::settings::open)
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
