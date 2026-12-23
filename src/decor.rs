use crate::{outline::Outline, visible::Part};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use rune::{Color, LineFill, LineLayout, Link, Span, TextDecoration};
use rune_kit::{Kit, syntax::SyntaxTheme};
use std::{collections::HashSet, ops::Range};

pub const BODY: f32 = 16.0;
pub const LINE: f32 = 26.0;
pub const CELL: f32 = 9.6;
const MARKER: f32 = 14.0;
const INLINE_MARKER: f32 = 7.0;
const SPACE: f32 = 4.5;
const SPACE_TIGHTEN: f32 = 4.0;
const CODE: f32 = 14.0;
const CAPTION: f32 = 12.0;
const BOX_PAD: f32 = 5.0;
const BOX: f32 = 13.0;
const CODE_INSET: f32 = 14.0;
const HANG: f32 = 36.0;
const HEADINGS: [f32; 6] = [30.0, 25.0, 21.0, 18.0, 16.5, 16.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Embed {
    Markdown,
    Properties,
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Widget {
    pub at: usize,
    pub source: Range<usize>,
    pub kind: Embed,
}

#[derive(Default)]
pub struct Decorations {
    pub spans: Vec<Span>,
    pub conceal: Vec<Range<usize>>,
    pub replace: Vec<(Range<usize>, String)>,
    pub fills: Vec<LineFill>,
    pub layouts: Vec<LineLayout>,
    pub links: Vec<Link>,
    pub strikes: Vec<TextDecoration>,
    pub widgets: Vec<Widget>,
    pub folds: Vec<(usize, f32)>,
}

struct Edit {
    range: Range<usize>,
    len: usize,
}

impl Decorations {
    fn edits(&self) -> Vec<Edit> {
        let mut hidden = self.conceal.clone();
        hidden.sort_by_key(|range| range.start);
        let mut merged: Vec<Edit> = Vec::with_capacity(hidden.len() + self.replace.len());
        for range in hidden {
            match merged.last_mut() {
                Some(last) if range.start <= last.range.end => {
                    last.range.end = last.range.end.max(range.end);
                }
                _ => merged.push(Edit { range, len: 0 }),
            }
        }
        let concealed = merged.len();
        for (range, text) in &self.replace {
            let next = merged[..concealed].partition_point(|edit| edit.range.end <= range.start);
            if merged[..concealed]
                .get(next)
                .is_none_or(|edit| edit.range.start >= range.end)
            {
                merged.push(Edit {
                    range: range.clone(),
                    len: text.len(),
                });
            }
        }
        merged.sort_by_key(|edit| edit.range.start);
        merged
    }

    fn place_links(&mut self) {
        let edits = self.edits();
        let mut shown_ends = Vec::with_capacity(edits.len());
        let (mut from, mut shown) = (0, 0);
        for edit in &edits {
            shown += edit.range.start - from + edit.len;
            from = edit.range.end;
            shown_ends.push(shown);
        }
        let displayed = |byte: usize| {
            let count = edits.partition_point(|edit| edit.range.start < byte);
            count.checked_sub(1).map_or(byte, |last| {
                shown_ends[last] + byte.saturating_sub(edits[last].range.end)
            }) as u32
        };
        for link in &mut self.links {
            (link.start, link.end) = (displayed(link.start as usize), displayed(link.end as usize));
        }
        self.links.retain(|link| link.start < link.end);
    }
}

fn flatten(mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain(|span| span.start < span.end);
    let mut bounds: Vec<u32> = spans
        .iter()
        .flat_map(|span| [span.start, span.end])
        .collect();
    bounds.sort();
    bounds.dedup();
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|index| spans[*index].start);
    let mut waiting = order.into_iter().peekable();
    let mut active: Vec<usize> = Vec::new();
    let mut flat = Vec::with_capacity(bounds.len());
    for bound in bounds.windows(2) {
        active.retain(|index| spans[*index].end > bound[0]);
        while let Some(index) = waiting.next_if(|index| spans[*index].start <= bound[0]) {
            active.insert(active.partition_point(|other| *other < index), index);
        }
        let mut layers = active.iter().map(|index| &spans[*index]);
        let Some(mut merged) = layers.next().cloned() else {
            continue;
        };
        (merged.start, merged.end) = (bound[0], bound[1]);
        for layer in layers {
            merged.weight = layer.weight.or(merged.weight);
            merged.size = layer.size.or(merged.size);
            merged.color = layer.color.or(merged.color);
            merged.underline = layer.underline.or(merged.underline);
            merged.mono |= layer.mono;
            merged.italic |= layer.italic;
            if layer.bg.is_some() {
                (merged.bg, merged.bg_pad) = (layer.bg, layer.bg_pad);
            }
        }
        flat.push(merged);
    }
    flat
}

pub fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
}

