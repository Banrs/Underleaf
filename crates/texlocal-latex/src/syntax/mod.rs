mod call;
pub mod catalog;
pub mod comments;
mod complete;
mod edit;
mod folds;
mod grid;
pub(crate) mod headings;
mod highlight;
mod paste;
mod preview;
pub(crate) mod prose;
mod render;
pub(crate) mod scan;
mod scans;
mod snippet;
mod stack;
mod style;
mod sync;
pub(crate) mod table;
mod typing;

use std::ops::Range;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use call::{Source, Syntax};
use complete::SnippetField;
pub use complete::{Installed, SymbolKind, Symbols};
pub use complete::{definitions, usages};
pub use headings::document_class;
use highlight::Highlight;
pub use highlight::HighlightKind;
pub use sync::{SyncLines, labelled_lines, sync_lines};

use crate::utf16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[repr(C)]
pub struct TextRange {
    pub start: u32,
    pub length: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextEdit {
    pub start: u32,
    pub length: u32,
    pub text: String,
}

impl TextRange {
    fn bounds(self) -> (usize, usize) {
        let start = self.start as usize;
        (start, start.saturating_add(self.length as usize))
    }
}

fn range(start: u32, length: u32) -> TextRange {
    TextRange { start, length }
}

fn edit(start: u32, length: u32, text: impl Into<String>) -> TextEdit {
    TextEdit {
        start,
        length,
        text: text.into(),
    }
}

fn span(start: usize, length: usize) -> TextRange {
    range(start as u32, length as u32)
}

fn splice(start: usize, length: usize, text: impl Into<String>) -> TextEdit {
    edit(start as u32, length as u32, text)
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Checker {
    Spelling,
    WritingTools,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Insertion {
    pub(crate) edit: TextEdit,
    pub(crate) caret: u32,
    pub(crate) fields: Vec<SnippetField>,
}

impl Insertion {
    fn plain(edit: TextEdit, caret: usize) -> Self {
        Self {
            edit,
            caret: caret as u32,
            fields: vec![],
        }
    }
}

pub(crate) const NEWLINE: u16 = b'\n' as u16;
const CARRIAGE_RETURN: u16 = b'\r' as u16;

#[derive(Clone, Copy)]
pub(crate) struct Line {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) next: usize,
}

pub struct Text {
    pub(crate) units: Vec<u16>,
    pub lines: Vec<u32>,
}

fn line_starts(units: &[u16], at: u32) -> impl Iterator<Item = u32> + '_ {
    units
        .iter()
        .enumerate()
        .filter(|&(_, &u)| u == NEWLINE)
        .map(move |(i, _)| at + i as u32 + 1)
}

impl Text {
    pub fn new(text: &str) -> Self {
        let units: Vec<u16> = text.encode_utf16().collect();
        let lines = std::iter::once(0).chain(line_starts(&units, 0)).collect();
        Self { units, lines }
    }

    fn len(&self) -> u32 {
        self.units.len() as u32
    }

    pub(crate) fn line_index(&self, offset: u32) -> usize {
        self.lines.partition_point(|&start| start <= offset) - 1
    }

    pub(crate) fn bounds(&self, index: usize) -> Line {
        let start = self.lines[index] as usize;
        let last = index + 1 == self.lines.len();
        let next = self
            .lines
            .get(index + 1)
            .map_or(self.units.len(), |&next| next as usize);
        let mut end = if last { next } else { next - 1 };
        if end > start && self.units[end - 1] == CARRIAGE_RETURN {
            end -= 1;
        }
        Line { start, end, next }
    }

    pub(crate) fn around(&self, offset: usize) -> Line {
        self.bounds(self.line_index(offset as u32))
    }

    /// The line break here, or on the preceding line when this is the last.
    fn newline(&self, index: usize) -> &'static str {
        let mut line = self.bounds(index);
        if line.end == line.next && index > 0 {
            line = self.bounds(index - 1);
        }
        match self.units[line.end..line.next] {
            [CARRIAGE_RETURN, NEWLINE] => "\r\n",
            [CARRIAGE_RETURN] => "\r",
            _ => "\n",
        }
    }

    pub(crate) fn string(&self, range: Range<usize>) -> String {
        utf16::lossy(&self.units[range])
    }

    /// The text of `within` with changes made in the order given. One that starts before the end of the last, or ends
    /// past `within`, isn't made.
    pub(crate) fn changed(
        &self,
        within: Range<usize>,
        changes: impl IntoIterator<Item = (Range<usize>, String)>,
    ) -> String {
        let (mut changed, mut at) = (String::new(), within.start);
        for (range, with) in changes {
            if range.start >= at && range.end <= within.end {
                changed.push_str(&self.string(at..range.start));
                changed.push_str(&with);
                at = range.end;
            }
        }
        changed + &self.string(at..within.end)
    }

    /// The spaces and tabs a line starts with.
    pub(crate) fn indent(&self, index: usize) -> String {
        let line = self.line(index);
        utf16::lossy(&line[..indentation(line)])
    }

    /// The number, from 1, of the line `at` is on.
    pub(crate) fn line_of(&self, at: usize) -> u32 {
        self.line_index(at as u32) as u32 + 1
    }

    pub(crate) fn line(&self, index: usize) -> &[u16] {
        let Line { start, end, .. } = self.bounds(index);
        &self.units[start..end]
    }

