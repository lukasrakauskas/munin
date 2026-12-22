use crate::{
    dialog::{Dialog, start_dialog},
    history::Kind,
    report,
    state::State,
};
use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

pub fn open(s: &mut State, kind: Kind) {
    let result = s.open_history(kind);
    report(s, result);
}

pub fn view(s: &State, k: &Kit) -> El {
    let panel = s.history.as_ref().unwrap();
    let deleted = panel.kind == Kind::Deleted;
    let mut list = col()
        .key("history-entries")
        .w_full()
        .max_h(165.0)
        .gap(4.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if panel.entries.is_empty() {
        list = list.child(
            text(if deleted {
                "No recently deleted notes or folders."
            } else {
                "No earlier versions."
            })
            .font(k.ty.ui)
            .color(k.c.text_muted),
        );
    }
    for (index, entry) in panel.entries.iter().enumerate() {
        let title = if deleted {
            let suffix = if entry.is_folder() { "/" } else { "" };
            format!(
                "{}{} · {}",
                crate::state::path_id(entry.note()),
                suffix,
                entry.date()
            )
        } else {
            entry.date()
        };
        let selected = panel
            .selected
            .as_ref()
            .is_some_and(|(selected, _)| *selected == index);
        list = list.child(
            Button::new(title.clone())
                .label_with(move |font, color| {
                    text(title).font(font).color(color).min_w(0.0).truncate()
                })
                .variant(if selected {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Ghost
                })
                .on_press(move |s: &mut State| {
                    let result = s.preview_history(index);
                    report(s, result);
                })
                .build(k)
                .key(format!("history-entry-{index}")),
        );
    }
    let mut content = col()
        .key("note-history")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .padding(24.0)
        .gap(12.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(
            row().w_full().gap(8.0).center_y()
                .child(
                    text(if deleted { "Recently deleted" } else { "Note history" })
                        .grow(1.0).font(k.ty.body_medium).color(k.c.text_base),
                )
                .child(
                    Button::new("Close")
                        .variant(ButtonVariant::Ghost)
                        .on_press(State::close_history)
                        .build(k)
                        .key("close-history"),
                ),
        )
        .child({
            let retention = s
                .workspace
                .as_deref()
                .map(crate::history::retention)
                .unwrap_or_default();
            let deleted = if retention.deleted == 0 {
                "Deleted notes stay here until restored or cleared."
            } else {
                "The oldest deleted-note copies are removed beyond the configured limit."
            };
            text(format!(
                "Munin keeps the latest {} revisions per note path on this device. {deleted} Device sync data and history on other devices have their own retention.",
                retention.revisions
            ))
            .w_full().wrap().font(k.ty.ui).color(k.c.text_muted)
        })
        .child(
            Button::new(if deleted { "Open note history" } else { "Recently deleted" })
                .variant(ButtonVariant::Ghost)
                .disabled(deleted && s.current.is_none())
                .on_press(move |s: &mut State| open(s, if deleted { Kind::Revision } else { Kind::Deleted }))
                .build(k)
                .key("switch-history-view"),
        )
        .child(list);
    if let Some((_, preview)) = &panel.selected {
        let selected_folder = deleted
            && panel
                .selected
                .as_ref()
                .and_then(|(index, _)| panel.entries.get(*index))
                .is_some_and(crate::history::Entry::is_folder);
        let mut actions = row().gap(8.0);
        if !selected_folder {
            actions = actions.child(
                Button::new("Copy text")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State, tx: &mut rune::Tx| {
                        if let Some((_, text)) =
                            s.history.as_ref().and_then(|p| p.selected.as_ref())
                        {
                            tx.copy(text.clone());
                        }
                    })
                    .build(k)
                    .key("copy-history-text"),
            );
        }
        actions = actions.child(
            Button::new(if deleted {
                if selected_folder {
                    "Restore folder…"
                } else {
                    "Restore note…"
                }
            } else {
                "Restore revision"
            })
            .on_press(move |s: &mut State| {
                if deleted {
                    match s.deleted_restore_path() {
                        Ok(path) => {
                            start_dialog(
                                s,
                                if selected_folder {
                                    Dialog::RestoreDeletedFolder
                                } else {
                                    Dialog::RestoreDeletedNote
                                },
                            );
                            s.input = rune::TextEdit::new(path);
                            s.input.focused = true;
                            s.input.anchor = 0;
                        }
                        Err(e) => s.error = Some(e.to_string()),
                    }
                } else {
                    let result = s.restore_revision();
                    report(s, result);
                }
            })
            .build(k)
            .key("restore-history-entry"),
        );
        content = content.child(actions).child(
            text(preview.clone())
                .key("history-preview")
                .w_full()
                .wrap_anywhere()
                .font(k.ty.ui)
                .color(k.c.text_base),
        );
    }
    content.child(
        Button::new("Clear workspace history…")
            .variant(ButtonVariant::Danger)
            .on_press(|s: &mut State| start_dialog(s, Dialog::ClearWorkspaceHistory))
            .build(k)
            .key("clear-history"),
    )
}
