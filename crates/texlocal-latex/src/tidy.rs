//! A bibliography tidied: entries that are the same work, fields BibTeX needs that an entry lacks, keys written unlike
//! most, and entries never cited. Each finding comes with the change that fixes it, when there is one, and nothing is
//! changed until that change is asked for.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::bib::{self, field, fields};
use crate::cite::{self, Work};
use crate::facts::{Facts, Place};
use crate::message::Message;
use crate::syntax::Text;
use crate::{FileKind, messages, utf16};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FindingKind {
    Duplicate,
    MissingFields,
    InconsistentKey,
    NeverCited,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Finding {
    pub kind: FindingKind,
    pub key: String,
    pub file: String,
    pub line: u32,
    pub message: Message,
    // The change that fixes it, made only when asked for.
    pub fix: Option<TidyFix>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum TidyFix {
    Merge(Merge),
    Rename(KeyRename),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Merge {
    // The entry taken out, whose citations cite `keep` instead.
    pub remove: String,
    pub keep: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyRename {
    pub from: String,
    pub to: String,
}

struct Entry<'a> {
    file: &'a str,
    line: u32,
    kind: String,
    key: &'a str,
    fields: Vec<(String, String)>,
}

fn entries(bibs: &[(String, String)]) -> Vec<Entry<'_>> {
    let mut entries = Vec::new();
    for (file, text) in bibs {
        let (mut line, mut counted) = (1, 0);
        for (entry, body) in bib::references(text) {
            let key = entry.get(2).expect("an entry has a key");
            line += text[counted..key.start()].matches('\n').count() as u32;
            counted = key.start();
            entries.push(Entry {
                file,
                line,
                kind: entry[1].to_ascii_lowercase(),
                key: key.as_str(),
                fields: fields(body),
            });
        }
    }
    entries
}

/// What tidying the bibliographies would change, by file and line. `cited` holds the keys the project cites, with `*`
/// when it cites every entry.
pub fn findings(bibs: &[(String, String)], cited: &HashSet<String>) -> Vec<Finding> {
    let entries = entries(bibs);
    let cited = |entry: &Entry| cited.contains("*") || cited.contains(entry.key);
    let finding = |entry: &Entry, kind, message, fix| Finding {
        kind,
        key: entry.key.to_owned(),
        file: entry.file.to_owned(),
        line: entry.line,
        message,
        fix,
    };
    let mut found: Vec<Finding> = Vec::new();
    for (entry, kept) in entries.iter().zip(duplicates(&entries, cited)) {
        if let Some(kept) = kept.map(|kept| &entries[kept]) {
            let message = messages::same_work(entry.key, kept.key, kept.line, kept.file);
            let fix = TidyFix::Merge(Merge {
                remove: entry.key.to_owned(),
                keep: kept.key.to_owned(),
            });
            found.push(finding(entry, FindingKind::Duplicate, message, Some(fix)));
        }
        let missing = missing(entry);
        if !missing.is_empty() {
            let (kind, missing) = (&entry.kind, either(&missing));
            let message = match field(&entry.fields, "doi") {
                Some(doi) => messages::missing_fields_doi(kind, entry.key, missing, doi.trim()),
                None => messages::missing_fields(kind, entry.key, missing),
            };
            found.push(finding(entry, FindingKind::MissingFields, message, None));
        }
        if !cited(entry) {
            let message = messages::never_cited(entry.key);
            found.push(finding(entry, FindingKind::NeverCited, message, None));
        }
    }
    for (entry, like, to) in unlike_most(&entries) {
        let message = messages::key_unlike_most(entry.key, like);
        let fix = to.map(|to| {
            let from = entry.key.to_owned();
            TidyFix::Rename(KeyRename { from, to })
        });
        found.push(finding(entry, FindingKind::InconsistentKey, message, fix));
    }
    found.sort_by(|a, b| (&a.file, a.line, a.kind).cmp(&(&b.file, b.line, b.kind)));
    found
}

/// For each entry, the one it is a duplicate of: of the entries that are each the same work as every other, the first
/// that is cited is kept, else the first. An entry that is the same work as only some of them isn't one of them: one
/// with no DOI can be the same as two whose DOIs differ. Entries with the same key are left to the check for keys
/// defined twice.
fn duplicates(entries: &[Entry], cited: impl Fn(&Entry) -> bool) -> Vec<Option<usize>> {
    let works: Vec<Work> = entries
        .iter()
        .map(|entry| Work::of(&entry.fields))
        .collect();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut of: Vec<usize> = Vec::with_capacity(entries.len());
    for i in 0..entries.len() {
        let same = |&j: &usize| entries[j].key != entries[i].key && works[j].same(&works[i]);
        let group = groups.iter().position(|group| group.iter().all(same));
        of.push(group.unwrap_or(groups.len()));
        match group {
            Some(group) => groups[group].push(i),
            None => groups.push(vec![i]),
        }
    }
    let kept = |group: &Vec<usize>| {
        let cited = group.iter().find(|&&i| cited(&entries[i]));
        *cited.unwrap_or(&group[0])
    };
    let kept: Vec<usize> = groups.iter().map(kept).collect();
    let kept = |i: usize| Some(kept[of[i]]).filter(|&k| entries[k].key != entries[i].key);
    (0..entries.len()).map(kept).collect()
}

/// The fields BibTeX needs for each type of entry, each with the names that give it, biblatex's among them.
fn needed(kind: &str) -> &'static [&'static str] {
    match kind {
        "article" => &["author", "title", "journal journaltitle", "year date"],
        "book" => &["author editor", "title", "publisher", "year date"],
        "inbook" => &[
            "author editor",
            "title",
            "chapter pages",
            "publisher",
            "year date",
        ],
        "incollection" => &["author", "title", "booktitle", "publisher", "year date"],
        "inproceedings" | "conference" => &["author", "title", "booktitle", "year date"],
        "mastersthesis" | "phdthesis" => &["author", "title", "school institution", "year date"],
        "techreport" => &["author", "title", "institution", "year date"],
        "unpublished" => &["author", "title", "note"],
        "booklet" | "manual" => &["title"],
        _ => &[],
    }
}

fn missing(entry: &Entry) -> Vec<&'static str> {
    let given = |name| field(&entry.fields, name).is_some_and(|value| !value.trim().is_empty());
    let needed = needed(&entry.kind).iter();
    let missing = needed.filter(|names| !names.split(' ').any(given));
    missing
        .map(|names| names.split(' ').next().unwrap())
        .collect()
}

