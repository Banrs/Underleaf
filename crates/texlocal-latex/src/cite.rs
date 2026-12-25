//! Citations fetched by DOI or arXiv identifier: where to ask, and the entry laid out for a project's `.bib`. Also the
//! entries another reference manager's library adds to it.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::{Regex, bytes};
use schemars::JsonSchema;
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use crate::bib::{self, Record, field, last_names, references, year};
use crate::lookup::Candidate;
use crate::percent_encoded;
use crate::tidy::KeyRename;

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CitationSource {
    pub id: String,
    pub url: String,
    pub accept: String,
}

// What identifies a paper, read from its PDF.
#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct PdfReference {
    // A DOI or arXiv identifier, as `AddReference` takes it.
    pub id: Option<String>,
    // The title its metadata gives, to find it by.
    pub title: Option<String>,
}

static DOI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\b10\.\d{4,9}(?:/|%2f)[^\s"<>]+"#).unwrap());
static ESCAPED: LazyLock<bytes::Regex> =
    LazyLock::new(|| bytes::Regex::new("%([0-9a-fA-F]{2})").unwrap());
static ARXIV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:arxiv:\s*|(?:https?://)?(?:www\.)?arxiv\.org/(?:abs|html|pdf)/)?(\d{4}\.\d{4,5}|[a-z-]+(?:\.[a-z]{2})?/\d{7})(?:v\d+)?(?:\.pdf)?/?$").unwrap()
});
/// An identifier a paper gives for itself: arXiv's stamp, or a DOI marked as one.
static OWN_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\barxiv:\s*(?:\d{4}\.\d{4,5}|[a-z-]+(?:\.[a-z]{2})?/\d{7})|(?:(?:https?://(?:dx\.)?)?doi\.org/|\bdoi:?\s*|digital object identifier:?\s*)10\.\d{4,9}/[^\s"<>]+"#).unwrap()
});
/// A title a program left in a PDF's metadata: a file's name or a placeholder.
static NO_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:untitled|microsoft word - .*|.*\.(?:tex|dvi|ps|pdf|docx?|odt|rtf|pages|indd))$",
    )
    .unwrap()
});

/// Where to fetch BibTeX for a DOI or an arXiv identifier, given bare or as a link.
pub fn citation_source(text: &str) -> Option<CitationSource> {
    let text = text.trim();
    if let Some(found) = ARXIV.captures(text) {
        let id = found[1].to_owned();
        let url = format!("https://arxiv.org/bibtex/{id}");
        return Some(CitationSource {
            id,
            url,
            accept: "text/plain".into(),
        });
    }
    let id = doi_in(text)?;
    Some(CitationSource {
        url: format!("https://doi.org/{}", percent_encoded(id.as_bytes())),
        id,
        accept: "application/x-bibtex; charset=utf-8".into(),
    })
}

/// The DOI in `text`, without the punctuation prose puts after it, and from a link without its query and escapes.
fn doi_in(text: &str) -> Option<String> {
    let found = DOI.find(text)?;
    let mut doi = found.as_str();
    let in_url = text[..found.start()]
        .rsplit(|c: char| c.is_whitespace() || "\"<>".contains(c))
        .next()
        .is_some_and(|token| token.contains("://"));
    if in_url {
        doi = doi.split(['?', '#']).next().unwrap();
    }
    let mut doi = doi.to_owned();
    if in_url || !doi.contains('/') {
        let byte = |found: &bytes::Captures| {
            let hex = str::from_utf8(&found[1]).expect("two hex digits");
            [u8::from_str_radix(hex, 16).expect("two hex digits")]
        };
        let plain = ESCAPED.replace_all(doi.as_bytes(), byte);
        doi = String::from_utf8_lossy(&plain).into_owned();
    }
    // Punctuation after a DOI in prose, but not a bracket the DOI opened, as in `10.1002/(SICI)1097-4636(199907)`.
    loop {
        let unopened = |close: char, open: char| {
            doi.ends_with(close) && doi.matches(close).count() > doi.matches(open).count()
        };
        if doi.ends_with(['.', ',', ';']) || unopened(')', '(') || unopened(']', '[') {
            doi.pop();
        } else {
            return Some(doi);
        }
    }
}

