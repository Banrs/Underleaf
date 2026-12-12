//! The grid over a table: its columns, rows and cells read from the source, and edits that change only what they must,
//! in the table's own style. A table the grid can't fully read is refused with the reason, and stays as source.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::edit::{Change, map_selections};
use super::scan::{Group, Scanner, Visit, blank_line, braced, tex_space};
use super::{
    NEWLINE, SourceDocument, Text, TextEdit, TextRange, clamp, escaped, indentation, is, letter,
    span, splice,
};
use crate::message::Message;
use crate::messages;

const NEWLINE_COMMAND: &str = "tabularnewline";

const ENVIRONMENTS: [&str; 5] = ["tabular", "tabular*", "tabularx", "array", "longtable"];

/// Commands that make rows, or end one the grid would read on past.
const MAKING_ROWS: &str = "input include csvreader DTLforeach foreach pgfplotstabletypeset kill";

/// A longtable's caption, and the marks that end its heads and feet. Between its rows they stay as written; in a
/// row, or in another table, they make the table one the grid can't read.
const LONG: [&str; 5] = [
    "caption",
    "endfirsthead",
    "endhead",
    "endfoot",
    "endlastfoot",
];

/// How long the copies a column spec's `*{n}{…}` stand for may be in all, in UTF-16 units.
const WRITTEN_OUT: usize = 1000;

static RULE_COLUMNS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\\c(?:line|midrule)\s*(?:\[[^\]]*\])?\s*(?:\([^)]*\))?\s*\{\s*(\d+)\s*-\s*(\d+)\s*\}",
    )
    .unwrap()
});

/// The arguments of a rule that goes between rows, each opening with one of these where it is there.
fn rule(name: &str) -> Option<&'static str> {
    Some(match name {
        "hline" | "morecmidrules" | "endfirsthead" | "endhead" | "endfoot" | "endlastfoot" => "",
        "cline" | "hhline" | "noalign" => "{",
        "toprule" | "midrule" | "bottomrule" | "addlinespace" => "[",
        "cmidrule" => "[({",
        "specialrule" => "{{{",
        _ => return None,
    })
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TableGrid {
    pub(crate) environment: String,
    // From `\begin` to the end of `\end{…}`.
    pub(crate) range: TextRange,
    pub(crate) columns: Vec<TableGridColumn>,
    // What the column spec has before, between and after its columns, as written: `|`, `@{}`, `!{…}`.
    pub(crate) rules: Vec<String>,
    pub(crate) rows: Vec<TableGridRow>,
    // Rules and comments after the last row, and a `longtable`'s caption there.
    pub(crate) after: Vec<String>,
    // Why the grid can't edit the table, which then has no columns or rows here.
    pub(crate) refused: Option<Message>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct TableGridColumn {
    // None for a paragraph column.
    pub(crate) align: Option<ColumnAlign>,
    // A `p`, `m` or `b` column's width as written.
    pub(crate) width: Option<String>,
    // Its part of the column spec as written, with any `>{…}` and `<{…}`.
    pub(crate) spec: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct TableGridRow {
    // Rules and comments on the lines above it, and in a `longtable` a caption's row and the marks that end a head
    // or foot.
    pub(crate) before: Vec<String>,
    pub(crate) cells: Vec<TableGridCell>,
    // Its end as written, `\\`, `\\[2pt]` or `\tabularnewline`; empty for a last row without one.
    pub(crate) end: String,
    // The same after its end on its line.
    pub(crate) after: Vec<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct TableGridCell {
    // Its LaTeX as written, without the spaces around it.
    pub(crate) text: String,
    pub(crate) range: TextRange,
    // More than one for a `\multicolumn`.
    pub(crate) columns: u32,
}

#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ColumnAlign {
    Left,
    Center,
    Right,
}

/// The tabs a line is indented with, and a number of characters after them.
type Place<'a> = (&'a [u16], usize);

/// Ranges of the source and their new text, and the selection once they are made, if not the old one moved.
type Rewrite = (Vec<(Range<usize>, String)>, Option<TextRange>);

#[derive(Default)]
struct Row {
    before: Vec<Range<usize>>,
    cells: Vec<Cell>,
    end: Range<usize>,
    after: Vec<Range<usize>>,
}

/// A cell's `raw` text runs from the separator before it to the one after it; an empty one's `text` is after the space
/// that follows the separator. A `\multicolumn` has the place of its count.
struct Cell {
    raw: Range<usize>,
    text: Range<usize>,
    columns: usize,
    count: Option<Range<usize>>,
}

/// A column spec with any `*{n}{…}` written out, and where each column, and its letter or `p{…}`, is in it.
struct Spec {
    text: Vec<u16>,
    columns: Vec<Range<usize>>,
    cores: Vec<Range<usize>>,
}

pub(crate) struct Table<'a> {
    source: &'a Text,
    spec_range: Range<usize>,
    spec: Spec,
    rows: Vec<Row>,
    after: Vec<Range<usize>>,
    spaced: bool,
}

struct Found<'a> {
    environment: String,
    range: Range<usize>,
    table: Result<Table<'a>, Message>,
}

