use super::edit::Change;
use super::table::{spreadsheet, tabular};
use super::{SourceDocument, TextRange, clamp, indentation, span, splice};
use crate::rich::write::{Options, hanging, latex};
use crate::rich::{Block, html};
use crate::utf16;

/// The most rows, and the most columns, a table put in by its size has.
const MOST: u32 = 100;

impl SourceDocument {
    pub(crate) fn paste_table(
        &self,
        selection: TextRange,
        cells: &str,
        booktabs: bool,
    ) -> Option<Change> {
        let table = spreadsheet(cells, booktabs)?;
        Some(self.paste(selection, &table, true))
    }

    /// An empty table of `rows` by `columns` where `paste_table` would write one and in its style, with the caret in
    /// the first cell, where the grid takes over. None for a table without a row or a column, or with more of either
    /// than `MOST`.
    pub(crate) fn insert_table(
        &self,
        selection: TextRange,
        rows: u32,
        columns: u32,
        booktabs: bool,
    ) -> Option<Change> {
        let sides = 1..=MOST;
        (sides.contains(&rows) && sides.contains(&columns)).then_some(())?;
        let empty = vec![vec![String::new(); columns as usize]; rows as usize];
        let mut change = self.paste(selection, &tabular(&empty, true, booktabs), true);
        let written = &change.edits[0];
        // The first empty cell ends at the first separator, or the row end in a single column.
        let cell = written.text.find(if columns == 1 { r"\\" } else { "&" })?;
        let caret = written.start as usize + utf16::len(&written.text[..cell]);
        change.selections = vec![span(caret, 0)];
        Some(change)
    }

    /// HTML as LaTeX: a single paragraph in line, anything else on lines of its own.
    pub(crate) fn paste_rich(
        &self,
        selection: TextRange,
        html: &str,
        booktabs: bool,
    ) -> Option<Change> {
        let blocks = html::read(html);
        let apart = !matches!(blocks.as_slice(), [Block::Paragraph(_)]);
        let pasted = latex(&blocks, &Options { booktabs });
        (!pasted.is_empty()).then(|| self.paste(selection, &pasted, apart))
    }

    /// `pasted` over the selection, its lines after the first at the current line's indentation, and when `apart`, on
    /// lines of its own, the text either side of it keeping theirs. The caret ends after it.
    fn paste(&self, selection: TextRange, pasted: &str, apart: bool) -> Change {
        let (text, selection) = (&self.text, clamp(selection, self.text.len()));
        let (start, end) = selection.bounds();
        let index = text.line_index(selection.start);
        let line = text.bounds(index);
        let before = &text.units[line.start..start];
        let indent = String::from_utf16_lossy(&before[..indentation(before)]);
        let after = &text.units[end..text.around(end).next];
        let blank = |units: &[u16]| {
            units
                .iter()
                .all(|u| matches!(u, 0x09..=0x0d | 0x20 | 0x85 | 0x2028 | 0x2029))
        };
        let newline = text.newline(index);
        let separator = format!("{newline}{indent}");
        let separate = |units: &[u16]| {
            if apart && !blank(units) {
                &separator[..]
            } else {
                ""
            }
        };
        let pasted = hanging(pasted, &indent);
        let pasted = if newline == "\n" {
            pasted
        } else {
            pasted.replace("\r\n", "\n").replace('\n', newline)
        };
        let pasted = format!("{}{pasted}{}", separate(before), separate(after));
        let caret = start + utf16::len(&pasted);
        Change {
            edits: vec![splice(start, end - start, pasted)],
            selections: vec![span(caret, 0)],
        }
    }
}
