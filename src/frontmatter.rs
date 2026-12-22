use std::ops::Range;

pub fn range(source: &str) -> Option<Range<usize>> {
    split(source).map(|(range, _)| range)
}

fn split(source: &str) -> Option<(Range<usize>, Range<usize>)> {
    let first_end = source.find('\n')?;
    let first = source[..first_end]
        .strip_suffix('\r')
        .unwrap_or(&source[..first_end]);
    if first.trim_end_matches([' ', '\t']) != "---" {
        return None;
    }
    let content_start = first_end + 1;
    let mut cursor = content_start;
    let mut non_blank = false;
    while cursor < source.len() {
        let line_start = cursor;
        let (line_end, next) = match source[cursor..].find('\n') {
            Some(rel) => (cursor + rel, cursor + rel + 1),
            None => (source.len(), source.len()),
        };
        let raw = &source[line_start..line_end];
        let content = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = content.trim_end_matches([' ', '\t']);
        if trimmed == "---" || trimmed == "..." {
            if !non_blank {
                return None;
            }
            return Some((0..next, content_start..line_start));
        }
        if !content.trim().is_empty() {
            non_blank = true;
        }
        cursor = next;
    }
    None
}

struct Pending {
    key: String,
    list_indent: Option<usize>,
    index: Option<usize>,
}

pub fn properties(source: &str) -> Vec<(String, Vec<String>)> {
    let Some((_, content)) = split(source) else {
        return Vec::new();
    };
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let mut pending: Option<Pending> = None;
    for line in source[content].lines() {
        let trimmed_start = line.trim_start_matches([' ', '\t']);
        if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
            continue;
        }
        let indent = line.len() - trimmed_start.len();
        if let Some(rest) = trimmed_start.strip_prefix('-')
            && (rest.is_empty() || rest.starts_with([' ', '\t']))
        {
            if let Some(p) = pending.as_mut() {
                let list_indent = *p.list_indent.get_or_insert(indent);
                if indent != list_indent {
                    continue;
                }
                let item_raw = rest.trim();
                if mapping_colon(item_raw).is_some()
                    || item_raw.starts_with(['[', '{'])
                    || item_raw
                        .strip_prefix('-')
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
                {
                    continue;
                }
                let item = unquote(item_raw);
                if item.is_empty() {
                    continue;
                }
                if let Some(index) = p.index {
                    out[index].1.push(item);
                } else {
                    let index = out.len();
                    out.push((p.key.clone(), vec![item]));
                    p.index = Some(index);
                }
            }
            continue;
        }
        if indent > 0 {
            pending = None;
            continue;
        }
        pending = None;
        let Some(colon) = mapping_colon(trimmed_start) else {
            continue;
        };
        let (key, rest) = (&trimmed_start[..colon], &trimmed_start[colon + 1..]);
        let key = unquote(key);
        if key.is_empty() {
            continue;
        }
        let rest = rest.trim_start_matches([' ', '\t']);
        if rest.is_empty() || rest.starts_with('#') {
            pending = Some(Pending {
                key,
                list_indent: None,
                index: None,
            });
            continue;
        }
        if rest.starts_with('[') {
            if let Some(values) = inline_list(rest) {
                out.push((key, values));
            }
            continue;
        }
        if rest.starts_with('{') || matches!(rest, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
            continue;
        }
        out.push((key, vec![unquote(rest)]));
    }
    out
}

pub fn tags(source: &str) -> Vec<String> {
    properties(source)
        .into_iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag"))
        .flat_map(|(_, values)| values)
        .filter_map(|value| {
            let value = value.trim();
            let tag = value.strip_prefix('#').unwrap_or(value);
            (!tag.is_empty()).then(|| tag.to_owned())
        })
        .collect()
}

fn mapping_colon(source: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            ':' => {
                let rest = &source[index + 1..];
                if rest.is_empty() || rest.starts_with([' ', '\t']) {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn unquote(source: &str) -> String {
    let source = source.trim();
    if source.len() >= 2 {
        let bytes = source.as_bytes();
        if (bytes[0] == b'"' && bytes[source.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[source.len() - 1] == b'\'')
        {
            return source[1..source.len() - 1].to_owned();
        }
    }
    source.to_owned()
}

fn inline_list(source: &str) -> Option<Vec<String>> {
    let source = source.trim();
    let inner = source.strip_prefix('[')?.strip_suffix(']')?;
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut values = Vec::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            ',' => {
                values.push(unquote(&inner[start..index]));
                start = index + 1;
            }
            '[' | ']' | '{' | '}' => return None,
            _ => {}
        }
    }
    if quote.is_some() {
        return None;
    }
    values.push(unquote(&inner[start..]));
    Some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_handles_lf_crlf_and_closing_markers() {
        let lf = "---\ntitle: Note\n---\nBody\n";
        assert_eq!(range(lf), Some(0..lf.find("Body").unwrap()));
        let crlf = "---\r\ntitle: Note\r\n...\r\nBody\r\n";
        assert_eq!(range(crlf), Some(0..crlf.find("Body").unwrap()));
        let eof = "---\nkey: value\n---";
        assert_eq!(range(eof), Some(0..eof.len()));
        let crlf_eof = "---\r\nkey: value\r\n...";
        assert_eq!(range(crlf_eof), Some(0..crlf_eof.len()));
    }

    #[test]
    fn range_rejects_unclosed_empty_and_later_delimiters() {
        assert_eq!(range("---\nkey: value\n"), None);
        assert_eq!(range("---\n---\n"), None);
        assert_eq!(range("---\n\n---\n"), None);
        assert_eq!(range("Body\n\n---\nkey: value\n---\n"), None);
        assert_eq!(range(" ---\nkey: value\n---\n"), None);
        assert_eq!(range("First\n\n---\n"), None);
    }

    #[test]
    fn properties_read_flat_values_lists_and_quotes() {
        let source = "---\ntitle: \"Hello: world\"\ndraft: 'true'\ntags: [one, \"#two\", 'three']\naliases:\n  - Home\n  - \"Start\"\nnumbered:\n- first\n- second\nnested:\n  child: value\nnested_list:\n  - name: Alice\n  - name: Bob\ninline: {a: b}\nblock: |\n  ignored\n---\nBody\n";
        assert_eq!(
            properties(source),
            vec![
                ("title".into(), vec!["Hello: world".into()]),
                ("draft".into(), vec!["true".into()]),
                (
                    "tags".into(),
                    vec!["one".into(), "#two".into(), "three".into()]
                ),
                ("aliases".into(), vec!["Home".into(), "Start".into()]),
                ("numbered".into(), vec!["first".into(), "second".into()]),
            ]
        );
    }

    #[test]
    fn tags_collect_tags_and_tag_without_hashes() {
        assert_eq!(
            tags("---\ntags: [one, \"#two\"]\ntag: '#three'\n---\n"),
            vec!["one", "two", "three"]
        );
        assert_eq!(
            tags("---\ntags:\n  - alpha\n  - \"#beta\"\ntag: gamma\n---\n"),
            vec!["alpha", "beta", "gamma"]
        );
        assert!(tags("Body without front matter\n").is_empty());
        assert!(tags("---\ntags: []\n---\n").is_empty());
    }
}