impl SourceDocument {
    fn table_at(&mut self, selection: TextRange) -> Option<Found<'_>> {
        let caret = clamp(selection, self.text.len()).start as usize;
        let units = &self.text.units;
        let mut scanner = self.scans.resume(&self.text, caret, caret).scanner;
        scanner.run(units, caret, &[], &mut ());
        let table = |g: &&Group| g.environment().is_some_and(|e| ENVIRONMENTS.contains(&e));
        let open = scanner.groups().find(table)?.open;
        let mut scanner = self.scans.resume(&self.text, open, open).scanner;
        scanner.run(units, open, &[], &mut ());
        Some(read(&self.text, scanner))
    }

    pub(crate) fn table_grid(&mut self, selection: TextRange) -> Option<TableGrid> {
        self.table_at(selection).map(|found| found.grid())
    }

    /// An edit to the table at the selection: none outside one, refused with the reason in one the grid can't read.
    pub(crate) fn edit_table(
        &mut self,
        selection: TextRange,
        edit: impl FnOnce(&Table) -> Result<Option<Rewrite>, Message>,
    ) -> Result<Option<Change>, Message> {
        let Some(found) = self.table_at(selection) else {
            return Ok(None);
        };
        let table = found.table?;
        let Some((mut rewrites, selected)) = edit(&table)? else {
            return Ok(None);
        };
        rewrites.retain(|(range, text)| {
            !table.source.units[range.clone()]
                .iter()
                .copied()
                .eq(text.encode_utf16())
        });
        rewrites.sort_by_key(|(range, _)| range.start);
        let mut edits: Vec<TextEdit> = Vec::new();
        for (range, text) in rewrites {
            let start = range.start as u32;
            match edits.last_mut() {
                // Removals that meet are one.
                Some(last)
                    if text.is_empty()
                        && last.text.is_empty()
                        && start <= last.start + last.length =>
                {
                    last.length = last.length.max(range.end as u32 - last.start);
                }
                _ => edits.push(splice(range.start, range.len(), text)),
            }
        }
        // A letter that an edit leaves straight after a command's name would read as more of the name.
        let mut met = None;
        for edit in &mut edits {
            let (start, end) = (edit.start as usize, (edit.start + edit.length) as usize);
            let written = edit.text.encode_utf16().next();
            let next = written.or_else(|| table.source.units.get(end).copied());
            if met != Some(start)
                && next.is_some_and(letter)
                && super::command_name_ends(&table.source.units[..start])
            {
                edit.text.insert(0, ' ');
            }
            met = Some(end);
        }
        let selection = selected.unwrap_or_else(|| map_selections(&edits, &[selection])[0]);
        let selections = vec![selection];
        Ok(Some(Change { edits, selections }))
    }
}

/// The scanner reads one token at a time when finding rows and checking replacement text.
#[derive(Default)]
struct Token {
    comment: bool,
    closed: Option<(usize, Range<usize>)>,
}

impl Visit for Token {
    fn comment(&mut self, _: usize, _: usize) {
        self.comment = true;
    }

    fn closed(&mut self, group: &Group, close: Range<usize>) {
        self.closed = Some((group.open, close));
    }
}

/// Reads the table whose `\begin` the scanner is at a token at a time, so that `&` and `\\` count only where the
/// table's own group is the innermost: not in braces, maths, comments, verbatim or a nested environment.
fn read(source: &Text, mut scanner: Scanner) -> Found<'_> {
    let units = &source.units;
    let open = scanner.i;
    scanner.run(units, open + 1, &[], &mut ());
    let depth = scanner.groups().count();
    let environment = scanner.groups().next().and_then(Group::environment);
    let environment = environment.unwrap_or_default().to_owned();
    let mut spec = braced(units, scanner.i);
    if matches!(environment.as_str(), "tabular*" | "tabularx") {
        spec = braced(units, spec.1);
    }
    let (spec, mut skip) = spec;
    let mut refused = None;
    let mut rows = Building {
        units,
        ..Building::default()
    };
    let long = environment == "longtable";
    // Where a caption's row started, and whether a row ended on that line.
    let mut caption: Option<(usize, bool)> = None;
    let close = loop {
        let at = scanner.i;
        if at >= units.len() {
            break None;
        }
        let level = scanner.groups().count();
        let mut token = Token::default();
        scanner.run(units, at + 1, &[], &mut token);
        if let Some((start, close)) = token.closed
            && start == open
        {
            if level > depth || skip > close.start {
                refused.get_or_insert_with(messages::table_unbalanced);
            }
            break Some(close);
        }
        let Some(inside) = scanner.groups().count().checked_sub(depth) else {
            refused.get_or_insert_with(messages::table_unbalanced);
            break Some(at..scanner.i);
        };
        let word = control_word(units, at);
        let word = word.as_deref();
        let mut around = scanner.groups().take(inside);
        let unseen = |w: &&str| {
            *w == "multirow"
                || LONG.contains(w)
                || MAKING_ROWS.split(' ').any(|m| m == *w)
                || level == depth && matches!(*w, "cr" | "crcr")
        };
        if let Some(word) = word.filter(unseen)
            && around.all(|g| g.environment().is_none())
        {
            let between = level == depth && at >= skip && rows.open.is_none() && caption.is_none();
            if !(long && between && LONG.contains(&word)) {
                refused.get_or_insert_with(|| match word {
                    "multirow" => messages::table_multirow(),
                    _ => messages::table_rows_made(word),
                });
            }
        }
        if at < skip || level != depth || refused.is_some() {
            continue;
        }
        let u = units[at];
        let ended = row_end(units, at, word).then(|| {
            let starred = units.get(scanner.i).is_some_and(|&v| is(v, '*'));
            arguments_end(units, scanner.i + starred as usize, "[")
        });
        if u == NEWLINE {
            rows.ending = false;
        } else if let Some((start, on_row)) = caption {
            // A caption's row is the caption's as far as its end: nothing in it is a cell.
            if let Some(end) = ended {
                skip = end;
                rows.item_on(start..end, on_row);
                caption = None;
            } else if is(u, '&') {
                refused = Some(messages::table_rows_made("caption"));
            }
        } else if token.comment && rows.open.is_none() {
            rows.item(at..source.around(at).end);
        } else if is(u, '&') {
            rows.separate(at);
        } else if let Some(end) = ended {
            skip = end;
            rows.end(at, at..end);
        } else if word == Some("caption") {
            caption = Some((at, rows.ending));
        } else if let Some(arguments) = word.and_then(rule).filter(|_| rows.open.is_none()) {
            skip = arguments_end(units, scanner.i, arguments);
            rows.item(at..skip);
        } else if !tex_space(u) {
            rows.content(at);
        }
    };
    if let (Some((start, on_row)), Some(close)) = (caption, &close) {
        // A caption after the last row needs no end.
        let blank = |u: &&u16| tex_space(**u) || **u == NEWLINE;
        let written = &units[start..close.start];
        let end = close.start - written.iter().rev().take_while(blank).count();
        rows.item_on(start..end, on_row);
    }
    let range = open..close.as_ref().map_or(units.len(), |close| close.end);
    let table = match (close, refused) {
        (None, _) => Err(messages::never_ended(&environment)),
        (_, Some(refused)) => Err(refused),
        (Some(close), None) => table(source, spec.map(|(_, at)| at), rows.finish(close.start)),
    };
    Found {
        environment,
        range,
        table,
    }
}

