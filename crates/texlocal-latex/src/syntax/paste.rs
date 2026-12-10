use super::edit::Change;
use super::table::spreadsheet;
use super::{SourceDocument, TextRange, clamp, indentation, span, splice};
use crate::rich::write::{Options, hanging, latex};
use crate::rich::{Block, html};
use crate::utf16;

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
        (!blocks.is_empty()).then(|| self.paste(selection, &pasted, apart))
    }

    /// `pasted` over the selection, its lines after the first at the current line's indentation, and when `apart`, on
    /// lines of its own, the text either side of it keeping theirs. The caret ends after it.
    fn paste(&self, selection: TextRange, pasted: &str, apart: bool) -> Change {
        let (text, selection) = (&self.text, clamp(selection, self.text.len()));
        let (start, end) = selection.bounds();
        let line = text.bounds(text.line_index(selection.start));
        let contents = &text.units[line.start..line.end];
        let indent = String::from_utf16_lossy(&contents[..indentation(contents)]);
        let before = &text.units[line.start..start];
        let after = &text.units[end..text.around(end).next];
        let blank = |units: &[u16]| {
            units
                .iter()
                .all(|u| matches!(u, 0x09..=0x0d | 0x20 | 0x85 | 0x2028 | 0x2029))
        };
        let newline = |units: &[u16]| {
            if !apart || blank(units) {
                String::new()
            } else {
                format!("\n{indent}")
            }
        };
        let pasted = hanging(pasted, &indent);
        let pasted = format!("{}{pasted}{}", newline(before), newline(after));
        let caret = start + utf16::len(&pasted);
        Change {
            edits: vec![splice(start, end - start, pasted)],
            selections: vec![span(caret, 0)],
        }
    }
}
