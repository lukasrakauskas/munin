use super::GUTTER;
use super::banners::resolve_sync_conflict;
use crate::dialog::{Dialog, dismiss_dialog, start_dialog, submit};
use crate::key;
use crate::state::State;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

const NAME: &str = "Name or folder/name";

fn bytes_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} bytes")
    }
}

pub(super) fn dialog(s: &State, mode: Dialog, k: &Kit) -> El {
    let d = col()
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
        .child(
            text(mode.title())
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        );
    match mode {
        Dialog::CleanUnusedAttachments => clean_unused_attachments(s, d, k),
        Dialog::RestoreWorkspaceBackup => restore_workspace_backup(s, d, k),
        Dialog::ResolveSyncConflict => resolve_sync_conflict_dialog(s, d, k),
        Dialog::NewNoteFromTemplate => new_note_from_template(s, d, k),
        Dialog::ClearWorkspaceHistory => clear_workspace_history(d, k),
        Dialog::DiscardUnsavedEdits => discard_unsaved_edits(d, k),
        Dialog::DeleteEntry => delete_entry(s, d, k),
        Dialog::DeleteNote => delete_note(d, k),
        Dialog::DailyNotesFolder => input_dialog(
            s,
            d,
            k,
            "Workspace-relative folder (blank for workspace root)",
            "Confirm",
        ),
        Dialog::RestoreDeletedFolder => input_dialog(s, d, k, "Folder path", "Restore folder"),
        Dialog::RestoreDeletedNote => input_dialog(s, d, k, NAME, "Restore note"),
        Dialog::RenameConflictCopy => input_dialog(
            s,
            d,
            k,
            "Workspace-relative path for the copy",
            "Rename copy",
        ),
        Dialog::SaveCopy => input_dialog(s, d, k, NAME, "Save copy"),
        Dialog::NewNote
        | Dialog::NewFolder
        | Dialog::RenameEntry
        | Dialog::RenameNote
        | Dialog::NameNewNote => input_dialog(s, d, k, NAME, "Confirm"),
    }
}

fn clean_unused_attachments(s: &State, mut d: El, k: &Kit) -> El {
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
    d.child(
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
                    .on_press(|s: &mut State| dismiss_dialog(s))
                    .build(k)
                    .key("cancel-dialog"),
            ),
    )
}

fn restore_workspace_backup(s: &State, mut d: El, k: &Kit) -> El {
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
    d.child(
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
                    .on_press(|s: &mut State| dismiss_dialog(s))
                    .build(k)
                    .key("cancel-dialog"),
            ),
    )
}

fn resolve_sync_conflict_dialog(s: &State, mut d: El, k: &Kit) -> El {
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
        return d
            .child(
                text("This sync conflict was already resolved.")
                    .w_full()
                    .wrap()
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            )
            .child(
                Button::new("Close")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| dismiss_dialog(s))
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
                            start_dialog(s, Dialog::RenameConflictCopy);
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
                        .on_press(|s: &mut State| dismiss_dialog(s))
                        .build(k)
                        .key("cancel-dialog"),
                ),
        );
    d
}

fn new_note_from_template(s: &State, mut d: El, k: &Kit) -> El {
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
                            start_dialog(s, Dialog::NameNewNote);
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
    d.child(
        Button::new("Cancel")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut State| dismiss_dialog(s))
            .build(k),
    )
}

fn clear_workspace_history(d: El, k: &Kit) -> El {
    d.child(
        text("Permanently remove all saved revisions and deleted-note copies for this workspace from this device?")
            .w_full()
            .wrap()
            .font(k.ty.ui)
            .color(k.c.text_muted),
    )
    .child(actions("Clear history", ButtonVariant::Neutral, k))
}

fn discard_unsaved_edits(d: El, k: &Kit) -> El {
    d.child(
        text("Discard the edits in the editor and use the version on disk?")
            .w_full()
            .wrap()
            .font(k.ty.ui)
            .color(k.c.text_muted),
    )
    .child(actions("Discard edits", ButtonVariant::Danger, k))
}

fn delete_entry(s: &State, d: El, k: &Kit) -> El {
    let target = s
        .dialog_target
        .as_deref()
        .unwrap_or_else(|| std::path::Path::new(""));
    let folder = s
        .workspace
        .as_ref()
        .is_some_and(|root| root.join(target).is_dir());
    d.child(
        text(if folder {
            format!(
                "Delete folder {}? The folder and all of its contents move to Recently deleted and can be restored later.",
                target.display()
            )
        } else {
            format!(
                "Delete {}? You can recover it from Recently deleted.",
                target.display()
            )
        })
        .w_full()
        .wrap_anywhere()
        .font(k.ty.ui)
        .color(k.c.text_muted),
    )
    .child(actions("Delete", ButtonVariant::Danger, k))
}

fn delete_note(d: El, k: &Kit) -> El {
    d.child(
        text("Delete the current note? You can recover it from Recently deleted.")
            .w_full()
            .wrap_anywhere()
            .font(k.ty.ui)
            .color(k.c.text_muted),
    )
    .child(actions("Delete", ButtonVariant::Danger, k))
}

fn input_dialog(s: &State, d: El, k: &Kit, placeholder: &str, confirm: &str) -> El {
    d.child(
        TextInput::new(&s.input)
            .width(None)
            .placeholder(placeholder)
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
    )
    .child(actions(confirm, ButtonVariant::Neutral, k))
}

fn actions(label: &str, variant: ButtonVariant, k: &Kit) -> El {
    row()
        .gap(8.0)
        .child(
            Button::new(label)
                .variant(variant)
                .on_press(|s: &mut State| submit(s))
                .build(k)
                .key("confirm-dialog"),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| dismiss_dialog(s))
                .build(k)
                .key("cancel-dialog"),
        )
}
