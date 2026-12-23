use crate::dialog::Dialog;
use crate::history::{self, Kind};
use rune::TextEdit;
use rune_kit::{FileNode, TreeModel};

pub fn path_id(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    }
}
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct Context {
    pub point: rune::PointerPress,
    pub target: Option<PathBuf>,
}

pub struct State {
    pub workspace: Option<PathBuf>,
    pub current: Option<PathBuf>,
    pub edit: TextEdit,
    pub saved: String,
    pub files: TreeModel<FileNode<()>>,
    pub error: Option<String>,
    pub sidebar: bool,
    pub arrow_from: Option<usize>,
    pub launcher: crate::launcher::Launcher,
    pub recents: Vec<PathBuf>,
    pub pins: Vec<PathBuf>,
    pub(crate) pin_path: Option<PathBuf>,
    pub navigation: crate::navigation::Navigation,
    pub viewport: (f32, f32),
    pub reading_width: f32,
    pub embed_heights: std::collections::HashMap<u64, f32>,
    pub embed_revision: u64,
    pub press: std::cell::RefCell<crate::press::Press>,
    pub visible: std::cell::RefCell<crate::visible::Visible>,
    pub theme: u8,
    pub dialog: Option<Dialog>,
    pub dialog_target: Option<PathBuf>,
    pub context: Option<Context>,
    pub input: TextEdit,
    pub changed_at: Option<std::time::Instant>,
    pub recovery: crate::recovery::Recovery,
    pub history: Option<history::Panel>,
    pub settings: bool,
    pub settings_tab: crate::settings::Tab,
    pub sync: crate::sync::Sync,
    pub index: crate::index::Index,
    pub(crate) applied_snapshot: Option<std::sync::Arc<crate::index::Snapshot>>,
    pub(crate) min_index_version: u64,
    pub attachment_preview: crate::attachments::Preview,
    pub cleanup: Option<crate::attachments::Cleanup>,
    pub restore: Option<crate::backup::Plan>,
    pub retention_revisions: TextEdit,
    pub retention_deleted: TextEdit,
    pub retention_error: Option<String>,
    pub conflict_selected: Option<String>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Preferences {
    workspace: Option<PathBuf>,
    file: Option<PathBuf>,
    theme: u8,
}

impl State {
    pub fn near(&mut self, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
        let outline = &mut self.visible.get_mut().outline;
        outline.sync(&self.edit.text);
        outline.around(range)
    }

