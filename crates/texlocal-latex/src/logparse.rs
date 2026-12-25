use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::message::Message;
use crate::messages;
use crate::syntax::catalog::CATALOG;
use crate::syntax::scan::closing_brace;

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

// What a warning is about, where the Issues filter tells it apart from other warnings.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Topic {
    BadBox,
    UndefinedReference,
}

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq, Hash)]
pub struct LogItem {
    pub kind: Severity,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: Message,
    #[serde(skip)]
    pub short: Message,
    #[serde(skip)]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) explain: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<Topic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "Shown")]
pub enum Fix {
    Install(String),
    AddPackage(String),
    Xelatex,
    ShellEscape,
}

impl TryFrom<String> for Fix {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        match id.split_once(':') {
            Some(("install", file)) => Ok(Self::Install(file.into())),
            Some(("package", name)) => Ok(Self::AddPackage(name.into())),
            Some(("engine", "xelatex")) => Ok(Self::Xelatex),
            None if id == "shellEscape" => Ok(Self::ShellEscape),
            _ => Err("There's no such fix."),
        }
    }
}

#[derive(Serialize, JsonSchema)]
struct Shown {
    id: String,
    title: Message,
    help: Message,
    #[serde(skip_serializing_if = "Option::is_none")]
    confirm: Option<Message>,
}

impl Fix {
    /// The id the fix is applied by.
    pub fn id(&self) -> String {
        match self {
            Self::Install(file) => format!("install:{file}"),
            Self::AddPackage(name) => format!("package:{name}"),
            Self::Xelatex => "engine:xelatex".into(),
            Self::ShellEscape => "shellEscape".into(),
        }
    }

    /// What the fix's button says.
    pub fn title(&self) -> Message {
        match self {
            Self::Install(_) => messages::install_title(),
            Self::AddPackage(name) => messages::add_package_title(name),
            Self::Xelatex => messages::xelatex_title(),
            Self::ShellEscape => messages::shell_escape_title(),
        }
    }

    fn help(&self) -> Message {
        match self {
            Self::Install(file) => messages::install_help(file),
            Self::AddPackage(name) => messages::add_package_help(name),
            Self::Xelatex => messages::xelatex_help(),
            Self::ShellEscape => messages::shell_escape_help(),
        }
    }
}

impl From<Fix> for Shown {
    fn from(fix: Fix) -> Self {
        let confirm = (fix == Fix::ShellEscape).then(messages::shell_escape_confirm);
        Self {
            id: fix.id(),
            title: fix.title(),
            help: fix.help(),
            confirm,
        }
    }
}

impl LogItem {
    fn read(kind: Severity, file: Option<String>, line: Option<u32>, text: String) -> Self {
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let short = flat.strip_prefix("LaTeX Error: ").unwrap_or(&flat);
        let command = undefined_command(short);
        let (explain, fix) = explained(short, command.as_deref());
        let topic = (kind == Severity::Warning && UNDEFINED_REFERENCE.is_match(short))
            .then_some(Topic::UndefinedReference);
        Self {
            kind,
            file,
            line,
            short: messages::tex(short),
            message: messages::tex(text),
            command,
            explain,
            fix,
            topic,
        }
    }

    pub(crate) fn new(
        kind: Severity,
        file: Option<String>,
        line: Option<u32>,
        message: Message,
    ) -> Self {
        Self {
            kind,
            file,
            line,
            short: message.clone(),
            message,
            command: None,
            explain: None,
            fix: None,
            topic: None,
        }
    }

    pub fn error(message: Message) -> Self {
        Self::new(Severity::Error, None, None, message)
    }

    fn shell_escape(file: Option<String>, line: Option<u32>) -> Self {
        Self {
            fix: Some(Fix::ShellEscape),
            ..Self::new(Severity::Error, file, line, messages::needs_shell_escape())
        }
    }
}

fn undefined_command(message: &str) -> Option<String> {
    let name = message.strip_prefix("Undefined control sequence: \\")?;
    let letters = name.chars().all(|c| c.is_ascii_alphabetic() || c == '@');
    ((!name.is_empty() && letters) || name.chars().count() == 1).then(|| format!("\\{name}"))
}

#[derive(Clone, Copy)]
enum Offer {
    Nothing,
    Install,
    Package,
    Xelatex,
}

