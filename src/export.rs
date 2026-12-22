use crate::{attachments, links, state::State};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use pulldown_cmark::{CowStr, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd, html};
use rune::{FileDialogOptions, Tx};
use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    ops::Range,
    path::{Path, PathBuf},
};

const CSS: &str = r#":root {
  color-scheme: light dark;
  --bg: #ffffff;
  --fg: #1f2328;
  --muted: #59636e;
  --border: #d1d9e0;
  --code-bg: #f6f8fa;
  --accent: #0969da;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #0d1117;
    --fg: #e6edf3;
    --muted: #8b949e;
    --border: #30363d;
    --code-bg: #161b22;
    --accent: #58a6ff;
  }
}
html {
  background: var(--bg);
  color: var(--fg);
  font-family: system-ui, -apple-system, "Segoe UI", sans-serif;
  line-height: 1.65;
}
body {
  max-width: 46rem;
  margin: 0 auto;
  padding: 2rem 1.25rem 4rem;
}
h1, h2, h3, h4, h5, h6 {
  line-height: 1.25;
  margin: 1.6em 0 0.6em;
}
a {
  color: var(--accent);
}
img {
  max-width: 100%;
  height: auto;
}
pre {
  overflow-x: auto;
  padding: 1rem;
  background: var(--code-bg);
  border: 1px solid var(--border);
  border-radius: 6px;
}
code {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 0.9em;
  background: var(--code-bg);
  padding: 0.15em 0.35em;
  border-radius: 4px;
}
pre code {
  padding: 0;
  background: none;
}
blockquote {
  margin: 1rem 0;
  padding: 0.25rem 1rem;
  border-left: 4px solid var(--border);
  color: var(--muted);
}
table {
  width: 100%;
  border-collapse: collapse;
  margin: 1rem 0;
}
th, td {
  border: 1px solid var(--border);
  padding: 0.4rem 0.65rem;
  text-align: left;
  vertical-align: top;
}
th {
  background: var(--code-bg);
}
hr {
  border: 0;
  border-top: 1px solid var(--border);
  margin: 2rem 0;
}
li:has(> input[type="checkbox"]) {
  list-style: none;
  margin-left: -1.35rem;
}
input[type="checkbox"] {
  margin-right: 0.45rem;
}
@media print {
  :root {
    color-scheme: light;
    --bg: #ffffff;
    --fg: #000000;
    --muted: #333333;
    --border: #999999;
    --code-bg: #f5f5f5;
    --accent: #000000;
  }
  html, body {
    background: #ffffff;
    color: #000000;
  }
  body {
    max-width: none;
    margin: 0;
    padding: 0;
    font-size: 11pt;
    line-height: 1.5;
  }
  a {
    color: #000000;
    text-decoration: underline;
  }
  h1, h2, h3, h4, h5, h6 {
    break-after: avoid;
  }
  pre, blockquote, table, img {
    break-inside: avoid;
  }
  pre {
    white-space: pre-wrap;
  }
  @page {
    margin: 1.8cm;
  }
}
"#;

pub fn begin(s: &mut State, tx: &mut Tx) {
    let Some(note) = s.current.clone() else {
        s.error = Some("Open a note first".into());
        return;
    };
    let file_name = format!(
        "{}.html",
        note.file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .unwrap_or("note")
    );
    tx.save_file(
        FileDialogOptions {
            title: "Export note as HTML".into(),
            directory: s.workspace.clone(),
            file_name: Some(file_name),
            ..Default::default()
        }
        .filter("HTML", &["html"]),
        |s, answer, _| match answer {
            Ok(Some(path)) => {
                let result = export(s, &path);
                crate::report(s, result);
            }
            Ok(None) => {}
            Err(error) => crate::report(s, Err(io::Error::other(error.to_string()))),
        },
    );
}