/// `a`, `a or b`, `a, b or c`.
fn either(names: &[&str]) -> String {
    match names {
        [rest @ .., last] if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        names => names.concat(),
    }
}

/// The shapes of key told apart: `smith2020`, `Smith2020`, `smith:2020` and `smith2020title`, each allowing a letter
/// after the year that tells two keys apart.
static SHAPES: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
        r"^[a-z]+\d{4}[a-z]?$",
        r"^[A-Z][a-z]+\d{4}[a-z]?$",
        r"^[a-z]+:\d{4}[a-z]?$",
        r"^[a-z]+\d{4}[a-z]{2,}$",
    ]
    .map(|shape| Regex::new(shape).unwrap())
});

/// The entries whose keys aren't in the shape at least two thirds of five or more keys have, each with a key that is,
/// and a new key in that shape when the entry has an author and a year.
fn unlike_most<'e, 'a>(entries: &'e [Entry<'a>]) -> Vec<(&'e Entry<'a>, &'a str, Option<String>)> {
    let shaped = |shape: &'static Regex| entries.iter().filter(|entry| shape.is_match(entry.key));
    let dominant = SHAPES
        .iter()
        .enumerate()
        .find(|(_, shape)| entries.len() >= 5 && 3 * shaped(shape).count() >= 2 * entries.len());
    let Some((shape, regex)) = dominant else {
        return Vec::new();
    };
    let like = shaped(regex).next().expect("a key in the shape").key;
    let mut taken: HashSet<String> = entries
        .iter()
        .map(|entry| entry.key.to_lowercase())
        .collect();
    let unlike = entries.iter().filter(|entry| !regex.is_match(entry.key));
    let unlike = unlike.map(|entry| {
        let base = in_shape(shape, cite::key_parts(&entry.fields));
        let key = base.map(|base| cite::free(&base, |key| taken.contains(&key.to_lowercase())));
        taken.extend(key.as_ref().map(|key| key.to_lowercase()));
        (entry, like, key)
    });
    unlike.collect()
}

fn in_shape(shape: usize, [surname, year, word]: [Option<String>; 3]) -> Option<String> {
    let (surname, year) = (surname?, year?);
    Some(match shape {
        0 => format!("{surname}{year}"),
        1 => format!("{}{}{year}", surname[..1].to_uppercase(), &surname[1..]),
        2 => format!("{surname}:{year}"),
        _ => format!("{surname}{year}{}", word?),
    })
}

