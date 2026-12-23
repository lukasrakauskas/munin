use crate::{live, state::State};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use pulldown_cmark::{Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use rune::Tx;
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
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

fn resolve_relative(source: &Path, url: &str) -> Option<(PathBuf, String)> {
    let (path, fragment) = url
        .split_once('#')
        .map_or((url, ""), |(path, fragment)| (path, fragment));
    if path.is_empty() {
        return Some((source.into(), fragment.to_owned()));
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
    Some((out, fragment.to_owned()))
}

pub fn resolve(source: &Path, url: &str) -> Option<(PathBuf, Option<String>)> {
    let (path, fragment) = resolve_relative(source, url)?;
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
    {
        return None;
    }
    let fragment = if fragment.is_empty() {
        None
    } else {
        Some(
            percent_decode_str(&fragment)
                .decode_utf8()
                .ok()?
                .into_owned(),
        )
    };
    Some((path, fragment))
}

fn stem(name: &str) -> String {
    let name = name.to_lowercase();
    name.strip_suffix(".md").unwrap_or(&name).to_owned()
}

struct Named {
    note: PathBuf,
    count: usize,
}

pub struct NoteNames {
    paths: HashMap<PathBuf, PathBuf>,
    stems: HashMap<String, Named>,
}

impl NoteNames {
    pub fn new<'a>(notes: impl IntoIterator<Item = &'a PathBuf>) -> Self {
        let mut paths = HashMap::new();
        let mut stems: HashMap<String, Named> = HashMap::new();
        for note in notes {
            paths.insert(note.clone(), note.clone());
            paths
                .entry(note.with_extension(""))
                .or_insert_with(|| note.clone());
            let Some(name) = note.file_name() else {
                continue;
            };
            let rank = |path: &Path| (path.as_os_str().len(), path.to_path_buf());
            stems
                .entry(stem(&name.to_string_lossy()))
                .and_modify(|named| {
                    named.count += 1;
                    if rank(note) < rank(&named.note) {
                        named.note = note.clone();
                    }
                })
                .or_insert_with(|| Named {
                    note: note.clone(),
                    count: 1,
                });
        }
        Self { paths, stems }
    }

    pub fn resolve(&self, target: &str, source: &Path) -> Option<(PathBuf, Option<String>)> {
        let (path, fragment) = target.split_once('#').unwrap_or((target, ""));
        let fragment = (!fragment.is_empty()).then(|| fragment.to_owned());
        if path.is_empty() {
            return Some((source.to_path_buf(), fragment));
        }
        let note = self.paths.get(Path::new(path)).or_else(|| {
            let name = path.rsplit('/').next()?;
            self.stems.get(&stem(name)).map(|named| &named.note)
        })?;
        Some((note.clone(), fragment))
    }

    fn is_unique(&self, note: &Path) -> bool {
        note.file_name()
            .and_then(|name| self.stems.get(&stem(&name.to_string_lossy())))
            .is_some_and(|named| named.count == 1 && named.note == note)
    }
}

pub struct Move<'a> {
    from: &'a Path,
    to: &'a Path,
    old: NoteNames,
    new: NoteNames,
}

impl<'a> Move<'a> {
    pub fn new(from: &'a Path, to: &'a Path, moved_notes: &[PathBuf]) -> Self {
        let old: Vec<_> = moved_notes
            .iter()
            .map(|note| map_target(note, to, from).unwrap_or_else(|| note.clone()))
            .collect();
        Self {
            from,
            to,
            old: NoteNames::new(&old),
            new: NoteNames::new(moved_notes),
        }
    }
}

fn map_target(target: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    if target == from {
        return Some(to.to_path_buf());
    }
    target.strip_prefix(from).ok().map(|suffix| to.join(suffix))
}

fn rebase_url(
    old_source: &Path,
    new_source: &Path,
    from: &Path,
    to: &Path,
    url: &str,
) -> Option<String> {
    let (target, fragment) = resolve_relative(old_source, url)?;
    let moved = map_target(&target, from, to);
    if old_source == new_source && moved.is_none() {
        return None;
    }
    let target = moved.unwrap_or(target);
    let mut rewritten = relative_link(new_source, &target);
    if !fragment.is_empty() {
        rewritten.push('#');
        rewritten.push_str(&fragment);
    }
    (rewritten != url).then_some(rewritten)
}

