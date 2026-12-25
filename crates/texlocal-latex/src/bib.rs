use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::syntax::headings::{SPACES, plain_title};

// A directive has no citation key. Read its whole body as well, so an example entry
// inside @comment or a field can't start a new record.
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i:@(comment|string|preamble))\s*[{(]|@([0-9A-Za-z_]+)\s*[{(]\s*([^,\s{}]+)\s*,")
        .unwrap()
});

pub(crate) struct Record<'a> {
    pub source: &'a str,
    pub kind: &'a str,
    pub span: Range<usize>,
    // Field names as written, and the ranges of their values in the original file.
    pub raw: Vec<(&'a str, Range<usize>)>,
}

impl Record<'_> {
    pub fn value(&self, name: &str) -> Option<Range<usize>> {
        self.raw
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, at)| at.clone())
    }

    pub fn fields(&self) -> Vec<(String, String)> {
        self.raw
            .iter()
            .map(|(name, at)| {
                let raw = &self.source[at.clone()];
                let value = if raw.contains('#') {
                    atoms(raw).map(unquoted).collect()
                } else {
                    unquoted(raw).to_owned()
                };
                (name.to_ascii_lowercase(), value)
            })
            .collect()
    }

    /// A literal cross-reference, without braces, quotes or surrounding spaces.
    pub fn crossref(&self) -> Option<Range<usize>> {
        let at = self.value("crossref")?;
        let raw = &self.source[at.clone()];
        let key = unquoted(raw).trim();
        if key.is_empty()
            || key.contains(['{', '}', '"', '#', ','])
            || key.contains(char::is_whitespace)
        {
            return None;
        }
        let start = at.start + raw.find(key)?;
        Some(start..start + key.len())
    }
}

pub(crate) fn references(source: &str) -> impl Iterator<Item = (regex::Match<'_>, Record<'_>)> {
    records(source).filter_map(|(key, record)| Some((key?, record)))
}

pub(crate) fn records(
    source: &str,
) -> impl Iterator<Item = (Option<regex::Match<'_>>, Record<'_>)> {
    let mut next = 0;
    std::iter::from_fn(move || {
        'record: loop {
            let head = HEADER.captures_at(source, next)?;
            let start = head.get_match();
            let kind = head.get(1).or_else(|| head.get(2)).unwrap().as_str();
            let comment = kind.eq_ignore_ascii_case("comment");
            let close = if start.as_str().contains('{') {
                '}'
            } else {
                ')'
            };
            let mut from = start.end();
            let mut raw = Vec::new();
            for (byte, c) in top_level(&source[from..], !comment) {
                let at = start.end() + byte;
                if c == '@' && !comment {
                    // Recover at the next header without offering an incomplete entry for removal.
                    next = at;
                    continue 'record;
                }
                if c != close && c != ',' {
                    continue;
                }
                if let Some((name, value)) = source[from..at].split_once('=') {
                    let offset = at - value.trim_start().len();
                    let (name, value) = (name.trim(), value.trim());
                    if !name.is_empty() && !value.is_empty() {
                        raw.push((name, offset..offset + value.len()));
                    }
                }
                from = at + 1;
                if c == close {
                    next = from;
                    let span = start.start()..next;
                    let record = Record {
                        source,
                        kind,
                        span,
                        raw,
                    };
                    return Some((head.get(3), record));
                }
            }
            return None;
        }
    })
}

/// BibTeX concatenates literals and macros with # outside quotes and braces.
pub(crate) fn atoms(value: &str) -> impl Iterator<Item = &str> {
    parted(value, "#").into_iter().map(str::trim)
}

fn unquoted(value: &str) -> &str {
    value
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| value.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
        .unwrap_or(value)
}

pub(crate) fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let (_, value) = fields.iter().find(|(n, _)| n == name)?;
    Some(value)
}

fn authors(fields: &[(String, String)]) -> Vec<String> {
    let Some(authors) = field(fields, "author") else {
        return Vec::new();
    };
    let authors = SPACES.replace_all(authors, " ");
    parted(&authors, " and ")
        .into_iter()
        .map(|name| name.trim().to_owned())
        .collect()
}

pub(crate) fn year(fields: &[(String, String)]) -> Option<String> {
    let date = || field(fields, "date").and_then(|date| date.get(..4));
    field(fields, "year").or_else(date).and_then(plain_title)
}

/// The authors' last names, as TeX.
pub(crate) fn last_names(fields: &[(String, String)]) -> Vec<String> {
    let last = |name: String| match parted(&name, ",").as_slice() {
        [last, _, ..] => (*last).to_owned(),
        _ => (*parted(&name, " ").last().expect("a part at least")).to_owned(),
    };
    authors(fields).into_iter().map(last).collect()
}

pub(crate) fn detail(fields: &[(String, String)]) -> Option<String> {
    let field = |name| field(fields, name);
    let surnames = last_names(fields).into_iter();
    let surnames: Vec<String> = surnames.filter_map(|name| plain_title(&name)).collect();
    let authors = match surnames.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        [one, two] => Some(format!("{one} and {two}")),
        [one, ..] => Some(format!("{one} et al.")),
    };
    let parts = [authors, year(fields), field("title").and_then(plain_title)];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub fn entry(source: &str, key: &str) -> Option<String> {
    let (_, record) = references(source).find(|(name, _)| name.as_str() == key)?;
    let fields = record.fields();
    let field = |name| field(&fields, name);
    let author = |name: String| match parted(&name, ",").as_slice() {
        [last, first, ..] => plain_title(&format!("{first} {last}")),
        _ => plain_title(&name),
    };
    let authors: Vec<String> = authors(&fields).into_iter().filter_map(author).collect();
    let authors = authors.join(", ");
    let published = ["journal", "journaltitle", "publisher", "booktitle"]
        .into_iter()
        .find_map(field);
    let lines = [
        Some(authors).filter(|authors| !authors.is_empty()),
        field("title").and_then(plain_title),
        year(&fields),
        published.and_then(plain_title),
    ];
    Some(lines.into_iter().flatten().collect::<Vec<_>>().join("\n"))
}

/// Positions outside braces and, in BibTeX field expressions, quoted strings.
fn top_level(text: &str, quotes: bool) -> impl Iterator<Item = (usize, char)> {
    let (mut depth, mut quoted) = (0_usize, false);
    text.char_indices().filter(move |&(_, c)| {
        match c {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            '"' if quotes && depth == 0 => quoted = !quoted,
            _ => return depth == 0 && !quoted,
        }
        false
    })
}

fn parted<'a>(text: &'a str, at: &str) -> Vec<&'a str> {
    let (mut parts, mut from) = (Vec::new(), 0);
    for (i, _) in top_level(text, at == "#") {
        if i >= from
            && text
                .get(i..i + at.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(at))
        {
            parts.push(&text[from..i]);
            from = i + at.len();
        }
    }
    parts.push(&text[from..]);
    parts
}