fn table(
    source: &Text,
    spec_range: Option<Range<usize>>,
    (mut rows, after): (Vec<Row>, Vec<Range<usize>>),
) -> Result<Table<'_>, Message> {
    let units = &source.units;
    let unread = messages::table_columns_unread;
    let spec_range = spec_range.unwrap_or_default();
    let written = &units[spec_range.clone()];
    let spec = columns(written)
        .ok_or_else(|| unread(format!("{{{}}}", String::from_utf16_lossy(written))))?;
    for (index, row) in rows.iter_mut().enumerate() {
        for cell in &mut row.cells {
            let spans = |at| control_word(units, at).as_deref() == Some("multicolumn");
            if !spans(cell.text.start) {
                if cell.text.clone().any(spans) {
                    return Err(unread(r"\multicolumn".into()));
                }
                continue;
            }
            let count = braced(units, cell.text.start + r"\multicolumn".len()).0;
            let count = count.and_then(|(n, at)| Some((n.trim().parse().ok()?, at)));
            let count = count.filter(|&(n, _)| n > 0);
            let (n, at) = count.ok_or_else(|| unread(r"\multicolumn".into()))?;
            (cell.columns, cell.count) = (n, Some(at));
        }
        if row.width() > spec.columns.len() {
            return Err(messages::table_row_too_long(index + 1, spec.columns.len()));
        }
    }
    let indent = |cell: &Cell| &units[source.around(cell.raw.start).start..cell.raw.start];
    let firsts = rows.iter().map(|row| &row.cells[0]);
    let filled = firsts
        .filter(|cell| !cell.text.is_empty())
        .find(|cell| blank_line(indent(cell)));
    if let Some(own) = filled.map(indent) {
        // An empty first cell's padding is the cell's, not the line's indentation.
        for cell in rows.iter_mut().map(|row| &mut row.cells[0]) {
            let blank = indent(cell);
            let padding = blank.len().saturating_sub(own.len());
            if cell.text.is_empty() && padding > 0 && blank_line(blank) && blank.starts_with(own) {
                cell.raw.start -= padding;
                cell.text = cell.raw.start..cell.raw.start;
            }
        }
    }
    let second = rows.iter().find_map(|row| row.cells.get(1));
    let blank = |&u: &u16| tex_space(u) || u == NEWLINE;
    let spaced = second.is_none_or(|c| units.get(c.raw.start).is_some_and(blank));
    Ok(Table {
        source,
        spec_range,
        spec,
        rows,
        after,
        spaced,
    })
}

#[derive(Default)]
struct Building<'a> {
    units: &'a [u16],
    rows: Vec<Row>,
    items: Vec<Range<usize>>,
    open: Option<Row>,
    start: usize,
    ending: bool,
}

impl Building<'_> {
    /// A rule or comment: after the last row while on the line it ends, before the next row otherwise.
    fn item(&mut self, range: Range<usize>) {
        self.item_on(range, self.ending);
    }

    fn item_on(&mut self, range: Range<usize>, ending: bool) {
        match self.rows.last_mut() {
            Some(row) if ending => row.after.push(range),
            _ => self.items.push(range),
        }
    }

    fn content(&mut self, at: usize) -> &mut Row {
        if self.open.is_none() {
            self.start = at;
        }
        self.ending = false;
        let before = std::mem::take(&mut self.items);
        self.open.get_or_insert_with(|| Row {
            before,
            ..Row::default()
        })
    }

    fn separate(&mut self, at: usize) {
        let units = self.units;
        let start = if self.open.is_some() { self.start } else { at };
        self.content(at).cells.push(cell(units, start..at));
        self.start = at + 1;
    }

    fn end(&mut self, at: usize, end: Range<usize>) {
        self.separate(at);
        self.rows
            .extend(self.open.take().map(|row| Row { end, ..row }));
        self.ending = true;
    }

    fn finish(mut self, at: usize) -> (Vec<Row>, Vec<Range<usize>>) {
        if self.open.is_some() {
            self.separate(at);
        }
        if let Some(mut row) = self.open.take() {
            let last = row.cells.last_mut().expect("a row has a cell");
            last.raw.end = last.text.end;
            row.end = last.raw.end..last.raw.end;
            self.rows.push(row);
        }
        (self.rows, self.items)
    }
}