/// Find the destination byte span of one inline Markdown link or image within its parser range.
fn destination_span(source: &str, range: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let raw = source.get(range.clone())?;
    if !raw.ends_with(')') {
        return None;
    }
    let boundary = raw.rfind("](")?;
    let mut start = range.start + boundary + 2;
    while source
        .as_bytes()
        .get(start)
        .is_some_and(u8::is_ascii_whitespace)
    {
        start += 1;
    }
    let bytes = source.as_bytes();
    if bytes.get(start) == Some(&b'<') {
        start += 1;
        let mut end = start;
        while end < range.end && bytes[end] != b'>' && bytes[end] != b'\n' {
            end += 1;
        }
        return (bytes.get(end) == Some(&b'>')).then_some(start..end);
    }
    let mut end = start;
    while end < range.end {
        match bytes[end] {
            b')' | b'\n' if end == start || bytes[end - 1] != b'\\' => break,
            b' ' | b'\t' | b'\r' | b'\n' => break,
            b'\\' => end += 2,
            _ => end += 1,
        }
    }
    let end = end.min(range.end);
    (end > start).then_some(start..end)
}

pub fn rewrite_text(
    source: &str,
    old_source: &Path,
    new_source: &Path,
    moved: &Move,
) -> Option<String> {
    let (from, to) = (moved.from, moved.to);
    let mut replacements = Vec::new();
    for (event, range) in Parser::new_ext(
        source,
        Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_WIKILINKS
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS,
    )
    .into_offset_iter()
    {
        let link_type = match &event {
            Event::Start(Tag::Link { link_type, .. })
            | Event::Start(Tag::Image { link_type, .. }) => link_type,
            _ => continue,
        };
        if matches!(link_type, LinkType::WikiLink { .. }) {
            let Some(raw) = source.get(range.clone()) else {
                continue;
            };
            let (open, close) = if range.start < range.end && source.as_bytes()[range.start] == b'!'
            {
                ("![[", "]]")
            } else {
                ("[[", "]]")
            };
            let Some(inner) = raw.strip_prefix(open).and_then(|s| s.strip_suffix(close)) else {
                continue;
            };
            let (target_and_fragment, label) = match inner.split_once('|') {
                Some((target, label)) => (target, Some(label)),
                None => (inner, None),
            };
            let (target_path, fragment) = match target_and_fragment.split_once('#') {
                Some((path, fragment)) => (path, Some(fragment)),
                None => (target_and_fragment, None),
            };
            if target_path.is_empty() {
                continue;
            }
            let Some((old_target, _)) = moved.old.resolve(target_path, old_source) else {
                continue;
            };
            let Some(new_target) = map_target(&old_target, from, to) else {
                continue;
            };
            let is_short =
                !target_path.contains('/') && !target_path.to_lowercase().ends_with(".md");
            let stem = new_target
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned());
            let replacement = if is_short && moved.new.is_unique(&new_target) {
                let stem = stem.unwrap_or_default();
                if target_path.to_lowercase() == stem.to_lowercase() {
                    target_path.to_owned()
                } else {
                    stem
                }
            } else {
                new_target.with_extension("").to_string_lossy().into_owned()
            };
            let mut new_inner = replacement;
            if let Some(fragment) = fragment {
                new_inner.push('#');
                new_inner.push_str(fragment);
            }
            if let Some(label) = label {
                new_inner.push('|');
                new_inner.push_str(label);
            }
            let rewritten = format!("{open}{new_inner}{close}");
            if rewritten != raw {
                replacements.push((range, rewritten));
            }
            continue;
        }
        let Some(span) = destination_span(source, range) else {
            continue;
        };
        if let Some(url) = rebase_url(old_source, new_source, from, to, &source[span.clone()]) {
            replacements.push((span, url));
        }
    }
    if replacements.is_empty() {
        return None;
    }
    let mut output = source.to_owned();
    for (span, url) in replacements.into_iter().rev() {
        output.replace_range(span, &url);
    }
    (output != source).then_some(output)
}

/// Move rewritten notes to the workspace revision store and replace them atomically.
fn write_rewritten(root: &Path, note: &Path, old: &str, new: &str) -> io::Result<()> {
    let full = crate::fs::markdown_file(root, note)?;
    let mut temp = tempfile::NamedTempFile::new_in(full.parent().unwrap())?;
    temp.as_file()
        .set_permissions(std::fs::metadata(&full)?.permissions())?;
    temp.write_all(new.as_bytes())?;
    temp.as_file().sync_all()?;
    crate::history::retain_before(
        root,
        crate::history::Kind::Revision,
        note,
        old.as_bytes(),
        || {
            if crate::fs::markdown_file(root, note).and_then(std::fs::read_to_string)? != old {
                return Err(io::Error::other("The note changed on disk"));
            }
            temp.persist(&full).map(|_| ()).map_err(|error| error.error)
        },
    )
}

