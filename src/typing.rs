use pulldown_cmark::{Event, Parser, Tag};
use rune::TextEdit;
use std::ops::Range;

struct Prefix {
    len: usize,
    quote: usize,
    lead: usize,
    marker: usize,
    next: String,
}

fn count(text: &str, accept: impl Fn(u8) -> bool) -> usize {
    text.bytes().take_while(|b| accept(*b)).count()
}

fn prefix(line: &str) -> Option<Prefix> {
    let mut quote = 0;
    loop {
        let rest = &line[quote..];
        let spaces = count(rest, |b| b == b' ');
        if !rest[spaces..].starts_with('>') {
            break;
        }
        quote += spaces + 1;
        quote += usize::from(line[quote..].starts_with(' '));
    }
    let lead = count(&line[quote..], |b| matches!(b, b' ' | b'\t'));
    let rest = &line[quote + lead..];
    let digits = count(rest, |b| b.is_ascii_digit());
    let bullet = rest.starts_with(['-', '*', '+']);
    let mark = if bullet {
        1
    } else if (1..=9).contains(&digits) && rest[digits..].starts_with(['.', ')']) {
        digits + 1
    } else {
        0
    };
    if mark == 0 || !rest[mark..].starts_with(' ') {
        return (quote > 0).then(|| Prefix {
            len: quote,
            quote,
            lead: 0,
            marker: 0,
            next: line[..quote].to_owned(),
        });
    }
    let mut marker = mark + 1;
    let mut next = line[..quote + lead].to_owned();
    if bullet {
        next.push_str(&rest[..marker]);
    } else {
        let number: u64 = rest[..digits].parse().ok()?;
        next.push_str(&format!("{}{} ", number + 1, &rest[digits..mark]));
    }
    if ["[ ] ", "[x] ", "[X] "]
        .iter()
        .any(|task| rest[marker..].starts_with(task))
    {
        marker += 4;
        next.push_str("[ ] ");
    }
    Some(Prefix {
        len: quote + lead + marker,
        quote,
        lead,
        marker: mark + 1,
        next,
    })
}

fn line_at(text: &str, byte: usize) -> Range<usize> {
    let start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let end = text[byte..].find('\n').map_or(text.len(), |i| byte + i);
    start..start + text[start..end].trim_end_matches('\r').len()
}

fn is_literal(text: &str, byte: usize) -> bool {
    Parser::new_ext(text, crate::decor::options())
        .into_offset_iter()
        .any(|(event, range)| {
            matches!(
                event,
                Event::Start(Tag::CodeBlock(_) | Tag::MetadataBlock(_))
            ) && range.start < byte
                && byte < range.end
        })
}

pub fn insert_newline(edit: &mut TextEdit, near: Range<usize>) {
    let newline = if edit.text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let (start, end) = edit.range();
    let line = line_at(&edit.text, start);
    let found = prefix(&edit.text[line.clone()]).filter(|found| {
        start >= line.start + found.len && {
            !is_literal(&edit.text[near.clone()], line.end - near.start)
        }
    });
    match found {
        Some(found)
            if start == end
                && edit.text[line.start + found.len..line.end]
                    .trim()
                    .is_empty() =>
        {
            edit.undo_group(|edit| {
                edit.set_selection(line.start, line.end);
                edit.insert("");
            });
        }
        Some(found) => edit.insert(&format!("{newline}{}", found.next)),
        None => edit.insert(newline),
    }
}