pub fn export(s: &mut State, destination: &Path) -> io::Result<()> {
    let note = s
        .current
        .as_deref()
        .ok_or_else(|| io::Error::other("Open a note first"))?;
    let source = s.edit.text.clone();
    let document = document(&source, s.workspace.as_deref(), note, &s.find_notes(""));
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(document.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(destination).map_err(|e| e.error)?;
    Ok(())
}

fn document(source: &str, root: Option<&Path>, note: &Path, notes: &[PathBuf]) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let parsed: Vec<(Event, Range<usize>)> = Parser::new_ext(source, options)
        .into_offset_iter()
        .collect();
    let headings = links::headings(source);
    let title = headings
        .iter()
        .find(|heading| heading.level == HeadingLevel::H1 && !heading.title.is_empty())
        .map(|heading| heading.title.clone())
        .unwrap_or_else(|| {
            note.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .filter(|stem| !stem.is_empty())
                .unwrap_or_else(|| "Note".into())
        });
    let ids: HashMap<usize, String> = headings
        .into_iter()
        .map(|heading| (heading.start, heading.id))
        .collect();
    let events = transform(&parsed, root, note, &links::NoteNames::new(notes), &ids);
    let mut body = String::new();
    html::push_html(&mut body, events.into_iter());
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>\n{CSS}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        escape(&title)
    )
}

fn transform<'a>(
    parsed: &'a [(Event<'a>, Range<usize>)],
    root: Option<&Path>,
    note: &Path,
    notes: &links::NoteNames,
    ids: &HashMap<usize, String>,
) -> Vec<Event<'a>> {
    let mut out = Vec::new();
    let mut links = Vec::new();
    let mut index = 0;
    while index < parsed.len() {
        let (event, range) = &parsed[index];
        match event {
            Event::Start(Tag::MetadataBlock(_)) => {
                index += 1;
                while index < parsed.len() {
                    let (event, _) = &parsed[index];
                    index += 1;
                    if matches!(event, Event::End(TagEnd::MetadataBlock(_))) {
                        break;
                    }
                }
                continue;
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                out.push(Event::Text(html.clone()));
            }
            Event::Start(Tag::Heading {
                level,
                id,
                classes,
                attrs,
            }) => {
                let id = ids
                    .get(&range.start)
                    .map(|id| CowStr::from(id.clone()))
                    .or_else(|| id.clone());
                out.push(Event::Start(Tag::Heading {
                    level: *level,
                    id,
                    classes: classes.clone(),
                    attrs: attrs.clone(),
                }));
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                if let LinkType::WikiLink { .. } = link_type {
                    let target = wikilink_target(note, dest_url, notes);
                    links.push(target.is_none());
                    if let Some(target) = target {
                        out.push(Event::Start(Tag::Link {
                            link_type: LinkType::Inline,
                            dest_url: target.into(),
                            title: title.clone(),
                            id: id.clone(),
                        }));
                    }
                } else if dangerous(dest_url) {
                    links.push(true);
                } else {
                    links.push(false);
                    let dest_url = html_target(note, dest_url)
                        .map(CowStr::from)
                        .unwrap_or_else(|| dest_url.clone());
                    out.push(Event::Start(Tag::Link {
                        link_type: *link_type,
                        dest_url,
                        title: title.clone(),
                        id: id.clone(),
                    }));
                }
            }
            Event::End(TagEnd::Link) => {
                if !links.pop().unwrap_or(false) {
                    out.push(Event::End(TagEnd::Link));
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let mut alt = String::new();
                let mut depth = 1usize;
                index += 1;
                while index < parsed.len() && depth > 0 {
                    let (event, _) = &parsed[index];
                    match event {
                        Event::Start(Tag::Image { .. }) => depth += 1,
                        Event::End(TagEnd::Image) => depth -= 1,
                        Event::Text(text) | Event::Code(text) => alt.push_str(text),
                        Event::Html(text) | Event::InlineHtml(text) => alt.push_str(text),
                        Event::SoftBreak | Event::HardBreak => alt.push(' '),
                        _ => {}
                    }
                    index += 1;
                }
                push_image(&mut out, root, note, dest_url, &alt);
                continue;
            }
            event => out.push(event.clone()),
        }
        index += 1;
    }
    out
}