/// What a PDF gives to look the paper up by: an identifier marked as one on its first page, else on its second, else
/// an arXiv identifier as its file's name, and the title its metadata gives. `text` is the pages' text, each ended by a
/// form feed.
pub fn pdf_reference(text: &str, title: Option<&str>, file_name: &str) -> PdfReference {
    let marked = text
        .split('\u{c}')
        .take(2)
        .find_map(|page| OWN_ID.find(page));
    let id = match marked {
        Some(marked) => citation_source(marked.as_str()),
        None => citation_source(file_name),
    };
    let title = title
        .map(str::trim)
        .filter(|title| !title.is_empty() && !NO_TITLE.is_match(title));
    PdfReference {
        id: id.map(|source| source.id),
        title: title.map(str::to_owned),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Tidied {
    pub key: String,
    pub entry: String,
    pub doi: Option<String>,
    pub eprint: Option<String>,
}

const FIRST: [&str; 15] = [
    "author",
    "title",
    "journal",
    "booktitle",
    "publisher",
    "volume",
    "number",
    "pages",
    "year",
    "month",
    "doi",
    "url",
    "eprint",
    "archiveprefix",
    "primaryclass",
];

/// The first entry of fetched BibTeX, one field a line, keyed by its first author's surname, its year and its title's
/// first word, as Google Scholar keys them (`einstein1905does`), or by its own key when `keyed`, with a letter added
/// while `taken` says the key is used.
pub fn tidy(source: &str, keyed: bool, taken: impl Fn(&str) -> bool) -> Option<Tidied> {
    let (key, record) = references(source).next()?;
    let parsed = record.fields();
    let key = free(&base(key.as_str(), keyed, &parsed), taken);
    Some(Tidied {
        entry: formatted(record, &key),
        key,
        doi: doi(&parsed),
        eprint: field(&parsed, "eprint")
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    })
}

fn base(original: &str, keyed: bool, fields: &[(String, String)]) -> String {
    let supplied = ascii_key(original);
    if keyed && !supplied.is_empty() {
        return supplied;
    }
    let made: String = key_parts(fields).into_iter().flatten().collect();
    [made, supplied]
        .into_iter()
        .find(|key| !key.is_empty())
        .unwrap_or_else(|| "ref".into())
}

fn formatted(mut record: Record<'_>, key: &str) -> String {
    let kind = record.kind.to_ascii_lowercase();
    record.raw.sort_by_key(|(name, _)| {
        FIRST
            .iter()
            .position(|first| name.eq_ignore_ascii_case(first))
            .unwrap_or(FIRST.len())
    });
    let lines: Vec<String> = record
        .raw
        .into_iter()
        .map(|(name, at)| format!("  {name} = {}", &record.source[at]))
        .collect();
    format!("@{kind}{{{key},\n{}\n}}\n", lines.join(",\n"))
}

/// What a key is made of: the first author's surname, the year, and the title's first word that isn't a small one, each
/// in lower-case ASCII.
pub(crate) fn key_parts(fields: &[(String, String)]) -> [Option<String>; 3] {
    let field = |name: &str| field(fields, name).map(str::trim);
    let year = year(fields).and_then(|year| {
        let year = year.get(..4)?;
        (year.bytes().all(|b| b.is_ascii_digit())).then(|| year.to_owned())
    });
    let word = field("title").and_then(|title| {
        let words = title
            .split(|c: char| c.is_whitespace() || c == '-')
            .map(ascii_word);
        words
            .filter(|word| !word.is_empty())
            .find(|word| !STOP_WORDS.contains(&word.as_str()))
    });
    [surname(fields), year, word]
}

/// The first author's surname in lower-case ASCII, unless it has no letters there.
fn surname(fields: &[(String, String)]) -> Option<String> {
    let surname = ascii_word(last_names(fields).first()?);
    (!surname.is_empty()).then_some(surname)
}

/// `base`, else `base` with a letter added, else with a number, whichever `taken` says is free first.
pub(crate) fn free(base: &str, taken: impl Fn(&str) -> bool) -> String {
    std::iter::once(base.to_owned())
        .chain((b'a'..=b'z').map(|letter| format!("{base}{}", char::from(letter))))
        .chain((2..).map(|n| format!("{base}{n}")))
        .find(|key| !taken(key))
        .expect("a free key")
}

/// An entry's DOI, from its `doi` field, bare or written as a link, or from a link to it, without what some programs
/// escape in it for TeX: `10.1000/a{\_}b`.
fn doi(fields: &[(String, String)]) -> Option<String> {
    let unescaped = |name: &str| Some(field(fields, name)?.replace(['\\', '{', '}'], ""));
    let written = unescaped("doi").filter(|doi| !doi.trim().is_empty());
    let doi = written.map(|doi| doi_in(&doi).unwrap_or_else(|| doi.trim().to_owned()));
    doi.or_else(|| doi_in(&unescaped("url")?))
}

/// What tells one work from another: its DOI, its title made plain with its year and its first author's surname, and
/// its fields when it has neither.
pub(crate) struct Work {
    doi: Option<String>,
    titled: Option<(String, Option<u16>)>,
    surname: Option<String>,
    written: Option<Vec<(String, String)>>,
}

impl Work {
    pub(crate) fn of(fields: &[(String, String)]) -> Self {
        let title = field(fields, "title").map(work_title);
        let year = year(fields).and_then(|year| year.parse().ok());
        let doi = doi(fields).map(|doi| doi.to_ascii_lowercase());
        let titled = title
            .filter(|title| !title.is_empty())
            .map(|title| (title, year));
        let written = (doi.is_none() && titled.is_none() && !fields.is_empty()).then(|| {
            let spaced = |(name, value): &(String, String)| {
                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                (name.clone(), value)
            };
            let mut written: Vec<_> = fields.iter().map(spaced).collect();
            written.sort();
            written
        });
        Self {
            doi,
            titled,
            surname: surname(fields),
            written,
        }
    }

    /// The same DOI, or the same title and year when one has no DOI, unless both name a first author and they differ
    /// (two chapters called Introduction), or the same fields when neither has a title.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let authors = self.surname.as_ref().zip(other.surname.as_ref());
        match (&self.doi, &other.doi) {
            (Some(doi), Some(other)) => doi == other,
            _ if self.titled.is_some() => {
                self.titled == other.titled && authors.is_none_or(|(one, other)| one == other)
            }
            _ => self.written.is_some() && self.written == other.written,
        }
    }
}

/// The key of an entry in `source` with the same DOI, ignoring case, in its `doi` field or its link, or the same arXiv
/// identifier, ignoring version.
pub fn find_entry(source: &str, doi: Option<&str>, eprint: Option<&str>) -> Option<String> {
    fn bare(id: &str) -> &str {
        let id = id.trim();
        ARXIV
            .captures(id)
            .and_then(|m| m.get(1))
            .map_or(id, |m| m.as_str())
    }
    let eprint = eprint.map(bare).filter(|id| !id.is_empty());
    let doi = doi.map(|doi| doi_in(doi).unwrap_or_else(|| doi.trim().to_owned()));
    references(source).find_map(|(key, record)| {
        let fields = record.fields();
        let same_doi =
            (doi.as_ref().zip(self::doi(&fields))).is_some_and(|(a, b)| a.eq_ignore_ascii_case(&b));
        let same_eprint = eprint
            .zip(field(&fields, "eprint"))
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(bare(b)));
        (same_doi || same_eprint).then(|| key.as_str().to_owned())
    })
}

