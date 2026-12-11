use super::catalog::{Menus, menus};
use super::comments::{self, Thread};
use super::complete::{Completions, Definition, SnippetField, SymbolName};
use super::edit::{Change, TextStyle, include_graphics, map_selections};
use super::folds::Fold;
use super::grid::{ColumnAlign, TableGrid};
use super::headings::{HeadingStyle, heading_styles};
use super::preview::MathPreview;
use super::render::{MathSvg, math_svg};
use super::snippet::Tabbing;
use super::style::TextStyles;
use super::typing::Keystroke;
use super::{Checker, Insertion, SourceDocument, TextEdit, TextRange};
use crate::cite::{CitationSource, citation_source};
use crate::logparse::{LogKind, log_kinds};
use crate::protocol::calls;

calls! {
    Source(doc: &mut SourceDocument) {
        Complete { caret: u32, explicit: bool } -> Option<Completions> = doc.complete(caret, explicit);
        ToggleComment { selections: Vec<TextRange> } -> Vec<TextEdit> = doc.toggle_comment(&selections);
        SetHeading { caret: u32, command: String } -> Insertion = doc.set_heading(caret, &command);
        InsertBlock { id: String, selection: TextRange } -> Option<Insertion> = doc.insert_block(&id, selection);
        InsertSymbol { command: String, selection: TextRange } -> Insertion = doc.insert_symbol(&command, selection);
        Cite { key: String, selection: TextRange } -> Insertion = doc.cite(&key, selection);
        MathAt { caret: u32 } -> Option<MathPreview> = doc.math_at(caret);
        StylesAt { selection: TextRange } -> TextStyles = doc.text_styles(selection);
        CodeRanges { selection: TextRange, checker: Checker } -> Vec<TextRange> = doc.code_ranges(selection, checker);
        Words { selection: TextRange } -> usize = doc.words(selection);
        TypeText { selection: TextRange, text: String, auto_pair: bool } -> Keystroke = doc.type_text(selection, &text, auto_pair);
        DeleteBackward { selection: TextRange, auto_pair: bool } -> Keystroke = doc.delete_backward(selection, auto_pair);
        InsertNewline { selection: TextRange } -> Keystroke = doc.insert_newline(selection);
        Partner { at: u32 } -> Option<u32> = doc.partner(at);
        SelectsCommand { selection: TextRange } -> bool = doc.selects_command(selection);
        DefinitionAt { at: u32 } -> Option<Definition> = doc.definition(at);
        SymbolAt { at: u32 } -> Option<SymbolName> = doc.symbol(at);
        ReferenceAt { at: u32 } -> Option<TextRange> = doc.reference(at);
        StartSnippet { fields: Vec<SnippetField>, at: u32 } -> Option<TextRange> = doc.start_snippet(&fields, at);
        EndSnippet {} -> bool = doc.end_snippet();
        InsertTab { selections: Vec<TextRange>, step: i64 } -> Tabbing = doc.tab(&selections, step);
        MoveLines { selections: Vec<TextRange>, up: bool } -> Option<Change> = doc.move_lines(&selections, up);
        DuplicateLines { selections: Vec<TextRange> } -> Change = doc.duplicate_lines(&selections);
        DeleteLines { selections: Vec<TextRange> } -> Change = doc.delete_lines(&selections);
        ToggleStyle { selections: Vec<TextRange>, style: TextStyle } -> Change = doc.toggle_style(&selections, style);
        Wrap { selections: Vec<TextRange>, template: String } -> Change = doc.wrap(&selections, &template);
        PasteTable { selection: TextRange, cells: String, booktabs: bool } -> Option<Change> = doc.paste_table(selection, &cells, booktabs);
        PasteRich { selection: TextRange, html: String, booktabs: bool } -> Option<Change> = doc.paste_rich(selection, &html, booktabs);
        MapSelections { edits: Vec<TextEdit>, selections: Vec<TextRange> } -> Vec<TextRange> = map_selections(&edits, &selections);
        Folds {} -> Vec<Fold> = doc.folds();
        TableAt { selection: TextRange } -> Option<TableGrid> = doc.table_grid(selection);
        SetTableCell { selection: TextRange, row: u32, cell: u32, text: String } -> Option<Change> = doc.edit_table(selection, |t| t.set_cell(row as usize, cell as usize, &text))?;
        InsertTableRow { selection: TextRange, row: u32, below: bool } -> Option<Change> = doc.edit_table(selection, |t| Ok(t.insert_row(row as usize, below)))?;
        DeleteTableRow { selection: TextRange, row: u32 } -> Option<Change> = doc.edit_table(selection, |t| Ok(t.delete_row(row as usize)))?;
        InsertTableColumn { selection: TextRange, column: u32, right: bool } -> Option<Change> = doc.edit_table(selection, |t| Ok(t.insert_column(column as usize, right)))?;
        DeleteTableColumn { selection: TextRange, column: u32 } -> Option<Change> = doc.edit_table(selection, |t| Ok(t.delete_column(column as usize)))?;
        AlignTableColumn { selection: TextRange, column: u32, align: ColumnAlign } -> Option<Change> = doc.edit_table(selection, |t| Ok(t.align_column(column as usize, align)))?;
        NextTableCell { selection: TextRange, step: i64 } -> Option<Change> = doc.edit_table(selection, |t| Ok(t.next_cell(selection.start as usize, step)))?;
        Threads {} -> Vec<Thread> = comments::threads(&doc.text);
        AddComment { line: u32, author: String, date: String, text: String, selections: Vec<TextRange> } -> Option<Change> = comments::add(&doc.text, line, &author, &date, &text).map(|e| Change::one(e, &selections));
        ReplyComment { line: u32, author: String, date: String, text: String, selections: Vec<TextRange> } -> Option<Change> = comments::reply(&doc.text, line, &author, &date, &text).map(|e| Change::one(e, &selections));
        ResolveComment { line: u32, selections: Vec<TextRange> } -> Option<Change> = comments::resolve(&doc.text, line).map(|e| Change::one(e, &selections));
        CommentAsTodo { line: u32, selections: Vec<TextRange> } -> Option<Change> = comments::as_todonote(&doc.text, line).map(|e| Change::one(e, &selections));
    }
}

calls! {
    Syntax {
        RenderMath { tex: String, display: bool, size: f64 } -> Option<MathSvg> = math_svg(&tex, display, size);
        ListMenus {} -> Menus = menus();
        HeadingStyles {} -> Vec<HeadingStyle> = heading_styles(None);
        IncludeGraphics { path: String, into: String } -> Option<String> = include_graphics(&path, &into);
        LogKinds { log: String } -> Vec<LogKind> = log_kinds(&log);
        LocateCitation { text: String } -> Option<CitationSource> = citation_source(&text);
    }
}