fn cell(units: &[u16], raw: Range<usize>) -> Cell {
    let blank = |u: &u16| tex_space(*u) || *u == NEWLINE;
    let start = raw.start + units[raw.clone()].iter().take_while(|u| blank(u)).count();
    let mut end = raw.end;
    while end > start && blank(&units[end - 1]) && !escaped(units, end - 1) {
        end -= 1;
    }
    let spaced = raw.start < raw.end && matches!(units[raw.start], 0x20 | 0x09);
    let empty = raw.start + spaced as usize;
    Cell {
        text: if start < end {
            start..end
        } else {
            empty..empty
        },
        raw,
        columns: 1,
        count: None,
    }
}

fn control_word(units: &[u16], at: usize) -> Option<String> {
    let rest = units.get(at..)?.strip_prefix(&[u16::from(b'\\')])?;
    let name = rest.iter().take_while(|&&u| letter(u)).count();
    (name > 0).then(|| String::from_utf16_lossy(&rest[..name]))
}

/// Whether a row ends at `at`: at `\\`, or at `\tabularnewline`, which ends one where a column has given `\\`
/// another meaning.
fn row_end(units: &[u16], at: usize, word: Option<&str>) -> bool {
    let slashes = is(units[at], '\\') && units.get(at + 1).is_some_and(|&v| is(v, '\\'));
    slashes || word == Some(NEWLINE_COMMAND)
}

/// Past the `{…}`, `[…]` or `(…)` opening at `at`, braces inside it paired.
fn past_group(units: &[u16], at: usize) -> Option<usize> {
    let close = match char::from_u32(u32::from(*units.get(at)?))? {
        '{' => '}',
        '[' => ']',
        '(' => ')',
        _ => return None,
    };
    let mut depth = 0;
    let closes = |&i: &usize| {
        let (u, plain) = (units[i], !escaped(units, i));
        if plain {
            depth += is(u, '{') as i32 - is(u, '}') as i32;
        }
        plain && depth == 0 && is(u, close)
    };
    (at..units.len()).find(closes).map(|i| i + 1)
}

/// Past a command's arguments, each opening with a character of `arguments` where it is there.
fn arguments_end(units: &[u16], mut end: usize, arguments: &str) -> usize {
    for open in arguments.chars() {
        let at = end + units[end..].iter().take_while(|&&u| tex_space(u)).count();
        if units.get(at).is_some_and(|&u| is(u, open))
            && let Some(past) = past_group(units, at)
        {
            end = past;
        }
    }
    end
}

/// The columns of a spec: `l`, `c`, `r`, `p{…}`, `m{…}`, `b{…}` and `X`, with `|`, `@{…}` and `!{…}` between them,
/// `>{…}` before and `<{…}` after one, and `*{n}{…}` as n copies. A spec whose `*`s would write out longer than
/// `WRITTEN_OUT` between them isn't read.
fn columns(spec: &[u16]) -> Option<Spec> {
    let mut text = spec.to_vec();
    let mut left = WRITTEN_OUT;
    let (mut columns, mut cores, mut prefix): (Vec<Range<usize>>, Vec<_>, _) =
        (vec![], vec![], None);
    let mut i = 0;
    while i < text.len() {
        let group = || past_group(&text, i + 1);
        let (end, core) = match char::from_u32(u32::from(text[i]))? {
            ' ' | '\t' | '\n' | '\r' | '|' => (i + 1, false),
            '*' => {
                // Expand only at column level. Charge nested and empty repeats before copying.
                let count = group()?;
                let n: usize = String::from_utf16_lossy(&text[i + 2..count - 1])
                    .trim()
                    .parse()
                    .ok()?;
                let end = past_group(&text, count)?;
                let copied = count + 1..end - 1;
                let written = n.checked_mul(copied.len())?.max(1);
                left = left.checked_sub(written).filter(|&left| left > 0)?;
                let copies = text[copied].repeat(n);
                text.splice(i..end, copies);
                continue;
            }
            '@' | '!' => (group()?, false),
            '>' => {
                prefix.get_or_insert(i);
                (group()?, false)
            }
            '<' if prefix.is_none() => {
                let end = group()?;
                columns.last_mut()?.end = end;
                (end, false)
            }
            'l' | 'c' | 'r' | 'X' => (i + 1, true),
            'p' | 'm' | 'b' => (group()?, true),
            _ => return None,
        };
        if core {
            columns.push(prefix.take().unwrap_or(i)..end);
            cores.push(i..end);
        }
        i = end;
    }
    (prefix.is_none() && !columns.is_empty()).then_some(Spec {
        text,
        columns,
        cores,
    })
}

impl Spec {
    fn replaced(&self, range: Range<usize>, with: &[u16]) -> Vec<u16> {
        let mut text = self.text.clone();
        text.splice(range, with.iter().copied());
        text
    }

    /// What is before column `k`, after the one before it.
    fn between(&self, k: usize) -> Range<usize> {
        let start = k.checked_sub(1).map_or(0, |k| self.columns[k].end);
        start..self.columns.get(k).map_or(self.text.len(), |c| c.start)
    }

    /// A copy of column `like` put at `k`, kept from the column beside it by the rule between columns nearest it, or
    /// in a table of one column by its `|`.
    fn inserted(&self, k: usize, like: usize) -> Vec<u16> {
        let n = self.columns.len();
        let rule = match n {
            1 if self.text[self.between(0)].iter().all(|&u| is(u, '|')) => self.between(0),
            1 => 0..0,
            _ => self.between(k.clamp(1, n - 1)),
        };
        let (column, rule) = (&self.text[self.columns[like].clone()], &self.text[rule]);
        match self.columns.get(k) {
            Some(next) => self.replaced(next.start..next.start, &[column, rule].concat()),
            None => {
                let end = self.columns[n - 1].end;
                self.replaced(end..end, &[rule, column].concat())
            }
        }
    }