static EXPLAINED: LazyLock<Vec<(Regex, Offer, Message)>> = LazyLock::new(|| {
    use Offer::{Install, Nothing, Package, Xelatex};
    [
        (r"File `([^`'/\\\s]+\.(?:sty|cls))' not found\.", Install, messages::package_not_installed()),
        (r"File `[^`']*' not found", Nothing, messages::file_not_found()),
        (r"Undefined control sequence", Package, messages::undefined_command()),
        (r"^Environment (\S+) undefined", Package, messages::undefined_environment()),
        (r"Missing \$ inserted", Nothing, messages::missing_dollar()),
        (r"Extra \}, or forgotten|Too many \}'s", Nothing, messages::extra_brace()),
        (r"Missing \} inserted", Nothing, messages::missing_brace()),
        (r"Runaway argument|Paragraph ended before \S+ was complete|File ended while scanning use of", Nothing, messages::runaway_argument()),
        (r"Misplaced alignment tab character", Nothing, messages::misplaced_ampersand()),
        (r"Extra alignment tab has been changed", Nothing, messages::extra_ampersand()),
        (r"\\begin\{[^}]*\} on input line \d+ ended by \\end", Nothing, messages::mismatched_end()),
        (r"Missing \\begin\{document\}", Nothing, messages::before_document()),
        (r"Can be used only in preamble", Nothing, messages::preamble_only()),
        (r"There's no line here to end", Nothing, messages::no_line_to_end()),
        (r"Option clash for package", Nothing, messages::option_clash()),
        (r"Emergency stop|no legal \\end found", Nothing, messages::emergency_stop()),
        (r"^Citation .* undefined", Nothing, messages::undefined_citation()),
        (r"Unicode character .* not set up for use with LaTeX", Xelatex, messages::unicode_character()),
        (r"requires (?:either )?XeTeX|Cannot be run with pdfLaTeX", Xelatex, messages::needs_xelatex()),
        (r"Command \\\S+ already defined", Nothing, messages::command_defined()),
    ]
    .into_iter()
    .map(|(pattern, offer, explain)| (Regex::new(pattern).unwrap(), offer, explain))
    .collect()
});

fn explained(short: &str, command: Option<&str>) -> (Option<Message>, Option<Fix>) {
    let Some((found, offer, explain)) = EXPLAINED
        .iter()
        .find_map(|(pattern, offer, explain)| Some((pattern.captures(short)?, *offer, explain)))
    else {
        return (None, None);
    };
    let named = || found.get(1).map(|name| name.as_str().to_owned());
    let fix = match offer {
        Offer::Nothing => None,
        Offer::Install => named().map(Fix::Install),
        Offer::Package => (command.map(str::to_owned).or_else(named))
            .and_then(|name| CATALOG.packages.get(&name).cloned())
            .map(Fix::AddPackage),
        Offer::Xelatex => Some(Fix::Xelatex),
    };
    (Some(explain.clone()), fix)
}

static ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?P<file>[^\s:!][^:]*):(?P<line>\d+):(?:\s+|$)|! )(?P<message>.*)$").unwrap()
});
static L_NO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^l\.(\d+)").unwrap());
static LAST_CS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\\(?:[A-Za-z@]+|.))\s*$").unwrap());
static WARNING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:LaTeX(?: \w+)?|Package \S+|Class \S+) Warning:\s*(?P<message>.*)$").unwrap()
});
static UNDEFINED_REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:Reference|Citation) `.*' on page \S+ undefined|^There were undefined (?:references|citations)")
        .unwrap()
});
/// What follows a `(`: a file's path, which can hold spaces before its extension, or else a word.
static OPENED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:([^\s()]*/[^()]*?\.[A-Za-z]+)(?:[\s()]|$)|[^\s()]*)").unwrap()
});
static ON_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"on input line (\d+)").unwrap());
static BAD_BOX_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:at lines|detected at line) (\d+)(?:--(\d+))?").unwrap());
static TOO_WIDE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\(([\d.]+)pt too wide\)").unwrap());
static BIBTEX_ERROR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*)---line (\d+) of file (.+)$").unwrap());
static BIBTEX_WARNING_PLACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^--line (\d+) of file (.+)$").unwrap());
static BIBER_MESSAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[\d+\] .*> (ERROR|WARN) - (.*)$").unwrap());
static SHELL_ESCAPE_ASKED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)shell[- ]escape|\\write18").unwrap());
static RUNSYSTEM_REFUSED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"runsystem\(.*\)\.\.\.disabled").unwrap());

fn error_start(line: &str) -> Option<Captures<'_>> {
    ERROR
        .captures(line)
        .filter(|m| (m.name("file")).is_none_or(|f| is_path(f.as_str())))
}

/// Whether an error names a chunk of Lua, as `[\directlua]`, where others name a file.
fn is_lua(name: &str) -> bool {
    name.starts_with("[\\")
}

fn is_path(text: &str) -> bool {
    text.contains('/')
        || is_lua(text)
        || (text.contains('.') && !text.contains(char::is_whitespace))
}

fn project_path(path: &str) -> Option<String> {
    (!path.starts_with('/')).then(|| path.strip_prefix("./").unwrap_or(path).to_owned())
}

fn named_file(token: &str) -> bool {
    token.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphabetic())
    })
}

fn track<'a>(open: &mut Vec<Option<&'a str>>, line: &'a str, opens: &dyn Fn(&str) -> bool) {
    let mut rest = line;
    while let Some(i) = rest.find(['(', ')']) {
        let paren = rest.as_bytes()[i];
        rest = &rest[i + 1..];
        if paren == b')' {
            open.pop();
            continue;
        }
        let (token, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => {
                let name = OPENED.captures(rest).expect("any text matches");
                rest.split_at(name.get(1).map_or(name[0].len(), |path| path.len()))
            }
        };
        open.push(opens(token).then_some(token));
        rest = after;
    }
}

fn locate(
    named: Option<&str>,
    line: Option<u32>,
    open: &[Option<&str>],
    main_file: &str,
    message: &mut String,
    project: &dyn Fn(&str) -> Option<String>,
) -> (Option<String>, Option<u32>) {
    let Some(line) = line else {
        return (None, None);
    };
    let mut files = open.iter().rev().flatten().copied();
    let Some(path) = named.or_else(|| files.clone().next()) else {
        return (Some(main_file.to_string()), Some(line));
    };
    if let Some(rel) = project(path) {
        return (Some(rel), Some(line));
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    *message = format!("{name}: {message}");
    (files.find_map(project), None)
}

fn continuation_tag(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace();
    match (words.next()?, words.next()?) {
        ("Package" | "Class", name) => Some(name),
        ("LaTeX", part) if !part.ends_with(':') => Some(part),
        ("LaTeX", _) => Some("LaTeX"),
        _ => None,
    }
}

fn starts_new(line: &str) -> bool {
    line.trim().is_empty()
        || line.starts_with(['!', '<'])
        || L_NO.is_match(line)
        || error_start(line).is_some()
        || WARNING.is_match(line)
}

fn continuation<'a>(
    prev: &str,
    next: &'a str,
    tag: Option<&str>,
) -> Option<(&'a str, &'static str)> {
    let tagged = tag.and_then(|tag| next.strip_prefix('(')?.strip_prefix(tag)?.strip_prefix(')'));
    if let Some(rest) = tagged {
        Some((rest.trim(), " "))
    } else if (prev.len() == 79 || prev.chars().count() == 79) && !next.starts_with('(') {
        Some((next, ""))
    } else {
        next.starts_with([' ', '\t']).then(|| (next.trim(), " "))
    }
}

fn blank_from(lines: &[&str], from: usize) -> usize {
    (from..lines.len())
        .find(|&j| lines[j].trim().is_empty())
        .unwrap_or(lines.len())
}

fn echo_of(lines: &[&str], i: usize) -> Option<usize> {
    lines[i + 1..(i + 12).min(lines.len())]
        .iter()
        .take_while(|next| !next.starts_with('!') && error_start(next).is_none())
        .position(|next| L_NO.is_match(next))
        .map(|k| i + 1 + k)
}

pub fn parse_log(log: &str, main_file: &str) -> (Vec<LogItem>, Vec<LogItem>) {
    parse(log, main_file, None)
}

type Ours<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn parse_live_log(log: &str, main_file: &str, ours: Ours) -> Vec<LogItem> {
    let (items, _) = parse(log, main_file, Some(ours));
    items
        .into_iter()
        .filter(|item| item.kind == Severity::Error)
        .collect()
}

struct Diagnostic<'a> {
    named: Option<&'a str>,
    error: bool,
    message: String,
    line: Option<u32>,
    echo: Option<usize>,
    summary: bool,
    /// The line after the entry: past TeX's echo of an error, or past a warning's continuation.
    end: usize,
}

fn diagnostic<'a>(lines: &[&str], i: usize, m: &Captures<'a>) -> Diagnostic<'a> {
    let named = m.name("file").map(|m| m.as_str());
    let error = named.is_some() || lines[i].starts_with("! ");
    let named = named.filter(|name| !is_lua(name));
    let mut message = m["message"].to_string();
    let echo = if error { echo_of(lines, i) } else { None };
    let tag = continuation_tag(if error { &m["message"] } else { lines[i] });
    let mut prev = lines[i];
    let mut end = i + 1;
    for next in lines[i + 1..].iter().take_while(|next| !starts_new(next)) {
        let Some((text, joiner)) = continuation(prev, next, tag) else {
            break;
        };
        end += 1;
        if !text.is_empty() {
            if !joiner.is_empty() {
                message.truncate(message.trim_end().len());
            }
            message.push_str(joiner);
            message.push_str(text);
        }
        prev = next;
    }
    let summary = error && message.trim_start().starts_with("==>");
    if message
        .trim_start()
        .starts_with("Undefined control sequence.")
        && let Some(j) = echo
        && let Some(m) = lines[i + 1..=j].iter().find_map(|l| LAST_CS.captures(l))
    {
        message = format!("Undefined control sequence: {}", &m[1]);
    }
    let line = if summary && named.is_some() {
        None
    } else if error {
        (m.name("line").filter(|_| named.is_some()))
            .or_else(|| echo.and_then(|j| L_NO.captures(lines[j])?.get(1)))
            .and_then(|line| line.as_str().parse().ok())
    } else {
        ON_LINE.captures(&message).and_then(|lm| lm[1].parse().ok())
    };
    Diagnostic {
        named,
        error,
        message,
        line,
        echo,
        summary,
        end,
    }
}

// The kinds of line the Logs filter shows or hides.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum LogKind {
    Error,
    Warning,
    BadBox,
    Info,
}

enum Entry<'a> {
    Diagnostic(Diagnostic<'a>),
    BadBox,
}

/// The error, warning or bad box that starts at line `i`, and the line after it: past TeX's echo of an error, past a
/// warning's continuation, or at the blank line that ends a bad box.
fn entry<'a>(lines: &[&'a str], i: usize) -> Option<(Entry<'a>, usize)> {
    let line = lines[i];
    if let Some(m) = error_start(line).or_else(|| WARNING.captures(line)) {
        let found = diagnostic(lines, i, &m);
        let end = if found.error {
            (found.echo).map_or_else(|| blank_from(lines, i + 1), |j| j + 2)
        } else {
            found.end
        };
        Some((Entry::Diagnostic(found), end))
    } else if line.starts_with("Overfull \\") || line.starts_with("Underfull \\") {
        Some((Entry::BadBox, blank_from(lines, i + 1)))
    } else {
        None
    }
}

fn split_lines(log: &str) -> Vec<&str> {
    (log.split('\n'))
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// The kind of each of the log's lines, split at each newline: those of each error, warning and bad box the parser
/// reads take its kind, and the rest are info.
pub fn log_kinds(log: &str) -> Vec<LogKind> {
    let lines = split_lines(log);
    let mut kinds = vec![LogKind::Info; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let (kind, end) = match entry(&lines, i) {
            Some((Entry::Diagnostic(found), end)) if found.error => (LogKind::Error, end),
            Some((Entry::Diagnostic(_), end)) => (LogKind::Warning, end),
            Some((Entry::BadBox, end)) => (LogKind::BadBox, end),
            None => (LogKind::Info, i + 1),
        };
        let end = end.clamp(i + 1, lines.len());
        kinds[i..end].fill(kind);
        i = end;
    }
    kinds
}

fn parse(log: &str, main_file: &str, ours: Option<Ours>) -> (Vec<LogItem>, Vec<LogItem>) {
    let opens = |token: &str| token.contains('/') || ours.is_some() && named_file(token);
    let project = |path: &str| ours.map_or_else(|| project_path(path), |ours| ours(path));
    let lines = split_lines(log);
    let mut items: Vec<LogItem> = Vec::new();
    let mut bad_boxes = Vec::new();
    let mut open = Vec::new();
    let mut quiet_until = 0;

    for (i, &line) in lines.iter().enumerate() {
        match entry(&lines, i) {
            Some((Entry::Diagnostic(mut found), end)) => {
                quiet_until = quiet_until.max(end);
                if found.summary && items.iter().any(|item| item.kind == Severity::Error) {
                    continue;
                }
                let message = &mut found.message;
                let (file, line_no) =
                    locate(found.named, found.line, &open, main_file, message, &project);
                let kind = if found.error {
                    Severity::Error
                } else {
                    Severity::Warning
                };
                items.push(LogItem::read(
                    kind,
                    file,
                    line_no,
                    found.message.trim().into(),
                ));
            }
            Some((Entry::BadBox, end)) => {
                quiet_until = end;
                let line_no = BAD_BOX_LINE.captures(line).and_then(|m| m[1].parse().ok());
                let mut message = line.trim().to_string();
                let (file, line_no) =
                    locate(None, line_no, &open, main_file, &mut message, &project);
                let read = LogItem::read(Severity::Warning, file, line_no, message);
                bad_boxes.push(LogItem {
                    topic: Some(Topic::BadBox),
                    ..read
                });
            }
            None => {}
        }
        if i >= quiet_until {
            track(&mut open, line, &opens);
        }
    }

    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.clone()));
    bad_boxes.retain(|item| seen.insert(item.clone()));
    (items, bad_boxes)
}

#[derive(Debug, PartialEq)]
pub struct BadBox {
    pub lines: RangeInclusive<u32>,
    /// How far past its width an overfull box runs, in points; `None` for an underfull one.
    pub too_wide: Option<f64>,
}

/// The source lines a bad box's message names, and how far an overfull one runs over.
pub fn bad_box(message: &str) -> Option<BadBox> {
    let found = BAD_BOX_LINE.captures(message)?;
    let first: u32 = found[1].parse().ok()?;
    let last = found.get(2).and_then(|last| last.as_str().parse().ok());
    let too_wide = message.strip_prefix("Overfull").map(|rest| {
        let wide = TOO_WIDE.captures(rest);
        wide.and_then(|wide| wide[1].parse().ok()).unwrap_or(0.0)
    });
    let lines = first..=last.unwrap_or(first).max(first);
    Some(BadBox { lines, too_wide })
}

pub fn parse_blg(blg: &str) -> Vec<LogItem> {
    let mut items: Vec<LogItem> = Vec::new();
    let mut above = "";
    for line in blg.lines() {
        if let Some(m) = BIBTEX_ERROR.captures(line) {
            let file = project_path(m[3].trim());
            let message = if m[1].trim().is_empty() { above } else { &m[1] };
            items.push(LogItem::read(
                Severity::Error,
                file.clone(),
                file.and(m[2].parse().ok()),
                message.trim().to_string(),
            ));
        } else if let Some(message) = line.strip_prefix("Warning--") {
            items.push(LogItem::read(
                Severity::Warning,
                None,
                None,
                message.trim().to_string(),
            ));
        } else if let Some(m) = BIBTEX_WARNING_PLACE.captures(line)
            && above.starts_with("Warning--")
            && let Some(warning) = items.last_mut()
        {
            warning.file = project_path(m[2].trim());
            warning.line = warning.file.as_ref().and(m[1].parse().ok());
        } else if let Some(m) = BIBER_MESSAGE.captures(line) {
            let kind = if &m[1] == "WARN" {
                Severity::Warning
            } else {
                Severity::Error
            };
            items.push(LogItem::read(kind, None, None, m[2].trim().to_string()));
        }
        above = line;
    }
    items
}

pub fn point_to_shell_escape(errors: &mut Vec<LogItem>, log: &str) {
    if let Some(error) = errors
        .iter_mut()
        .find(|e| SHELL_ESCAPE_ASKED.is_match(&e.short.text))
    {
        *error = LogItem::shell_escape(error.file.take(), error.line);
    } else if RUNSYSTEM_REFUSED.is_match(log) {
        errors.insert(0, LogItem::shell_escape(None, None));
    }
}

pub fn latexmk_errors(output: &str) -> Vec<LogItem> {
    output
        .lines()
        .skip_while(|line| !line.starts_with("Collected error summary"))
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter(|line| !line.starts_with("   "))
        .map(|line| LogItem::read(Severity::Error, None, None, line.trim().into()))
        .collect()
}

pub fn label_number(aux: &str, label: &str) -> Option<String> {
    let key = format!("\\newlabel{{{label}}}{{{{");
    let (_, number) = aux.split_once(&key)?;
    let end = closing_brace(number)?;
    let page = number[end + 1..].strip_prefix('{')?;
    let page = &page[..closing_brace(page)?];
    Some(format!("{} on page {page}", &number[..end]))
}

pub fn aux_inputs(aux: &str) -> impl Iterator<Item = &str> {
    let inputs = aux.split("\\@input{").skip(1);
    inputs.filter_map(|rest| rest.split_once('}').map(|(file, _)| file))
}

static PAGES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\((\d+) pages?[,)]").unwrap());
static RELEASE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"LaTeX2e <(\d{4})[-/](\d{2})[-/](\d{2})>").unwrap());

/// How many pages the engine wrote, from the log's last `Output written on main.pdf (3 pages, 1234 bytes).`, which
/// TeX wraps at 79 characters like any other line.
pub fn pages(log: &str) -> Option<u32> {
    let written = &log[log.rfind("Output written on ")?..];
    let mut said = String::new();
    for line in split_lines(written) {
        said.push_str(line);
        if line.len() != 79 && line.chars().count() != 79 {
            break;
        }
    }
    PAGES.captures_iter(&said).last()?[1].parse().ok()
}

/// The date of the LaTeX release that made the log, as its first lines give it: `2025-11-01`.
pub fn latex_release(log: &str) -> Option<String> {
    let banner = RELEASE.captures(log)?;
    Some(format!("{}-{}-{}", &banner[1], &banner[2], &banner[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(log: &str, kind: Severity) -> Vec<LogItem> {
        let (items, _) = parse_log(log, "main.tex");
        items.into_iter().filter(|i| i.kind == kind).collect()
    }

    fn errors(log: &str) -> Vec<LogItem> {
        found(log, Severity::Error)
    }

    #[test]
    fn an_error_names_its_file_and_line() {
        let log = "(./main.tex\n(./chapters/intro.tex\n./chapters/intro.tex:12: Undefined control sequence.\nl.12 \\foo\n          \n)\n)";
        let found = errors(log);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file.as_deref(), Some("chapters/intro.tex"));
        assert_eq!(found[0].line, Some(12));
        assert!(found[0].message.text.contains("Undefined control sequence"));
    }

    #[test]
    fn a_missing_package_offers_to_install_it() {
        let log = "(./main.tex\n./main.tex:3: LaTeX Error: File `fancyfoo.sty' not found.\n\nType X to quit or <RETURN> to proceed,\nl.3 \\usepackage{fancyfoo}\n)";
        let found = errors(log);
        assert_eq!(found[0].line, Some(3));
        assert_eq!(found[0].fix, Some(Fix::Install("fancyfoo.sty".into())));
        assert!(found[0].explain.is_some());
    }

    #[test]
    fn a_command_a_known_package_defines_offers_that_package() {
        let log = "(./main.tex\n./main.tex:8: Undefined control sequence.\nl.8 \\toprule\n)";
        let fix = errors(log)[0].fix.clone().unwrap();
        assert_eq!(fix, Fix::AddPackage("booktabs".into()));
        let title = serde_json::json!({
            "id": "add_package_title",
            "args": { "package": "booktabs" },
            "text": r"Add \usepackage{booktabs}",
        });
        assert_eq!(serde_json::to_value(fix).unwrap()["title"], title);
    }

    #[test]
    fn a_character_pdflatex_lacks_offers_xelatex() {
        let log = "(./main.tex\n./main.tex:5: LaTeX Error: Unicode character ✓ (U+2713)\n               not set up for use with LaTeX.\nl.5 ✓\n)";
        assert_eq!(errors(log)[0].fix, Some(Fix::Xelatex));
    }

    #[test]
    fn undefined_references_and_citations_are_warnings_on_their_lines() {
        let log = "(./main.tex\n(./chapters/intro.tex\n\
            LaTeX Warning: Reference `fig:x)' on page 1 undefined on input line 7.\n\n\
            LaTeX Warning: Citation `knuth' on page 1 undefined on input line 9.\n)\n\
            LaTeX Warning: Citation `lamport' on page 1 undefined on input line 10.\n)";
        let found = found(log, Severity::Warning);
        let places: Vec<_> = found
            .iter()
            .map(|item| (item.file.as_deref(), item.line))
            .collect();
        assert_eq!(
            places,
            [
                (Some("chapters/intro.tex"), Some(7)),
                (Some("chapters/intro.tex"), Some(9)),
                (Some("main.tex"), Some(10)),
            ]
        );
    }

    #[test]
    fn a_warning_in_a_file_with_spaces_in_its_name_names_that_file() {
        let log = "(./main.tex (./my chapter.tex\n\n\
            LaTeX Warning: Reference `a' on page 1 undefined on input line 7.\n\n) (./parts/one two.tex [1])\n\
            LaTeX Warning: Reference `b' on page 1 undefined on input line 9.\n)";
        let files = found(log, Severity::Warning).into_iter();
        let files: Vec<_> = files.filter_map(|item| item.file).collect();
        assert_eq!(files, ["my chapter.tex", "main.tex"]);
    }

    #[test]
    fn a_lua_error_is_on_the_line_that_ran_the_lua() {
        let log = "(./main.tex\n[\\directlua]:1: attempt to call a nil value\nstack traceback:\n\
            \t[\\directlua]:1: in main chunk.\nl.4 \\directlua{x()}\n                  \n\
            The lua interpreter ran into a problem, so the\nremainder of this lua chunk will be ignored.\n)";
        let found = errors(log);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].file.as_deref(), found[0].line),
            (Some("main.tex"), Some(4))
        );
        assert_eq!(found[0].message.text, "attempt to call a nil value");
    }

    #[test]
    fn a_warning_from_a_part_of_latex_is_read_with_its_continuation() {
        let log = "(./main.tex\nLaTeX hooks Warning: Cannot remove chunk 'x' from hook 'begindocument'\n\
            (hooks)               because it is undefined on input line 2.\n)";
        let found = found(log, Severity::Warning);
        assert_eq!(found[0].line, Some(2));
        assert!(
            found[0]
                .message
                .text
                .ends_with("'begindocument' because it is undefined on input line 2.")
        );
    }

    #[test]
    fn a_line_pdftex_wrapped_at_79_bytes_is_joined_again() {
        let warning = "LaTeX Warning: Reference `fig:résumé-and-a-long-long-label' on page 1 undefined on input line 7.";
        let (head, tail) = warning.split_at(79);
        let found = found(
            &format!("(./main.tex\n{head}\n{tail}\n)"),
            Severity::Warning,
        );
        assert_eq!(found[0].line, Some(7));
    }

    #[test]
    fn the_page_count_is_read_from_where_the_log_says_the_output_was_written() {
        let log = "LaTeX2e <2025-11-01>\n(./main.tex [1] [2] [3])\nOutput written on main.pdf (3 pages, 1234 bytes).";
        assert_eq!(pages(log), Some(3));
        assert_eq!(
            pages("Output written on main.xdv (1 page, 520 bytes)."),
            Some(1)
        );
        assert_eq!(pages("(./main.tex)\nNo pages of output."), None);
        let twice =
            "Output written on main.pdf (3 pages, 9 bytes).\nOutput written on main.pdf (4 pages).";
        assert_eq!(pages(twice), Some(4));
    }

    #[test]
    fn a_page_count_on_a_wrapped_line_is_still_read() {
        let folder = "/Users/ada/Library/Application Support/TeXLocal/Projects/A thesis with a long name about typesetting and what it takes to finish one";
        let said =
            format!("Output written on {folder}/build/thesis.pdf (128 pages, 1048576 bytes).");
        let chars: Vec<char> = said.chars().collect();
        assert!(chars.len() > 2 * 79);
        let lines: Vec<String> = chars.chunks(79).map(|line| line.iter().collect()).collect();
        let log = format!("{}\nPDF statistics:\n 12 pages", lines.join("\n"));
        assert_eq!(pages(&log), Some(128));
    }

    #[test]
    fn the_latex_release_is_read_from_the_logs_banner() {
        let log = "This is pdfTeX, Version 3.141592653\nLaTeX2e <2023-11-01> patch level 1\nL3 programming layer <2024-01-22>";
        assert_eq!(latex_release(log).as_deref(), Some("2023-11-01"));
        assert_eq!(
            latex_release("LaTeX2e <2018/12/01>").as_deref(),
            Some("2018-12-01")
        );
        assert_eq!(latex_release("(./main.tex)"), None);
    }

    #[test]
    fn a_bad_box_names_its_lines_and_how_far_it_runs_over() {
        let over = bad_box("Overfull \\hbox (12.5pt too wide) in paragraph at lines 5--6").unwrap();
        assert_eq!((over.lines, over.too_wide), (5..=6, Some(12.5)));
        let under = bad_box("Underfull \\hbox (badness 10000) detected at line 23").unwrap();
        assert_eq!((under.lines, under.too_wide), (23..=23, None));
        let page = "Underfull \\vbox (badness 10000) has occurred while \\output is active";
        assert_eq!(bad_box(page), None);
    }

    #[test]
    fn bad_boxes_are_kept_apart_and_they_and_undefined_references_say_so() {
        let log = "(./main.tex\nOverfull \\hbox (12.0pt too wide) in paragraph at lines 5--6\n[]\\OT1/cmr/m/n/10 text\n\nLaTeX Warning: Reference `lem:x' on page 1 undefined on input line 17.\n\nLaTeX Warning: Citation `knuth' on page 2 undefined on input line 9.\n\nLaTeX Warning: There were undefined references.\n\nLaTeX Font Warning: Font shape `OT1/cmr/m/n' in size <5.5> not available\n)";
        let (items, bad_boxes) = parse_log(log, "main.tex");
        let topics: Vec<_> = items.iter().map(|item| item.topic).collect();
        let undefined = Some(Topic::UndefinedReference);
        assert_eq!(topics, [undefined, undefined, undefined, None]);
        assert_eq!(bad_boxes.len(), 1);
        assert_eq!(
            (bad_boxes[0].topic, bad_boxes[0].line),
            (Some(Topic::BadBox), Some(5))
        );
    }

    #[test]
    fn each_line_takes_the_kind_of_the_entry_it_belongs_to() {
        let log = "(./main.tex\n./main.tex:12: Undefined control sequence.\nl.12 \\foo\n          bar\n(./main.aux)\nPackage hyperref Warning: Token not allowed in a PDF string (Unicode):\n(hyperref)                removing `math shift' on input line 12.\n\nOverfull \\hbox (12.0pt too wide) in paragraph at lines 5--6\n[]\\OT1/cmr/m/n/10 text\n\n! Missing $ inserted.\n<inserted text>\nl.20 x^\n       2\nLaTeX Warning: There were undefined references.\nOutput written on main.pdf (1 page).\n";
        use LogKind::{BadBox, Error, Info, Warning};
        let expected = [
            Info, Error, Error, Error, Info, Warning, Warning, Info, BadBox, BadBox, Info, Error,
            Error, Error, Error, Warning, Info, Info,
        ];
        assert_eq!(log_kinds(log), expected);
    }

    #[test]
    fn a_line_after_one_wrapped_at_79_bytes_continues_it() {
        let warning = format!("LaTeX Warning: Reference `fig:{}", "x".repeat(80));
        let log = format!(
            "{}\n' on page 1 undefined on input line 7.\nOutput written on main.pdf (1 page).",
            &warning[..79]
        );
        assert_eq!(
            log_kinds(&log),
            [LogKind::Warning, LogKind::Warning, LogKind::Info]
        );
    }

    #[test]
    fn a_clean_log_has_nothing() {
        let log = "This is pdfTeX, Version 3.141592653\n(./main.tex\nLaTeX2e <2025-11-01>\n) [1]\nOutput written on main.pdf (1 page, 1234 bytes).";
        let (items, bad_boxes) = parse_log(log, "main.tex");
        assert!(items.is_empty() && bad_boxes.is_empty());
    }

    #[test]
    fn what_bibtex_and_biber_report_keeps_its_file_and_line() {
        let blg = "The style file: plain.bst\nDatabase file #1: refs.bib\n\
            Warning--string name \"foo\" is undefined\n--line 1 of file refs.bib\n\
            I was expecting a `,' or a `}'---line 3 of file refs.bib\n : \n : @misc{c,title={d}}\n\
            Warning--I didn't find a database entry for \"knuth\"\n\
            [12] Biber.pm:131> ERROR - Cannot find 'refs.bib'!\n[13] Biber.pm:131> WARN - Odd\n";
        let found = parse_blg(blg);
        let found: Vec<_> = (found.iter())
            .map(|item| (item.kind.clone(), item.line, item.message.text.as_str()))
            .collect();
        use Severity::{Error, Warning};
        assert_eq!(
            found,
            [
                (Warning, Some(1), "string name \"foo\" is undefined"),
                (Error, Some(3), "I was expecting a `,' or a `}'"),
                (
                    Warning,
                    None,
                    "I didn't find a database entry for \"knuth\""
                ),
                (Error, None, "Cannot find 'refs.bib'!"),
                (Warning, None, "Odd"),
            ]
        );
    }

    #[test]
    fn latexmk_summarises_what_failed() {
        let output = "Latexmk: Errors, so I did not complete making targets\nCollected error summary (may duplicate other messages):\n  pdflatex: Command for 'pdflatex' gave return code 1\n      Refer to 'main.log' for details\n";
        let found = latexmk_errors(output);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.text.starts_with("pdflatex: Command"));
    }

    #[test]
    fn shell_escape_refused_says_how_to_turn_it_on() {
        let mut found = Vec::new();
        point_to_shell_escape(&mut found, "runsystem(pygmentize -V)...disabled.");
        assert_eq!(found[0].message, messages::needs_shell_escape());
    }

    #[test]
    fn a_fix_id_round_trips() {
        for id in [
            "install:foo.sty",
            "package:booktabs",
            "engine:xelatex",
            "shellEscape",
        ] {
            let fix = Fix::try_from(id.to_owned()).unwrap();
            assert_eq!(serde_json::to_value(&fix).unwrap()["id"], id);
        }
        assert!(Fix::try_from("format:disk".to_owned()).is_err());
    }
}
