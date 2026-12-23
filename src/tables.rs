use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub row: usize,
    pub column: usize,
}

pub fn cell_of(path: &str) -> Option<Cell> {
    let mut parts = path.rsplit('/');
    while let Some(part) = parts.next() {
        let Some(column) = part.strip_prefix('c').and_then(|n| n.parse().ok()) else {
            continue;
        };
        let row = match parts.next()? {
            "th" => 0,
            row => {
                let row = row.trim_start_matches('v').strip_prefix('r')?;
                row.parse::<usize>().ok()? + 1
            }
        };
        return Some(Cell { row, column });
    }
    None
}

pub fn caret(source: &str, cell: Cell, offset: usize) -> Option<usize> {
    let mut row = 0;
    let mut column = 0;
    let mut inside: Option<Range<usize>> = None;
    let mut shown = 0;
    let mut last = None;
    for (event, range) in Parser::new_ext(source, crate::decor::options()).into_offset_iter() {
        match event {
            Event::Start(Tag::TableCell) if row == cell.row && column == cell.column => {
                inside = Some(range);
            }
            Event::End(TagEnd::TableCell) => {
                if let Some(cell) = inside {
                    return Some(last.unwrap_or_else(|| blank(source, &cell)));
                }
                column += 1;
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                (row, column) = (row + 1, 0);
            }
            Event::Text(text) | Event::Code(text) if inside.is_some() => {
                let lead = source[range.clone()].find(&*text).unwrap_or(0);
                let start = range.start + lead;
                if offset <= shown + text.len() {
                    let at = (start + offset.saturating_sub(shown)).min(range.end);
                    return Some(source.floor_char_boundary(at));
                }
                shown += text.len();
                last = Some(range.end);
            }
            _ => {}
        }
    }
    None
}

fn blank(source: &str, cell: &Range<usize>) -> usize {
    let text = &source[cell.clone()];
    let start = cell.start + usize::from(text.starts_with('|'));
    let space = source[start..cell.end.max(start)].starts_with(' ');
    start + usize::from(space)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "| Name | Note |\n|---|:-:|\n| one | has **bold** and `code` |\n| two | |\n| é🐦 | a \\| b |\n";

    fn at(row: usize, column: usize, offset: usize) -> &'static str {
        &TABLE[caret(TABLE, Cell { row, column }, offset).unwrap()..]
    }

    #[test]
    fn a_shown_character_maps_to_its_source() {
        assert!(at(0, 1, 2).starts_with("te |"));
        assert!(at(1, 0, 3).starts_with(" | has"));
        assert!(at(1, 1, 6).starts_with("ld** and"));
        assert!(at(1, 1, 15).starts_with("de` |"));
        assert!(at(1, 1, 99).starts_with(" |\n| two"));
        assert!(at(2, 1, 0).starts_with("|\n| é"));
        assert!(at(3, 0, 2).starts_with("🐦"));
        assert!(at(3, 0, 4).starts_with("🐦"));
        assert!(at(3, 1, 4).starts_with(" b |") || at(3, 1, 4).starts_with("b |"));
        assert_eq!(caret(TABLE, Cell { row: 9, column: 0 }, 0), None);
    }

    #[test]
    fn a_text_path_names_its_cell() {
        let cell = |row, column| Some(Cell { row, column });
        assert_eq!(cell_of("a/b0/scroll/#0/th/c1/#0"), cell(0, 1));
        assert_eq!(cell_of("a/b0/scroll/#0/r12/c0/#0"), cell(13, 0));
        assert_eq!(cell_of("a/b0/vrows/vr3/c2/#0"), cell(4, 2));
        assert_eq!(cell_of("a/rendered-note/b0/#0"), None);
    }
}