/// The key of an entry in `source` that is the same work as the first entry of `fetched`, for one that has no
/// identifier to find it by.
pub fn find_work(source: &str, fetched: &str) -> Option<String> {
    let (_, record) = references(fetched).next()?;
    let work = Work::of(&record.fields());
    references(source).find_map(|(key, record)| {
        Work::of(&record.fields())
            .same(&work)
            .then(|| key.as_str().to_owned())
    })
}

/// The key of an entry in `source` for a reference found by words: one with its DOI, else one with the same title
/// and year.
pub fn entry_for(source: &str, found: &Candidate) -> Option<String> {
    let doi = doi_in(&found.id).map(|id| id.to_ascii_lowercase());
    let title = work_title(&found.title);
    let mut by_title = None;
    for (key, record) in references(source) {
        let work = Work::of(&record.fields());
        if let (Some(id), Some(ours)) = (&doi, &work.doi) {
            if id == ours {
                return Some(key.as_str().to_owned());
            }
        } else if let Some((name, year)) = work.titled
            && name == title
            && year == found.year
        {
            by_title.get_or_insert(key.as_str());
        }
    }
    by_title.map(str::to_owned)
}

/// EndNote's records, which Pandoc writes without a key.
static KEYLESS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(@[0-9A-Za-z_]+\s*\{)\s*,").unwrap());

/// A library as Pandoc writes it in BibTeX, with a key for each of EndNote's records, and with the DOIs its BibLaTeX
/// writer keeps and its BibTeX writer leaves out. Both are written from the same library, entry for entry.
pub fn converted(bibtex: &str, biblatex: &str) -> String {
    let bibtex = KEYLESS.replace_all(bibtex, "${1}ref,");
    let biblatex = KEYLESS.replace_all(biblatex, "${1}ref,");
    let (mut with, mut copied) = (String::new(), 0);
    for ((_, entry), (_, other)) in references(&bibtex).zip(references(&biblatex)) {
        if let (Some(at), Some((_, last)), None) =
            (other.value("doi"), entry.raw.last(), entry.value("doi"))
        {
            with.push_str(&bibtex[copied..last.end]);
            with.push_str(&format!(",\n  doi = {}", &biblatex[at]));
            copied = last.end;
        }
    }
    with.push_str(&bibtex[copied..]);
    with
}

#[derive(Debug, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    // The entries to add, one after another.
    #[serde(skip)]
    pub entries: String,
    // Their keys.
    pub added: Vec<String>,
    // The library's keys that were taken, and what they became.
    pub renamed: Vec<KeyRename>,
    pub skipped: Vec<Skipped>,
}

// An entry of the library that the bibliography has already.
#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub key: String,
    // The key the bibliography has the same work under.
    pub in_bibliography: String,
}

/// The entries of another reference manager's library to add to a bibliography: each that `bibliographies` hasn't the
/// same work as already, as it is under its own key, unless that isn't plain or `keyed` is false: then keyed and laid
/// out as `tidy` does a fetched entry. A letter is added to a key while `taken` says it is used or an entry added
/// before it has it in any case, as BibTeX reads `Smith2000` and `smith2000` as one key. The library's
/// `@string` definitions that the entries use and the bibliographies lack come first; the name of one they define
/// otherwise is the error, and nothing is added.
pub fn library(
    source: &str,
    keyed: bool,
    bibliographies: &[&str],
    taken: impl Fn(&str) -> bool,
) -> Result<Library, String> {
    let mut had: Vec<(String, Work)> = bibliographies
        .iter()
        .flat_map(|bib| {
            references(bib)
                .map(|(key, record)| (key.as_str().to_owned(), Work::of(&record.fields())))
        })
        .collect();
    let defined = strings(source);
    let (mut used, mut reserved) = (Vec::new(), HashSet::new());
    let mut assigned = HashMap::new();
    let mut library = Library::default();
    let mut entries = Vec::new();
    for (at, record) in references(source) {
        let key = at.as_str();
        let fields = record.fields();
        let work = Work::of(&fields);
        if let Some((had, _)) = had.iter().find(|(_, other)| other.same(&work)) {
            assigned.entry(key).or_insert_with(|| had.clone());
            library.skipped.push(Skipped {
                key: key.to_owned(),
                in_bibliography: had.clone(),
            });
            continue;
        }
        if !defined.is_empty() {
            used.extend(macros(&record));
        }
        let taken = |key: &str| taken(key) || reserved.contains(&key.to_ascii_lowercase());
        let (added, text) = if keyed && ascii_key(key) == key {
            let added = free(key, taken);
            if added != key {
                library.renamed.push(KeyRename {
                    from: key.to_owned(),
                    to: added.clone(),
                });
            }
            let before = &source[record.span.start..at.start()];
            let after = &source[at.end()..record.span.end];
            let text = format!("{before}{added}{after}\n");
            (added, text)
        } else {
            let added = free(&base(key, false, &fields), taken);
            let text = formatted(record, &added);
            (added, text)
        };
        reserved.insert(added.to_ascii_lowercase());
        assigned.entry(key).or_insert_with(|| added.clone());
        had.push((added.clone(), work));
        library.added.push(added);
        entries.push(text);
    }
    // A parent can follow its child and may have been skipped in favour of an existing entry.
    for entry in &mut entries {
        let crossref = references(entry)
            .next()
            .and_then(|(_, record)| record.crossref());
        if let Some(at) = crossref
            && let Some(key) = assigned.get(&entry[at.clone()])
        {
            entry.replace_range(at, key);
        }
    }
    let needed = lacked(&defined, used, bibliographies)?;
    if !needed.is_empty() {
        entries.insert(0, needed);
    }
    library.entries = entries.join("\n");
    Ok(library)
}