/// The file with the entry `remove`, when it and `keep` are entries of the same work, as a merge needs them to be.
pub fn mergeable(bibs: &[(String, String)], remove: &str, keep: &str) -> Result<String, Message> {
    let entries = entries(bibs);
    let entry = |key| {
        let entry = entries.iter().find(|entry| entry.key == key);
        entry.ok_or_else(|| messages::no_citation(key))
    };
    let (removed, kept) = (entry(remove)?, entry(keep)?);
    if remove == keep || !Work::of(&removed.fields).same(&Work::of(&kept.fields)) {
        return Err(messages::not_same_work(remove, keep));
    }
    Ok(removed.file.to_owned())
}

/// What merging `remove` into `keep` changes in a bibliography: a `crossref` to `remove` names `keep`, and, when the
/// file `holds` it, the entry `remove` is taken out with the blank lines after it.
pub fn merged(text: &str, remove: &str, keep: &str, holds: bool) -> Vec<(Place, String)> {
    let facts = Facts::read(text, FileKind::Bib);
    let crossrefs = facts.uses.iter().filter(|used| used.name == remove);
    let mut edits: Vec<(Place, String)> = crossrefs.map(|used| (used.place, keep.into())).collect();
    let entry = bib::references(text).find(|(entry, _)| &entry[2] == remove);
    if let Some((entry, body)) = entry.filter(|_| holds) {
        let (mut start, end) = (
            entry.get_match().start(),
            entry.get_match().end() + bib::end(body),
        );
        let end = text.len() - text[end..].trim_start().len();
        // The last entry takes the blank lines before it instead, so the file still ends with a line break.
        if end == text.len() {
            let kept = text[..start].trim_end().len();
            let line_end = text[kept..start].find('\n').map_or(0, |at| at + 1);
            start = if kept == 0 { 0 } else { kept + line_end };
        }
        let units = |byte| utf16::len(&text[..byte]);
        let place = Place::of(&Text::new(text), units(start)..units(end));
        edits.push((place, String::new()));
        edits.sort_by_key(|(place, _)| *place);
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tidied(bib: &str, cited: &[&str]) -> Vec<(FindingKind, String, u32, Option<TidyFix>)> {
        let bibs = [("refs.bib".to_owned(), bib.to_owned())];
        let cited = cited.iter().map(|&key| key.to_owned()).collect();
        let found = findings(&bibs, &cited).into_iter();
        found.map(|f| (f.kind, f.key, f.line, f.fix)).collect()
    }

    fn merge(remove: &str, keep: &str) -> Option<TidyFix> {
        let (remove, keep) = (remove.into(), keep.into());
        Some(TidyFix::Merge(Merge { remove, keep }))
    }

    #[test]
    fn the_same_work_by_doi_or_by_title_and_year_is_merged_into_the_first_cited() {
        let bib = "@article{a, title={Notes}, year={1843}, author={Ada Lovelace}, journal={J}}\n\
                   @article{b, title={{N}otes}, year={1843}, author={A. Lovelace}, journal={J}}\n\
                   @misc{c, url={https://doi.org/10.1000/X}}\n\
                   @misc{d, doi={10.1000/x}}\n\
                   @misc{e, title={Notes}, year={1843}, doi={10.1000/other}}\n";
        let duplicates: Vec<_> = (tidied(bib, &["b", "c", "d"]).into_iter())
            .filter(|(kind, ..)| *kind == FindingKind::Duplicate)
            .map(|(_, key, line, fix)| (key, line, fix))
            .collect();
        assert_eq!(
            duplicates,
            [
                ("a".into(), 1, merge("a", "b")),
                ("d".into(), 4, merge("d", "c")),
                ("e".into(), 5, merge("e", "b")),
            ]
        );
        let bibs = [("refs.bib".to_owned(), bib.to_owned())];
        assert_eq!(mergeable(&bibs, "a", "b").as_deref(), Ok("refs.bib"));
        let refused = |remove, keep| mergeable(&bibs, remove, keep).unwrap_err().id;
        assert_eq!(refused("c", "a"), "not_same_work");
        assert_eq!(refused("a", "a"), "not_same_work");
        assert_eq!(refused("gone", "a"), "no_citation");
    }

    #[test]
    fn an_entry_that_is_the_same_work_as_two_that_differ_is_merged_with_the_first_alone() {
        let bib = "@misc{loose, title={Notes}, year={1843}}\n\
                   @misc{first, title={Notes}, year={1843}, doi={10.1000/first}}\n\
                   @misc{second, title={Notes}, year={1843}, doi={10.1000/second}}\n\
                   @misc{third, title={Other}, doi={https://doi.org/10.1000/SECOND}}\n";
        let duplicates: Vec<_> = (tidied(bib, &[]).into_iter())
            .filter(|(kind, ..)| *kind == FindingKind::Duplicate)
            .map(|(_, key, line, fix)| (key, line, fix))
            .collect();
        assert_eq!(
            duplicates,
            [
                ("first".into(), 2, merge("first", "loose")),
                ("third".into(), 4, merge("third", "second")),
            ]
        );
    }

    #[test]
    fn an_entry_lacking_a_field_its_type_needs_is_found_and_biblatex_names_count() {
        let bib = "@article{a, author={X}, title={A}, journaltitle={J}, date={2020-01}}\n\
                   @book{b, editor={X}, title={B}, year={2020}}\n\
                   @phdthesis{c, author={X}, title={}, institution={U}, year={2020}, doi={10.1/c}}\n\
                   @misc{d}\n";
        let found = findings(&[("refs.bib".into(), bib.into())], &["*".into()].into());
        let said: Vec<&str> = found.iter().map(|f| f.message.text.as_str()).collect();
        assert_eq!(
            said,
            [
                "The @book “b” has no publisher.",
                "The @phdthesis “c” has no title. Looking up its DOI, 10.1/c, gives what is missing.",
            ]
        );
    }

    #[test]
    fn keys_unlike_the_shape_most_have_are_given_one_in_it() {
        let bib = "@misc{knuth1984, author={Donald Knuth}, year={1984}}\n\
                   @misc{lamport1994, author={Leslie Lamport}, year={1994}}\n\
                   @misc{lovelace1843, author={Ada Lovelace}, year={1843}}\n\
                   @misc{turing1936a, author={Alan Turing}, year={1936}}\n\
                   @misc{Turing:Computable, author={Turing, Alan}, year={1936}}\n\
                   @misc{anon, title={Anonymous}}\n";
        let keys: Vec<_> = (tidied(bib, &["*"]).into_iter())
            .map(|(kind, key, _, fix)| (kind, key, fix))
            .collect();
        let rename = |from: &str, to: &str| {
            let (from, to) = (from.into(), to.into());
            Some(TidyFix::Rename(KeyRename { from, to }))
        };
        assert_eq!(
            keys,
            [
                (
                    FindingKind::InconsistentKey,
                    "Turing:Computable".into(),
                    rename("Turing:Computable", "turing1936")
                ),
                (FindingKind::InconsistentKey, "anon".into(), None),
            ]
        );
        let mixed = "@misc{knuth1984}\n@misc{lamport1994}\n@misc{Lovelace1843}\n@misc{turing:1936}\n@misc{anon}\n";
        assert!(tidied(mixed, &["*"]).is_empty());
    }

    #[test]
    fn an_entry_no_file_cites_is_found_unless_every_entry_is_cited() {
        let bib =
            "% a comment\n@string{j = {Journal}}\n@misc{a, note={x}}\n\n@misc{b,\n note={y}}\n";
        let never = |cited| {
            tidied(bib, cited)
                .into_iter()
                .map(|(_, key, line, _)| (key, line))
        };
        assert_eq!(never(&["a"]).collect::<Vec<_>>(), [("b".into(), 5)]);
        assert_eq!(never(&["*"]).count(), 0);
    }

    #[test]
    fn a_merge_takes_the_entry_out_and_points_its_crossrefs_at_the_kept_one() {
        let bib =
            "@book{a, title={T}}\n\n@book{b, title={T}}\n\n@inbook{c, crossref={b}, title={C}}\n";
        let edits = merged(bib, "b", "a", true);
        let edits: Vec<_> = edits
            .iter()
            .map(|(place, to)| (place.line, place.column, place.length, to.as_str()))
            .collect();
        assert_eq!(edits, [(3, 0, 21, ""), (5, 21, 1, "a")]);
        assert_eq!(merged(bib, "b", "a", false).len(), 1);
        assert_eq!(
            merged(bib, "c", "a", true)[0].0,
            Place::of(&Text::new(bib), 41..78)
        );
        assert_eq!(
            merged("@book{a, title={T}}\n", "a", "b", true)[0].0.length,
            20
        );
    }
}