    fn removed(&self, k: usize) -> Vec<u16> {
        let range = match self.columns.get(k + 1) {
            Some(next) => self.columns[k].start..next.start,
            None => self.columns[k - 1].end..self.columns[k].end,
        };
        self.replaced(range, &[])
    }
}

impl Row {
    fn start(&self) -> usize {
        self.cells[0].raw.start
    }

    /// The cell holding `column`, and the first column it holds.
    fn at(&self, column: usize) -> Option<(usize, usize)> {
        let mut start = 0;
        for (i, cell) in self.cells.iter().enumerate() {
            if column < start + cell.columns {
                return Some((i, start));
            }
            start += cell.columns;
        }
        None
    }

    fn width(&self) -> usize {
        self.cells
            .iter()
            .map(|cell| cell.columns)
            .fold(0, usize::saturating_add)
    }
}

impl Found<'_> {
    fn grid(&self) -> TableGrid {
        let mut grid = TableGrid {
            environment: self.environment.clone(),
            range: span(self.range.start, self.range.len()),
            columns: vec![],
            rules: vec![],
            rows: vec![],
            after: vec![],
            refused: self.table.as_ref().err().cloned(),
        };
        let Ok(table) = &self.table else {
            return grid;
        };
        let strings = |ranges: &[Range<usize>]| ranges.iter().map(|r| table.string(r)).collect();
        let spec = &table.spec;
        let text = |range: Range<usize>| String::from_utf16_lossy(&spec.text[range]);
        let column = |(column, core): (&Range<usize>, &Range<usize>)| TableGridColumn {
            align: match char::from_u32(u32::from(spec.text[core.start])) {
                Some('l') => Some(ColumnAlign::Left),
                Some('c') => Some(ColumnAlign::Center),
                Some('r') => Some(ColumnAlign::Right),
                _ => None,
            },
            width: (core.len() > 1).then(|| text(core.start + 2..core.end - 1)),
            spec: text(column.clone()),
        };
        grid.columns = spec.columns.iter().zip(&spec.cores).map(column).collect();
        grid.rules = (0..=spec.columns.len())
            .map(|k| text(spec.between(k)))
            .collect();
        let cell = |cell: &Cell| TableGridCell {
            text: table.string(&cell.text),
            range: span(cell.text.start, cell.text.len()),
            columns: cell.columns as u32,
        };
        let row = |row: &Row| TableGridRow {
            before: strings(&row.before),
            cells: row.cells.iter().map(cell).collect(),
            end: table.string(&row.end),
            after: strings(&row.after),
        };
        grid.rows = table.rows.iter().map(row).collect();
        grid.after = strings(&table.after);
        grid
    }
}