struct Painter<'a> {
    source: &'a str,
    base: usize,
    selection: Option<Range<usize>>,
    kit: &'a Kit,
    width: f32,
    lines: Vec<usize>,
    gaps: HashSet<usize>,
    theme: Option<SyntaxTheme>,
    out: Decorations,
}

impl Painter<'_> {
    fn touches(&self, range: &Range<usize>) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|s| s.start <= range.end && s.end >= range.start)
    }

    fn line_of(&self, byte: usize) -> usize {
        self.lines.partition_point(|start| *start <= byte) - 1
    }

    fn line(&self, index: usize) -> Range<usize> {
        let start = self.lines[index];
        let end = self
            .lines
            .get(index + 1)
            .map_or(self.source.len(), |next| next - 1);
        start..start + self.source[start..end].trim_end_matches('\r').len()
    }

    fn line_at(&self, byte: usize) -> Range<usize> {
        self.line(self.line_of(byte))
    }

    fn trimmed(&self, range: Range<usize>) -> Range<usize> {
        range.start..range.start + self.source[range].trim_end().len()
    }

    fn marker_color(&self, active: bool) -> Color {
        if active {
            self.kit.alpha(self.kit.c.text_muted, 0.75)
        } else {
            Color::TRANSPARENT
        }
    }

    fn marker(&mut self, range: Range<usize>, active: bool) {
        let color = self.marker_color(active);
        self.out
            .spans
            .push(Span::new(range.start, range.end).color(color));
    }

    fn cells(&mut self, range: Range<usize>, active: bool) {
        let color = self.marker_color(active);
        self.out.spans.push(
            Span::new(range.start, range.end)
                .mono()
                .size(BODY)
                .weight(400.0)
                .color(color),
        );
    }

    fn inset(&mut self, byte: usize, first: f32, wrap: f32) {
        let line = self.line_of(byte);
        let layout = &mut self.out.layouts[line];
        layout.first_line_x += first;
        layout.wrap_x += wrap;
    }

    fn heading(&mut self, range: Range<usize>, level: usize) {
        let range = self.trimmed(range);
        let size = HEADINGS[level - 1];
        self.out.spans.push(
            Span::new(range.start, range.end)
                .size(size)
                .weight(if level < 3 { 700.0 } else { 650.0 })
                .color(self.kit.c.text_base),
        );
        let active = self.touches(&range);
        let text = &self.source[range.clone()];
        let hashes = text.bytes().take_while(|b| *b == b'#').count();
        if hashes == level {
            let gap = text[hashes..]
                .bytes()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            let prefix = range.start..range.start + hashes + gap;
            let color = self.marker_color(active);
            self.out.spans.push(
                Span::new(prefix.start, prefix.end)
                    .mono()
                    .size(MARKER)
                    .weight(400.0)
                    .color(color),
            );
            let advance = prefix.len() as f32 * MARKER * CELL / BODY;
            if self.lines.binary_search(&range.start).is_ok() {
                self.inset(range.start, -advance.min(HANG), 0.0);
            }
        } else if let Some(newline) = text.rfind('\n') {
            let underline = range.start + newline + 1..range.end;
            self.out.spans.push(
                Span::new(underline.start, underline.end)
                    .size(BODY)
                    .weight(400.0),
            );
            self.marker(underline, active);
        }
    }

    fn delimited(&mut self, range: Range<usize>, width: usize, active: bool) {
        for marker in [
            range.start..range.start + width,
            range.end - width..range.end,
        ] {
            let color = self.marker_color(active);
            self.out.spans.push(
                Span::new(marker.start, marker.end)
                    .mono()
                    .size(INLINE_MARKER)
                    .weight(400.0)
                    .color(color),
            );
        }
        let advance = width as f32 * INLINE_MARKER * CELL / BODY;
        if self.lines.binary_search(&range.start).is_ok() {
            self.inset(range.start, -advance, 0.0);
        } else if self.source[..range.start].ends_with(' ') {
            let tighten = if self.gaps.contains(&range.start) {
                advance
            } else {
                advance.min(SPACE_TIGHTEN)
            };
            self.tighten(range.start - 1, tighten);
        }
        if self.source[range.end..].starts_with(' ') {
            self.tighten(range.end, advance.min(SPACE_TIGHTEN));
        }
    }

    fn tighten(&mut self, space: usize, by: f32) {
        self.out
            .spans
            .push(Span::new(space, space + 1).size(BODY * (1.0 - by / SPACE)));
    }

    fn code(&mut self, range: Range<usize>) {
        let active = self.touches(&range);
        let text = &self.source[range.clone()];
        let ticks = text.bytes().take_while(|b| *b == b'`').count();
        self.out.spans.push(
            Span::new(range.start, range.end)
                .mono()
                .size(CODE)
                .bg(self.kit.alpha(self.kit.c.text_base, 0.08), 0.0),
        );
        for marker in [
            range.start..range.start + ticks,
            range.end - ticks..range.end,
        ] {
            self.out
                .spans
                .push(Span::new(marker.start, marker.end).size(INLINE_MARKER));
            self.marker(marker, active);
        }
    }

    fn link(&mut self, range: Range<usize>, label: Range<usize>, target: String) {
        let accent = self.kit.c.text_accent;
        self.out.spans.push(
            Span::new(label.start, label.end)
                .color(accent)
                .underline(self.kit.alpha(accent, 0.45)),
        );
        if self.touches(&range) {
            self.marker(range.start..label.start, true);
            self.marker(label.end..range.end, true);
        } else {
            self.hide(range.start..label.start);
            self.hide(label.end..range.end);
            self.out.links.push(Link::new(label, target));
        }
    }

    fn hide(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.out.conceal.push(range);
        }
    }

    fn embed(&mut self, range: Range<usize>, kind: Embed, preview_while_editing: bool) {
        let range = self.trimmed(range);
        let first = self.line_of(range.start);
        let block = self.lines[first]..self.line_at(range.end).end;
        let active = self.touches(&block);
        if active && !preview_while_editing {
            self.out.spans.push(
                Span::new(block.start, block.end)
                    .mono()
                    .size(CODE)
                    .color(self.kit.c.text_base),
            );
            return;
        }
        let at = if active {
            block.end
        } else {
            let at = if first > 0 {
                self.line(first - 1).end
            } else {
                block.start
            };
            self.hide(at..block.end);
            at
        };
        self.out.widgets.push(Widget {
            at,
            source: range,
            kind,
        });
    }

    fn image(&mut self, range: Range<usize>, wiki: bool) {
        let line = self.line_at(range.start);
        if self.source[line].trim() == &self.source[range.clone()] {
            self.embed(range, Embed::Markdown, true);
            return;
        }
        let text = &self.source[range.clone()];
        let label = if wiki {
            range.start + 3..range.end - 2
        } else {
            range.start + 2..range.start + text.find("](").or(text.find(']')).unwrap_or(text.len())
        };
        self.out
            .spans
            .push(Span::new(range.start, range.end).color(self.kit.c.text_muted));
        if !self.touches(&range) && label.start < label.end {
            self.hide(range.start..label.start);
            self.hide(label.end..range.end);
        }
        self.out.widgets.push(Widget {
            at: range.end,
            source: range,
            kind: Embed::Markdown,
        });
    }

    fn fence(&mut self, range: Range<usize>, language: Option<&str>) {
        let block = self.trimmed(range);
        if language == Some("mermaid") {
            let source = block.clone();
            self.embed(block.clone(), Embed::Markdown, true);
            if self.touches(&source) {
                self.paint_code(source, language);
            }
            return;
        }
        self.paint_code(block, language);
    }

    fn paint_code(&mut self, block: Range<usize>, language: Option<&str>) {
        let active = self.touches(&block);
        let (first, last) = (self.line_of(block.start), self.line_of(block.end));
        self.out.fills.push(
            LineFill::new(self.lines[first], block.end)
                .bg(self.kit.alpha(self.kit.c.text_base, 0.045))
                .radius(8.0),
        );
        self.out
            .spans
            .push(Span::new(self.lines[first], block.end).mono().size(CODE));
        for line in first..=last {
            let start = self.lines[line];
            self.inset(start, CODE_INSET, CODE_INSET);
        }
        let opening = self.line(first);
        let fenced = self.source[block.clone()].starts_with(['`', '~']);
        if !fenced {
            return;
        }
        let body_start = self.lines.get(first + 1).copied().unwrap_or(block.end);
        let closing = self.line(last);
        let quoted = |line: &Range<usize>| {
            let limit = block.start - opening.start;
            if !self.source[opening.start..block.start].contains('>') {
                return 0;
            }
            self.source[line.clone()]
                .bytes()
                .take(limit)
                .take_while(|b| matches!(b, b'>' | b' '))
                .count()
        };
        let prefixes: Vec<_> = (first + 1..=last)
            .map(|line| self.line(line))
            .map(|line| line.start..line.start + quoted(&line))
            .filter(|prefix| !prefix.is_empty())
            .collect();
        let closed = last > first
            && self.source[closing.start + quoted(&closing)..closing.end]
                .trim_start()
                .starts_with(['`', '~']);
        let body = body_start.min(block.end)..if closed { closing.start } else { block.end };
        if let Some(code) = self.source.get(body.clone()) {
            let ranges = rune_kit::syntax::Highlighter::builtin().highlight(language, code);
            self.out.spans.extend(
                self.theme
                    .get_or_insert_with(|| SyntaxTheme::from_kit(self.kit))
                    .spans(&ranges, body.start),
            );
        }
        for prefix in prefixes {
            self.marker(prefix, active);
        }
        if closed {
            self.marker(closing, active);
        }
        if active {
            self.marker(opening, true);
            return;
        }
        let label = language.unwrap_or("code");
        let caption = format!("{label}   Copy");
        let advance =
            (caption.len() as f32 * CAPTION + (block.start - opening.start) as f32 * CODE) * CELL
                / BODY;
        let line = &mut self.out.layouts[first];
        line.first_line_x = (self.width - advance - CODE_INSET).max(CODE_INSET);
        self.out.spans.push(
            Span::new(block.start, opening.end)
                .size(CAPTION)
                .color(self.kit.c.text_muted),
        );
        self.out.links.push(
            Link::new(
                block.start..opening.end,
                format!("copy:{}", self.base + block.start),
            )
            .role("button")
            .label("Copy code"),
        );
        self.out.replace.push((block.start..opening.end, caption));
    }

    fn quote(&mut self, range: Range<usize>, depth: usize) {
        let range = self.trimmed(range);
        let active = self.touches(&range);
        if depth == 0 {
            self.out.fills.push(
                LineFill::new(self.line_at(range.start).start, range.end)
                    .left_bar(3.0, self.kit.alpha(self.kit.c.text_accent, 0.55))
                    .radius(0.0),
            );
            self.out
                .spans
                .push(Span::new(range.start, range.end).color(self.kit.c.text_muted));
        }
        if depth > 0 {
            return;
        }
        for line in self.line_of(range.start)..=self.line_of(range.end) {
            let line = self.line(line);
            let prefix = self.source[line.clone()]
                .bytes()
                .take_while(|b| matches!(b, b'>' | b' '))
                .count();
            if prefix > 0 {
                self.cells(line.start..line.start + prefix, active);
                self.inset(line.start, 0.0, prefix as f32 * CELL);
            }
        }
    }

    fn checkbox(&self, check: &Range<usize>) -> Link {
        Link::new(check.clone(), format!("task:{}", self.base + check.start)).role("checkbox")
    }

    fn item(&mut self, range: Range<usize>, ordered: bool, task: Option<(Range<usize>, bool)>) {
        let line = self.line_at(range.start);
        let text = &self.source[range.start..line.end];
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        let mark = if ordered { digits + 1 } else { 1 };
        let gap = text[mark.min(text.len())..]
            .bytes()
            .take_while(|b| *b == b' ')
            .count();
        let marker = range.start..(range.start + mark + gap).min(line.end);
        let indent = self.source[line.start..range.start]
            .bytes()
            .rev()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        let leading = range.start - indent..marker.end;
        self.gaps.insert(marker.end);
        self.cells(leading.clone(), true);
        let mut columns = leading.len();
        self.out
            .spans
            .push(Span::new(marker.start, marker.end).color(if ordered {
                self.kit.c.text_muted
            } else {
                self.kit.c.text_accent
            }));
        if let Some((check, done)) = task {
            let after = check.end + usize::from(self.source[check.end..].starts_with(' '));
            self.gaps.insert(after);
            self.cells(check.start..after, true);
            if self.touches(&(marker.start..check.end)) {
                columns += after - check.start;
                self.out.links.push(self.checkbox(&check));
            } else {
                self.hide(marker.start..check.start);
                self.out.spans.push(
                    Span::new(check.start, check.start + 1)
                        .mono()
                        .size(BOX_PAD * BODY / CELL)
                        .color(Color::TRANSPARENT),
                );
                self.cells(check.end - 1..after, false);
                columns = indent + 1 + after - (check.end - 1);
                let face = check.start + 1..check.end - 1;
                let accent = self.kit.c.text_accent;
                self.out.spans.push(
                    Span::new(face.start, face.end)
                        .size(BOX)
                        .weight(700.0)
                        .color(self.kit.c.page)
                        .bg(
                            if done {
                                accent
                            } else {
                                self.kit.alpha(self.kit.c.text_base, 0.16)
                            },
                            4.5,
                        ),
                );
                if done {
                    self.out.replace.push((face.clone(), "✓".into()));
                }
                self.inset(range.start, 0.0, BOX_PAD + (BOX - BODY) * CELL / BODY);
                self.out.links.push(self.checkbox(&check));
            }
            if done {
                let end = self.line_at(check.end).end;
                if after < end {
                    self.out
                        .spans
                        .push(Span::new(after, end).color(self.kit.c.text_muted));
                    self.out
                        .strikes
                        .push(TextDecoration::strikethrough(after..end));
                }
            }
        } else if !ordered && !self.touches(&marker) {
            self.out
                .replace
                .push((marker.start..marker.start + 1, "•".into()));
        }
        self.inset(range.start, 0.0, columns as f32 * CELL);
        for next in self.line_of(range.start) + 1..=self.line_of(self.trimmed(range.clone()).end) {
            let line = self.line(next);
            let spaces = self.source[line.clone()]
                .bytes()
                .take_while(|b| *b == b' ')
                .count();
            if spaces > 0 && self.out.layouts[next].wrap_x == 0.0 {
                self.cells(line.start..line.start + spaces, false);
            }
        }
    }

    fn rule(&mut self, range: Range<usize>) {
        let range = self.trimmed(range);
        if self.touches(&range) {
            self.marker(range, true);
        } else {
            self.embed(range, Embed::Rule, false);
        }
    }
}