pub fn indent(edit: &mut TextEdit, outdent: bool) -> bool {
    let (start, end) = edit.range();
    let first = line_at(&edit.text, start).start;
    let last = line_at(&edit.text, end).end.max(first);
    if is_literal(&edit.text, start) {
        if !outdent {
            edit.insert("    ");
        }
        return true;
    }
    let mut out = String::new();
    let mut found = false;
    let (mut anchor, mut focus) = (edit.anchor, edit.focus);
    let mut at = first;
    for line in edit.text[first..last].split_inclusive('\n') {
        let item = prefix(line).filter(|item| item.marker > 0);
        let Some(item) = item else {
            out.push_str(line);
            at += line.len();
            continue;
        };
        found = true;
        let place = at + item.quote;
        out.push_str(&line[..item.quote]);
        if outdent {
            let removed = if line[item.quote..].starts_with('\t') {
                1
            } else {
                item.lead.min(item.marker)
            };
            out.push_str(&line[item.quote + removed..]);
            for (caret, original) in [(&mut anchor, edit.anchor), (&mut focus, edit.focus)] {
                *caret -= original.saturating_sub(place).min(removed);
            }
        } else {
            out.push_str(&" ".repeat(item.marker));
            out.push_str(&line[item.quote..]);
            for (caret, original) in [(&mut anchor, edit.anchor), (&mut focus, edit.focus)] {
                if original >= place {
                    *caret += item.marker;
                }
            }
        }
        at += line.len();
    }
    if found && out != edit.text[first..last] {
        edit.undo_group(|edit| {
            edit.set_selection(first, last);
            edit.insert(&out);
            edit.set_selection(anchor, focus);
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enter(text: &str) -> String {
        let caret = text.find('|').unwrap();
        let mut edit = TextEdit::new(text.replacen('|', "", 1));
        edit.set_caret(caret);
        let whole = 0..edit.text.len();
        insert_newline(&mut edit, whole);
        let mut out = edit.text.to_string();
        out.insert(edit.focus, '|');
        out
    }

    fn tab(text: &str, outdent: bool) -> Option<String> {
        let caret = text.find('|').unwrap();
        let mut edit = TextEdit::new(text.replacen('|', "", 1));
        edit.set_caret(caret);
        indent(&mut edit, outdent).then(|| {
            let mut out = edit.text.to_string();
            out.insert(edit.focus, '|');
            out
        })
    }

    #[test]
    fn enter_continues_lists_tasks_and_quotes() {
        for (before, after) in [
            ("- one|", "- one\n- |"),
            ("  * o|ne", "  * o\n  * |ne"),
            ("9. nine|", "9. nine\n10. |"),
            ("- [x] done|", "- [x] done\n- [ ] |"),
            ("> quote|", "> quote\n> |"),
            ("> - Žąsis|", "> - Žąsis\n> - |"),
            ("plain|", "plain\n|"),
            ("|- one", "\n|- one"),
            ("-|", "-\n|"),
            ("a\r\n- b|\r\n", "a\r\n- b\r\n- |\r\n"),
        ] {
            assert_eq!(enter(before), after, "{before}");
        }
    }

    #[test]
    fn enter_on_an_empty_item_ends_the_list() {
        for (before, after) in [
            ("- one\n- |", "- one\n|"),
            ("- [ ] |\nnext", "|\nnext"),
            ("> |", "|"),
        ] {
            assert_eq!(enter(before), after, "{before}");
        }
    }

    #[test]
    fn enter_in_code_and_metadata_does_not_continue_markers() {
        assert_eq!(enter("```\n- a|\n```"), "```\n- a\n|\n```");
        assert_eq!(enter("---\n- a|\n---\n"), "---\n- a\n|\n---\n");
    }

    #[test]
    fn tab_moves_items_by_their_marker_width() {
        assert_eq!(tab("- a\n- b|", false).unwrap(), "- a\n  - b|");
        assert_eq!(tab("1. a|", false).unwrap(), "   1. a|");
        assert_eq!(tab("- a\n  - b|", true).unwrap(), "- a\n- b|");
        assert_eq!(tab("|- a", true).unwrap(), "|- a");
        assert_eq!(tab("plain|", false), None);
        assert_eq!(tab("```\na|\n```", false).unwrap(), "```\na    |\n```");
    }

    #[test]
    fn tab_moves_every_selected_item_and_undo_restores_them() {
        let source = "- a\n- b\n- c";
        let mut edit = TextEdit::new(source);
        edit.set_selection(2, 7);
        assert!(indent(&mut edit, false));
        assert_eq!(edit.text, "  - a\n  - b\n- c");
        assert_eq!(edit.range(), (4, 11));
        edit.undo();
        assert_eq!(edit.text, source);
    }
}