pub type RewriteResult = (Vec<PathBuf>, Vec<(PathBuf, String)>);

pub fn rewrite_workspace_links(root: &Path, from: &Path, to: &Path) -> io::Result<RewriteResult> {
    let notes = crate::fs::scan_workspace(root)?;
    let mut changed = Vec::new();
    let mut skipped = Vec::new();
    let moved = Move::new(from, to, &notes);
    for note in &notes {
        let old_source = note
            .strip_prefix(to)
            .map(|suffix| from.join(suffix))
            .unwrap_or_else(|_| note.clone());
        let source = match crate::fs::read_markdown(root, note) {
            Ok(source) => source,
            Err(err) => {
                skipped.push((note.clone(), err.to_string()));
                continue;
            }
        };
        let Some(rewritten) = rewrite_text(&source, &old_source, note, &moved) else {
            continue;
        };
        if let Err(err) = write_rewritten(root, note, &source, &rewritten) {
            skipped.push((note.clone(), err.to_string()));
            continue;
        }
        changed.push(note.clone());
    }
    Ok((changed, skipped))
}

pub struct Heading {
    pub title: String,
    pub level: HeadingLevel,
    pub id: String,
    pub start: usize,
}

pub fn slug(title: &str) -> String {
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
}

pub fn headings(source: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut used = HashSet::new();
    let mut heading = None;
    let mut in_metadata = false;
    for (event, range) in Parser::new_ext(
        source,
        Options::ENABLE_HEADING_ATTRIBUTES
            | Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS,
    )
    .into_offset_iter()
    {
        match event {
            Event::Start(Tag::MetadataBlock(_)) => in_metadata = true,
            Event::End(TagEnd::MetadataBlock(_)) => in_metadata = false,
            Event::Start(Tag::Heading { id, level, .. }) => {
                heading = Some((level, range.start, id, String::new()));
            }
            Event::Text(text) | Event::Code(text) => {
                if !in_metadata && let Some((_, _, _, title)) = &mut heading {
                    title.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if !in_metadata && let Some((_, _, _, title)) = &mut heading {
                    title.push(' ');
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, start, explicit, title)) = heading.take() {
                    let base = explicit.map_or_else(|| slug(&title), |id| id.into_string());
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

fn follow_resolved(
    s: &mut State,
    path: PathBuf,
    fragment: Option<String>,
    tx: &mut Tx,
) -> io::Result<()> {
    let source = s
        .current
        .clone()
        .ok_or_else(|| io::Error::other("No note is open"))?;
    let same_note = path == source;
    if !same_note {
        s.open_file(&path)
            .map_err(|err| io::Error::other(format!("Could not open {}: {err}", path.display())))?;
    }
    let at = if let Some(fragment) = fragment {
        let heading = headings(&s.edit.text)
            .into_iter()
            .find(|heading| {
                heading.id.to_lowercase() == fragment.to_lowercase()
                    || heading.title.to_lowercase() == fragment.to_lowercase()
            })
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
}

pub fn follow(s: &mut State, url: &str, tx: &mut Tx) {
    if let Some(target) = url.strip_prefix("wikilink:") {
        follow_wikilink(s, target, tx);
        return;
    }
    if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:") {
        if let Err(err) = tx.open_url(url) {
            s.error = Some(err.to_string());
        }
        return;
    }
    let result = (|| {
        let source = s
            .current
            .clone()
            .ok_or_else(|| io::Error::other("No note is open"))?;
        let (path, fragment) = resolve(&source, url)
            .ok_or_else(|| io::Error::other(format!("Unsupported note link: {url}")))?;
        follow_resolved(s, path, fragment, tx)
    })();
    crate::report(s, result);
}

pub fn follow_wikilink(s: &mut State, target: &str, tx: &mut Tx) {
    let result = (|| {
        let source = s
            .current
            .clone()
            .ok_or_else(|| io::Error::other("No note is open"))?;
        let notes = s.find_notes("");
        let (path, fragment) = NoteNames::new(&notes)
            .resolve(target, &source)
            .ok_or_else(|| io::Error::other(format!("Wikilink target not found: {target}")))?;
        follow_resolved(s, path, fragment, tx)
    })();
    crate::report(s, result);
}

pub fn backlinks(s: &State) -> Vec<PathBuf> {
    s.current
        .as_deref()
        .map(|target| s.index.backlinks(target))
        .unwrap_or_default()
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
    fn renames_rebase_links_and_preserve_fragments_and_external_urls() {
        let source = "[Target](folder/target.md#quick%20start) and [Web](https://example.com/a.md)\n\
                      `[Code](folder/target.md)`\n\
                      ![Image](.munin-attachments/abc.png)\n\
                      [Title](folder/target.md \"title\")";
        let old = Path::new("home.md");
        let new = Path::new("sub/home.md");
        let rewritten = rewrite_text(
            source,
            old,
            new,
            &Move::new(
                Path::new("folder/target.md"),
                Path::new("renamed/target.md"),
                &[],
            ),
        )
        .unwrap();
        assert!(rewritten.contains("[Target](../renamed/target.md#quick%20start)"));
        assert!(rewritten.contains("[Web](https://example.com/a.md)"));
        assert!(rewritten.contains("`[Code](folder/target.md)`"));
        assert!(rewritten.contains("![Image](../.munin-attachments/abc.png)"));
        assert!(rewritten.contains("[Title](../renamed/target.md \"title\")"));
        assert_eq!(
            rewrite_text(
                source,
                old,
                old,
                &Move::new(
                    Path::new("folder/target.md"),
                    Path::new("folder/target.md"),
                    &[]
                ),
            ),
            None
        );
    }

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

    #[test]
    fn headings_ignore_yaml_metadata_block_text() {
        let source = "---\ntitle: x\n# Not a heading\nkey: [[Target]]\n---\n# Real\n";
        let items = headings(source);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Real");
        assert_eq!(items[0].id, "real");
    }

    #[test]
    fn wikilinks_resolve_exact_path_case_insensitive_stem_and_tie_break() {
        let notes = vec![
            PathBuf::from("folder/Target.md"),
            PathBuf::from("a/Target.md"),
            PathBuf::from("b/Unique.md"),
            PathBuf::from("c/Unique.md"),
            PathBuf::from("z/Tie.md"),
            PathBuf::from("a/Tie.md"),
            PathBuf::from("Release v1.md"),
            PathBuf::from("docs/Release v1.2.md"),
        ];
        let source = Path::new("folder/Source.md");
        let names = NoteNames::new(&notes);
        assert_eq!(
            names.resolve("folder/Target", source),
            Some((PathBuf::from("folder/Target.md"), None))
        );
        assert_eq!(
            names.resolve("folder/Target.md", source),
            Some((PathBuf::from("folder/Target.md"), None))
        );
        assert_eq!(
            names.resolve("TARGET", source),
            Some((PathBuf::from("a/Target.md"), None))
        );
        assert_eq!(
            names.resolve("Unique", source),
            Some((PathBuf::from("b/Unique.md"), None))
        );
        assert_eq!(
            names.resolve("Tie", source),
            Some((PathBuf::from("a/Tie.md"), None))
        );
        assert_eq!(
            names.resolve("Target#My Heading", source),
            Some((PathBuf::from("a/Target.md"), Some("My Heading".into())))
        );
        assert_eq!(
            names.resolve("#Intro", source),
            Some((source.into(), Some("Intro".into())))
        );
        assert_eq!(
            names.resolve("release v1.2", source),
            Some((PathBuf::from("docs/Release v1.2.md"), None))
        );
        assert_eq!(names.resolve("release v1.3", source), None);
        assert_eq!(names.resolve("Missing", source), None);
    }

    #[test]
    fn wikilinks_rewrite_on_move_keep_fragments_labels_and_code() {
        let source = "---\nref: [[folder/Note]]\n---\n[[Note#Heading|Label]] [[folder/Note#H]] [[#Local]] `[[folder/Note]]`\n```\n[[folder/Note]]\n```\n";
        let notes = vec![PathBuf::from("notes/Note.md"), PathBuf::from("Top.md")];
        let rewritten = rewrite_text(
            source,
            Path::new("Top.md"),
            Path::new("Top.md"),
            &Move::new(Path::new("folder"), Path::new("notes"), &notes),
        )
        .unwrap();
        assert_eq!(
            rewritten,
            "---\nref: [[folder/Note]]\n---\n[[Note#Heading|Label]] [[notes/Note#H]] [[#Local]] `[[folder/Note]]`\n```\n[[folder/Note]]\n```\n"
        );
        let unique = vec![PathBuf::from("folder/New.md"), PathBuf::from("Top.md")];
        assert_eq!(
            rewrite_text(
                "[[Old#H|L]]",
                Path::new("Top.md"),
                Path::new("Top.md"),
                &Move::new(
                    Path::new("folder/Old.md"),
                    Path::new("folder/New.md"),
                    &unique
                ),
            )
            .unwrap(),
            "[[New#H|L]]"
        );
        assert_eq!(
            rewrite_text(
                "[[folder/Old#H]]",
                Path::new("Top.md"),
                Path::new("Top.md"),
                &Move::new(
                    Path::new("folder/Old.md"),
                    Path::new("folder/New.md"),
                    &unique
                ),
            )
            .unwrap(),
            "[[folder/New#H]]"
        );
        let ambiguous = vec![
            PathBuf::from("folder/New.md"),
            PathBuf::from("other/New.md"),
        ];
        assert_eq!(
            rewrite_text(
                "[[Old#H|L]]",
                Path::new("Source.md"),
                Path::new("Source.md"),
                &Move::new(
                    Path::new("folder/Old.md"),
                    Path::new("folder/New.md"),
                    &ambiguous
                ),
            )
            .unwrap(),
            "[[folder/New#H|L]]"
        );
    }

    #[test]
    fn workspace_rewrite_continues_after_non_utf8_note() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a-bad.md"), [0xff, 0xfe]).unwrap();
        std::fs::write(
            dir.path().join("b-link.md"),
            "[Target](target.md) and [[target]]",
        )
        .unwrap();
        std::fs::write(dir.path().join("renamed.md"), "").unwrap();
        let (changed, skipped) =
            rewrite_workspace_links(dir.path(), Path::new("target.md"), Path::new("renamed.md"))
                .unwrap();
        assert_eq!(changed, vec![PathBuf::from("b-link.md")]);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, PathBuf::from("a-bad.md"));
        assert!(!skipped[0].1.is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("b-link.md")).unwrap(),
            "[Target](renamed.md) and [[renamed]]"
        );
    }

    #[test]
    fn rename_skips_unreadable_note_but_refreshes_buffer_and_completes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a-bad.md"), [0xff, 0xfe]).unwrap();
        std::fs::write(
            dir.path().join("b-link.md"),
            "[Target](target.md) and [[target#Start|T]]",
        )
        .unwrap();
        std::fs::write(dir.path().join("target.md"), "# Start\nBody").unwrap();
        let mut state = State::restore(Some(dir.path().into()), Some("b-link.md".into()));
        let error = state
            .rename_entry(Path::new("target.md"), "renamed.md")
            .unwrap_err()
            .to_string();
        assert!(error.contains("a-bad.md"));
        assert!(!error.contains("b-link.md"));
        assert!(dir.path().join("renamed.md").exists());
        assert!(!dir.path().join("target.md").exists());
        assert_eq!(
            state.edit.text,
            "[Target](renamed.md) and [[renamed#Start|T]]"
        );
        assert_eq!(state.saved, state.edit.text);
    }

    #[test]
    fn wikilink_follow_uses_prefix_matches_heading_id_and_title_and_reports_missing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("home.md"), "Home").unwrap();
        std::fs::write(
            dir.path().join("note.md"),
            "# Quick Start\n\n## Target Heading\n\nBody\n",
        )
        .unwrap();
        let state = State::restore(Some(dir.path().into()), Some("home.md".into()));
        let mut runtime = rune::Runtime::new(
            state,
            crate::view,
            (1000.0, 700.0),
            rune::Env::new(false, 1.0),
        );
        runtime.update(|s, tx| {
            follow(s, "wikilink:note#target heading", tx);
            assert_eq!(s.current.as_deref(), Some(Path::new("note.md")));
            assert!(s.error.is_none());
            assert_eq!(s.edit.focus, "# Quick Start\n\n".len());
            follow(s, "wikilink:home", tx);
            assert_eq!(s.current.as_deref(), Some(Path::new("home.md")));
            follow(s, "wikilink:note#QUICK-START", tx);
            assert_eq!(s.current.as_deref(), Some(Path::new("note.md")));
            assert_eq!(s.edit.focus, 0);
            follow(s, "wikilink:#Target Heading", tx);
            assert_eq!(s.current.as_deref(), Some(Path::new("note.md")));
            assert_eq!(s.edit.focus, "# Quick Start\n\n".len());
            assert!(s.error.is_none());
            follow_wikilink(s, "missing", tx);
            assert!(s.error.as_ref().unwrap().contains("missing"));
            assert_eq!(s.current.as_deref(), Some(Path::new("note.md")));
        });
    }
}