struct OpenLink {
    range: Range<usize>,
    target: String,
    kind: LinkType,
    label: Option<Range<usize>>,
}

fn moved(range: &mut Range<usize>, by: usize) {
    *range = range.start + by..range.end + by;
}

impl Decorations {
    fn shift(&mut self, by: usize) {
        for span in &mut self.spans {
            (span.start, span.end) = (span.start + by as u32, span.end + by as u32);
        }
        for link in &mut self.links {
            (link.start, link.end) = (link.start + by as u32, link.end + by as u32);
        }
        for range in self
            .conceal
            .iter_mut()
            .chain(self.replace.iter_mut().map(|(range, _)| range))
        {
            moved(range, by);
        }
        for fill in &mut self.fills {
            (fill.start, fill.end) = (fill.start + by as u32, fill.end + by as u32);
        }
        for strike in &mut self.strikes {
            (strike.start, strike.end) = (strike.start + by as u32, strike.end + by as u32);
        }
        for widget in &mut self.widgets {
            widget.at += by;
            moved(&mut widget.source, by);
        }
    }

    fn append(&mut self, mut other: Decorations) {
        self.spans.append(&mut other.spans);
        self.conceal.append(&mut other.conceal);
        self.replace.append(&mut other.replace);
        self.fills.append(&mut other.fills);
        self.layouts.append(&mut other.layouts);
        self.links.append(&mut other.links);
        self.strikes.append(&mut other.strikes);
        self.widgets.append(&mut other.widgets);
    }
}

