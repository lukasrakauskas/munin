use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

const IGNORED_FOLDERS: &[&str] = &["node_modules", "target", "vendor"];

pub fn ignored(name: &OsStr, is_dir: bool) -> bool {
    name.to_string_lossy().starts_with('.')
        || (is_dir
            && IGNORED_FOLDERS
                .iter()
                .any(|ignored| name == OsStr::new(ignored)))
}

pub fn scan_workspace(root: &Path) -> io::Result<Vec<PathBuf>> {
    scan_workspace_until(root, || false)
}

pub fn scan_workspace_until(root: &Path, cancelled: impl Fn() -> bool) -> io::Result<Vec<PathBuf>> {
    scan(root, cancelled, true)
}

pub fn scan_workspace_all(root: &Path) -> io::Result<Vec<PathBuf>> {
    scan(root, || false, false)
}

fn scan(root: &Path, cancelled: impl Fn() -> bool, skip_ignored: bool) -> io::Result<Vec<PathBuf>> {
    fn walk(
        root: &Path,
        relative: &Path,
        out: &mut Vec<PathBuf>,
        cancelled: &impl Fn() -> bool,
        skip_ignored: bool,
    ) -> io::Result<()> {
        let entries = match std::fs::read_dir(root.join(relative)) {
            Ok(entries) => entries,
            Err(_) if skip_ignored && !relative.as_os_str().is_empty() => return Ok(()),
            Err(error) => return Err(error),
        };
        for entry in entries {
            if cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Scan cancelled"));
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) if skip_ignored => continue,
                Err(error) => return Err(error),
            };
            let name = entry.file_name();
            if name == crate::sync::store::META || name == crate::attachments::DIR {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(_) if skip_ignored => continue,
                Err(error) => return Err(error),
            };
            let path = relative.join(&name);
            if kind.is_dir() {
                if skip_ignored && ignored(&name, true) {
                    continue;
                }
                walk(root, &path, out, cancelled, skip_ignored)?;
            } else if kind.is_file()
                && !(skip_ignored && ignored(&name, false))
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("md"))
            {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    walk(root, Path::new(""), &mut paths, &cancelled, skip_ignored)?;
    paths.sort();
    Ok(paths)
}

pub fn markdown_file(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    if !relative
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
    {
        return Err(io::Error::other("Expected a Markdown path"));
    }
    let mut full = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(io::Error::other("Invalid workspace path"));
        };
        if name == crate::sync::store::META || name == crate::attachments::DIR {
            return Err(io::Error::other("Workspace metadata is private"));
        }
        full.push(name);
        if std::fs::symlink_metadata(&full)?.file_type().is_symlink() {
            return Err(io::Error::other("Workspace path contains a symlink"));
        }
    }
    if !std::fs::metadata(&full)?.is_file() {
        return Err(io::Error::other("Expected a regular Markdown file"));
    }
    Ok(full)
}

pub fn read_markdown(root: &Path, relative: &Path) -> io::Result<String> {
    std::fs::read_to_string(markdown_file(root, relative)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_finds_nested_unicode_markdown_only() {
        let root = std::env::temp_dir().join(format!("munin-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("rašymas")).unwrap();
        std::fs::write(root.join("rašymas/žodis.md"), "labas").unwrap();
        std::fs::write(root.join("other.txt"), "ignored").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        assert_eq!(
            scan_workspace(&root).unwrap(),
            vec![PathBuf::from("rašymas/žodis.md")]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scan_skips_hidden_and_ignored_folders_except_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join(".hidden/secret.md"), "hidden").unwrap();
        std::fs::write(root.join(".secret.md"), "hidden").unwrap();
        for folder in ["node_modules", "target", "vendor"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join("note.md"), "ignored").unwrap();
        }
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/keep.md"), "keep").unwrap();
        assert_eq!(
            scan_workspace(root).unwrap(),
            vec![PathBuf::from("notes/keep.md")]
        );
        std::fs::create_dir_all(root.join("target/inside")).unwrap();
        std::fs::write(root.join("target/inside/root-note.md"), "root").unwrap();
        assert_eq!(
            scan_workspace(&root.join("target")).unwrap(),
            vec![
                PathBuf::from("inside/root-note.md"),
                PathBuf::from("note.md"),
            ]
        );
        assert_eq!(
            scan_workspace_all(root).unwrap(),
            vec![
                PathBuf::from(".hidden/secret.md"),
                PathBuf::from(".secret.md"),
                PathBuf::from("node_modules/note.md"),
                PathBuf::from("notes/keep.md"),
                PathBuf::from("target/inside/root-note.md"),
                PathBuf::from("target/note.md"),
                PathBuf::from("vendor/note.md"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_subfolder_is_skipped_for_display_but_fails_a_complete_scan() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("locked")).unwrap();
        std::fs::write(root.join("locked/secret.md"), "secret").unwrap();
        std::fs::write(root.join("note.md"), "note").unwrap();
        std::fs::set_permissions(root.join("locked"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let scanned = scan_workspace(root).unwrap();
        let complete = scan_workspace_all(root);
        std::fs::set_permissions(root.join("locked"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        assert_eq!(scanned, vec![PathBuf::from("note.md")]);
        assert!(complete.is_err());
    }
}
