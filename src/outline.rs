use pulldown_cmark::{CodeBlockKind, CowStr, Event, Parser, Tag};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub len: usize,
    pub lines: usize,
    pub words: usize,
    pub images: bool,
    pub height: Option<f32>,
    pub joined: bool,
    opens_metadata: bool,
    definitions: Vec<(String, String)>,
}

#[derive(Default)]
pub struct Outline {
    text: String,
    blocks: Vec<Block>,
    pub revision: u64,
}

fn label(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn embedded(source: &str, event: &Event, range: &Range<usize>) -> bool {
    match event {
        Event::Start(Tag::Table(_) | Tag::MetadataBlock(_)) | Event::Rule => true,
        Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
            info.split_whitespace().next() == Some("mermaid")
        }
        Event::Start(Tag::Image { .. }) => {
            let start = source[..range.start].rfind('\n').map_or(0, |i| i + 1);
            let end = source[range.end..]
                .find('\n')
                .map_or(source.len(), |i| range.end + i);
            source[start..end].trim() == &source[range.clone()]
        }
        _ => false,
    }
}

pub fn embeds(source: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    Parser::new_ext(source, crate::decor::options())
        .into_offset_iter()
        .filter(|(event, range)| embedded(source, event, range))
        .map(|(_, range)| range.start..range.start + source[range].trim_end().len())
}

fn definition_lines(source: &str) -> Vec<usize> {
    source
        .match_indices("]:")
        .map(|(at, _)| source[..at].rfind('\n').map_or(0, |i| i + 1))
        .collect()
}

fn definitions(source: &str) -> Vec<(String, String)> {
    if !source.contains("]:") {
        return Vec::new();
    }
    let parser = Parser::new_ext(source, crate::decor::options());
    let mut found: Vec<_> = parser
        .reference_definitions()
        .iter()
        .map(|(name, found)| (found.span.start, label(name), found.dest.to_string()))
        .collect();
    found.sort();
    found
        .into_iter()
        .map(|(_, name, target)| (name, target))
        .collect()
}