impl Table<'_> {
    fn string(&self, range: &Range<usize>) -> String {
        String::from_utf16_lossy(&self.source.units[range.clone()])
    }

    fn gap(&self) -> &'static str {
        if self.spaced { " " } else { "" }
    }

    /// After the last cell of an unterminated row, a trailing comment forces a separator onto its own line.
    fn gap_after(&self, cell: &Cell) -> &'static str {
        let text = &self.source.units[cell.text.clone()];
        if text.contains(&u16::from(b'%'))
            && let Some(&at) = super::comments::starts(text).last()
            && !text[at..].contains(&NEWLINE)
        {
            self.source
                .newline(self.source.line_index(cell.text.end as u32))
        } else {
            self.gap()
        }
    }

    fn before(&self, at: usize) -> &[u16] {
        &self.source.units[self.source.around(at).start..at]
    }

    /// The place of `at` on its line: the tabs its line is indented with, and how many characters follow them. Two
    /// places are one where both are the same. None after a tab further along the line, which is as wide as the
    /// person's editor makes it.
    fn place(&self, at: usize) -> Option<Place<'_>> {
        let before = self.before(at);
        let indent = &before[..indentation(before)];
        let tabs = indent.iter().rposition(|&u| is(u, '\t'));
        let (tabs, rest) = before.split_at(tabs.map_or(0, |tab| tab + 1));
        let low_surrogate = |u: &&u16| (0xDC00..0xE000).contains(*u);
        let tab = rest.iter().any(|&u| is(u, '\t'));
        (!tab).then(|| (tabs, rest.iter().filter(|u| !low_surrogate(u)).count()))
    }

    /// Whether what lies between rows at `item` is a longtable's caption or one of its marks, which no edit takes,
    /// copies or reaches past.
    fn stays(&self, item: &Range<usize>) -> bool {
        control_word(&self.source.units, item.start)
            .is_some_and(|word| LONG.contains(&word.as_str()))
    }

    /// Where a row's own line ends: after its end and the rules and comments that follow it there, as far as a
    /// caption or mark.
    fn line_end(&self, row: &Row) -> usize {
        let own = row.after.iter().take_while(|item| !self.stays(item));
        own.last().map_or(row.end.end, |item| item.end)
    }

    /// How a row put beside `row` ends: as that row does, or else the nearest row above or below that has an end.
    fn row_end(&self, row: usize) -> &'static str {
        let (above, below) = self.rows.split_at((row + 1).min(self.rows.len()));
        let ended = above.iter().rev().chain(below).find(|r| !r.end.is_empty());
        let word = ended.and_then(|r| control_word(&self.source.units, r.end.start));
        match word.as_deref() {
            Some(NEWLINE_COMMAND) => "\\tabularnewline",
            _ => "\\\\",
        }
    }

    fn indent(&self, row: &Row) -> String {
        std::iter::once(row)
            .chain(&self.rows)
            .map(|row| self.before(row.start()))
            .find(|before| blank_line(before))
            .map_or_else(String::new, String::from_utf16_lossy)
    }

    /// The cells starting column `j` that a separator follows on their line, and the place of those separators, if
    /// it is the same for all of them.
    fn ends(&self, j: usize) -> Option<(Vec<&Cell>, Place<'_>)> {
        let (mut cells, mut place) = (Vec::new(), None);
        for row in &self.rows {
            let Some((i, start)) = row.at(j) else {
                continue;
            };
            let cell = &row.cells[i];
            let followed = i + 1 < row.cells.len() || !row.end.is_empty();
            let one_line = !self.source.units[cell.raw.clone()].contains(&NEWLINE);
            if start == j && cell.columns == 1 && followed && one_line {
                let at = self.place(cell.raw.end)?;
                (*place.get_or_insert(at) == at).then_some(())?;
                cells.push(cell);
            }
        }
        Some((cells, place?)).filter(|(cells, _)| cells.len() > 1)
    }

    /// A table is padded when some column's separators line up with extra space after a filled cell.
    fn padded(&self) -> bool {
        let extra = |c: &&Cell| !c.text.is_empty() && c.raw.end - c.text.end > self.gap().len();
        (0..self.spec.columns.len()).any(|j| {
            self.ends(j)
                .is_some_and(|(cells, _)| cells.iter().any(extra))
        })
    }

    fn spec_rewrite(&self, spec: &[u16]) -> (Range<usize>, String) {
        (self.spec_range.clone(), String::from_utf16_lossy(spec))
    }

    fn recount(&self, cell: &Cell, by: isize) -> (Range<usize>, String) {
        let count = cell
            .count
            .clone()
            .expect("a cell of several columns has a count");
        (count, cell.columns.saturating_add_signed(by).to_string())
    }

    /// The `\cline` and `\cmidrule` ranges mapped, a rule taken out where its range is gone.
    fn renumbered(
        &self,
        map: impl Fn(usize, usize) -> Option<(usize, usize)>,
    ) -> Vec<(Range<usize>, String)> {
        let items = self
            .rows
            .iter()
            .flat_map(|row| row.before.iter().chain(&row.after));
        let renumber = |item: &Range<usize>| {
            let rule = self.string(item);
            let found = RULE_COLUMNS.captures(&rule)?;
            let (from, to) = (found.get(1)?, found.get(2)?);
            let (a, b) = (from.as_str().parse().ok()?, to.as_str().parse().ok()?);
            if a == 0 || a > b || b > self.spec.columns.len() {
                return None;
            }
            let Some((a, b)) = map(a, b) else {
                return Some((self.removal(item.clone()), String::new()));
            };
            let (head, middle, tail) = (
                &rule[..from.start()],
                &rule[from.end()..to.start()],
                &rule[to.end()..],
            );
            Some((item.clone(), format!("{head}{a}{middle}{b}{tail}")))
        };
        items.chain(&self.after).filter_map(renumber).collect()
    }

    /// What taking out `range` takes: its whole line if nothing else is on it, else the spaces before it, or after it
    /// at a line's start.
    fn removal(&self, range: Range<usize>) -> Range<usize> {
        let units = &self.source.units;
        let spaces =
            |run: &mut dyn Iterator<Item = &u16>| run.take_while(|&&u| tex_space(u)).count();
        let start = range.start - spaces(&mut units[..range.start].iter().rev());
        let end = range.end + spaces(&mut units[range.end..].iter());
        let alone = start == 0 || units[start - 1] == NEWLINE;
        match (alone, units.get(end).is_none_or(|&u| u == NEWLINE)) {
            (true, true) => start..(end + 1).min(units.len()),
            (true, false) => range.start..end,
            (false, _) => start..range.end,
        }
    }

    /// A cell's text set to `text` as `contained` writes it, or refused as it refuses it. Text in a cell that was or
    /// becomes empty gets the spaces the table puts around a cell; in an aligned column the column is padded again.
    pub(crate) fn set_cell(
        &self,
        row: usize,
        cell: usize,
        text: &str,
    ) -> Result<Option<Rewrite>, Message> {
        let Some(r) = self.rows.get(row) else {
            return Ok(None);
        };
        let Some(c) = r.cells.get(cell) else {
            return Ok(None);
        };
        let line = &self.source.units[c.text.end..self.source.around(c.text.end).next];
        let line = line.strip_suffix(&[NEWLINE]).unwrap_or(line);
        let mut text = contained(text, if blank_line(line) { '\n' } else { '&' })?;
        if cell == 0 && text.trim_start().starts_with(['[', '*']) {
            text.insert_str(0, "{}");
        }
        if text.is_empty() && r.cells.len() == 1 && r.end.is_empty() {
            text = self.row_end(row).to_owned();
        }
        let column = r.cells[..cell].iter().map(|c| c.columns).sum();
        if !text.contains(['\n', '\t'])
            && let Some((cells, (_, place))) = self.ends(column)
            && cells.iter().any(|a| a.raw == c.raw)
            && self.padded()
        {
            let place_of = |at| self.place(at).map_or(0, |(_, place)| place);
            let changed_end = place_of(c.text.start) + text.chars().count();
            let end_of = |a: &Cell| {
                if a.raw == c.raw {
                    changed_end
                } else {
                    place_of(a.text.end)
                }
            };
            let filled = cells.iter().filter(|a| !a.text.is_empty());
            let gap = filled
                .map(|a| place - place_of(a.text.end))
                .min()
                .unwrap_or(self.gap().len());
            let end = cells.iter().copied().map(end_of).max().unwrap_or_default() + gap;
            // Replacing an untouched cell's text would move any selection in it to its end.
            let pad = |a: &Cell| {
                let spaces = " ".repeat(end - end_of(a));
                if a.raw == c.raw {
                    (a.text.start..a.raw.end, format!("{text}{spaces}"))
                } else {
                    (a.text.end..a.raw.end, spaces)
                }
            };
            return Ok(Some((cells.into_iter().map(pad).collect(), None)));
        }
        let one_line = !self.source.units[c.raw.clone()].contains(&NEWLINE);
        if !(c.text.is_empty() || text.is_empty()) || !one_line {
            return Ok(Some((vec![(c.text.clone(), text)], None)));
        }
        let followed = cell + 1 < r.cells.len() || !r.end.is_empty();
        let lead = if cell > 0 { self.gap() } else { "" };
        let trail = if followed { self.gap() } else { "" };
        let written = match text.is_empty() {
            true if lead.is_empty() => String::new(),
            true => trail.to_owned(),
            false => format!("{lead}{text}{trail}"),
        };
        Ok(Some((vec![(c.raw.clone(), written)], None)))
    }

    /// A blank row put above or below a row, at its indentation and ending as the rows do, with the rules every row
    /// ends with. A new last row can omit its end if the old one did. The selection is its first cell.
    pub(crate) fn insert_row(&self, row: usize, below: bool) -> Option<Rewrite> {
        let r = self.rows.get(row)?;
        let unended = r.end.is_empty();
        let indent = self.indent(r);
        let ending = self.row_end(row);
        // A single empty cell needs an explicit end or there is no new row.
        let needs_end = !below || !unended || self.spec.columns.len() == 1;
        let line = self.blank_row(&indent, needs_end.then_some(ending));
        let start = r.start();
        let newline = self.source.newline(self.source.line_index(start as u32));
        let (at, text, offset) = if below {
            let end = if unended {
                format!("{}{ending}", self.gap_after(r.cells.last()?))
            } else {
                String::new()
            };
            let offset = end.len() + newline.len() + indent.len();
            (
                self.line_end(r),
                format!("{end}{newline}{indent}{line}"),
                offset,
            )
        } else if blank_line(self.before(start)) {
            (
                self.source.around(start).start,
                format!("{indent}{line}{newline}"),
                indent.len(),
            )
        } else {
            (start, format!("{line} "), 0)
        };
        Some((vec![(at..at, text)], Some(span(at + offset, 0))))
    }

    /// A row of empty cells with the end given, padded to the separators' places in an aligned table whose lines are
    /// indented as this one is.
    fn blank_row(&self, indent: &str, end: Option<&str>) -> String {
        let indent: Vec<u16> = indent.encode_utf16().collect();
        let mut line = String::new();
        let padded = self.padded();
        for j in 0..self.spec.columns.len() {
            if j > 0 {
                line.push('&');
                line.push_str(self.gap());
            }
            if padded
                && let Some((_, (tabs, place))) = self.ends(j)
                && let Some(rest) = indent.strip_prefix(tabs)
                && !rest.iter().any(|&u| is(u, '\t'))
            {
                line.push_str(&" ".repeat(place.saturating_sub(rest.len() + line.len())));
            }
        }
        let Some(end) = end else {
            return line.trim_end().to_owned();
        };
        let rules = |row: &Row| {
            let rules = row
                .after
                .iter()
                .take_while(|item| !is(self.source.units[item.start], '%') && !self.stays(item));
            rules
                .map(|item| self.string(item))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut ends = self.rows.iter().map(rules);
        let first = ends.next().unwrap_or_default();
        match first.is_empty() || !ends.all(|end| end == first) {
            true => format!("{line}{end}"),
            false => format!("{line}{end} {first}"),
        }
    }

    /// A row taken out with what follows its end on its line. Where rules are both above and below it, those below
    /// go too, or those above for the last row, so the rows either side keep one rule between them. A longtable's
    /// caption or mark stays, and so do the rules beyond it.
    pub(crate) fn delete_row(&self, row: usize) -> Option<Rewrite> {
        let r = self.rows.get(row).filter(|_| self.rows.len() > 1)?;
        let rules = |items: &[Range<usize>]| {
            let rules = !items
                .iter()
                .any(|item| is(self.source.units[item.start], '%'));
            rules.then_some(items.first()?.start..items.last()?.end)
        };
        let stays = |item: &Range<usize>| self.stays(item);
        let below = self
            .rows
            .get(row + 1)
            .map_or(&self.after, |next| &next.before);
        let below = below.split(stays).next().unwrap_or_default();
        let below = if r.after.iter().any(stays) {
            &[]
        } else {
            below
        };
        let above = r.before.rsplit(stays).next().unwrap_or_default();
        let gone = match (rules(above), rules(below)) {
            (Some(above), Some(_)) if row + 1 == self.rows.len() => Some(above),
            (Some(_), below) => below,
            _ => None,
        };
        let removals = std::iter::once(r.start()..self.line_end(r)).chain(gone);
        Some((
            removals
                .map(|range| (self.removal(range), String::new()))
                .collect(),
            None,
        ))
    }

    /// A blank column put left or right of a column, with a copy of its spec and an empty cell in every row that
    /// reaches it. A `\multicolumn`, `\cline` or `\cmidrule` across it spans it too.
    pub(crate) fn insert_column(&self, column: usize, right: bool) -> Option<Rewrite> {
        (column < self.spec.columns.len()).then_some(())?;
        let k = column + right as usize;
        let mut rewrites = vec![self.spec_rewrite(&self.spec.inserted(k, column))];
        let separator = format!("&{}", self.gap());
        for row in &self.rows {
            let (cells, last) = (&row.cells, &row.cells[row.cells.len() - 1]);
            let at = match row.at(k) {
                Some((i, start)) if start < k => {
                    rewrites.push(self.recount(&cells[i], 1));
                    continue;
                }
                Some((0, _)) => cells[0].raw.start,
                Some((i, _)) => cells[i - 1].raw.end,
                None if row.width() != k => continue,
                None if row.end.is_empty() => {
                    rewrites.push((
                        last.text.end..last.text.end,
                        format!("{}&", self.gap_after(last)),
                    ));
                    continue;
                }
                None => last.raw.end,
            };
            rewrites.push((at..at, separator.clone()));
        }
        let shifted = |column: usize| column + (column > k) as usize;
        rewrites.extend(self.renumbered(|a, b| Some((shifted(a), shifted(b)))));
        Some((rewrites, None))
    }

    /// A column taken out of the spec, and out of every row with the separator before it, or after it for a row's
    /// first cell. A `\multicolumn`, `\cline` or `\cmidrule` across it spans one fewer; a rule over it alone goes.
    pub(crate) fn delete_column(&self, column: usize) -> Option<Rewrite> {
        (column < self.spec.columns.len() && self.spec.columns.len() > 1).then_some(())?;
        let mut rewrites = vec![self.spec_rewrite(&self.spec.removed(column))];
        for row in &self.rows {
            let Some((i, _)) = row.at(column) else {
                continue;
            };
            let cells = &row.cells;
            let unended = i + 1 == cells.len() && row.end.is_empty();
            let mut guard = "";
            let gone = match (cells[i].columns > 1, i.checked_sub(1), cells.get(1)) {
                (true, ..) => {
                    rewrites.push(self.recount(&cells[i], -1));
                    continue;
                }
                (_, Some(before), _) if unended => cells[before].text.end..cells[i].raw.end,
                (_, Some(before), _) => cells[before].raw.end..cells[i].raw.end,
                (_, None, Some(next)) => {
                    let starts = self.source.units[next.text.clone()].first();
                    if starts.is_some_and(|&u| u == b'[' as u16 || u == b'*' as u16) {
                        guard = "{}";
                    }
                    cells[0].raw.start..next.text.start
                }
                (_, None, None) => cells[0].text.clone(),
            };
            rewrites.push((gone, guard.to_owned()));
        }
        let gone = column + 1;
        rewrites.extend(self.renumbered(|a, b| {
            let (a, b) = (a - (a > gone) as usize, b - (b >= gone) as usize);
            (a <= b).then_some((a, b))
        }));
        Some((rewrites, None))
    }

    /// A column's alignment set in the spec, its rules and `>{…}` kept. A `p{…}`, `m{…}`, `b{…}` or `X` column loses
    /// its width.
    pub(crate) fn align_column(&self, column: usize, align: ColumnAlign) -> Option<Rewrite> {
        let core = self.spec.cores.get(column)?.clone();
        let letter = match align {
            ColumnAlign::Left => 'l',
            ColumnAlign::Center => 'c',
            ColumnAlign::Right => 'r',
        };
        Some((
            vec![self.spec_rewrite(&self.spec.replaced(core, &[letter as u16]))],
            None,
        ))
    }

    /// The text of the cell `step` cells on from the one at `at`, as the selection; past the last cell, a blank row
    /// below it.
    pub(crate) fn next_cell(&self, at: usize, step: i64) -> Option<Rewrite> {
        let mut cells = self.rows.iter().flat_map(|row| &row.cells);
        let next = match cells.clone().take_while(|c| c.raw.start <= at).count() {
            0 => (step > 0).then_some(0)?,
            n => (n - 1).checked_add_signed(step.try_into().ok()?)?,
        };
        match cells.nth(next) {
            Some(cell) => Some((vec![], Some(span(cell.text.start, cell.text.len())))),
            None => self.insert_row(self.rows.len().checked_sub(1)?, true),
        }
    }
}