/// The definitions of the `@string` names used, and of those these use in turn, that the bibliographies lack; or the
/// first name they define otherwise.
fn lacked(
    defined: &[MacroDef<'_>],
    mut used: Vec<String>,
    bibliographies: &[&str],
) -> Result<String, String> {
    let mut wanted = HashSet::new();
    while let Some(name) = used.pop() {
        if let Some(def) = defined.iter().find(|def| def.name == name)
            && wanted.insert(name)
        {
            used.extend(macros(&def.record));
        }
    }
    let mut lacked = String::new();
    if wanted.is_empty() {
        return Ok(lacked);
    }
    let had: Vec<_> = bibliographies.iter().flat_map(|bib| strings(bib)).collect();
    for def in defined.iter().filter(|def| wanted.contains(&def.name)) {
        match had.iter().find(|had| had.name == def.name) {
            Some(had) if had.value != def.value => return Err(def.name.clone()),
            Some(_) => {}
            None => {
                lacked.push_str(&def.record.source[def.record.span.clone()]);
                lacked.push('\n');
            }
        }
    }
    Ok(lacked)
}

struct MacroDef<'a> {
    name: String,
    value: String,
    record: Record<'a>,
}

static MACRO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r##"^[A-Za-z_][^\s"#%'(),={}]*$"##).unwrap());

fn strings(source: &str) -> Vec<MacroDef<'_>> {
    bib::records(source)
        .filter_map(|(_, record)| {
            if !record.kind.eq_ignore_ascii_case("string") {
                return None;
            }
            let (name, value) = record.fields().into_iter().next()?;
            Some(MacroDef {
                name,
                value,
                record,
            })
        })
        .collect()
}

/// The `@string` names a body's fields use, in lower case.
fn macros(record: &Record<'_>) -> Vec<String> {
    record
        .raw
        .iter()
        .flat_map(|(_, value)| bib::atoms(&record.source[value.clone()]))
        .filter(|part| MACRO.is_match(part))
        .map(str::to_ascii_lowercase)
        .collect()
}

const STOP_WORDS: [&str; 15] = [
    "a", "an", "the", "on", "of", "in", "for", "and", "to", "with", "from", "at", "by", "is", "are",
];

/// Keep every script in a title, even when a Latin name or acronym makes up most of it.
fn work_title(title: &str) -> String {
    word(title, true)
}

/// Lower-case ASCII letters, with accents dropped, whether written as TeX (`{\"o}`) or as Unicode (`ö`).
fn ascii_word(text: &str) -> String {
    word(text, false)
}

fn word(text: &str, any_script: bool) -> String {
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let mut name = String::new();
            while let Some(&next) = chars.peek().filter(|c| c.is_ascii_alphabetic()) {
                name.push(next);
                chars.next();
            }
            if name.is_empty() {
                chars.next();
            }
            // A letter in a formula can be written either as a command or as its Unicode glyph.
            if any_script
                && !name.is_empty()
                && let Some(symbol) = crate::syntax::catalog::CATALOG
                    .symbol_groups
                    .iter()
                    .flat_map(|group| &group.symbols)
                    .find(|s| {
                        s.command.strip_prefix('\\') == Some(&name)
                            && s.glyph.chars().all(char::is_alphabetic)
                    })
            {
                word.push_str(&symbol.glyph.to_lowercase());
                continue;
            }
            word.push_str(match name.as_str() {
                "o" | "O" => "o",
                "ss" => "ss",
                "l" | "L" => "l",
                "i" => "i",
                "j" => "j",
                "dj" | "DJ" => "d",
                "aa" | "AA" => "a",
                "ae" | "AE" => "ae",
                "oe" | "OE" => "oe",
                _ => "",
            });
        } else if c.is_ascii_alphanumeric() {
            word.push(c.to_ascii_lowercase());
        } else if let Some(folded) = fold(c) {
            word.push_str(&folded);
        } else if any_script && c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
    }
    word
}

fn ascii_key(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_:.".contains(*c))
        .collect()
}

