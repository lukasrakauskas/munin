use super::GUTTER;
use crate::dialog::{Dialog, dismiss_dialog, start_dialog};
use crate::report;
use crate::state::State;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

pub(super) fn visible_error(s: &State) -> Option<&String> {
    s.error.as_ref().or_else(|| {
        if s.edit.text != s.saved {
            s.sync.file_error.as_ref()
        } else {
            None
        }
    })
}

pub(super) fn recovery_prompt(s: &State, k: &Kit) -> El {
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

pub(super) fn conflict_banner(s: &State, k: &Kit) -> El {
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
                            start_dialog(s, Dialog::SaveCopy);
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
                        .on_press(|s: &mut State| start_dialog(s, Dialog::DiscardUnsavedEdits))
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

pub(super) fn resolve_sync_conflict(
    s: &mut State,
    copy: &str,
    resolution: crate::sync::ConflictResolution,
) {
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
        start_dialog(s, Dialog::ResolveSyncConflict);
        s.conflict_selected = Some(next);
    } else {
        dismiss_dialog(s);
    }
}

pub(super) fn sync_conflict_banner(s: &State, k: &Kit) -> El {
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