fn split(source: &str) -> Vec<Block> {
    let resolve = |_: pulldown_cmark::BrokenLink| Some((CowStr::from("/"), CowStr::from("")));
    let parser =
        Parser::new_with_broken_link_callback(source, crate::decor::options(), Some(resolve));
    let mut starts = vec![0];
    let mut images = Vec::new();
    let mut embeds: Vec<Range<usize>> = Vec::new();
    let mut depth = 0;
    let mut list = false;
    for (event, range) in parser.into_offset_iter() {
        let start = source[..range.start].rfind('\n').map_or(0, |i| i + 1);
        if embedded(source, &event, &range) {
            embeds.push(start..range.start + source[range.clone()].trim_end().len());
        }
        match &event {
            Event::Start(tag) => {
                let item = depth == 1 && list && matches!(tag, Tag::Item) && start == range.start;
                let indented = source[start..].starts_with([' ', '\t'])
                    && !matches!(tag, Tag::CodeBlock(CodeBlockKind::Indented));
                if (depth == 0 && !indented) || item {
                    starts.push(start);
                }
                if depth == 0 {
                    list = matches!(tag, Tag::List(_));
                }
                if matches!(tag, Tag::Image { .. }) {
                    images.push(range.start);
                }
                depth += 1;
            }
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    starts.dedup();
    let defining = definition_lines(source);
    let mut covering = embeds.iter().peekable();
    starts.retain(|start| {
        if *start == 0 {
            return true;
        }
        let previous = source[..start - 1].rfind('\n').map_or(0, |i| i + 1);
        while covering.next_if(|embed| embed.end < previous).is_some() {}
        let before = defining.partition_point(|at| at < start);
        let open = before > 0
            && !source[defining[before - 1]..*start]
                .lines()
                .any(|line| line.trim().is_empty());
        !open && covering.peek().is_none_or(|embed| embed.start > *start)
    });
    let mut images = images.into_iter().peekable();
    let mut openers = metadata_openers(source).into_iter().peekable();
    (0..starts.len())
        .map(|index| {
            let end = starts.get(index + 1).copied().unwrap_or(source.len());
            let text = &source[starts[index]..end];
            let mut found = false;
            while images.next_if(|at| *at < end).is_some() {
                found = true;
            }
            let mut opens_metadata = false;
            while openers.next_if(|at| *at < end).is_some() {
                opens_metadata = true;
            }
            Block {
                len: text.len(),
                lines: text.bytes().filter(|b| *b == b'\n').count(),
                words: text.split_whitespace().count(),
                images: found,
                height: None,
                joined: false,
                opens_metadata,
                definitions: definitions(text),
            }
        })
        .collect()
}

fn common(a: impl Iterator<Item = u8>, b: impl Iterator<Item = u8>) -> usize {
    a.zip(b).take_while(|(a, b)| a == b).count()
}

fn difference(old: &str, new: &str) -> (usize, usize) {
    const STEP: usize = 1024;
    let (old, new) = (old.as_bytes(), new.as_bytes());
    let mut head = old
        .as_chunks::<STEP>()
        .0
        .iter()
        .zip(new.as_chunks::<STEP>().0)
        .take_while(|(a, b)| a == b)
        .count()
        * STEP;
    head += common(old[head..].iter().copied(), new[head..].iter().copied());
    let (old, new) = (&old[head..], &new[head..]);
    let mut tail = old
        .as_rchunks::<STEP>()
        .1
        .iter()
        .rev()
        .zip(new.as_rchunks::<STEP>().1.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
        * STEP;
    tail += common(
        old[..old.len() - tail].iter().rev().copied(),
        new[..new.len() - tail].iter().rev().copied(),
    );
    (head, tail)
}

fn metadata_openers(source: &str) -> Vec<usize> {
    source
        .match_indices("---")
        .map(|(at, _)| at)
        .filter(|at| *at == 0 || matches!(source.as_bytes()[at - 1], b'\n' | b'\r'))
        .filter(|at| {
            let Some((line, rest)) = source[*at..].split_once(['\n', '\r']) else {
                return false;
            };
            let rest = rest.strip_prefix('\n').unwrap_or(rest);
            let next = rest.split(['\n', '\r']).next().unwrap_or_default();
            line.trim_end() == "---" && !next.trim().is_empty()
        })
        .collect()
}

fn closes_metadata(source: &str) -> bool {
    source
        .split(['\n', '\r'])
        .any(|line| matches!(line.trim_end(), "---" | "..."))
}

impl Outline {
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn words(&self) -> usize {
        let hidden = crate::frontmatter::range(&self.text)
            .map_or(0, |range| self.text[range].split_whitespace().count());
        self.blocks.iter().map(|block| block.words).sum::<usize>() - hidden
    }

    pub fn definition(&self, name: &str) -> Option<&str> {
        if self.blocks.iter().all(|block| block.definitions.is_empty()) {
            return None;
        }
        let name = label(name);
        self.blocks
            .iter()
            .flat_map(|block| &block.definitions)
            .find(|(known, _)| *known == name)
            .map(|(_, target)| target.as_str())
    }

    pub fn image_source(&self) -> String {
        let mut out = String::new();
        let mut at = 0;
        for block in &self.blocks {
            if block.images || !block.definitions.is_empty() {
                out.push_str(&self.text[at..at + block.len]);
                out.push('\n');
            }
            at += block.len;
        }
        out
    }

    pub fn around(&self, range: Range<usize>) -> Range<usize> {
        let first = self.block_at(range.start);
        let last = self.block_at(range.end);
        let first = (first.0 > 0).then(|| (first.0 - 1, first.1 - self.blocks[first.0 - 1].len));
        let end: usize = self.blocks[last.0..].iter().take(2).map(|b| b.len).sum();
        first.map_or(0, |first| first.1)..last.1 + end
    }

    fn block_at(&self, byte: usize) -> (usize, usize) {
        let mut at = 0;
        for (index, block) in self.blocks.iter().enumerate() {
            if byte < at + block.len || index + 1 == self.blocks.len() {
                return (index, at);
            }
            at += block.len;
        }
        (0, 0)
    }

    pub fn forget_heights(&mut self) {
        self.set_height(0..self.blocks.len(), None);
    }

    pub fn set_height(&mut self, run: Range<usize>, height: Option<f32>) {
        for index in run.clone() {
            let block = &mut self.blocks[index];
            block.joined = height.is_some() && index > run.start;
            block.height = height.map(|height| if block.joined { 0.0 } else { height });
        }
    }

    fn forget_split_runs(&mut self, range: Range<usize>) {
        let joined = |index: usize| self.blocks.get(index).is_some_and(|b| b.joined);
        let mut run = range;
        while joined(run.start) {
            run.start -= 1;
        }
        while joined(run.end) {
            run.end += 1;
        }
        self.set_height(run, None);
    }

    pub fn sync(&mut self, text: &str) {
        if self.text == text && !self.blocks.is_empty() {
            return;
        }
        self.revision += 1;
        if self.blocks.is_empty() {
            self.text = text.to_owned();
            self.blocks = split(text);
            return;
        }
        let (head, tail) = difference(&self.text, text);
        let old_end = self.text.len() - tail;
        let (touched, at) = self.block_at(head);
        let mut first = touched.saturating_sub(2);
        let mut start = at
            - self.blocks[first..touched]
                .iter()
                .map(|b| b.len)
                .sum::<usize>();
        let (mut last, last_at) = self.block_at(old_end);
        let mut resume = last_at + self.blocks[last].len;
        last += 1;
        if let Some(opener) = self.blocks[..first].iter().position(|b| b.opens_metadata)
            && closes_metadata(&text[start..resume + text.len() - self.text.len()])
        {
            start -= self.blocks[opener..first]
                .iter()
                .map(|b| b.len)
                .sum::<usize>();
            first = opener;
        }
        let shift = |byte: usize| byte + text.len() - self.text.len();
        let mut ahead = 2;
        let (blocks, last) = loop {
            let until = (last + ahead).min(self.blocks.len());
            let mut end = shift(resume)
                + self.blocks[last..until]
                    .iter()
                    .map(|b| b.len)
                    .sum::<usize>();
            if !metadata_openers(&text[start..end]).is_empty() {
                end = text.len();
            }
            let mut blocks = split(&text[start..end]);
            if last == self.blocks.len() {
                break (blocks, last);
            }
            let mut at = start;
            let boundary = blocks.iter().position(|block| {
                let found = at == shift(resume);
                at += block.len;
                found
            });
            if let Some(boundary) = boundary {
                blocks.truncate(boundary);
                break (blocks, last);
            }
            resume += self.blocks[last..until]
                .iter()
                .map(|b| b.len)
                .sum::<usize>();
            last = until;
            ahead *= 2;
        };
        self.text.replace_range(.., text);
        self.forget_split_runs(first..last);
        self.blocks.splice(first..last, blocks);
    }
}

pub fn parse<'a>(source: &'a str, outline: Option<&'a Outline>) -> Vec<(Event<'a>, Range<usize>)> {
    let resolve = |link: pulldown_cmark::BrokenLink<'a>| {
        let target = outline?.definition(&link.reference)?;
        Some((CowStr::from(target.to_owned()), CowStr::from("")))
    };
    Parser::new_with_broken_link_callback(source, crate::decor::options(), Some(resolve))
        .into_offset_iter()
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const PIECES: &[&str] = &[
        "\n",
        "\n\n",
        "text",
        "**bold** ",
        "# Head\n",
        "- item\n",
        "  nested\n",
        "  - deep\n",
        "1. one\n",
        "- [ ] task\n",
        "> quote\n",
        "```rust\n",
        "```\n",
        "---\n",
        "| a | b |\n",
        "|---|---|\n",
        "| 1 | 2 |\n",
        "![i](a.png)\n",
        "[ref]: /target\n",
        "[ref] ",
        "<div>\n",
        "</div>\n",
        "<!--",
        "-->",
        "    code\n",
        "===\n",
        "é🐦",
        "\r\n",
        "```mermaid\n",
        "* star\n",
        "key: value\n",
        "`",
    ];

    pub struct Random(pub u64);

    impl Random {
        pub fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit.max(1) as u64) as usize
        }

        pub fn text(&mut self, pieces: usize) -> String {
            (0..pieces)
                .map(|_| PIECES[self.below(PIECES.len())])
                .collect()
        }
    }

    #[test]
    fn edits_update_the_outline_as_a_full_parse_does() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for round in 0..1500 {
            let mut text = random.text(4 + round / 25);
            let mut outline = Outline::default();
            outline.sync(&text);
            for _ in 0..15 {
                let mut start = random.below(text.len() + 1);
                let mut end = (start + random.below(12)).min(text.len());
                while !text.is_char_boundary(start) {
                    start -= 1;
                }
                while !text.is_char_boundary(end) {
                    end += 1;
                }
                let before = text.clone();
                let pieces = random.below(3);
                text.replace_range(start..end, &random.text(pieces));
                outline.sync(&text);
                let mut fresh = Outline::default();
                fresh.sync(&text);
                assert_eq!(outline.definition("ref"), fresh.definition("ref"));
                for block in outline.blocks.iter_mut().chain(&mut fresh.blocks) {
                    block.definitions.clear();
                }
                assert_eq!(outline.blocks, fresh.blocks, "{before:?} -> {text:?}");
                outline = Outline::default();
                outline.sync(&text);
            }
        }
    }

    #[test]
    fn every_block_parses_alone_as_it_does_in_the_note() {
        let mut random = Random(0x2545_f491_4f6c_dd1d);
        for _ in 0..1000 {
            let text = random.text(30);
            let mut outline = Outline::default();
            outline.sync(&text);
            let whole: Vec<_> = parse(&text, None)
                .into_iter()
                .filter(|(event, _)| {
                    !matches!(
                        event,
                        Event::Start(Tag::List(_) | Tag::Paragraph) | Event::End(_)
                    )
                })
                .map(|(event, range)| {
                    (
                        format!("{event:?}").chars().take(12).collect::<String>(),
                        range,
                    )
                })
                .collect();
            let mut at = 0;
            let mut parts = Vec::new();
            for block in outline.blocks() {
                for (event, range) in parse(&text[at..at + block.len], Some(&outline)) {
                    if !matches!(
                        event,
                        Event::Start(Tag::List(_) | Tag::Paragraph) | Event::End(_)
                    ) {
                        parts.push((
                            format!("{event:?}").chars().take(12).collect::<String>(),
                            range.start + at..range.end + at,
                        ));
                    }
                }
                at += block.len;
            }
            assert_eq!(parts, whole, "{text:?}");
        }
    }
}
