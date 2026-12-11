use std::ops::Range;

use super::stack::Stack;
use super::{NAME, NEWLINE, ascii, catalog::CATALOG, is, letter};

pub(crate) fn closing_brace(body: &str) -> Option<usize> {
    let (mut depth, mut slashes) = (1, 0);
    body.find(|c| {
        if slashes % 2 == 0 {
            depth += match c {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        depth == 0
    })
}

pub(crate) fn tex_space(u: u16) -> bool {
    matches!(u, 0x09 | 0x0d | 0x20)
}

pub(crate) fn blank_line(line: &[u16]) -> bool {
    line.iter().all(|&u| tex_space(u))
}

fn spaces_end(src: &[u16], from: usize) -> usize {
    from + src[from..].iter().take_while(|&&u| tex_space(u)).count()
}

fn paragraph_end(src: &[u16], at: usize) -> bool {
    src.get(spaces_end(src, at + 1)) == Some(&NEWLINE)
}

pub(super) fn find(src: &[u16], from: usize, needle: &[u16]) -> Option<usize> {
    let tail = src.get(from..)?;
    if needle.is_empty() {
        return Some(from);
    }
    tail.windows(needle.len())
        .position(|window| window == needle)
        .map(|at| from + at)
}

pub(crate) fn arguments(
    src: &[u16],
    mut i: usize,
    mut piece: impl FnMut(Range<usize>, bool),
) -> (usize, bool) {
    let at = |i: usize| char::from_u32(src[i] as u32).unwrap_or_default();
    let (mut close, mut from, mut depth) = (None, i, 0);
    while i < src.len() && !(at(i) == '\n' && paragraph_end(src, i)) {
        match (at(i), close) {
            ('%', _) => {
                if let Some(c) = close {
                    piece(from..i, c == '}');
                }
                i = find(src, i, &[NEWLINE]).unwrap_or(src.len());
                from = i;
                continue;
            }
            ('\\', Some(_)) if i + 1 < src.len() && at(i + 1) != '\n' => i += 1,
            ('{', Some(_)) => depth += 1,
            ('}', Some(_)) if depth > 0 => depth -= 1,
            (c, Some(delimiter)) if c == delimiter && depth == 0 => {
                piece(from..i, c == '}');
                if c == '}' {
                    return (i + 1, true);
                }
                close = None;
            }
            (_, Some(_)) | ('*' | ' ' | '\t' | '\r' | '\n', None) => {}
            ('[', None) => (close, from) = (Some(']'), i + 1),
            ('{', None) => (close, from) = (Some('}'), i + 1),
            _ => break,
        }
        i += 1;
    }
    if let Some(c) = close {
        piece(from..i, c == '}');
    }
    (i, false)
}

pub(crate) fn braced(units: &[u16], name_end: usize) -> (Option<(String, Range<usize>)>, usize) {
    let (mut text, mut span) = (Vec::new(), None);
    let (stop, closed) = arguments(units, name_end, |piece, braced| {
        if braced {
            text.extend_from_slice(&units[piece.clone()]);
            span.get_or_insert(piece.clone()).end = piece.end;
        }
    });
    let span = span.filter(|_| closed);
    let found = span.map(|span| (String::from_utf16_lossy(&text), span));
    (found, stop)
}

const NAME_WINDOW: usize = 64;

pub(crate) fn environment_name(src: &[u16], from: usize) -> Option<(&[u16], usize)> {
    let window = &src[from..(from + NAME_WINDOW).min(src.len())];
    let leading = window
        .iter()
        .take_while(|&&u| tex_space(u) || u == NEWLINE)
        .count();
    let rest = &window[leading..];
    if !rest.first().is_some_and(|&u| is(u, '{')) {
        return None;
    }
    let close = rest[1..].iter().position(|&u| is(u, '{') || is(u, '}'))? + 1;
    is(rest[close], '}').then_some((&rest[1..close], from + leading + close + 1))
}

/// Where the code after `\verb`, `\lstinline` or `\mintinline` ends on its line: past its options and its closing
/// delimiter, or at the line's end if nothing closes it.
pub(crate) fn inline_code_end(line: &[u16], mut i: usize, name: &str) -> usize {
    let at = |i: usize, c| line.get(i).is_some_and(|&u| is(u, c));
    let past = |i: usize, close: u16| find(line, i, &[close]).map_or(line.len(), |at| at + 1);
    if name != "verb" && at(i, '[') {
        i = past(i, b']'.into());
    }
    if name == "mintinline" && at(i, '{') {
        i = past(i, b'}'.into());
    }
    let Some(&delimiter) = line.get(i) else {
        return i;
    };
    if name != "verb" && is(delimiter, '{') {
        let mut depth = 0;
        let close = line[i..].iter().position(|&u| {
            depth += is(u, '{') as i32 - is(u, '}') as i32;
            depth == 0
        });
        return close.map_or(line.len(), |close| i + close + 1);
    }
    past(i + 1, delimiter)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum End {
    Brace,
    Dollar,
    Dollars,
    Parenthesis,
    Bracket,
    Environment(String),
}

#[derive(Clone)]
pub(crate) struct Group {
    pub(crate) math: bool,
    pub(crate) end: End,
    pub(crate) open: usize,
    pub(crate) command: Option<(usize, usize)>,
}

impl Group {
    fn new(math: bool, end: End, open: usize) -> Self {
        Self {
            math,
            end,
            open,
            command: None,
        }
    }

    pub(crate) fn environment(&self) -> Option<&str> {
        match &self.end {
            End::Environment(name) => Some(name),
            _ => None,
        }
    }

    pub(crate) fn delimiter(&self) -> Option<usize> {
        match self.end {
            End::Dollar => Some(1),
            End::Dollars | End::Parenthesis | End::Bracket => Some(2),
            End::Brace | End::Environment(_) => None,
        }
    }
}

pub(crate) trait Visit {
    fn range(&mut self, _from: usize, _to: usize) {}
    fn command(&mut self, _name: &str, _start: usize, _name_end: usize) {}
    fn math_command(&mut self, _name: &str, _start: usize, _name_end: usize) {}
    fn comment(&mut self, _from: usize, _to: usize) {}
    fn at(&mut self, _groups: Vec<Group>) {}
    fn closed(&mut self, _group: &Group, _close: Range<usize>) {}
    fn literal(&mut self, _open: usize, _close: Range<usize>) {}
    fn brace(&mut self, _at: usize, _open: bool) {}
    fn unclosed(&mut self, _group: &Group) {}
}

impl Visit for () {}

#[derive(Clone, Default)]
pub(crate) struct Scanner {
    stack: Stack<Group>,
    text_argument: bool,
    math_run: bool,
    last_command: Option<(usize, usize)>,
    pub(super) i: usize,
    pub(super) reach: usize,
}

impl Scanner {
    pub(crate) fn in_math(&self) -> bool {
        self.stack.top().is_some_and(|g| g.math)
    }

    pub(crate) fn groups(&self) -> impl Iterator<Item = &Group> {
        self.stack.iter()
    }

    /// Steps over the character at `i` as the text a backslash before it makes of it.
    pub(super) fn pass_escaped(&mut self) {
        self.i += 1;
        (self.last_command, self.text_argument) = (None, false);
        self.reach = self.reach.max(self.i + 1);
    }

    pub(crate) fn run(
        &mut self,
        src: &[u16],
        until: usize,
        probes: &[usize],
        visit: &mut impl Visit,
    ) {
        let (mut probe, mut paragraph_ended) = (0, false);
        while self.i < src.len().min(until) {
            let start = self.i;
            while probe < probes.len() && probes[probe] <= start {
                visit.at(self.outermost_first());
                probe += 1;
            }
            let answered = !probes.is_empty() && probe == probes.len();
            if answered && (paragraph_ended || !self.groups().any(|g| g.end == End::Brace)) {
                break;
            }
            let pending = self.last_command.take();
            self.i += 1;
            let (mut code, mut read) = (false, self.i + 1);
            match char::from_u32(src[start] as u32).unwrap_or_default() {
                '%' if !self.in_address(src) => {
                    self.comment(src, start, pending, visit);
                    continue;
                }
                '\n' => {
                    paragraph_ended |= self.line_feed(src, start, pending, visit) && answered;
                    continue;
                }
                '$' => self.dollar(src, start, visit),
                '{' => {
                    visit.brace(start, true);
                    let math = !self.text_argument && self.in_math();
                    self.stack.push(Group {
                        command: pending,
                        ..Group::new(math, End::Brace, start)
                    });
                    self.text_argument = false;
                }
                '}' => {
                    visit.brace(start, false);
                    self.close(start..self.i, &End::Brace, visit);
                }
                '\\' if self.i < src.len() => (code, read) = self.control(src, start, visit),
                _ => {
                    let space = tex_space(src[start]);
                    self.text_argument &= space;
                    if space {
                        self.last_command = pending;
                    }
                }
            }
            let next_math = self.in_math();
            if code || self.math_run || next_math {
                visit.range(start, self.i);
            }
            self.math_run = next_math;
            self.reach = self.reach.max(read).max(self.i + 1);
        }
        for _ in &probes[probe..] {
            visit.at(self.outermost_first());
        }
    }

    fn outermost_first(&self) -> Vec<Group> {
        let mut groups: Vec<Group> = self.groups().cloned().collect();
        groups.reverse();
        groups
    }

    fn in_address(&self, src: &[u16]) -> bool {
        let command = self.stack.top().and_then(|group| group.command);
        command.is_some_and(|(start, name_end)| {
            let mut buf = [0; NAME];
            matches!(ascii(&src[start + 1..name_end], &mut buf), "url" | "href")
        })
    }

    fn comment(
        &mut self,
        src: &[u16],
        start: usize,
        pending: Option<(usize, usize)>,
        visit: &mut impl Visit,
    ) {
        self.math_run = false;
        self.last_command = pending;
        self.i = find(src, self.i, &[NEWLINE]).unwrap_or(src.len());
        self.reach = self.reach.max(self.i + 1);
        visit.comment(start, self.i);
    }

    fn line_feed(
        &mut self,
        src: &[u16],
        start: usize,
        pending: Option<(usize, usize)>,
        visit: &mut impl Visit,
    ) -> bool {
        let next = spaces_end(src, self.i);
        self.reach = self.reach.max(next + 1);
        let ends = src.get(next) == Some(&NEWLINE);
        if ends {
            let delimited = |group: &Group| group.delimiter().is_some();
            self.stack
                .pop_to(true, delimited, |group| visit.unclosed(group));
            self.text_argument = false;
        } else {
            self.last_command = pending;
        }
        if self.math_run {
            visit.range(start, self.i);
        }
        self.math_run = self.in_math();
        ends
    }

    fn dollar(&mut self, src: &[u16], start: usize, visit: &mut impl Visit) {
        let double = src.get(self.i).is_some_and(|&u| is(u, '$'));
        let top = self.stack.top().map(|g| &g.end);
        if let Some(end @ (End::Dollar | End::Dollars)) = top {
            self.i += (*end == End::Dollars && double) as usize;
            let close = start..self.i;
            self.stack
                .pop_to(false, |_| true, |g| visit.closed(g, close));
        } else if !self.in_math() {
            let end = if double { End::Dollars } else { End::Dollar };
            self.stack.push(Group::new(true, end, start));
            self.i += double as usize;
        }
        self.text_argument = false;
    }

    fn close(&mut self, token: Range<usize>, end: &End, visit: &mut impl Visit) {
        self.stack
            .pop_to(false, |g| g.end == *end, |g| visit.closed(g, token));
    }

    fn control(&mut self, src: &[u16], start: usize, visit: &mut impl Visit) -> (bool, usize) {
        let in_math = self.in_math();
        self.text_argument = false;
        if src[self.i] == NEWLINE {
            return (false, self.i + 1);
        }
        if !letter(src[self.i]) {
            let token = start..start + 2;
            match char::from_u32(src[self.i] as u32).unwrap_or_default() {
                '(' if !in_math => self.stack.push(Group::new(true, End::Parenthesis, start)),
                '[' if !in_math => self.stack.push(Group::new(true, End::Bracket, start)),
                ')' => self.close(token, &End::Parenthesis, visit),
                ']' => self.close(token, &End::Bracket, visit),
                _ if !in_math => visit.command("", start, start + 2),
                _ => {}
            }
            self.i += 1;
            return (false, self.i + 1);
        }
        let name_start = self.i;
        self.i += src[name_start..].iter().take_while(|&&u| letter(u)).count();
        let name_end = self.i;
        let mut buf = [0; NAME];
        let name = ascii(&src[name_start..name_end], &mut buf);
        let (code, read) = match name {
            "verb" | "lstinline" | "mintinline" => (true, self.verb(src, name)),
            "begin" | "end" => self.environment(src, start, name == "end", in_math, visit),
            _ => {
                self.text_argument = in_math && CATALOG.text_commands.contains(name);
                self.last_command = Some((start, name_end));
                (false, self.i + 1)
            }
        };
        if !code {
            if in_math {
                visit.math_command(name, start, name_end);
            } else {
                visit.command(name, start, name_end);
            }
        }
        (code, read)
    }

    fn verb(&mut self, src: &[u16], name: &str) -> usize {
        let line_end = find(src, self.i, &[NEWLINE]).unwrap_or(src.len());
        let line = &src[..line_end];
        let starred = name == "verb" && line.get(self.i).is_some_and(|&u| is(u, '*'));
        self.i = inline_code_end(line, self.i + starred as usize, name);
        line_end + 1
    }

    fn environment(
        &mut self,
        src: &[u16],
        start: usize,
        end: bool,
        in_math: bool,
        visit: &mut impl Visit,
    ) -> (bool, usize) {
        let read = (self.i + NAME_WINDOW).min(src.len() + 1);
        let Some((name, after)) = environment_name(src, self.i) else {
            return (false, read);
        };
        let name = String::from_utf16_lossy(name);
        let name = name.trim();
        self.i = after;
        if end {
            let end = End::Environment(name.to_owned());
            self.close(start..after, &end, visit);
        } else if CATALOG.verbatim_environments.contains(name) {
            let end: Vec<u16> = format!("\\end{{{name}}}").encode_utf16().collect();
            self.skip_literal(src, after, &end);
            if src[..self.i].ends_with(&end) {
                visit.literal(start, self.i - end.len()..self.i);
            }
            return (true, read);
        } else {
            let bare = name.strip_suffix('*').unwrap_or(name);
            let math = in_math || CATALOG.math_environments.contains(bare);
            let end = End::Environment(name.to_owned());
            self.stack.push(Group::new(math, end, start));
        }
        (false, read)
    }

    fn skip_literal(&mut self, src: &[u16], from: usize, end: &[u16]) {
        self.i = match find(src, from, end) {
            Some(at) => at + end.len(),
            None => {
                self.stack = Stack::default();
                src.len()
            }
        };
    }
}