    fn replace(&mut self, start: u32, length: u32, text: &[u16]) -> usize {
        let end = start + length;
        let first = self.lines.partition_point(|&s| s <= start);
        let last = self.lines.partition_point(|&s| s <= end);
        let delta = text.len() as i64 - length as i64;
        for line in &mut self.lines[last..] {
            *line = (*line as i64 + delta) as u32;
        }
        self.lines.splice(first..last, line_starts(text, start));
        self.units
            .splice(start as usize..end as usize, text.iter().copied());
        first
    }
}

pub struct SourceDocument {
    text: Text,
    highlighter: highlight::Cache,
    scans: scans::Scans,
    symbols: Arc<Symbols>,
    typing: typing::Typing,
    pub path: String,
}

impl SourceDocument {
    pub fn new(text: &str) -> Self {
        Self {
            text: Text::new(text),
            highlighter: highlight::Cache::default(),
            scans: scans::Scans::default(),
            symbols: Arc::default(),
            typing: typing::Typing::default(),
            path: String::new(),
        }
    }

    pub fn named(text: &str, path: &str) -> Self {
        Self {
            path: path.to_owned(),
            ..Self::new(text)
        }
    }

    pub fn set_symbols(&mut self, symbols: Arc<Symbols>) {
        self.symbols = symbols;
    }

    pub fn edit(&mut self, start: u32, length: u32, text: &str) {
        let start = start.min(self.text.len());
        let length = length.min(self.text.len() - start);
        let units: Vec<u16> = text.encode_utf16().collect();
        let first = self.text.replace(start, length, &units);
        self.highlighter.forget_from(first);
        self.scans.forget_from(start as usize);
    }

    pub fn text(&self) -> String {
        utf16::lossy(&self.text.units)
    }

    pub fn holds(&self, text: &str) -> bool {
        self.text.units.iter().copied().eq(text.encode_utf16())
    }

    pub fn line_at(&self, offset: u32) -> u32 {
        self.text.line_index(offset) as u32 + 1
    }

    pub fn line_start(&self, line: u32) -> u32 {
        let index = (line.max(1) as usize - 1).min(self.text.lines.len() - 1);
        self.text.lines[index]
    }

    pub fn line(&self, line: u32) -> Option<String> {
        let index = (line as usize).checked_sub(1)?;
        (index < self.text.lines.len()).then(|| utf16::lossy(self.text.line(index)))
    }

    pub fn line_count(&self) -> u32 {
        self.text.lines.len() as u32
    }

    pub fn highlights(&mut self, start: u32, length: u32) -> Vec<Highlight> {
        let end = start.saturating_add(length).min(self.text.len());
        self.highlighter.highlights(&self.text, start.min(end), end)
    }

    pub fn command_ranges(&self, line: u32, command: &str) -> Vec<TextRange> {
        let index = line.max(1) as usize - 1;
        let name: Vec<u16> = command.encode_utf16().collect();
        if index >= self.text.lines.len() || name.is_empty() {
            return vec![];
        }
        let units = self.text.line(index);
        let tex_letter = |u: u16| letter(u) || is(u, '@');
        let code = &units[..comment_start(units)];
        let word = name.get(1).is_some_and(|&u| tex_letter(u));
        let (mut found, mut from) = (vec![], 0);
        while let Some(at) = scan::find(code, from, &name) {
            from = at + name.len();
            let longer = word && units.get(from).is_some_and(|&u| tex_letter(u));
            if !escaped(units, at) && !longer {
                found.push(span(at, name.len()));
            }
        }
        found
    }

    pub(crate) fn selects_command(&self, selection: TextRange) -> bool {
        let (start, end) = clamp(selection, self.text.len()).bounds();
        let units = &self.text.units;
        let backslash = |at: usize| is(units[at], '\\') && !escaped(units, at);
        start > 0 && backslash(start - 1) || end > start && backslash(start)
    }

    pub fn reset_typing(&mut self) {
        self.typing = typing::Typing::default();
    }

    fn scanned_to(&mut self, at: usize) -> scan::Scanner {
        let mut scanner = self.scans.resume(&self.text, at, at).scanner;
        scanner.run(&self.text.units[..at], at, &mut ());
        scanner
    }
}

pub(crate) fn is(u: u16, c: char) -> bool {
    u == c as u16
}

fn escaped(units: &[u16], at: usize) -> bool {
    let slashes = units[..at]
        .iter()
        .rev()
        .take_while(|&&u| is(u, '\\'))
        .count();
    slashes % 2 == 1
}

pub(crate) fn command_name_ends(code: &[u16]) -> bool {
    let letters = code.iter().rev().take_while(|&&u| letter(u)).count();
    letters > 0 && escaped(code, code.len() - letters)
}

fn comment_start(line: &[u16]) -> usize {
    let percent = |&i: &usize| is(line[i], '%') && !escaped(line, i);
    (0..line.len()).find(percent).unwrap_or(line.len())
}

const NAME: usize = 64;

pub(crate) const INDENT: &str = "  ";

fn ascii<'a>(units: &[u16], buf: &'a mut [u8; NAME]) -> &'a str {
    if units.len() > buf.len() || units.iter().any(|&u| u > 0x7f) {
        return "";
    }
    for (b, &u) in buf.iter_mut().zip(units) {
        *b = u as u8;
    }
    std::str::from_utf8(&buf[..units.len()]).unwrap_or_default()
}

pub(crate) fn letter(u: u16) -> bool {
    u < 128 && (u as u8).is_ascii_alphabetic()
}

fn indentation(line: &[u16]) -> usize {
    line.iter()
        .take_while(|&&u| is(u, ' ') || is(u, '\t'))
        .count()
}

fn clamp(selection: TextRange, len: u32) -> TextRange {
    let start = selection.start.min(len);
    range(start, selection.length.min(len - start))
}