/// The ASCII letters a letter outside ASCII is written with, without its accent.
fn fold(c: char) -> Option<String> {
    let letters = match c {
        'Æ' | 'æ' => "ae",
        'Œ' | 'œ' => "oe",
        'ß' | 'ẞ' => "ss",
        'Đ' | 'đ' => "d",
        'ı' => "i",
        'Ł' | 'ł' => "l",
        'Ø' | 'ø' => "o",
        _ => {
            let bare = std::iter::once(c).nfd().next()?;
            return (bare.is_ascii_alphabetic()).then(|| bare.to_ascii_lowercase().into());
        }
    };
    Some(letters.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_doi_or_arxiv_identifier_is_found_bare_or_in_a_link() {
        let doi = |text| citation_source(text).map(|found| (found.id, found.url));
        let arxiv = |text: &str| citation_source(text).map(|found| found.url);
        assert_eq!(
            doi("https://doi.org/10.1103/PhysRevLett.116.061102."),
            Some((
                "10.1103/PhysRevLett.116.061102".into(),
                "https://doi.org/10.1103/PhysRevLett.116.061102".into()
            ))
        );
        assert_eq!(doi("doi:10.1000/a<b>c").unwrap().0, "10.1000/a");
        assert_eq!(
            doi("10.1002/(SICI)1097-4636").unwrap().1,
            "https://doi.org/10.1002/%28SICI%291097-4636"
        );
        let url = "https://doi.org/10.1000/a%28b%29";
        assert_eq!(doi(url).unwrap().1, url);
        assert_eq!(
            doi("10.1000/a%28b%29").unwrap().1,
            "https://doi.org/10.1000/a%2528b%2529"
        );
        for (text, path) in [
            (
                "https://doi.org/10.1103/PhysRevLett.116.061102?nols=y",
                "10.1103/PhysRevLett.116.061102",
            ),
            ("https://doi.org/10.1000/a#section", "10.1000/a"),
            ("https://doi.org/10.1038%2F171737a0", "10.1038/171737a0"),
            (
                "https://doi.org/10.1000/a%3Fb%23c?query#fragment",
                "10.1000/a%3Fb%23c",
            ),
            ("10.1000/a?b#c%20", "10.1000/a%3Fb%23c%2520"),
            ("https://example.org see 10.1000/a%20", "10.1000/a%2520"),
        ] {
            let url = format!("https://doi.org/{path}");
            assert_eq!(doi(text).unwrap().1, url, "{text}");
        }
        for id in [
            "1706.03762",
            "arXiv:1706.03762v5",
            "https://arxiv.org/abs/1706.03762",
            "https://arxiv.org/pdf/1706.03762v2.pdf",
            "https://arxiv.org/html/1706.03762v7",
            "arxiv.org/abs/1706.03762",
        ] {
            assert_eq!(
                arxiv(id).as_deref(),
                Some("https://arxiv.org/bibtex/1706.03762"),
                "{id}"
            );
        }
        assert_eq!(
            arxiv("hep-th/9901001").as_deref(),
            Some("https://arxiv.org/bibtex/hep-th/9901001")
        );
        assert_eq!(
            arxiv("math.GT/0309136").as_deref(),
            Some("https://arxiv.org/bibtex/math.GT/0309136")
        );
        for nothing in ["", "hello", "1706", "see 1706.03762 here"] {
            assert_eq!(citation_source(nothing), None, "{nothing}");
        }
    }

    const CROSSREF: &str = " @article{Abbott_2016, title={Observation of {Gravitational} Waves}, volume={116}, \
        DOI={10.1103/physrevlett.116.061102}, number={6}, journal={Physical Review Letters}, \
        author={Abbott, B. P. and Abbott, R.}, year={2016}, month=feb, pages={061102} }";

    #[test]
    fn a_fetched_entry_is_keyed_and_laid_out_one_field_a_line() {
        let tidied = tidy(CROSSREF, false, |_| false).unwrap();
        assert_eq!(tidied.key, "abbott2016observation");
        assert_eq!(
            tidied.doi.as_deref(),
            Some("10.1103/physrevlett.116.061102")
        );
        assert_eq!(
            tidied.entry,
            "@article{abbott2016observation,\n  author = {Abbott, B. P. and Abbott, R.},\n  \
             title = {Observation of {Gravitational} Waves},\n  journal = {Physical Review Letters},\n  \
             volume = {116},\n  number = {6},\n  pages = {061102},\n  year = {2016},\n  month = feb,\n  \
             DOI = {10.1103/physrevlett.116.061102}\n}\n"
        );
        let taken = ["abbott2016observation", "abbott2016observationa"];
        assert_eq!(
            tidy(CROSSREF, false, |key| taken.contains(&key))
                .unwrap()
                .key,
            "abbott2016observationb"
        );
    }

    #[test]
    fn an_entrys_card_has_its_authors_title_year_and_where_biblatex_says_it_was_published() {
        let bib = "@article{k, author={Lovelace, Ada and {Royal Society}}, title={On {Notes}}, date={1843-10},\n\
                   journaltitle={Taylor's Memoirs}, publisher={Taylor}}";
        assert_eq!(
            crate::bib::entry(bib, "k").as_deref(),
            Some("Ada Lovelace, Royal Society\nOn Notes\n1843\nTaylor's Memoirs")
        );
    }

    #[test]
    fn a_parenthesized_entry_loses_only_its_closing_parenthesis() {
        let tidied = tidy("@misc(k,title={X})", false, |_| false).unwrap();
        assert_eq!(tidied.entry, "@misc{x,\n  title = {X}\n}\n");
        assert_eq!(crate::bib::entry(&tidied.entry, "x").as_deref(), Some("X"));
    }

    #[test]
    fn a_key_drops_accents_and_skips_a_titles_small_first_words() {
        let arxiv = "@misc{x2023, title={The {\\\"O}rsted Effect}, author={Ashish {\\\"O}rsted and Noam Shazeer}, \
                     year={2023}, eprint={1706.03762}, archivePrefix={arXiv}}";
        let tidied = tidy(arxiv, false, |_| false).unwrap();
        assert_eq!(tidied.key, "orsted2023orsted");
        assert_eq!(tidied.eprint.as_deref(), Some("1706.03762"));
        let unicode = "@book{k, author={Gödel, Kurt}, title={On Formally Undecidable Propositions}, year={1931}}";
        assert_eq!(
            tidy(unicode, false, |_| false).unwrap().key,
            "godel1931formally"
        );
        let wrapped = "@book{k, author={Donald Knuth\nand Leslie Lamport}, title={Literate Programming}, year={1984}}";
        assert_eq!(
            tidy(wrapped, false, |_| false).unwrap().key,
            "knuth1984literate"
        );
        let bare = "@misc{Some_Key:1, howpublished={x}}";
        assert_eq!(tidy(bare, false, |_| false).unwrap().key, "Some_Key:1");
        assert_eq!(tidy(arxiv, true, |_| false).unwrap().key, "x2023");
        assert_eq!(tidy("no entry", false, |_| false), None);
    }

    #[test]
    fn a_key_keeps_the_letter_under_an_accent_however_it_is_written() {
        for (author, year, key) in [
            (r"Garc{\'\i}a, Ana", "2005", "garcia2005notes"),
            (r"Garc{\'{\i}}a, Ana", "{2005}", "garcia2005notes"),
            (r"{\DJ}oko Bari\c{s}", "2005", "baris2005notes"),
            ("Nguyễn, Văn", "2005", "nguyen2005notes"),
            ("Ľupták, A.", "2005", "luptak2005notes"),
            ("İnan, A.", "2005", "inan2005notes"),
            ("Strauße, Łukasz", "2005", "strausse2005notes"),
        ] {
            let entry =
                format!("@book{{k, author={{{author}}}, title={{Notes}}, year={{{year}}}}}");
            let tidied = tidy(&entry, false, |_| false).unwrap();
            assert_eq!(tidied.key, key, "{author}");
        }
    }

    #[test]
    fn an_entry_already_cited_is_found_by_doi_or_arxiv_identifier() {
        let bib = "@article{mine, doi = {10.1103/PhysRevLett.116.061102}}\n@misc{other, eprint = {1706.03762v2}}\n\
                   @misc{old, eprint = {solv-int/9901001}}";
        assert_eq!(
            find_entry(bib, Some("10.1103/physrevlett.116.061102"), None).as_deref(),
            Some("mine")
        );
        assert_eq!(
            find_entry(bib, None, Some("1706.03762")).as_deref(),
            Some("other")
        );
        assert_eq!(
            find_entry(bib, None, Some("solv-int/9901001v1")).as_deref(),
            Some("old")
        );
        assert_eq!(find_entry(bib, Some("10.1/x"), Some("1111.11111")), None);
        assert_eq!(
            find_entry(bib, None, Some("arXiv:1706.03762v4")).as_deref(),
            Some("other")
        );
        assert_eq!(find_entry("@misc{k, eprint={}}", None, Some("")), None);
        let linked = "@misc{gw, url = {https://doi.org/10.1103/PhysRevLett.116.061102}}";
        assert_eq!(
            find_entry(linked, Some("10.1103/physrevlett.116.061102"), None).as_deref(),
            Some("gw")
        );
    }

    #[test]
    fn a_doi_written_as_a_link_or_left_empty_is_read_as_the_doi_it_gives() {
        let bib = "@misc{linked, doi = {https://doi.org/10.1000/X}}\n@misc{marked, doi = {doi:10.1000/y}}\n\
                   @misc{empty, doi = {}, url = {https://dx.doi.org/10.1000/z?download=1}}\n";
        let found = |doi| find_entry(bib, Some(doi), None);
        assert_eq!(found("10.1000/x").as_deref(), Some("linked"));
        assert_eq!(
            found("https://doi.org/10.1000/Y").as_deref(),
            Some("marked")
        );
        assert_eq!(found("10.1000/z").as_deref(), Some("empty"));
        // As Mendeley escapes one, and as a link does.
        let escaped = r"@misc{escaped, doi = {10.1000/(a){\_}b\_c}}";
        for doi in ["10.1000/(a)_b_c", "https://doi.org/10.1000%2F%28a%29_b_c"] {
            let id = citation_source(doi).unwrap().id;
            assert_eq!(
                find_entry(escaped, Some(&id), None).as_deref(),
                Some("escaped"),
                "{doi}"
            );
        }
        assert_eq!(found(""), None);
        let library = "@misc{a, doi = {10.1000/x}}\n@misc{b, doi = {}, title = {B}}\n@misc{c, doi = { }, title = {C}}\n";
        let kept = super::library(library, true, &[bib], |_| false).unwrap();
        assert_eq!(kept.added, ["b", "c"]);
        let fetched = "@misc{k, DOI = {https://doi.org/10.1000/X}, title = {Fetched}}";
        let tidied = tidy(fetched, false, |_| false).unwrap();
        assert_eq!(tidied.doi.as_deref(), Some("10.1000/X"));
    }

    #[test]
    fn an_entry_with_no_identifier_is_found_by_its_title_and_year_or_else_by_its_fields() {
        let bib = "@book{knuth1984texbook,\n  author = {Knuth, Donald},\n  title = {The {TeXbook}},\n  \
                   year = {1984}\n}\n@misc{site,\n  howpublished = {\\url{https://example.org}},\n  note = {Seen  2020}\n}\n";
        let found = |fetched| find_work(bib, fetched);
        let texbook =
            "@book{item, title = {The TeXbook}, year = 1984, publisher = {Addison-Wesley}}";
        assert_eq!(found(texbook).as_deref(), Some("knuth1984texbook"));
        let site = "@misc{item, note = {Seen 2020}, howpublished = {\\url{https://example.org}}}";
        assert_eq!(found(site).as_deref(), Some("site"));
        assert_eq!(
            found("@book{item, title = {The TeXbook}, year = 1986}"),
            None
        );
        assert_eq!(found("@misc{item, note = {Seen 2021}}"), None);
        assert_eq!(found("no entry"), None);
    }

    #[test]
    fn a_reference_found_by_words_is_in_the_bibliography_by_doi_or_by_title_and_year() {
        let bib = "@article{gw, url = {https://doi.org/10.1103/PhysRevLett.116.061102}}\n\
                   @inproceedings{vaswani, title = {Attention is {All} you Need}, year = {2017}}";
        let found = |id: &str, title: &str, year| Candidate {
            id: id.into(),
            title: title.into(),
            authors: Vec::new(),
            year,
            venue: None,
            source: crate::lookup::Catalog::Crossref,
        };
        let gw = found("10.1103/PHYSREVLETT.116.061102", "Another title", None);
        assert_eq!(entry_for(bib, &gw).as_deref(), Some("gw"));
        let attention = found("10.1000/1", "Attention Is All You Need", Some(2017));
        assert_eq!(entry_for(bib, &attention).as_deref(), Some("vaswani"));
        let later = found("10.1000/1", "Attention Is All You Need", Some(2018));
        assert_eq!(entry_for(bib, &later), None);
        let other =
            "@article{other, title={Attention Is All You Need}, year={2017}, doi={10.1000/2}}";
        assert_eq!(entry_for(other, &attention), None);
    }

    const PREPRINT: &str = "Provided proper attribution is provided, Google hereby grants permission to\n\
        reproduce the tables and figures in this paper solely for use in journalistic or\nscholarly works.\n\n\
        Attention Is All You Need\n\narXiv:1706.03762v7 [cs.CL] 2 Aug 2023\n\nAshish Vaswani\u{2217}\n\
        Google Brain\navaswani@google.com\n\nAbstract\nThe dominant sequence transduction models are based on \
        complex recurrent or\nconvolutional neural networks.\n\u{c}1 Introduction\nRecurrent neural networks, long \
        short-term memory [13, doi:10.1162/neco.1997.9.8.1735]\n\u{c}";
    const LETTER: &str = "PRL 116, 061102 (2016)\nPHYSICAL REVIEW LETTERS\nweek ending\n12 FEBRUARY 2016\n\n\
        Observation of Gravitational Waves from a Binary Black Hole Merger\nB. P. Abbott et al.*\n\
        (LIGO Scientific Collaboration and Virgo Collaboration)\n(Received 21 January 2016; published 11 February \
        2016)\n\nOn September 14, 2015 at 09:50:45 UTC the two detectors [1] 10.1002/andp.19163540702 observed \
        a transient\ngravitational-wave signal.\n\nDOI: 10.1103/PhysRevLett.116.061102\n\u{c}";

    #[test]
    fn a_pdf_gives_its_own_identifier_from_its_first_pages_or_its_file_name() {
        let id = |text: &str, file: &str| pdf_reference(text, None, file).id;
        assert_eq!(id(PREPRINT, "paper.pdf").as_deref(), Some("1706.03762"));
        assert_eq!(
            id(LETTER, "paper.pdf").as_deref(),
            Some("10.1103/PhysRevLett.116.061102")
        );
        let elsevier = "Cell\nVolume 181, Issue 2, 16 April 2020, Pages 271-280.e8\n\
                        Available online 5 March 2020, https://doi.org/10.1016/j.cell.2020.02.052.\n\u{c}";
        assert_eq!(
            id(elsevier, "1-s2.0-S0092867420302294-main.pdf").as_deref(),
            Some("10.1016/j.cell.2020.02.052")
        );
        assert_eq!(
            id("https://doi.org/10.1000/x?ref=pdf#page", "a.pdf").as_deref(),
            Some("10.1000/x")
        );
        let cover =
            "Downloaded from the repository\n\u{c}The DOI Handbook, doi:10.1000/182.\n\u{c}";
        assert_eq!(id(cover, "handbook.pdf").as_deref(), Some("10.1000/182"));
        let third = "\u{c}\u{c}doi:10.1000/182\n\u{c}";
        assert_eq!(id(third, "2106.01234v2.pdf").as_deref(), Some("2106.01234"));
        assert_eq!(id("Doing 10.1000/182 bare\u{c}", "paper.pdf"), None);
    }

    #[test]
    fn a_pdfs_title_is_kept_unless_a_program_left_a_file_name_or_placeholder() {
        let title = |title| pdf_reference("", Some(title), "paper.pdf").title;
        assert_eq!(
            title(" Attention Is All You Need ").as_deref(),
            Some("Attention Is All You Need")
        );
        for left in [
            "",
            "Microsoft Word - draft.docx",
            "main.tex",
            "Untitled",
            "paper.dvi",
        ] {
            assert_eq!(title(left), None, "{left}");
        }
    }

    #[test]
    fn pandocs_bibtex_gets_a_key_for_each_keyless_record_and_the_doi_its_biblatex_keeps() {
        // Pandoc 3.1.3's answers for a RIS file and for an EndNote XML library.
        let bibtex = "@article{Watson_Crick_1953,\n  author = {Watson, J. D. and Crick, F. H. C.},\n  \
                      year = {1953}\n}\n@book{,\n  title = {The {TeXbook}},\n  year = {1984}\n}\n";
        let biblatex = "@article{Watson_Crick_1953,\n  author = {Watson, J. D. and Crick, F. H. C.},\n  \
                        date = {1953},\n  doi = {10.1038/171737a0}\n}\n@book{,\n  title = {The {TeXbook}},\n  \
                        date = {1984}\n}\n";
        assert_eq!(
            converted(bibtex, biblatex),
            "@article{Watson_Crick_1953,\n  author = {Watson, J. D. and Crick, F. H. C.},\n  year = {1953},\n  \
             doi = {10.1038/171737a0}\n}\n@book{ref,\n  title = {The {TeXbook}},\n  year = {1984}\n}\n"
        );
    }

    #[test]
    fn a_library_adds_what_the_bibliography_hasnt_under_a_free_key() {
        let bib = "@article{watson, doi = {10.1038/171737A0}}\n@book{knuth1984, title = {Other}}\n";
        let library = "@article{w, title = {Molecular Structure}, doi = {10.1038/171737a0}}\n\
                       @book{knuth1984, author = {Knuth, Donald}, title = {The {TeXbook}}, year = {1984}}\n\
                       @book{again, title = {The TeXbook}, year = {1984}}\n\
                       @misc{http://example.org/items/1, title = {Link}}\n";
        let taken = |key: &str| key == "knuth1984";
        let kept = super::library(library, true, &[bib], taken).unwrap();
        assert_eq!(kept.added, ["knuth1984a", "link"]);
        assert_eq!(
            kept.renamed,
            [KeyRename {
                from: "knuth1984".into(),
                to: "knuth1984a".into()
            }]
        );
        let skipped = |key: &str, had: &str| Skipped {
            key: key.into(),
            in_bibliography: had.into(),
        };
        assert_eq!(
            kept.skipped,
            [skipped("w", "watson"), skipped("again", "knuth1984a")]
        );
        assert_eq!(
            kept.entries,
            "@book{knuth1984a, author = {Knuth, Donald}, title = {The {TeXbook}}, year = {1984}}\n\n\
             @misc{link,\n  title = {Link}\n}\n"
        );
        let made = super::library(library, false, &[], |_| false).unwrap();
        assert_eq!(made.added, ["molecular", "knuth1984texbook", "link"]);
        assert_eq!(made.skipped, [skipped("again", "knuth1984texbook")]);
        // One title and year by two first authors are two works.
        let chapters = "@incollection{a, author = {Ada Lovelace}, title = {Introduction}, year = {2020}}\n\
                        @incollection{b, author = {Turing, Alan}, title = {Introduction}, year = {2020}}\n";
        let both = super::library(chapters, true, &[], |_| false).unwrap();
        assert_eq!(
            (both.added, both.skipped),
            (vec!["a".to_owned(), "b".to_owned()], vec![])
        );
    }

    #[test]
    fn a_key_that_differs_from_one_before_it_only_by_case_gets_a_letter() {
        let library = "@book{Smith2000, title = {One}}\n@book{smith2000, title = {Two}}\n\
                       @book{SMITH2000, author = {Smith, A.}, title = {Three}, year = {2000}}\n";
        let kept = super::library(library, true, &[], |_| false).unwrap();
        assert_eq!(kept.added, ["Smith2000", "smith2000a", "SMITH2000b"]);
        let made = super::library(library, false, &[], |key| key == "one").unwrap();
        assert_eq!(made.added, ["onea", "two", "smith2000three"]);
    }

    #[test]
    fn short_non_latin_words_distinguish_titles_with_the_same_acronym() {
        let bib = "@article{one, title={ChatGPT 教育}, year={2025}}\n@article{two, title={ChatGPT 医学}, year={2025}}\n";
        assert_eq!(
            library(bib, true, &[], |_| false).unwrap().added,
            ["one", "two"]
        );
    }

    #[test]
    fn a_library_added_a_second_time_adds_nothing() {
        let library = "@book{first, title = {Первая книга}, year = {2000}}\n\
                       @book{second, title = {Вторая книга}, year = {2000}}\n\
                       @misc{net-a, title = {5G 网络安全研究}, year = {2020}}\n\
                       @misc{net-b, title = {5G 天线设计方法}, year = {2020}}\n\
                       @misc{site, howpublished = {\\url{https://example.org}}}\n\
                       @misc{http://example.org/1, note = {Seen in 2020}}\n\
                       @article{decay, title = {α-decay of heavy nuclei}, year = {1999}}\n";
        let once = super::library(library, true, &[], |_| false).unwrap();
        assert_eq!(
            once.added,
            [
                "first",
                "second",
                "net-a",
                "net-b",
                "site",
                "http:example.org1",
                "decay"
            ]
        );
        assert_eq!(once.skipped, []);
        let had = "@article{had, title = {$\\alpha$-Decay of Heavy Nuclei}, year = {1999}}\n";
        let bib = format!("{had}\n{}", once.entries);
        let taken = |key: &str| once.added.iter().any(|added| added == key);
        let again = super::library(library, true, &[&bib], taken).unwrap();
        assert_eq!((again.added, again.entries), (Vec::new(), String::new()));
        let had: Vec<&str> = (again.skipped.iter())
            .map(|skipped| skipped.in_bibliography.as_str())
            .collect();
        assert_eq!(
            had,
            [
                "first",
                "second",
                "net-a",
                "net-b",
                "site",
                "http:example.org1",
                "had"
            ]
        );
    }

    #[test]
    fn a_library_brings_the_strings_its_added_entries_use_that_the_bibliography_lacks() {
        let library = "@string{jgr = {J. Geophys. Res.}}\n@String(agu = \"AGU\")\n@string{unused = {X}}\n\
                       @string{pub = agu # \" Publications\"}\n\
                       @article{a, title = {A}, journal = jgr, publisher = pub, month = jan}\n";
        let added = |bib: &str| super::library(library, true, &[bib], |_| false);
        assert_eq!(
            added("").unwrap().entries,
            "@string{jgr = {J. Geophys. Res.}}\n@String(agu = \"AGU\")\n@string{pub = agu # \" Publications\"}\n\n\
             @article{a, title = {A}, journal = jgr, publisher = pub, month = jan}\n"
        );
        let had = "@STRING{JGR = \"J. Geophys. Res.\"}\n@string{agu = {AGU}}\n";
        assert!(added(had).unwrap().entries.starts_with("@string{pub = agu"));
        assert_eq!(added("@string{jgr = {JGR}}").unwrap_err(), "jgr");
        let skipped = "@article{mine, title = {A}}";
        assert_eq!(added(skipped).unwrap().entries, "");
    }

    #[test]
    fn a_reference_inside_a_comment_or_a_field_is_not_an_entry() {
        let bib = "@comment{discard, @book{old, title={Old}}}\n\
                   @string{book = {A Book}}\n\
                   @misc{new, title={Example @book{fake, title={X}}}, note={See #book# here}}";
        let imported = library(bib, true, &[], |_| false).unwrap();
        assert_eq!(imported.added, ["new"]);
        assert_eq!(
            imported.entries,
            format!("{}\n", bib.lines().last().unwrap())
        );
        assert_eq!(tidy(bib, true, |_| false).unwrap().key, "new");
        assert!(find_work(bib, "@book{x, title={Old}}").is_none());
    }

    #[test]
    fn imported_crossrefs_follow_renamed_and_skipped_parents() {
        let existing = "@book{old, title={First}}";
        let bib = "@inbook{a, title={See crossref={taken}}, crossref={taken}}\n\
                   @inbook{b, title={B}, CROSSREF = \" same \"}\n\
                   @book{same, title={First}}\n\
                   @book{taken, title={Second}}";
        let imported = library(bib, true, &[existing], |key| key == "taken").unwrap();
        assert_eq!(
            imported.entries,
            "@inbook{a, title={See crossref={taken}}, crossref={takena}}\n\n\
                @inbook{b, title={B}, CROSSREF = \" old \"}\n\n\
                @book{takena, title={Second}}\n"
        );
        let rekeyed = library(bib, false, &[existing], |_| false).unwrap();
        assert!(rekeyed.entries.contains("crossref = {second}"));
        assert!(rekeyed.entries.contains("CROSSREF = \" old \""));
    }
}
