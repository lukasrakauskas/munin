use crate::{live, state::State};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use rune::Tx;
use std::{
    collections::HashSet,
    io,
    path::{Component, Path, PathBuf},
};

const PATH_SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'(')
    .add(b')')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b':')
    .add(b'&');

pub fn relative_link(source: &Path, target: &Path) -> String {
    let from = source.parent().unwrap_or(Path::new(""));
    let common = from
        .iter()
        .zip(target.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let up = from.iter().skip(common).map(|_| "..".to_owned());
    let down = target
        .iter()
        .skip(common)
        .map(|part| utf8_percent_encode(&part.to_string_lossy(), PATH_SEGMENT).to_string());
    up.chain(down).collect::<Vec<_>>().join("/")
}

pub fn resolve(source: &Path, url: &str) -> Option<(PathBuf, Option<String>)> {
    let (path, fragment) = url
        .split_once('#')
        .map_or((url, None), |(path, fragment)| (path, Some(fragment)));
    let fragment = match fragment.filter(|value| !value.is_empty()) {
        Some(value) => Some(percent_decode_str(value).decode_utf8().ok()?.into_owned()),
        None => None,
    };
    if path.is_empty() {
        return Some((source.into(), fragment));
    }
    if path.starts_with('/') || path.contains([':', '?']) {
        return None;
    }
    let mut out = source.parent()?.to_path_buf();
    for part in path.split('/') {
        let part = percent_decode_str(part).decode_utf8().ok()?;
        match part.as_ref() {
            "." => {}
            ".." => {
                if !out.pop() {
                    return None;
                }
            }
            _ => {
                if part.is_empty()
                    || part.contains(['/', '\\', '\0'])
                    || !matches!(
                        Path::new(part.as_ref()).components().next(),
                        Some(Component::Normal(_))
                    )
                    || part == crate::sync::store::META
                {
                    return None;
                }
                out.push(part.as_ref());
            }
        }
    }
    out.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        .then_some((out, fragment))
}

pub struct Heading {
    pub title: String,
    pub level: HeadingLevel,
    pub id: String,
    pub start: usize,
}

pub fn headings(source: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut used = HashSet::new();
    let mut heading = None;
    for (event, range) in Parser::new_ext(
        source,
        Options::ENABLE_HEADING_ATTRIBUTES | Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    )
    .into_offset_iter()
    {
        match event {
            Event::Start(Tag::Heading { id, level, .. }) => {
                heading = Some((level, range.start, id, String::new()));
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, _, _, title)) = &mut heading {
                    title.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, _, _, title)) = &mut heading {
                    title.push(' ');
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, start, explicit, title)) = heading.take() {
                    let base = explicit.map(|id| id.into_string()).unwrap_or_else(|| {
                        title
                            .to_lowercase()
                            .chars()
                            .filter_map(|c| match c {
                                '-' | '_' => Some(c),
                                c if c.is_alphanumeric() => Some(c),
                                c if c.is_whitespace() => Some('-'),
                                _ => None,
                            })
                            .collect()
                    });
                    let mut id = base.clone();
                    let mut suffix = 1;
                    while !used.insert(id.clone()) {
                        id = format!("{base}-{suffix}");
                        suffix += 1;
                    }
                    out.push(Heading {
                        id,
                        start,
                        title,
                        level,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

pub fn reveal(s: &mut State, at: usize, tx: &mut Tx) {
    live::blur(s);
    s.edit.set_caret(at);
    if let Some(range) = live::blocks(&s.edit.text)
        .into_iter()
        .find(|range| range.contains(&at))
    {
        let key = format!("live-block-{}", range.start);
        tx.scroll_key_to(key.clone(), 16.0);
        tx.focus(key, false);
    } else {
        tx.scroll_to_y("editor-scroll", 0.0);
    }
}

pub fn follow(s: &mut State, url: &str, tx: &mut Tx) {
    if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:") {
        if let Err(err) = tx.open_url(url) {
            s.error = Some(err.to_string());
        }
        return;
    }
    let result = (|| {
        let source = s
            .current
            .as_ref()
            .ok_or_else(|| io::Error::other("No note is open"))?;
        let (path, fragment) = resolve(source, url)
            .ok_or_else(|| io::Error::other(format!("Unsupported note link: {url}")))?;
        let same_note = &path == source;
        if !same_note {
            s.open_file(&path).map_err(|err| {
                io::Error::other(format!("Could not open {}: {err}", path.display()))
            })?;
        }
        let at = if let Some(fragment) = fragment {
            let heading = headings(&s.edit.text)
                .into_iter()
                .find(|heading| heading.id == fragment)
                .ok_or_else(|| {
                    io::Error::other(format!(
                        "Heading #{fragment} was not found in {}",
                        path.display()
                    ))
                })?;
            heading.start
        } else {
            0
        };
        if same_note {
            s.navigation.record(path, s.edit.focus);
        }
        reveal(s, at, tx);
        Ok(())
    })();
    crate::report(s, result);
}

pub fn backlinks(s: &State) -> Vec<PathBuf> {
    let (Some(workspace), Some(target)) = (&s.workspace, &s.current) else {
        return Vec::new();
    };
    s.find_notes("")
        .into_iter()
        .filter(|path| {
            path != target
                && std::fs::read_to_string(workspace.join(path)).is_ok_and(|text| {
                    Parser::new_ext(&text, Options::ENABLE_TABLES).any(|event| {
                        matches!(event, Event::Start(Tag::Link { dest_url, .. })
                    if resolve(path, &dest_url).is_some_and(|(note, _)| note == *target))
                    })
                })
        })
        .collect()
}

pub fn insert(doc: &mut rune::TextEdit, source: &Path, target: &Path) {
    let (start, end) = doc.range();
    let text = if start == end {
        target.file_stem().unwrap_or_default().to_string_lossy()
    } else {
        doc.text[start..end].into()
    };
    let label = text
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    doc.insert(&format!("[{label}]({})", relative_link(source, target)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_wraps_a_full_source_selection_and_undo_restores_it() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.md"), "Text to link.").unwrap();
        std::fs::write(root.path().join("b.md"), "# Target").unwrap();
        let state = State::restore(Some(root.path().into()), Some("a.md".into()));
        let mut runtime = rune::Runtime::new(
            state,
            crate::view,
            (1000.0, 700.0),
            rune::Env::new(false, 1.0),
        );
        runtime.update(|s, tx| {
            live::whole(s, false);
            s.edit.set_selection(0, 4);
            crate::launcher::open(s, crate::launcher::Scope::Actions);
            s.launcher.query = rune::TextEdit::new("Insert link to note");
            crate::launcher::choose(s, 0, tx);
            assert!(s.live.full);
            assert_eq!(s.edit.range(), (0, 4));
            s.launcher.query = rune::TextEdit::new("b.md");
            crate::launcher::choose(s, 0, tx);
            assert_eq!(s.edit.text, "[Text](b.md) to link.");
            live::history(s, false, tx);
            assert_eq!(s.edit.text, "Text to link.");
        });
    }

    #[test]
    fn links_round_trip_relative_encoded_paths_and_reject_escape() {
        let source = Path::new("notes/sub/Index.md");
        let target = Path::new("other/Žąsis (test)#.md");
        let link = relative_link(source, target);
        assert!(link.starts_with("../../other/"));
        assert_eq!(resolve(source, &link), Some((target.into(), None)));
        assert_eq!(
            resolve(source, "#quick%20start"),
            Some((source.into(), Some("quick start".into())))
        );
        assert!(resolve(source, "../../../outside.md").is_none());
        assert!(resolve(source, "../../%2foutside.md").is_none());
    }

    #[test]
    fn heading_fragments_include_duplicate_and_explicit_names() {
        let source = "# Quick **start**\n\n## Quick start\n\nCustom {#chosen}\n======\n";
        let items = headings(source);
        assert_eq!(
            items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["quick-start", "quick-start-1", "chosen"]
        );
        assert_eq!(&source[items[1].start..items[1].start + 2], "##");
    }
}
