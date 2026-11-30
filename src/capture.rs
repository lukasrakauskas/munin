use crate::state::State;
use std::{
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

pub const TEMPLATE_DIR: &str = "Templates";
const DAILY_CONFIG: &str = ".munin-daily-folder";

fn local_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn folder_path(value: &str) -> io::Result<&Path> {
    let path = Path::new(value);
    if path
        .components()
        .any(|part| !matches!(part, Component::Normal(name) if name != crate::sync::store::META && name != crate::attachments::DIR))
    {
        return Err(io::Error::other("Enter a folder path inside the workspace"));
    }
    Ok(path)
}

fn ensure_folder(root: &Path, folder: &Path) -> io::Result<()> {
    let mut current = root.to_path_buf();
    for part in folder {
        current.push(part);
        match std::fs::create_dir(&current) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if !std::fs::symlink_metadata(&current)?.is_dir() {
                    return Err(io::Error::other(
                        "The daily folder contains a non-directory or symlink",
                    ));
                }
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn root(s: &State) -> io::Result<&Path> {
    s.workspace
        .as_deref()
        .ok_or_else(|| io::Error::other("Open a workspace first"))
}

pub fn daily_folder(s: &State) -> io::Result<String> {
    let path = root(s)?.join(DAILY_CONFIG);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => std::fs::read_to_string(path),
        Ok(_) => Err(io::Error::other("Invalid daily folder settings file")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok("Daily".into()),
        Err(err) => Err(err),
    }
}

pub fn set_daily_folder(s: &State, value: &str) -> io::Result<()> {
    folder_path(value)?;
    let root = root(s)?;
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(value.as_bytes())?;
    file.persist(root.join(DAILY_CONFIG))
        .map_err(|err| err.error)?;
    Ok(())
}

pub fn open_today(s: &mut State) -> io::Result<()> {
    open_daily(s, &local_date())
}

fn open_daily(s: &mut State, date: &str) -> io::Result<()> {
    let folder = daily_folder(s)?;
    let folder = folder_path(&folder)?;
    s.save()?;
    let root = root(s)?;
    ensure_folder(root, folder)?;
    let relative = folder.join(format!("{date}.md"));
    let mut file = tempfile::NamedTempFile::new_in(root.join(folder))?;
    writeln!(file, "# {date}\n")?;
    match file.persist_noclobber(root.join(&relative)) {
        Ok(_) => s.refresh()?,
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.error),
    }
    s.open_file(relative)
}

pub fn templates(s: &State) -> io::Result<Vec<PathBuf>> {
    let folder = root(s)?.join(TEMPLATE_DIR);
    match std::fs::symlink_metadata(&folder) {
        Ok(meta) if meta.is_dir() => Ok(crate::fs::scan_workspace(&folder)?
            .into_iter()
            .map(|path| Path::new(TEMPLATE_DIR).join(path))
            .collect()),
        Ok(_) => Err(io::Error::other(
            "Templates must be a folder inside the workspace",
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

pub fn create_from_template(s: &mut State, path: &Path, name: &str) -> io::Result<()> {
    s.save()?;
    if !path.starts_with(TEMPLATE_DIR) {
        return Err(io::Error::other("Select a Markdown template"));
    }
    let template = std::fs::read_to_string(s.checked_entry(path)?)?;
    let destination = s.destination(name, true)?;
    let title = destination
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    // Expand the template in one pass so fields typed into the title remain literal.
    let mut text = String::new();
    let date = local_date();
    let mut rest = template.as_str();
    while let Some((prefix, field)) = rest.split_once("{{") {
        text.push_str(prefix);
        if let Some(tail) = field.strip_prefix("title}}") {
            text.push_str(&title);
            rest = tail;
        } else if let Some(tail) = field.strip_prefix("date}}") {
            text.push_str(&date);
            rest = tail;
        } else {
            text.push_str("{{");
            rest = field;
        }
    }
    text.push_str(rest);
    s.create_note_with_text(name, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_note_is_created_once_in_the_configured_folder() {
        let workspace = tempfile::tempdir().unwrap();
        let mut state = State::restore(Some(workspace.path().into()), None);
        set_daily_folder(&state, "journal/daily").unwrap();
        open_daily(&mut state, "2026-11-30").unwrap();
        state.edit.text.push_str("Keep this");
        state.save().unwrap();
        open_daily(&mut state, "2026-11-30").unwrap();
        assert_eq!(
            state.current.as_deref(),
            Some(Path::new("journal/daily/2026-11-30.md"))
        );
        assert_eq!(state.edit.text, "# 2026-11-30\n\nKeep this");
    }

    #[test]
    fn template_expansion_preserves_bytes_and_never_overwrites() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join(TEMPLATE_DIR)).unwrap();
        let template = Path::new("Templates/plain.md");
        std::fs::write(
            workspace.path().join(template),
            "# {{title}}\r\n{{date}}\r\n",
        )
        .unwrap();
        let mut state = State::restore(Some(workspace.path().into()), None);
        create_from_template(&mut state, template, "Example").unwrap();
        assert_eq!(
            state.edit.text,
            format!("# Example\r\n{}\r\n", local_date())
        );
        assert!(create_from_template(&mut state, template, "Example").is_err());
    }
}
