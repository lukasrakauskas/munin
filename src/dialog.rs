use crate::{live, state::State};
use rune::TextEdit;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    DailyNotesFolder,
    NameNewNote,
    NewNote,
    NewFolder,
    RenameEntry,
    DeleteEntry,
    SaveCopy,
    DiscardUnsavedEdits,
    RestoreDeletedNote,
    RestoreDeletedFolder,
    RenameConflictCopy,
    ClearWorkspaceHistory,
    CleanUnusedAttachments,
    RestoreWorkspaceBackup,
    RenameNote,
    DeleteNote,
    ResolveSyncConflict,
    NewNoteFromTemplate,
}

impl Dialog {
    pub fn title(self) -> &'static str {
        match self {
            Self::DailyNotesFolder => "Daily notes folder",
            Self::NameNewNote => "Name the new note",
            Self::NewNote => "New note",
            Self::NewFolder => "New folder",
            Self::RenameEntry => "Rename entry",
            Self::DeleteEntry => "Delete entry",
            Self::SaveCopy => "Save a copy",
            Self::DiscardUnsavedEdits => "Discard unsaved edits",
            Self::RestoreDeletedNote => "Restore deleted note",
            Self::RestoreDeletedFolder => "Restore deleted folder",
            Self::RenameConflictCopy => "Rename conflict copy",
            Self::ClearWorkspaceHistory => "Clear workspace history",
            Self::CleanUnusedAttachments => "Clean unused attachments",
            Self::RestoreWorkspaceBackup => "Restore workspace backup",
            Self::RenameNote => "Rename note",
            Self::DeleteNote => "Delete note",
            Self::ResolveSyncConflict => "Resolve sync conflict",
            Self::NewNoteFromTemplate => "New note from template",
        }
    }
}

pub fn start_dialog(s: &mut State, dialog: Dialog) {
    s.dialog = Some(dialog);
    s.dialog_target = None;
    s.cleanup = None;
    s.restore = None;
    s.conflict_selected = None;
    s.context = None;
    s.launcher.open = false;
    s.launcher.query.focused = false;
    live::pause(s);
    s.input = TextEdit::new("");
    s.input.focused = true;
}

pub fn dismiss_dialog(s: &mut State) {
    s.dialog = None;
    s.dialog_target = None;
    s.cleanup = None;
    s.restore = None;
    s.conflict_selected = None;
    s.input.focused = false;
    live::focus(s);
}

pub fn submit(s: &mut State) {
    let name = s.input.text.trim().to_owned();
    let contextual_name = s
        .dialog_target
        .as_deref()
        .unwrap_or_else(|| Path::new(""))
        .join(&name);
    let target = s.dialog_target.clone();
    let r = match s.dialog {
        Some(Dialog::DailyNotesFolder) => crate::capture::set_daily_folder(s, &name),
        Some(Dialog::NameNewNote) => target
            .as_deref()
            .ok_or_else(|| std::io::Error::other("Select a Markdown template"))
            .and_then(|template| crate::capture::create_from_template(s, template, &name)),
        Some(Dialog::NewNote) => s.create_note(&contextual_name.to_string_lossy()),
        Some(Dialog::NewFolder) => s.create_folder(&contextual_name.to_string_lossy()),
        Some(Dialog::RenameEntry) => target
            .as_deref()
            .ok_or_else(|| std::io::Error::other("No entry selected"))
            .and_then(|p| s.rename_entry(p, &name)),
        Some(Dialog::DeleteEntry) => target
            .as_deref()
            .ok_or_else(|| std::io::Error::other("No entry selected"))
            .and_then(|p| s.delete_entry(p)),
        Some(Dialog::SaveCopy) => s.save_recovery_copy(&name),
        Some(Dialog::DiscardUnsavedEdits) => s.discard_checkpoint(),
        Some(Dialog::RestoreDeletedNote) | Some(Dialog::RestoreDeletedFolder) => {
            s.restore_deleted(&name)
        }
        Some(Dialog::RenameConflictCopy) => {
            if let Some(copy) = target.as_deref() {
                let copy = copy.to_string_lossy();
                conflict_rename_path(&name).and_then(|new_path| {
                    crate::sync::resolve_conflict(
                        s,
                        &copy,
                        crate::sync::ConflictResolution::Rename(new_path),
                    )
                })
            } else {
                Err(std::io::Error::other("No conflict copy selected"))
            }
        }
        Some(Dialog::ClearWorkspaceHistory) => s.purge_history(),
        Some(Dialog::CleanUnusedAttachments) => crate::attachments::cleanup(s),
        Some(Dialog::RestoreWorkspaceBackup) => crate::backup::apply(s),
        Some(Dialog::RenameNote) => s.rename_current(&name),
        Some(Dialog::DeleteNote) => s.delete_current(),
        Some(Dialog::ResolveSyncConflict) | Some(Dialog::NewNoteFromTemplate) => Ok(()),
        None => Ok(()),
    };
    if r.is_ok() {
        dismiss_dialog(s);
    }
    crate::report(s, r);
}

fn conflict_rename_path(name: &str) -> std::io::Result<String> {
    if name.is_empty() {
        return Err(std::io::Error::other("Enter a name for the copy"));
    }
    let mut path = name.to_owned();
    if !Path::new(&path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        path.push_str(".md");
    }
    Ok(path)
}