fn push_image<'a>(
    out: &mut Vec<Event<'a>>,
    root: Option<&Path>,
    note: &Path,
    url: &str,
    alt: &str,
) {
    if let Some(key) = attachments::key_for(note, url) {
        if let Some(root) = root
            && let Some(bytes) = load_attachment(root, &key)
        {
            let mime = if key.ends_with(".png") {
                "image/png"
            } else {
                "image/jpeg"
            };
            out.push(Event::Html(
                format!(
                    "<img src=\"data:{mime};base64,{}\" alt=\"{}\">",
                    STANDARD.encode(&bytes),
                    escape(alt)
                )
                .into(),
            ));
        } else {
            out.push(Event::Text(alt.to_owned().into()));
        }
        return;
    }
    if dangerous(url) {
        out.push(Event::Text(alt.to_owned().into()));
    } else {
        out.push(Event::Html(
            format!("<a href=\"{}\">{}</a>", escape(url), escape(alt)).into(),
        ));
    }
}

fn load_attachment(root: &Path, key: &str) -> Option<Vec<u8>> {
    let path = attachments::image_path(root, key, false).ok()?;
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || meta.len() > attachments::MAX_BYTES as u64
    {
        return None;
    }
    let bytes = attachments::read_bounded(&path).ok()?;
    attachments::verify(key, &bytes).ok()?;
    Some(bytes)
}

fn dangerous(url: &str) -> bool {
    let cleaned: String = url
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
        .collect();
    let lower = cleaned.to_ascii_lowercase();
    lower.starts_with("javascript:") || lower.starts_with("data:") || lower.starts_with("vbscript:")
}

fn html_target(source: &Path, url: &str) -> Option<String> {
    links::resolve(source, url)?;
    let (path, fragment) = url
        .split_once('#')
        .map_or((url, None), |(path, fragment)| (path, Some(fragment)));
    let extension = path.get(path.len().checked_sub(3)?..)?;
    if !extension.eq_ignore_ascii_case(".md") {
        return None;
    }
    let stem = &path[..path.len() - 3];
    Some(match fragment {
        Some(fragment) => format!("{stem}.html#{fragment}"),
        None => format!("{stem}.html"),
    })
}