fn line_break_before(source: &str, at: usize) -> usize {
    let line = &source[..at];
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line).len()
}

pub fn decorate(
    source: &str,
    parts: &[Part],
    selection: Option<Range<usize>>,
    width: f32,
    kit: &Kit,
    outline: &Outline,
) -> Decorations {
    let mut out = Decorations::default();
    for (index, part) in parts.iter().enumerate() {
        let Range { start, end } = part.range;
        if let Some(height) = part.fold {
            let at = line_break_before(source, start);
            out.conceal.push(at..line_break_before(source, end));
            out.folds.push((at, height));
            out.layouts
                .resize(out.layouts.len() + part.lines, LineLayout::default());
            continue;
        }
        let selection = selection
            .clone()
            .filter(|range| range.start <= end && range.end >= start)
            .map(|range| range.start.max(start) - start..range.end.min(end) - start);
        let mut painted = paint(&source[start..end], start, selection, width, kit, outline);
        if index + 1 < parts.len() {
            painted.layouts.truncate(part.lines);
        }
        painted.shift(start);
        out.append(painted);
    }
    out.place_links();
    out.spans = flatten(out.spans);
    out
}

fn paint(
    source: &str,
    base: usize,
    selection: Option<Range<usize>>,
    width: f32,
    kit: &Kit,
    outline: &Outline,
) -> Decorations {
    let lines: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut p = Painter {
        source,
        base,
        selection,
        kit,
        width,
        out: Decorations {
            layouts: vec![LineLayout::default(); lines.len()],
            ..Default::default()
        },
        lines,
        gaps: HashSet::new(),
        theme: None,
    };
    let events = crate::outline::parse(source, Some(outline));
    let mut lists = Vec::new();
    let mut quotes = 0;
    let mut skip: Option<Range<usize>> = None;
    let mut open: Option<OpenLink> = None;
    for (index, (event, range)) in events.iter().enumerate() {
        if skip
            .as_ref()
            .is_some_and(|skip| skip.contains(&range.start))
        {
            continue;
        }
        if let Some(link) = &mut open
            && *range != link.range
            && !matches!(event, Event::End(TagEnd::Link))
        {
            link.label = Some(match link.label.take() {
                Some(label) => label.start.min(range.start)..label.end.max(range.end),
                None => range.clone(),
            });
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => p.heading(range.clone(), *level as usize),
            Event::Start(Tag::Strong) => {
                p.out
                    .spans
                    .push(Span::new(range.start, range.end).weight(700.0));
                let active = p.touches(range);
                p.delimited(range.clone(), 2, active);
            }
            Event::Start(Tag::Emphasis) => {
                p.out.spans.push(Span::new(range.start, range.end).italic());
                let active = p.touches(range);
                p.delimited(range.clone(), 1, active);
            }
            Event::Start(Tag::Strikethrough) => {
                let width = source[range.clone()]
                    .bytes()
                    .take_while(|b| *b == b'~')
                    .count();
                p.out.strikes.push(TextDecoration::strikethrough(
                    range.start + width..range.end - width,
                ));
                p.out
                    .spans
                    .push(Span::new(range.start, range.end).color(kit.c.text_muted));
                let active = p.touches(range);
                p.delimited(range.clone(), width, active);
            }
            Event::Code(_) => p.code(range.clone()),
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => {
                let target = if matches!(link_type, LinkType::WikiLink { .. }) {
                    format!("wikilink:{dest_url}")
                } else {
                    dest_url.to_string()
                };
                open = Some(OpenLink {
                    range: range.clone(),
                    target,
                    kind: *link_type,
                    label: None,
                });
            }
            Event::End(TagEnd::Link) => {
                if let Some(link) = open.take() {
                    let label = match link.kind {
                        LinkType::WikiLink { .. } => {
                            let inner = link.range.start + 2..link.range.end - 2;
                            source[inner.clone()]
                                .find('|')
                                .map_or(inner.clone(), |bar| inner.start + bar + 1..inner.end)
                        }
                        LinkType::Autolink | LinkType::Email => {
                            link.range.start + 1..link.range.end - 1
                        }
                        _ => link.label.unwrap_or(link.range.clone()),
                    };
                    p.link(link.range, label, link.target);
                }
            }
            Event::Start(Tag::Image { link_type, .. }) => {
                p.image(
                    range.clone(),
                    matches!(link_type, LinkType::WikiLink { .. }),
                );
                skip = Some(range.clone());
            }
            Event::Start(Tag::Table(_)) => {
                p.embed(range.clone(), Embed::Markdown, false);
                skip = Some(range.clone());
            }
            Event::Start(Tag::MetadataBlock(_)) => {
                p.embed(range.clone(), Embed::Properties, false);
                skip = Some(range.clone());
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match kind {
                    pulldown_cmark::CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .filter(|name| !name.is_empty()),
                    pulldown_cmark::CodeBlockKind::Indented => None,
                };
                p.fence(range.clone(), language);
                skip = Some(range.clone());
            }
            Event::Start(Tag::BlockQuote(_)) => {
                p.quote(range.clone(), quotes);
                quotes += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => quotes -= 1,
            Event::Start(Tag::List(first)) => lists.push(first.is_some()),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                let task =
                    events[index + 1..]
                        .iter()
                        .take(2)
                        .find_map(|(event, range)| match event {
                            Event::TaskListMarker(done) => Some((range.clone(), *done)),
                            _ => None,
                        });
                p.item(range.clone(), lists.last() == Some(&true), task);
            }
            Event::Rule => p.rule(range.clone()),
            Event::Html(_) | Event::InlineHtml(_) => p.out.spans.push(
                Span::new(range.start, range.end)
                    .mono()
                    .size(CODE)
                    .color(kit.c.text_muted),
            ),
            _ => {}
        }
    }
    for (tag, range) in crate::tags::from_events(source, &events) {
        p.out
            .spans
            .push(Span::new(range.start, range.end).color(kit.c.text_accent));
        if !p.touches(&range) {
            p.out.links.push(Link::new(range, format!("tag:{tag}")));
        }
    }
    p.out
}

