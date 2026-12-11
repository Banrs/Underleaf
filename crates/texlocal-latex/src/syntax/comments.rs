//! Comments written into the source, as `%` lines in one form that Overleaf shows and Git merges as text:
//!
//! ```text
//! % NOTE(Ada, 2026-12-10): Is this the right citation?
//! % REPLY(Ben, 2026-12-11): Yes, see page 4.
//! The paragraph the comment is about starts here.
//! ```
//!
//! A thread is a `NOTE` line and the `REPLY` lines directly under it, and is about the first line after it that isn't a
//! thread's. The `% TODO: text`, `% TODO text` and `% FIXME: text` lines people write already are threads too, with no
//! author or date.

use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;

use super::scan::{Scanner, Visit};
use super::{Line, Text, TextEdit, edit, indentation, is, splice};
use crate::facts::Place;
use crate::rich::write::escaped;
use crate::utf16;

/// The package whose `\todo` a thread is turned into.
pub const TODONOTES: &str = "todonotes";

static NOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*%[ \t]*(NOTE|REPLY)\(([^,)]*),[ \t]*(\d{4}-\d{2}-\d{2})[ \t]*\)[ \t]*:[ \t]*(.*?)[ \t]*$")
        .unwrap()
});

static TODO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*%[ \t]*(?:TODO|FIXME)(?::|[ \t]|$)[ \t]*(.*?)[ \t]*$").unwrap()
});

#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
// Swift's Foundation has a Thread.
#[schemars(rename = "CommentThread")]
pub struct Thread {
    // Its first line, from 1.
    pub line: u32,
    pub lines: u32,
    // The line it is about; one past the last line for a thread at the end of a file.
    pub anchor: u32,
    // That line's text.
    pub about: String,
    pub entries: Vec<Entry>,
}