fn wikilink_target(source: &Path, target: &str, notes: &links::NoteNames) -> Option<String> {
    let (path, fragment) = notes.resolve(target, source)?;
    let fragment = fragment.map(|fragment| links::slug(&fragment));
    if path == source {
        return Some(format!("#{}", fragment.unwrap_or_default()));
    }
    let url = html_target(source, &links::relative_link(source, &path))?;
    Some(match fragment {
        Some(fragment) => format!("{url}#{fragment}"),
        None => url,
    })
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, FileDialogKind, Runtime};

    #[test]
    fn escapes_raw_html_title_and_dangerous_links() {
        let source = "# Hello & World\n\n<script>alert(1)</script>\n\nInline <img src=x onerror=alert(2)> text.\n\n[js](javascript:alert(1)) [data](data:text/html;base64,xxxx) [vb](vbscript:msgbox) [safe](https://example.com)\n";
        let html = document(source, None, Path::new("Note.md"), &[]);
        assert!(html.contains("<title>Hello &amp; World</title>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;img src=x onerror=alert(2)&gt;"));
        assert!(!html.contains("href=\"javascript:"));
        assert!(!html.contains("href=\"data:"));
        assert!(!html.contains("href=\"vbscript:"));
        assert!(html.contains("href=\"https://example.com\""));
        let fallback = document("body", None, Path::new("A & B.md"), &[]);
        assert!(fallback.contains("<title>A &amp; B</title>"));
    }

    #[test]
    fn embeds_attachments_and_links_other_images() {
        let root = tempfile::tempdir().unwrap();
        let (key, bytes) = attachments::test_png(64);
        attachments::install(root.path(), &key, &bytes).unwrap();
        let missing = format!("{}.png", "a".repeat(64));
        let source = format!(
            "![Alt text]({}/{key})\n\n![Missing alt]({}/{missing})\n\n![Remote](https://example.com/pic.png)\n\n![Bad](data:image/png;base64,xxxx)",
            attachments::DIR,
            attachments::DIR,
        );
        let html = document(&source, Some(root.path()), Path::new("note.md"), &[]);
        let data = STANDARD.encode(&bytes);
        assert!(html.contains(&format!(
            "<img src=\"data:image/png;base64,{data}\" alt=\"Alt text\">"
        )));
        assert_eq!(html.matches("<img ").count(), 1);
        assert!(html.contains("Missing alt"));
        assert!(!html.contains(&missing));
        assert!(html.contains("<a href=\"https://example.com/pic.png\">Remote</a>"));
        assert!(html.contains("Bad"));
        assert!(!html.contains("base64,xxxx"));
    }

    #[test]
    fn exports_unsaved_buffer_without_changing_the_note() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("note.md"), "saved text").unwrap();
        let mut state = State::restore(Some(root.path().into()), Some("note.md".into()));
        state.edit.text = "# Unsaved\n\nbuffer text".into();
        let destination = root.path().join("note.html");
        export(&mut state, &destination).unwrap();
        let html = fs::read_to_string(&destination).unwrap();
        assert!(html.contains("Unsaved"));
        assert!(html.contains("buffer text"));
        assert_eq!(
            fs::read_to_string(root.path().join("note.md")).unwrap(),
            "saved text"
        );
        assert_eq!(state.edit.text, "# Unsaved\n\nbuffer text");
    }

    #[test]
    fn heading_ids_match_links_and_front_matter_is_omitted() {
        let source = "---\ntitle: Front\n---\n\n# Quick **start**\n\n## Quick start\n\nCustom {#chosen}\n======\n\n[moved](other.md#quick%20start)\n";
        let html = document(source, None, Path::new("note.md"), &[]);
        let all: Vec<_> = links::headings(source)
            .into_iter()
            .map(|heading| heading.id)
            .collect();
        assert_eq!(all, ["quick-start", "quick-start-1", "chosen"]);
        for id in ["quick-start", "quick-start-1", "chosen"] {
            assert!(html.contains(&format!("id=\"{id}\"")));
        }
        assert!(!html.contains("Front"));
        assert!(html.contains("href=\"other.html#quick%20start\""));
        assert!(html.contains("<title>Quick start</title>"));
    }

    #[test]
    fn wikilinks_become_relative_html_links_and_unknown_targets_stay_text() {
        let notes = [
            PathBuf::from("home.md"),
            PathBuf::from("Projects/My plan.md"),
        ];
        let html = document(
            "[[My plan#Next|the plan]] [[#Here]] [[Missing]]",
            None,
            Path::new("home.md"),
            &notes,
        );
        assert!(html.contains("<a href=\"Projects/My%20plan.html#next\">the plan</a>"));
        assert!(html.contains("<a href=\"#here\">"));
        assert!(html.contains("Missing"));
        assert_eq!(html.matches("<a ").count(), 2);
    }

    #[test]
    fn save_dialog_exports_runtime_buffer_and_reports_errors() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("note.md"), "saved").unwrap();
        let mut state = State::restore(Some(root.path().into()), Some("note.md".into()));
        state.edit.text = "# Dialog\n\nunsaved dialog body".into();
        let mut runtime = Runtime::new(state, crate::view, (1000.0, 700.0), Env::new(false, 1.0));
        runtime.frame(0.0);
        let disabled = State::restore(None, None);
        assert!(
            !crate::commands::registry()
                .into_iter()
                .find(|command| command.action == crate::commands::Action::ExportHtml)
                .unwrap()
                .enabled(&disabled)
        );
        runtime.update(|s, tx| {
            crate::commands::dispatch(s, crate::commands::Action::ExportHtml, tx);
        });
        let (kind, options) = runtime.file_dialog().expect("save dialog");
        assert_eq!(kind, FileDialogKind::Save);
        assert_eq!(options.file_name.as_deref(), Some("note.html"));
        let destination = root.path().join("dialog.html");
        runtime
            .resolve_file_dialog(Some(destination.clone()))
            .unwrap();
        runtime.frame(0.0);
        let html = fs::read_to_string(&destination).unwrap();
        assert!(html.contains("unsaved dialog body"));
        assert_eq!(
            fs::read_to_string(root.path().join("note.md")).unwrap(),
            "saved"
        );
        assert!(runtime.state.error.is_none());

        runtime.update(|s, tx| {
            crate::commands::dispatch(s, crate::commands::Action::ExportHtml, tx);
        });
        let missing = root.path().join("missing/out.html");
        runtime.resolve_file_dialog(Some(missing)).unwrap();
        runtime.frame(0.0);
        assert!(runtime.state.error.is_some());
    }
}
