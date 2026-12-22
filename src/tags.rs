use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{collections::HashSet, ops::Range};

pub fn inline(source: &str) -> Vec<(String, Range<usize>)> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let events: Vec<_> = Parser::new_ext(source, options)
        .into_offset_iter()
        .collect();
    from_events(source, &events)
}

pub fn from_events(source: &str, events: &[(Event, Range<usize>)]) -> Vec<(String, Range<usize>)> {
    let front = crate::frontmatter::range(source);
    let mut out = Vec::new();
    let mut links = 0usize;
    let mut images = 0usize;
    let mut code = 0usize;
    let mut metadata = 0usize;
    for (event, range) in events {
        match event {
            Event::Start(Tag::Link { .. }) => links += 1,
            Event::End(TagEnd::Link) => links = links.saturating_sub(1),
            Event::Start(Tag::Image { .. }) => images += 1,
            Event::End(TagEnd::Image) => images = images.saturating_sub(1),
            Event::Start(Tag::CodeBlock(_)) => code += 1,
            Event::End(TagEnd::CodeBlock) => code = code.saturating_sub(1),
            Event::Start(Tag::MetadataBlock(_)) => metadata += 1,
            Event::End(TagEnd::MetadataBlock(_)) => metadata = metadata.saturating_sub(1),
            Event::Text(_) if links == 0 && images == 0 && code == 0 && metadata == 0 => {
                if front
                    .as_ref()
                    .is_some_and(|front| range.start < front.end && range.end > front.start)
                {
                    continue;
                }
                scan(source, range, &mut out);
            }
            _ => {}
        }
    }
    out
}

pub fn all(source: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    crate::frontmatter::tags(source)
        .into_iter()
        .chain(inline(source).into_iter().map(|(tag, _)| tag))
        .filter(|tag| seen.insert(tag.to_lowercase()))
        .collect()
}

fn scan(source: &str, range: &Range<usize>, out: &mut Vec<(String, Range<usize>)>) {
    let Some(slice) = source.get(range.clone()) else {
        return;
    };
    let bytes = slice.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'#' {
            index += 1;
            continue;
        }
        let absolute = range.start + index;
        if !at_boundary(source, absolute) {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < bytes.len() {
            let ch = slice[end..].chars().next().unwrap();
            if tag_char(ch) {
                end += ch.len_utf8();
            } else {
                break;
            }
        }
        let mut trimmed = end;
        while trimmed > index + 1 {
            let ch = slice[..trimmed].chars().next_back().unwrap();
            if ch == '/' || ch == '-' {
                trimmed -= ch.len_utf8();
            } else {
                break;
            }
        }
        if trimmed > index + 1 {
            let tag = &slice[index + 1..trimmed];
            if tag.chars().any(|ch| !ch.is_numeric()) {
                out.push((tag.to_owned(), absolute..range.start + trimmed));
            }
        }
        index = end;
    }
}

fn at_boundary(source: &str, at: usize) -> bool {
    match source[..at].chars().next_back() {
        None => true,
        Some(ch) => ch.is_whitespace() || ch == '(',
    }
}

fn tag_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(source: &str) -> Vec<String> {
        inline(source).into_iter().map(|(tag, _)| tag).collect()
    }

    #[test]
    fn inline_reads_unicode_nested_and_trimmed_tags_with_offsets() {
        let source = "start #žąsis_1 and (#work/client/) then #kebab-case- and #a/b-";
        let tags = inline(source);
        assert_eq!(
            tags.iter().map(|(tag, _)| tag.as_str()).collect::<Vec<_>>(),
            vec!["žąsis_1", "work/client", "kebab-case", "a/b"]
        );
        for (tag, range) in &tags {
            assert_eq!(&source[range.clone()], format!("#{tag}"));
        }
    }

    #[test]
    fn inline_skips_digits_headings_code_urls_links_and_front_matter() {
        let source = "---\ntags: [front]\n#notfront\n---\n# Heading # notag\n\n#123 #١٢٣ #1a\n\n`#inline` and\n\n```\n#block\n```\n\nhttps://example.com/#frag <https://example.com/#auto>\n\n[#label](https://example.com/#dest) ![#image](a.png#frag)\n\n<span>#html</span>\n\nword#attached *#emph* (#ok)";
        assert_eq!(names(source), vec!["1a", "ok"]);
    }

    #[test]
    fn all_merges_front_matter_and_inline_case_insensitively() {
        let source = "---\ntags: [Work, \"#tag\"]\n---\n\n#work #WORK/client #Tag";
        assert_eq!(all(source), vec!["Work", "tag", "WORK/client"]);
    }
}