    pub fn find_notes(&self, query: &str) -> Vec<PathBuf> {
        let paths = match self.index.snapshot() {
            Some(snapshot) => {
                let mut paths: Vec<PathBuf> = snapshot.notes.keys().cloned().collect();
                paths.extend(snapshot.unreadable.iter().cloned());
                paths.sort();
                paths.dedup();
                paths
            }
            None => self
                .workspace
                .as_deref()
                .and_then(|root| crate::fs::scan_workspace(root).ok())
                .unwrap_or_default(),
        };
        paths
            .into_iter()
            .filter(|p| {
                p.to_string_lossy()
                    .to_lowercase()
                    .contains(&query.to_lowercase())
            })
            .collect()
    }
    pub fn read_preferences(path: &Path) -> Self {
        let prefs: Preferences = std::fs::read(path)
            .ok()
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default();
        let mut s = Self::restore(prefs.workspace, prefs.file);
        s.theme = if usize::from(prefs.theme) < crate::theme::THEMES.len() {
            prefs.theme
        } else {
            0
        };
        s
    }
    pub fn write_preferences(&self, path: &Path) -> io::Result<()> {
        let prefs = Preferences {
            workspace: self.workspace.clone(),
            file: self.current.clone(),
            theme: self.theme,
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_vec(&prefs)?)
    }
    pub fn restore(workspace: Option<PathBuf>, file: Option<PathBuf>) -> Self {
        let workspace = workspace.filter(|p| p.is_dir());
        let retention = workspace
            .as_deref()
            .map(history::retention)
            .unwrap_or_default();
        let sync = crate::sync::Sync::load(workspace.as_deref());
        let index = workspace
            .as_deref()
            .map(crate::index::Index::start)
            .unwrap_or_default();
        let pin_path = workspace.as_deref().and_then(crate::pins::storage);
        let pins = pin_path.as_deref().map(crate::pins::load).transpose();
        let mut s = Self {
            workspace,
            current: None,
            edit: TextEdit::new(""),
            saved: String::new(),
            files: TreeModel::new(),
            error: pins
                .as_ref()
                .err()
                .map(|err| format!("Could not load pins: {err}")),
            sidebar: true,
            arrow_from: None,
            launcher: crate::launcher::Launcher::default(),
            recents: Vec::new(),
            pins: pins.ok().flatten().unwrap_or_default(),
            pin_path,
            navigation: crate::navigation::Navigation::default(),
            viewport: (1000.0, 700.0),
            reading_width: 640.0,
            embed_heights: Default::default(),
            embed_revision: 0,
            press: Default::default(),
            visible: Default::default(),
            theme: 0,
            dialog: None,
            dialog_target: None,
            context: None,
            input: TextEdit::new(""),
            changed_at: None,
            recovery: Default::default(),
            history: None,
            settings: false,
            settings_tab: crate::settings::Tab::default(),
            sync,
            index,
            applied_snapshot: None,
            min_index_version: 0,
            attachment_preview: crate::attachments::Preview::default(),
            cleanup: None,
            restore: None,
            retention_revisions: TextEdit::new(retention.revisions.to_string()),
            retention_deleted: TextEdit::new(retention.deleted.to_string()),
            retention_error: None,
            conflict_selected: None,
        };
        let _ = s.reload_tree();
        if let Some(file) = file {
            let _ = s.open_file(file);
        }
        s
    }
    pub fn toggle_pin(&mut self, path: &Path) -> io::Result<()> {
        let mut pins = self.pins.clone();
        if let Some(index) = pins.iter().position(|pin| pin == path) {
            pins.remove(index);
        } else {
            if !self.checked_entry(path)?.is_file() {
                return Err(io::Error::other("Only notes can be pinned"));
            }
            pins.push(path.to_path_buf());
        }
        if let Some(storage) = &self.pin_path {
            crate::pins::save(storage, &pins)?;
        }
        self.pins = pins;
        Ok(())
    }
    fn rename_pins(&mut self, source: &Path, destination: &Path) -> io::Result<()> {
        let mut changed = false;
        for pin in &mut self.pins {
            if let Ok(suffix) = pin.strip_prefix(source) {
                *pin = if suffix.as_os_str().is_empty() {
                    destination.to_path_buf()
                } else {
                    destination.join(suffix)
                };
                changed = true;
            }
        }
        if changed && let Some(storage) = &self.pin_path {
            crate::pins::save(storage, &self.pins).map_err(|err| {
                io::Error::other(format!("Renamed entry, but could not save pins: {err}"))
            })?;
        }
        Ok(())
    }
    fn relocate_history(&self, source: &Path, destination: &Path, folder: bool) -> io::Result<()> {
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let result = if folder {
            crate::fs::scan_workspace_all(&root.join(destination)).and_then(|notes| {
                for note in notes {
                    history::relocate(root, &source.join(&note), &destination.join(&note))?;
                }
                Ok(())
            })
        } else {
            history::relocate(root, source, destination)
        };
        result.map_err(|err| {
            io::Error::other(format!("Renamed entry, but could not move history: {err}"))
        })
    }
    pub(crate) fn destination(&self, name: &str, markdown: bool) -> io::Result<PathBuf> {
        let path = Path::new(name);
        if name.is_empty()
            || !path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::Error::other("Invalid name"));
        }
        let mut relative = path.to_path_buf();
        if markdown
            && !relative
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            relative.set_extension("md");
        }
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let parent = root.join(relative.parent().unwrap()).canonicalize()?;
        if !parent.starts_with(root.canonicalize()?) {
            return Err(io::Error::other("Path outside workspace"));
        }
        Ok(relative)
    }
    pub fn create_note(&mut self, name: &str) -> io::Result<()> {
        self.create_note_with_text(name, "")
    }
    pub(crate) fn create_note_with_text(&mut self, name: &str, text: &str) -> io::Result<()> {
        self.save()?;
        let rel = self.destination(name, true)?;
        let path = self.workspace.as_ref().unwrap().join(&rel);
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        file.write_all(text.as_bytes())?;
        file.persist_noclobber(path).map_err(|err| err.error)?;
        self.refresh()?;
        self.open_file(rel)?;
        Ok(())
    }
    pub fn create_folder(&mut self, name: &str) -> io::Result<()> {
        crate::sync::settle(self)?;
        let rel = self.destination(name, false)?;
        std::fs::create_dir(self.workspace.as_ref().unwrap().join(rel))?;
        self.refresh()
    }
    pub(crate) fn checked_entry(&self, entry: &Path) -> io::Result<PathBuf> {
        if entry.as_os_str().is_empty()
            || !entry
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::Error::other("Invalid entry path"));
        }
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let mut full = root.clone();
        for component in entry.components() {
            full.push(component);
            if std::fs::symlink_metadata(&full)?.file_type().is_symlink() {
                return Err(io::Error::other("Symlink entries cannot be modified"));
            }
        }
        if !full.canonicalize()?.starts_with(root.canonicalize()?) {
            return Err(io::Error::other("Path outside workspace"));
        }
        if !full.is_dir()
            && !entry
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            return Err(io::Error::other("Only Markdown entries can be modified"));
        }
        Ok(full)
    }
    pub fn rename_entry(&mut self, entry: &Path, name: &str) -> io::Result<()> {
        crate::sync::settle(self)?;
        if self.edit.text != self.saved {
            self.save()?;
        }
        let source = self.checked_entry(entry)?;
        if name.is_empty()
            || Path::new(name).components().count() != 1
            || !Path::new(name)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::Error::other("Enter a name, not a path"));
        }
        let folder = source.is_dir();
        let destination = entry.parent().unwrap().join(name);
        let relative = self.destination(&destination.to_string_lossy(), !folder)?;
        if relative == entry {
            return Ok(());
        }
        let affected = self
            .current
            .as_ref()
            .and_then(|p| p.strip_prefix(entry).ok())
            .map(Path::to_path_buf);
        if affected.is_some() {
            self.save()?;
        }
        let target = self.workspace.as_ref().unwrap().join(&relative);
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(io::Error::other("An entry with that name already exists"));
        }
        if folder {
            std::fs::rename(&source, &target)?;
        } else {
            // Hard-link then unlink rather than rename: never overwrite another note.
            std::fs::hard_link(&source, &target)?;
            if let Err(e) = std::fs::remove_file(&source) {
                let _ = std::fs::remove_file(&target);
                return Err(e);
            }
        }
        for recent in &mut self.recents {
            if let Ok(suffix) = recent.strip_prefix(entry) {
                *recent = if suffix.as_os_str().is_empty() {
                    relative.clone()
                } else {
                    relative.join(suffix)
                };
            }
        }
        let pins = self.rename_pins(entry, &relative);
        let history = self.relocate_history(entry, &relative, folder);
        self.navigation.rename(entry, &relative);
        if let Some(suffix) = affected {
            self.current = Some(if suffix.as_os_str().is_empty() {
                relative.clone()
            } else {
                relative.join(suffix)
            });
        }
        let links = self.rewrite_links_for_move(entry, &relative);
        let refreshed = self.refresh().and(pins).and(history);
        links.and(refreshed)
    }
    fn rewrite_links_for_move(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let root = self
            .workspace
            .clone()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        let links = crate::links::rewrite_workspace_links(&root, from, to);
        let refreshed: io::Result<()> = (|| {
            let Some(current) = self.current.clone() else {
                return Ok(());
            };
            let text = crate::fs::read_markdown(&root, &current)?;
            if text == self.saved && text == self.edit.text {
                return Ok(());
            }
            let boundary = |mut byte: usize| {
                byte = byte.min(text.len());
                while !text.is_char_boundary(byte) {
                    byte -= 1;
                }
                byte
            };
            let anchor = boundary(self.edit.anchor);
            let focus = boundary(self.edit.focus);
            self.edit.text = text.clone();
            self.edit.set_selection(anchor, focus);
            self.saved = text;
            Ok(())
        })();
        let links = match links {
            Ok((_, skipped)) if skipped.is_empty() => Ok(()),
            Ok((_, skipped)) => Err(io::Error::other(format!(
                "Could not update links in {}",
                skipped
                    .iter()
                    .map(|(path, reason)| format!("{} ({reason})", path.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
            Err(err) => Err(err),
        };
        links.and(refreshed)
    }
    pub fn delete_entry(&mut self, entry: &Path) -> io::Result<()> {
        crate::sync::settle(self)?;
        let full = self.checked_entry(entry)?;
        if self.current.as_deref() == Some(entry) {
            return self.delete_current();
        }
        if full.is_dir() {
            let contained_current = self
                .current
                .as_ref()
                .is_some_and(|current| current.starts_with(entry));
            if contained_current {
                self.save()?;
            }
            let full = self.checked_entry(entry)?;
            let root = self
                .workspace
                .as_ref()
                .ok_or_else(|| io::Error::other("No workspace"))?;
            history::archive_folder(root, entry, &full)?;
            if contained_current {
                self.history = None;
                self.current = None;
                self.edit = TextEdit::new("");
                self.saved.clear();
            }
        } else {
            let bytes = std::fs::read(&full)?;
            self.remove_note(entry, &full, &bytes)?;
        }
        self.refresh()
    }
    pub fn rename_current(&mut self, name: &str) -> io::Result<()> {
        self.save()?;
        let current = self
            .current
            .clone()
            .ok_or_else(|| io::Error::other("No note selected"))?;
        let destination = current.parent().unwrap().join(name);
        let rel = self.destination(&destination.to_string_lossy(), true)?;
        let root = self.workspace.as_ref().unwrap();
        std::fs::hard_link(root.join(&current), root.join(&rel))?;
        if let Err(e) = std::fs::remove_file(root.join(&current)) {
            let _ = std::fs::remove_file(root.join(&rel));
            return Err(e);
        }
        for recent in &mut self.recents {
            if *recent == current {
                *recent = rel.clone();
            }
        }
        let pins = self.rename_pins(&current, &rel);
        let history = self.relocate_history(&current, &rel, false);
        self.navigation.rename(&current, &rel);
        self.current = Some(rel.clone());
        let links = self.rewrite_links_for_move(&current, &rel);
        let refreshed = self.refresh().and(pins).and(history);
        links.and(refreshed)
    }
    pub fn delete_current(&mut self) -> io::Result<()> {
        self.save()?;
        let current = self
            .current
            .as_ref()
            .ok_or_else(|| io::Error::other("No note selected"))?;
        let path = self.workspace.as_ref().unwrap().join(current);
        if std::fs::read_to_string(&path)? != self.saved {
            return Err(io::Error::other("File changed on disk"));
        }
        self.remove_note(current, &path, self.saved.as_bytes())?;
        self.history = None;
        self.current = None;
        self.edit = TextEdit::new("");
        self.saved.clear();
        self.refresh()
    }
    fn remove_note(&self, relative: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let root = self.workspace.as_ref().unwrap();
        history::retain_before(root, Kind::Deleted, relative, bytes, || {
            if std::fs::read(path)? != bytes {
                return Err(io::Error::other("File changed on disk"));
            }
            std::fs::remove_file(path)
        })
    }
    pub fn refresh(&mut self) -> io::Result<()> {
        self.reload_tree()?;
        if self.workspace.is_some() {
            self.min_index_version = self.index.refresh();
        }
        Ok(())
    }

    fn reload_tree(&mut self) -> io::Result<()> {
        fn visit(root: &Path, rel: &Path, out: &mut Vec<(PathBuf, bool)>) -> io::Result<()> {
            let entries = match std::fs::read_dir(root.join(rel)) {
                Ok(entries) => entries,
                Err(_) if !rel.as_os_str().is_empty() => return Ok(()),
                Err(error) => return Err(error),
            };
            let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name();
                if name == crate::sync::store::META || name == crate::attachments::DIR {
                    continue;
                }
                let Ok(ty) = e.file_type() else {
                    continue;
                };
                let is_dir = ty.is_dir();
                if !(is_dir
                    || ty.is_file()
                        && Path::new(&name)
                            .extension()
                            .is_some_and(|s| s.eq_ignore_ascii_case("md")))
                {
                    continue;
                }
                if crate::fs::ignored(&name, is_dir) {
                    continue;
                }
                let path = rel.join(name);
                out.push((path.clone(), is_dir));
                if is_dir {
                    visit(root, &path, out)?;
                }
            }
            Ok(())
        }
        let mut entries = Vec::new();
        if let Some(root) = &self.workspace {
            visit(root, Path::new(""), &mut entries)?;
        }
        if self.tree_matches(&entries) {
            if let Some(path) = self.current.clone() {
                self.select_active(&path);
            }
            return Ok(());
        }
        self.apply_tree(&entries);
        Ok(())
    }

    fn tree_matches(&self, entries: &[(PathBuf, bool)]) -> bool {
        self.files.len() == entries.len()
            && entries.iter().all(|(path, is_dir)| {
                self.files
                    .get(&path_id(path))
                    .is_some_and(|node| node.dir == *is_dir)
            })
    }

    fn apply_tree(&mut self, entries: &[(PathBuf, bool)]) {
        let mut expanded = Vec::new();
        let mut selected = Vec::new();
        let mut stack: Vec<String> = self.files.children(None).map(str::to_owned).collect();
        while let Some(id) = stack.pop() {
            if self.files.is_expanded(&id) {
                expanded.push(id.clone());
            }
            if self.files.is_selected(&id) {
                selected.push(id.clone());
            }
            stack.extend(self.files.children(Some(&id)).map(str::to_owned));
        }
        let mut tree = TreeModel::new().key("files");
        for (path, is_dir) in entries {
            let id = path_id(path);
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(path_id);
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            tree.insert(
                parent.as_deref(),
                id.clone(),
                FileNode {
                    name,
                    path: id,
                    dir: *is_dir,
                    data: if *is_dir { None } else { Some(()) },
                },
            );
        }
        for id in expanded {
            if tree.contains(&id) {
                tree.set_expanded(&id, true);
            }
        }
        for id in selected {
            if tree.contains(&id) {
                tree.select(&id);
            }
        }
        self.files = tree;
        if let Some(path) = self.current.clone() {
            self.select_active(&path);
        }
    }

    pub(crate) fn update_tree_from_snapshot(&mut self, snapshot: &crate::index::Snapshot) -> bool {
        let mut entries: Vec<(PathBuf, bool)> = snapshot
            .folders
            .iter()
            .map(|path| (path.clone(), true))
            .chain(snapshot.notes.keys().map(|path| (path.clone(), false)))
            .chain(snapshot.unreadable.iter().map(|path| (path.clone(), false)))
            .collect();
        entries.sort();
        entries.dedup();
        if self.tree_matches(&entries) {
            return false;
        }
        self.apply_tree(&entries);
        true
    }
    pub(crate) fn select_active(&mut self, path: &Path) {
        let mut parent = path.parent();
        while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
            self.files.set_expanded(&path_id(p), true);
            parent = p.parent();
        }
        self.files.select(&path_id(path));
    }
    pub fn save(&mut self) -> io::Result<()> {
        self.check_recovered_disk()?;
        if self.sync.enabled() {
            crate::sync::flush(self)?;
        } else {
            self.save_local()?;
        }
        self.finish_recovery();
        Ok(())
    }
    fn save_local(&mut self) -> io::Result<()> {
        let Some(path) = self
            .current
            .as_ref()
            .and_then(|p| self.workspace.as_ref().map(|w| w.join(p)))
        else {
            return Ok(());
        };
        if self.edit.text == self.saved {
            return Ok(());
        }
        self.check_disk_before_save()?;
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        tmp.as_file()
            .set_permissions(std::fs::metadata(&path)?.permissions())?;
        tmp.write_all(self.edit.text.as_bytes())?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        history::retain_before(
            self.workspace.as_ref().unwrap(),
            Kind::Revision,
            self.current.as_ref().unwrap(),
            &self.saved,
            || {
                if std::fs::read_to_string(&path)? != self.saved {
                    return Err(io::Error::other("The note changed on disk"));
                }
                tmp.persist(&path).map(|_| ()).map_err(|e| e.error)
            },
        )?;
        self.saved = self.edit.text.clone();
        Ok(())
    }
    pub fn open_file(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        self.save()?;
        let path = path.as_ref();
        let origin = self.current.clone().filter(|current| current != path);
        let caret = self.edit.focus;
        self.load_note(path)?;
        if let Some(origin) = origin {
            self.navigation.record(origin, caret);
        }
        self.navigation.reset_offset();
        Ok(())
    }
    pub(crate) fn load_note(&mut self, path: &Path) -> io::Result<()> {
        if !path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::Error::other("Invalid file path"));
        }
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))?;
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("md"))
        {
            return Err(io::Error::other("Only Markdown files can be opened"));
        }
        let full = root.join(path);
        if std::fs::symlink_metadata(&full)?.file_type().is_symlink()
            || !full.canonicalize()?.starts_with(root.canonicalize()?)
        {
            return Err(io::Error::other(
                "File is outside workspace or is a symlink",
            ));
        }
        let text = std::fs::read_to_string(full)?;
        self.edit = TextEdit::new(&text);
        self.saved = text;
        self.current = Some(path.to_path_buf());
        self.settings = false;
        self.history = None;
        self.recents.retain(|p| p != path);
        self.recents.insert(0, path.to_path_buf());
        self.recents.truncate(32);
        self.select_active(path);
        crate::sync::capture(self);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn root() -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "munin-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn missing_file_save_failure_keeps_dirty_buffer_and_blocks_switch() {
        let p = root();
        fs::write(p.join("first.md"), "first").unwrap();
        fs::write(p.join("second.md"), "second").unwrap();
        let mut s = State::restore(Some(p.clone()), None);
        s.open_file("first.md").unwrap();
        s.edit.text = "unsaved".into();
        fs::remove_file(p.join("first.md")).unwrap();
        assert!(s.open_file("second.md").is_err());
        assert_eq!(s.edit.text, "unsaved");
        assert_eq!(s.current.as_deref(), Some(std::path::Path::new("first.md")));
        fs::remove_dir_all(p).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn save_preserves_existing_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let p = root();
        fs::write(p.join("note.md"), "old").unwrap();
        fs::set_permissions(p.join("note.md"), fs::Permissions::from_mode(0o644)).unwrap();
        let mut s = State::restore(Some(p.clone()), None);
        s.open_file("note.md").unwrap();
        s.edit.text = "new".into();
        s.save().unwrap();
        assert_eq!(
            fs::metadata(p.join("note.md"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );
        fs::remove_dir_all(p).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn unix_backslash_filename_is_preserved_in_tree() {
        let p = root();
        fs::write(p.join("back\\slash.md"), "note").unwrap();
        let mut s = State::restore(Some(p.clone()), None);
        assert!(s.files.get("back\\slash.md").is_some());
        s.open_file("back\\slash.md").unwrap();
        assert_eq!(s.edit.text, "note");
        fs::remove_dir_all(p).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn symlink_note_is_not_opened_outside_workspace() {
        let p = root();
        let external = tempfile::tempdir().unwrap();
        fs::write(external.path().join("secret.md"), "secret").unwrap();
        std::os::unix::fs::symlink(external.path().join("secret.md"), p.join("link.md")).unwrap();
        let mut s = State::restore(Some(p.clone()), None);
        assert!(s.open_file("link.md").is_err());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn opened_file_is_selected_and_parent_is_expanded() {
        let p = root();
        fs::create_dir(p.join("folder")).unwrap();
        fs::write(p.join("folder/note.md"), "").unwrap();
        let mut s = State::restore(Some(p.clone()), None);
        s.open_file("folder/note.md").unwrap();
        assert!(s.files.is_expanded("folder"));
        assert!(s.files.selected().any(|id| id == "folder/note.md"));
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn quick_open_filters_workspace_notes() {
        let p = root();
        fs::write(p.join("first.md"), "").unwrap();
        fs::write(p.join("second.md"), "").unwrap();
        let s = State::restore(Some(p.clone()), None);
        assert_eq!(
            s.find_notes("COND"),
            vec![std::path::PathBuf::from("second.md")]
        );
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn invalid_preferences_fall_back_to_system_theme() {
        let p = root();
        let path = p.join("state.json");
        fs::write(&path, "{\"theme\":99}").unwrap();
        assert_eq!(State::read_preferences(&path).theme, 0);
        fs::write(&path, "broken json").unwrap();
        assert_eq!(State::read_preferences(&path).theme, 0);
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn every_theme_survives_restarting_the_app() {
        let p = root();
        let path = p.join("state.json");
        let mut s = State::restore(None, None);
        for theme in 0..12 {
            s.theme = theme;
            s.write_preferences(&path).unwrap();
            assert_eq!(State::read_preferences(&path).theme, theme);
        }
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn preferences_round_trip() {
        let p = root();
        let settings = p.join("settings.json");
        let mut s = State::restore(Some(p.clone()), None);
        s.theme = 2;
        s.write_preferences(&settings).unwrap();
        let loaded = State::read_preferences(&settings);
        assert_eq!(loaded.workspace.as_deref(), Some(p.as_path()));
        assert_eq!(loaded.theme, 2);
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn create_rename_delete_rejects_traversal_and_collisions() {
        let p = root();
        let mut s = State::restore(Some(p.clone()), None);
        assert!(s.create_note("../escape").is_err());
        s.create_folder("folder").unwrap();
        s.create_note("folder/note").unwrap();
        assert!(p.join("folder/note.md").exists());
        assert!(s.create_note("folder/note").is_err());
        s.rename_current("renamed").unwrap();
        assert!(p.join("folder/renamed.md").exists());
        assert!(s.files.is_expanded("folder"));
        assert!(s.files.selected().any(|id| id == "folder/renamed.md"));
        s.delete_current().unwrap();
        assert!(!p.join("folder/renamed.md").exists());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn renames_update_incoming_and_outgoing_links_and_keep_history() {
        let p = root();
        fs::create_dir(p.join("folder")).unwrap();
        fs::write(
            p.join("home.md"),
            "[Target](folder/target.md#quick-start) and [Web](https://example.com/a.md)\n",
        )
        .unwrap();
        fs::write(p.join("folder/target.md"), "# Target\n[Home](../home.md)\n").unwrap();
        let mut s = State::restore(Some(p.clone()), Some("home.md".into()));
        s.rename_entry(Path::new("folder/target.md"), "renamed.md")
            .unwrap();
        assert_eq!(
            fs::read_to_string(p.join("home.md")).unwrap(),
            "[Target](folder/renamed.md#quick-start) and [Web](https://example.com/a.md)\n"
        );
        assert_eq!(
            fs::read_to_string(p.join("folder/renamed.md")).unwrap(),
            "# Target\n[Home](../home.md)\n"
        );
        assert!(p.join("folder/renamed.md").exists());
        assert!(!p.join("folder/target.md").exists());

        fs::write(
            p.join("home.md"),
            "[Target](folder/renamed.md#quick-start)\n",
        )
        .unwrap();
        s.rename_entry(Path::new("folder"), "notes").unwrap();
        assert_eq!(
            fs::read_to_string(p.join("home.md")).unwrap(),
            "[Target](notes/renamed.md#quick-start)\n"
        );
        assert_eq!(
            fs::read_to_string(p.join("notes/renamed.md")).unwrap(),
            "# Target\n[Home](../home.md)\n"
        );
        s.open_file("home.md").unwrap();
        s.open_history(history::Kind::Revision).unwrap();
        assert_eq!(s.history.as_ref().unwrap().entries.len(), 2);
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn rename_saves_dirty_open_note_before_rewriting_links() {
        let p = root();
        fs::write(p.join("a.md"), "[B](b.md)").unwrap();
        fs::write(p.join("b.md"), "").unwrap();
        let mut s = State::restore(Some(p.clone()), Some("a.md".into()));
        s.edit.text = "[B](b.md) plus unsaved".into();
        s.rename_entry(Path::new("b.md"), "c.md").unwrap();
        assert_eq!(
            fs::read_to_string(p.join("a.md")).unwrap(),
            "[B](c.md) plus unsaved"
        );
        assert_eq!(s.edit.text, "[B](c.md) plus unsaved");
        assert_eq!(s.saved, "[B](c.md) plus unsaved");
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn missing_workspace_is_not_restored() {
        assert!(
            State::restore(
                Some(std::path::PathBuf::from("/not-a-munin-workspace")),
                None
            )
            .workspace
            .is_none()
        );
    }
    #[test]
    fn switching_saves_unicode_and_conflicts_preserve_buffer() {
        let p = root();
        fs::write(p.join("one.md"), "one").unwrap();
        fs::write(p.join("two.md"), "two").unwrap();
        let mut s = State::restore(Some(p.clone()), None);
        s.open_file("one.md").unwrap();
        s.edit.text = "Žąsis 🐦".into();
        s.open_file("two.md").unwrap();
        assert_eq!(fs::read_to_string(p.join("one.md")).unwrap(), "Žąsis 🐦");
        s.edit.text = "unsaved".into();
        fs::write(p.join("two.md"), "external").unwrap();
        assert!(s.open_file("one.md").is_err());
        assert_eq!(s.edit.text, "unsaved");
        assert_eq!(fs::read_to_string(p.join("two.md")).unwrap(), "external");
        fs::remove_dir_all(p).unwrap();
    }
}