/// `text` as one cell holds it, when `follows` comes after it on its line: an `&` that would end the cell is escaped,
/// and so is a `%` whose comment would take in what follows. Text that would end the row is refused, and so is text
/// that isn't whole without what is around it: a group it opens and doesn't close or closes and didn't open, or a
/// last command that would read on past it.
fn contained(text: &str, follows: char) -> Result<String, Message> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let length = units.len();
    units.push(follows as u16);
    let (mut scanner, mut written) = (Scanner::default(), Vec::with_capacity(length));
    while scanner.i < length {
        let (at, before, mut token) = (scanner.i, scanner.clone(), Token::default());
        scanner.run(&units, at + 1, &[], &mut token);
        let (u, top) = (units[at], before.groups().next().is_none());
        if scanner.i > length && token.comment {
            scanner = before;
            scanner.pass_escaped();
            written.extend([u16::from(b'\\'), u]);
            continue;
        }
        let word = control_word(&units, at);
        let ended = word.as_deref() == Some("end") && scanner.i > at + 4;
        if scanner.i > length || (is(u, '}') || ended) && token.closed.is_none() {
            return Err(messages::table_cell_unbalanced());
        }
        if top
            && (row_end(&units, at, word.as_deref())
                || matches!(word.as_deref(), Some("cr" | "crcr")))
        {
            return Err(messages::table_cell_ends_row());
        }
        if top && is(u, '&') {
            written.push(u16::from(b'\\'));
        }
        written.extend_from_slice(&units[at..scanner.i]);
    }
    if scanner.groups().next().is_some() {
        return Err(messages::table_cell_unbalanced());
    }
    Ok(String::from_utf16_lossy(&written))
}