pub fn code(source: &str, start: usize) -> Option<String> {
    let mut found: Option<String> = None;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match (&mut found, event) {
            (None, Event::Start(Tag::CodeBlock(_))) if range.start == start => {
                found = Some(String::new());
            }
            (Some(code), Event::Text(text)) => code.push_str(&text),
            (Some(_), Event::End(TagEnd::CodeBlock)) => break,
            _ => {}
        }
    }
    found.map(|mut code| {
        if code.ends_with('\n') {
            code.pop();
        }
        code
    })
}

pub fn cross_embed(source: &str, from: usize, to: usize) -> Option<usize> {
    let mut blocks = crate::outline::embeds(source);
    if from < to {
        blocks
            .find(|block| from < block.start && to >= block.end)
            .map(|block| {
                let above = source[..block.start].strip_suffix('\n').unwrap_or_default();
                let above = above.strip_suffix('\r').unwrap_or(above);
                if above.ends_with('\n') && from < above.len() {
                    above.len()
                } else {
                    block.start
                }
            })
    } else {
        blocks
            .filter(|block| from > block.end && to <= block.start)
            .last()
            .map(|block| block.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decorate(
        source: &str,
        selection: Option<Range<usize>>,
        width: f32,
        kit: &Kit,
    ) -> Decorations {
        let mut outline = Outline::default();
        outline.sync(source);
        let whole = Part {
            range: 0..source.len(),
            lines: 0,
            fold: None,
        };
        super::decorate(source, &[whole], selection, width, kit, &outline)
    }
    fn at<'a>(spans: &'a [Span], source: &str, needle: &str) -> Vec<&'a Span> {
        let index = source.find(needle).unwrap() as u32;
        spans
            .iter()
            .filter(|s| s.start <= index && s.end >= index + needle.len() as u32)
            .collect()
    }
    fn spans(source: &str, dark: bool) -> Vec<Span> {
        decorate(source, None, 700.0, &Kit::neutral(dark)).spans
    }
    #[test]
    fn a_note_painted_in_parts_looks_the_same() {
        let kit = Kit::neutral(false);
        let mut random = crate::outline::tests::Random(0x1234_5678_9abc_def1);
        for _ in 0..1000 {
            let source = random.text(30);
            let mut outline = Outline::default();
            outline.sync(&source);
            let mut caret = random.below(source.len() + 1);
            while !source.is_char_boundary(caret) {
                caret -= 1;
            }
            let selection = Some(caret..caret);
            let mut start = 0;
            let parts: Vec<Part> = outline
                .blocks()
                .iter()
                .map(|block| {
                    start += block.len;
                    Part {
                        range: start - block.len..start,
                        lines: block.lines,
                        fold: None,
                    }
                })
                .collect();
            let whole = decorate(&source, selection.clone(), 600.0, &kit);
            let split = super::decorate(&source, &parts, selection, 600.0, &kit, &outline);
            let shape = |look: &Decorations| {
                format!(
                    "{:?}",
                    (
                        &look.spans,
                        look.edits()
                            .iter()
                            .map(|edit| (edit.range.clone(), edit.len))
                            .collect::<Vec<_>>(),
                        &look.fills,
                        &look.layouts,
                        &look.links,
                        &look.strikes,
                        look.widgets
                            .iter()
                            .map(|widget| (widget.at, widget.source.clone()))
                            .collect::<Vec<_>>(),
                    )
                )
            };
            let (split, whole) = (shape(&split), shape(&whole));
            let same = split
                .bytes()
                .zip(whole.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            let near = same.saturating_sub(200);
            assert!(
                split == whole,
                "{source:?} caret {caret}\n{}\n{}",
                &split[near..(same + 200).min(split.len())],
                &whole[near..(same + 200).min(whole.len())]
            );
        }
    }

    #[test]
    fn front_matter_is_not_styled_as_heading_or_rule() {
        let source = "---\ntitle: Hello\ntags: [one, two]\n---\n\n# Real heading\n";
        let spans = spans(source, false);
        let front = crate::frontmatter::range(source).unwrap();
        assert!(
            spans
                .iter()
                .all(|s| s.end as usize <= front.start || s.start as usize >= front.end)
        );
        assert!(at(&spans, source, "title").is_empty());
        assert!(at(&spans, source, "Hello").is_empty());
        assert!(
            at(&spans, source, "Real heading")
                .iter()
                .any(|s| s.size.is_some_and(|size| size > BODY))
        );
    }
    #[test]
    fn source_styles_nested_unicode_emphasis_without_changing_offsets() {
        let source = "Žąsis **bold *italic 🐦*** and `**literal**`";
        let spans = spans(source, false);
        assert!(
            at(&spans, source, "bold")
                .iter()
                .any(|s| s.weight.is_some_and(|w| w >= 600.0))
        );
        assert!(at(&spans, source, "italic 🐦").iter().any(|s| s.italic));
        assert!(
            !at(&spans, source, "literal")
                .iter()
                .any(|s| s.weight.is_some() || s.italic)
        );
        assert!(
            spans
                .iter()
                .all(|s| source.is_char_boundary(s.start as usize)
                    && source.is_char_boundary(s.end as usize))
        );
    }
    #[test]
    fn source_headings_have_hierarchy_but_code_stays_literal() {
        let source = "# First\n\n### Third\n\n```md\n**not bold**\n# not a heading\n```\n";
        let spans = spans(source, true);
        assert!(
            at(&spans, source, "First")
                .iter()
                .any(|s| s.size.is_some_and(|v| v >= 26.0))
        );
        assert!(
            at(&spans, source, "Third")
                .iter()
                .any(|s| s.size.is_some_and(|v| (18.0..26.0).contains(&v)))
        );
        assert!(
            !at(&spans, source, "not bold")
                .iter()
                .any(|s| s.weight.is_some())
        );
        assert!(
            !at(&spans, source, "not a heading")
                .iter()
                .any(|s| s.size.is_some_and(|size| size > BODY))
        );
    }
    #[test]
    fn code_text_leaves_out_quote_prefixes_and_fences() {
        let source = "> ```text\n> nested Žąsis\n> second line\n> ```\n";
        assert_eq!(
            code(source, 2).as_deref(),
            Some("nested Žąsis\nsecond line")
        );
        assert_eq!(code(source, 0), None);
    }
    #[test]
    fn crossing_an_embed_stops_at_its_near_edge() {
        let source = "a\n\n---\n\nb ![x](y.png) c\n\n![x](y.png)\n";
        assert_eq!(cross_embed(source, 1, 8), Some(2));
        assert_eq!(cross_embed(source, 2, 8), Some(3));
        assert_eq!(cross_embed(source, 8, 2), Some(6));
        assert_eq!(cross_embed(source, 0, 2), None);
        let image = source.rfind('!').unwrap();
        assert_eq!(cross_embed(source, 9, source.len()), Some(image - 1));
    }
    #[test]
    fn every_range_is_on_a_char_boundary_for_mixed_content() {
        let source = "---\nä: ö\n---\r\n# Žą #\n\nTitle ß\n===\n\n- [x] **ą** `ž` ~~ß~~ ![ą](ž.png) <b>\n  - [[Žą|ß]] [ą][ß]\n\n>> ## ą\n> - ```ž\n>   ą\n\n\tcode ą\n\n<div>ž</div>\n\n[ß]: https://ž.lt\n***ą***\n```\nž";
        for caret in (0..=source.len()).filter(|at| source.is_char_boundary(*at)) {
            let look = decorate(source, Some(caret..caret), 300.0, &Kit::neutral(false));
            let ranges = look
                .conceal
                .iter()
                .cloned()
                .chain(look.replace.iter().map(|(range, _)| range.clone()))
                .chain(
                    look.spans
                        .iter()
                        .map(|span| span.start as usize..span.end as usize),
                )
                .chain(look.widgets.iter().map(|widget| widget.at..widget.at));
            for range in ranges {
                assert!(source.get(range.clone()).is_some(), "{range:?} at {caret}");
            }
        }
    }

    #[test]
    fn quoted_code_hides_its_quote_marks_and_closing_fence_until_edited() {
        let source = "> Text\n>\n> ```sh\n> cargo run\n> ```\n";
        let color = |selection, at: usize| {
            decorate(source, selection, 700.0, &Kit::neutral(false))
                .spans
                .iter()
                .rfind(|s| s.color.is_some() && (s.start as usize..s.end as usize).contains(&at))
                .and_then(|s| s.color)
        };
        let code = source.find("> cargo").unwrap();
        let fence = source.rfind("```").unwrap();
        assert_eq!(color(None, code), Some(Color::TRANSPARENT));
        assert_eq!(color(None, fence), Some(Color::TRANSPARENT));
        assert_ne!(color(None, code + 2), Some(Color::TRANSPARENT));
        assert_ne!(color(Some(code..code), code), Some(Color::TRANSPARENT));
    }
}