impl Thread {
    /// The indices of its first and last lines.
    fn rows(&self) -> (usize, usize) {
        let first = self.line as usize - 1;
        (first, first + self.lines as usize - 1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Entry {
    pub kind: EntryKind,
    pub author: Option<String>,
    // As written, YYYY-MM-DD.
    pub date: Option<String>,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    Note,
    Reply,
    Todo,
}

#[derive(Default)]
struct Comments(Vec<usize>);

impl Visit for Comments {
    fn comment(&mut self, from: usize, _: usize) {
        self.0.push(from);
    }
}

pub fn threads(text: &Text) -> Vec<Thread> {
    let mut comments = Comments::default();
    Scanner::default().run(&text.units, text.units.len(), &[], &mut comments);
    read(text, &comments.0)
}

/// The threads of a text, given where the scanner found its comments: those that are a whole line.
pub(crate) fn read(text: &Text, comments: &[usize]) -> Vec<Thread> {
    let mut threads: Vec<Thread> = Vec::new();
    for &at in comments {
        let index = text.line_index(at as u32);
        let start = text.lines[index] as usize;
        let indented = text.units[start..at]
            .iter()
            .all(|&u| is(u, ' ') || is(u, '\t'));
        let Some(entry) = indented
            .then(|| entry(&utf16::lossy(text.line(index))))
            .flatten()
        else {
            continue;
        };
        let line = index as u32 + 1;
        match threads.last_mut() {
            Some(thread)
                if entry.kind == EntryKind::Reply && thread.line + thread.lines == line =>
            {
                thread.lines += 1;
                thread.entries.push(entry);
            }
            _ => threads.push(Thread {
                line,
                lines: 1,
                anchor: 0,
                about: String::new(),
                entries: vec![entry],
            }),
        }
    }
    // A thread directly above another is about what that one is about.
    for i in (0..threads.len()).rev() {
        let end = threads[i].line + threads[i].lines;
        let (anchor, about) = match threads.get(i + 1) {
            Some(below) if below.line == end => (below.anchor, below.about.clone()),
            _ => {
                let index = end as usize - 1;
                let about = (index < text.lines.len()).then(|| utf16::lossy(text.line(index)));
                (end, about.unwrap_or_default().trim().to_owned())
            }
        };
        (threads[i].anchor, threads[i].about) = (anchor, about);
    }
    threads
}

fn entry(line: &str) -> Option<Entry> {
    if let Some(note) = NOTE.captures(line) {
        let author = note[2].trim();
        return Some(Entry {
            kind: match &note[1] {
                "NOTE" => EntryKind::Note,
                _ => EntryKind::Reply,
            },
            author: (!author.is_empty()).then(|| author.to_owned()),
            date: Some(note[3].to_owned()),
            text: note[4].to_owned(),
        });
    }
    TODO.captures(line).map(|todo| Entry {
        kind: EntryKind::Todo,
        author: None,
        date: None,
        text: todo[1].to_owned(),
    })
}

fn thread_at(text: &Text, line: u32) -> Option<Thread> {
    let mut threads = threads(text).into_iter();
    threads.find(|thread| (thread.line..thread.line + thread.lines).contains(&line))
}

/// A `NOTE` line inserted above `line` at its indentation, or above the thread `line` is in. None when there's no such
/// line.
pub fn add(text: &Text, line: u32, author: &str, date: &str, body: &str) -> Option<TextEdit> {
    let line = thread_at(text, line).map_or(line, |thread| thread.line);
    let index = (line as usize)
        .checked_sub(1)
        .filter(|&i| i < text.lines.len())?;
    let note = written(text, index, "NOTE", author, date, body);
    Some(edit(text.lines[index], 0, note + &newline(text, index)))
}

/// A `REPLY` line under the last line of the thread `line` is in, at the thread's indentation.
pub fn reply(text: &Text, line: u32, author: &str, date: &str, body: &str) -> Option<TextEdit> {
    let (first, last) = thread_at(text, line)?.rows();
    let reply = written(text, first, "REPLY", author, date, body);
    let Line { end, next, .. } = text.bounds(last);
    let newline = newline(text, last);
    Some(match next > end {
        true => splice(next, 0, reply + &newline),
        false => splice(end, 0, newline + &reply),
    })
}

/// The lines of the thread `line` is in taken out.
pub fn resolve(text: &Text, line: u32) -> Option<TextEdit> {
    let (first, last) = thread_at(text, line)?.rows();
    Some(removal(text, first, last))
}

/// The thread `line` is in, as `todonotes` notes shown in the PDF: a `\todo{text}%` line for each of its entries, with
/// `[author={name}]` when it has one, in its place at the start of what it is about. The document needs `todonotes`.
pub fn as_todonote(text: &Text, line: u32) -> Option<TextEdit> {
    let thread = thread_at(text, line)?;
    let (first, last) = thread.rows();
    let indent = indent(text, first);
    let notes: Vec<String> = (thread.entries.iter())
        .map(|entry| {
            let author = (entry.author.as_deref())
                .map_or(String::new(), |a| format!("[author={{{}}}]", escaped(a)));
            format!("{indent}\\todo{author}{{{}}}%", escaped(&entry.text))
        })
        .collect();
    let start = text.lines[first] as usize;
    Some(splice(
        start,
        text.bounds(last).end - start,
        notes.join(&newline(text, first)),
    ))
}

/// `as_todonote`'s change to a whole text, as where it is and what goes there.
pub fn todonotes(source: &str, line: u32) -> Option<(Place, String)> {
    let text = Text::new(source);
    let TextEdit {
        start,
        length,
        text: notes,
    } = as_todonote(&text, line)?;
    let range = start as usize..(start + length) as usize;
    Some((Place::of(&text, range), notes))
}

/// The text with every thread's lines taken out, or none when it has no thread.
pub fn without_threads(source: &str) -> Option<String> {
    let text = Text::new(source);
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for thread in threads(&text) {
        match runs.last_mut() {
            Some(run) if run.1 == thread.line => run.1 += thread.lines,
            _ => runs.push((thread.line, thread.line + thread.lines)),
        }
    }
    if runs.is_empty() {
        return None;
    }
    let mut units = text.units.clone();
    for (first, end) in runs.into_iter().rev() {
        let removal = removal(&text, first as usize - 1, end as usize - 2);
        let start = removal.start as usize;
        units.splice(start..start + removal.length as usize, []);
    }
    Some(utf16::lossy(&units))
}

/// The lines from `first` to `last`, with the line break after them, or before them at the end of the text.
fn removal(text: &Text, first: usize, last: usize) -> TextEdit {
    let Line { end, next, .. } = text.bounds(last);
    let start = match first {
        1.. if end == next => text.bounds(first - 1).end,
        _ => text.lines[first] as usize,
    };
    splice(start, next - start, "")
}

/// A comment line, its text on one line and its author's name without the commas and parentheses that end it.
fn written(text: &Text, index: usize, kind: &str, author: &str, date: &str, body: &str) -> String {
    let (author, body) = (
        one_line(author, &[',', ')', '\n', '\r']),
        one_line(body, &['\n', '\r']),
    );
    let line = format!("{}% {kind}({author}, {date}): {body}", indent(text, index));
    line.trim_end().to_owned()
}

fn one_line(text: &str, breaks: &[char]) -> String {
    let parts: Vec<&str> = text
        .split(breaks)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" ")
}

fn indent(text: &Text, index: usize) -> String {
    let line = text.line(index);
    utf16::lossy(&line[..indentation(line)])
}

/// The line break that ends the line at `index`, else the one above, else LF.
fn newline(text: &Text, index: usize) -> String {
    let ending = |index: usize| {
        let line = text.bounds(index);
        utf16::lossy(&text.units[line.end..line.next])
    };
    let found = [index, index.saturating_sub(1)]
        .map(ending)
        .into_iter()
        .find(|e| !e.is_empty());
    found.unwrap_or_else(|| "\n".to_owned())
}
