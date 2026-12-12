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
use super::{Line, Text, TextEdit, edit, indentation, splice};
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
    read(text, &starts(&text.units))
}

pub(crate) fn starts(units: &[u16]) -> Vec<usize> {
    let mut comments = Comments::default();
    Scanner::default().run(units, units.len(), &[], &mut comments);
    comments.0
}

/// Group whole-line comments before looking up the lines they refer to. Edits need only the groups.
fn grouped(text: &Text, comments: &[usize]) -> Vec<Thread> {
    let mut threads: Vec<Thread> = Vec::new();
    for &at in comments {
        let index = text.line_index(at as u32);
        let start = text.lines[index] as usize;
        if indentation(&text.units[start..at]) != at - start {
            continue;
        }
        let Some(entry) = entry(&utf16::lossy(text.line(index))) else {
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
    threads
}

pub(crate) fn read(text: &Text, comments: &[usize]) -> Vec<Thread> {
    let mut threads = grouped(text, comments);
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
    let mut threads = grouped(text, &starts(&text.units)).into_iter();
    threads.find(|thread| (thread.line..thread.line + thread.lines).contains(&line))
}

/// Insert above the line or its thread, only where a percent sign actually starts a comment.
pub fn add(text: &Text, line: u32, author: &str, date: &str, body: &str) -> Option<TextEdit> {
    let index = (line as usize).checked_sub(1)?;
    let start = *text.lines.get(index)? as usize;
    // Probe the new line in context, including an unfinished verbatim block at EOF.
    let mut prefix = Vec::with_capacity(start + 1);
    prefix.extend_from_slice(&text.units[..start]);
    prefix.push(b'%' as u16);
    let comments = starts(&prefix);
    (comments.last() == Some(&start)).then_some(())?;
    let index = grouped(text, &comments)
        .last()
        .filter(|thread| thread.rows().1 == index)
        .map_or(index, |thread| thread.rows().0);
    let note = written(&indent(text, index), "NOTE", author, date, body)?;
    Some(edit(text.lines[index], 0, note + text.newline(index)))
}

/// A `REPLY` line under the last line of the thread `line` is in, at the thread's indentation.
pub fn reply(text: &Text, line: u32, author: &str, date: &str, body: &str) -> Option<TextEdit> {
    let (first, last) = thread_at(text, line)?.rows();
    let reply = written(&indent(text, first), "REPLY", author, date, body)?;
    let Line { end, next, .. } = text.bounds(last);
    let newline = text.newline(last);
    Some(match next > end {
        true => splice(next, 0, reply + newline),
        false => splice(end, 0, format!("{newline}{reply}")),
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
        notes.join(text.newline(first)),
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
    let threads = grouped(&text, &starts(&text.units));
    threads.first()?;
    let (mut units, mut from) = (Vec::new(), 0);
    for run in threads.chunk_by(|a, b| a.line + a.lines == b.line) {
        let removed = removal(&text, run[0].rows().0, run.last()?.rows().1);
        units.extend_from_slice(&text.units[from..removed.start as usize]);
        from = (removed.start + removed.length) as usize;
    }
    units.extend_from_slice(&text.units[from..]);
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
fn written(indent: &str, kind: &str, author: &str, date: &str, body: &str) -> Option<String> {
    let (author, body) = (
        one_line(author, &[',', ')', '\n', '\r']),
        one_line(body, &['\n', '\r']),
    );
    let line = format!("{indent}% {kind}({author}, {date}): {body}");
    (&NOTE.captures(&line)?[3] == date).then(|| line.trim_end().to_owned())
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
