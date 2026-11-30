use std::io;
use std::path::{Path, PathBuf};

pub fn scan_workspace(root: &Path) -> io::Result<Vec<PathBuf>> {
    scan_workspace_until(root, || false)
}

pub fn scan_workspace_until(root: &Path, cancelled: impl Fn() -> bool) -> io::Result<Vec<PathBuf>> {
    fn walk(
        root: &Path,
        relative: &Path,
        out: &mut Vec<PathBuf>,
        cancelled: &impl Fn() -> bool,
    ) -> io::Result<()> {
        for entry in std::fs::read_dir(root.join(relative))? {
            if cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Scan cancelled"));
            }
            let entry = entry?;
            if entry.file_name() == crate::sync::store::META
                || entry.file_name() == crate::attachments::DIR
            {
                continue;
            }
            let kind = entry.file_type()?;
            let path = relative.join(entry.file_name());
            if kind.is_dir() {
                walk(root, &path, out, cancelled)?;
            } else if kind.is_file()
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
    walk(root, Path::new(""), &mut paths, &cancelled)?;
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
}
