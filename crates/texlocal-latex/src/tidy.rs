//! A bibliography tidied: entries that are the same work, fields BibTeX needs that an entry lacks, keys written unlike
//! most, and entries never cited. Each finding comes with the change that fixes it, when there is one, and nothing is
//! changed until that change is asked for.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::bib::{self, field};
use crate::cite::{self, Work};
use crate::facts::Place;
use crate::message::Message;
use crate::syntax::Text;
use crate::{messages, utf16};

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
    repeated: bool,
    fields: Vec<(String, String)>,
}

fn entries(bibs: &[(String, String)]) -> Vec<Entry<'_>> {
    let mut entries: Vec<Entry<'_>> = Vec::new();
    let mut seen = HashMap::new();
    for (file, text) in bibs {
        let (mut line, mut counted) = (1, 0);
        for (key, record) in bib::references(text) {
            line += text[counted..key.start()].matches('\n').count() as u32;
            counted = key.start();
            let key = key.as_str();
            let previous = seen.insert(key.to_ascii_lowercase(), entries.len());
            if let Some(index) = previous {
                entries[index].repeated = true;
            }
            entries.push(Entry {
                file,
                line,
                kind: record.kind.to_ascii_lowercase(),
                key,
                repeated: previous.is_some(),
                fields: record.fields(),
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
    let parents = |entry| ["crossref", "xdata"].map(|name| field(entry, name).unwrap_or_default());
    let parents: HashSet<&str> = (entries.iter())
        .flat_map(|entry| parents(&entry.fields))
        .flat_map(|keys| keys.split(',').map(str::trim))
        .collect();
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
        if !cited(entry) && !parents.contains(entry.key) {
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
    for (i, entry) in entries.iter().enumerate() {
        if entry.repeated {
            continue;
        }
        let same = |&j: &usize| works[j].same(&works[i]);
        match groups.iter_mut().find(|group| group.iter().all(same)) {
            Some(group) => group.push(i),
            None => groups.push(vec![i]),
        }
    }
    let mut targets = vec![None; entries.len()];
    for group in groups {
        let keep = *group
            .iter()
            .find(|&&i| cited(&entries[i]))
            .unwrap_or(&group[0]);
        for i in group {
            if i != keep && !points_to(&entries[keep], entries[i].key) {
                targets[i] = Some(keep);
            }
        }
    }
    targets
}

fn points_to(entry: &Entry<'_>, key: &str) -> bool {
    field(&entry.fields, "crossref").map(str::trim) == Some(key)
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
    // BibTeX and biblatex fill what an entry lacks from the one its `crossref` or `xdata` names.
    if given("crossref") || given("xdata") {
        return Vec::new();
    }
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
    let unlike = entries
        .iter()
        .filter(|entry| !entry.repeated && !regex.is_match(entry.key));
    let unlike = unlike.filter_map(|entry| {
        let base = in_shape(shape, cite::key_parts(&entry.fields));
        // A key that is what the shape makes of its entry is in it, whatever the letters of its word: `bragg1913x`.
        if base
            .as_ref()
            .is_some_and(|base| base.eq_ignore_ascii_case(entry.key))
        {
            return None;
        }
        let key = base.map(|base| cite::free(&base, |key| taken.contains(&key.to_lowercase())));
        let key = key.filter(|key| regex.is_match(key));
        taken.extend(key.as_ref().map(|key| key.to_lowercase()));
        Some((entry, like, key))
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
        let entry = entries
            .iter()
            .find(|entry| entry.key == key)
            .ok_or_else(|| messages::no_citation(key))?;
        if entry.repeated {
            return Err(messages::citation_defined_twice(
                key, entry.line, entry.file,
            ));
        }
        Ok(entry)
    };
    let (removed, kept) = (entry(remove)?, entry(keep)?);
    if remove == keep
        || points_to(kept, remove)
        || !Work::of(&removed.fields).same(&Work::of(&kept.fields))
    {
        return Err(messages::not_same_work(remove, keep));
    }
    Ok(removed.file.to_owned())
}

/// What merging `remove` into `keep` changes in a bibliography: a `crossref` to `remove` names `keep`, and, when the
/// file `holds` it, the entry `remove` is taken out with the blank lines after it.
pub fn merged(text: &str, remove: &str, keep: &str, holds: bool) -> Vec<(Place, String)> {
    let source = Text::new(text);
    let mut edits = Vec::new();
    let mut removed = false;
    let (mut byte, mut unit) = (0, 0);
    let mut units = |to| {
        unit += utf16::len(&text[byte..to]);
        byte = to;
        unit
    };
    for (key, record) in bib::references(text) {
        let (range, replacement) = if holds && key.as_str() == remove {
            if removed {
                return Vec::new();
            }
            removed = true;
            let mut start = record.span.start;
            let mut end = text.len() - text[record.span.end..].trim_start().len();
            // The last entry takes the blank lines before it, leaving a final line break.
            if end == text.len() {
                let kept = text[..start].trim_end().len();
                let line_end = text[kept..start].find('\n').map_or(0, |at| at + 1);
                start = if kept == 0 { 0 } else { kept + line_end };
            } else if let Some(newline) = text[record.span.end..end].rfind('\n') {
                // Remove this entry's indentation and keep the next line's.
                let line = text[..start].rfind('\n').map_or(0, |at| at + 1);
                if text[line..start].trim().is_empty() {
                    start = line;
                }
                end = record.span.end + newline + 1;
            }
            (start..end, String::new())
        } else if let Some(at) = record.crossref().filter(|at| &text[at.clone()] == remove) {
            (at, keep.to_owned())
        } else {
            continue;
        };
        let place = Place::of(&source, units(range.start)..units(range.end));
        edits.push((place, replacement));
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
        let mixed = "@misc{knuth1984,}\n@misc{lamport1994,}\n@misc{Lovelace1843,}\n@misc{turing:1936,}\n@misc{anon,}\n";
        assert_eq!(entries(&[(String::new(), mixed.to_owned())]).len(), 5);
        assert_eq!(tidied(mixed, &["*"]), []);
        // A key as the shape makes it from a title's first word, whatever that word's letters.
        let made = "@misc{knuth1984texbook, author={Donald Knuth}, year={1984}, title={The TeXbook}}\n\
                    @misc{lamport1994latex, author={Leslie Lamport}, year={1994}, title={LaTeX}}\n\
                    @misc{lovelace1843notes, author={Ada Lovelace}, year={1843}, title={Notes}}\n\
                    @misc{turing1936computable, author={Alan Turing}, year={1936}, title={On Computable Numbers}}\n\
                    @misc{bragg1913x, author={W. H. Bragg}, year={1913}, title={X-ray reflection}}\n";
        assert_eq!(tidied(made, &["*"]), []);
    }

    #[test]
    fn an_entry_with_a_crossref_takes_the_fields_it_lacks_from_its_parent() {
        let bib = "@inproceedings{paper, author={X}, title={T}, crossref={proc}}\n\
                   @proceedings{proc, title={Proc}, year={2020}}\n";
        assert_eq!(tidied(bib, &["*"]), []);
    }

    #[test]
    fn an_entry_that_others_take_fields_from_isnt_one_never_cited() {
        let bib = "@inbook{a, crossref = {book}}\n@misc{b, xdata={one, two}}\n@book{book, title={T}}\n\
                   @xdata{one,}\n@xdata{two,}\n@xdata{three,}";
        let found = tidied(bib, &["a", "b"]).into_iter();
        let never = found.filter(|(kind, ..)| *kind == FindingKind::NeverCited);
        assert_eq!(never.map(|(_, key, ..)| key).collect::<Vec<_>>(), ["three"]);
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

    #[test]
    fn an_ambiguous_key_is_never_a_merge_target_or_source() {
        let bib = "@book{one, title={A}}\n@book{two, title={A}}\n@book{one, title={B}}";
        assert!(tidied(bib, &["*"]).iter().all(|f| f.3.is_none()));
        assert!(
            tidied(&bib.replace("one, title={B}", "ONE, title={B}"), &["*"])
                .iter()
                .all(|f| f.3.is_none())
        );
        assert!(merged("@book{one,}\n\n@book{one,}", "one", "two", true).is_empty());
        let bibs = [("refs.bib".into(), bib.into())];
        for (remove, keep) in [("one", "two"), ("two", "one")] {
            assert_eq!(
                mergeable(&bibs, remove, keep).unwrap_err().id,
                "citation_defined_twice"
            );
        }
    }

    #[test]
    fn a_deleted_entry_cannot_also_receive_a_crossref_edit() {
        let bib = "@book{a, title={A}}\n@book{b, title={A}, crossref={b}}";
        let edits = merged(bib, "b", "a", true);
        assert_eq!(edits.len(), 1);
        assert!(edits[0].1.is_empty());
    }

    #[test]
    fn merging_preserves_the_next_entrys_indentation_and_utf16_offsets() {
        let removed = "  @book{b, title={😀}}\n\n";
        let bib = format!("{removed}    @inbook{{c, crossref={{b}}}}");
        let edits = merged(&bib, "b", "a", true);
        assert_eq!(
            edits[0].0,
            Place::of(&Text::new(&bib), 0..utf16::len(removed))
        );
        assert_eq!((edits[1].0.line, edits[1].0.column), (3, 25));
    }

    #[test]
    fn a_merge_cannot_delete_an_unfinished_entry_or_make_the_kept_one_its_own_parent() {
        let incomplete = "@book{a, title={A}}\n@book{b, title={A}\n@string{j={Journal}}";
        assert!(merged(incomplete, "b", "a", true).is_empty());
        let child = "@book{a, title={A}, crossref={b}}\n@book{b, title={A}}";
        let bibs = [("refs.bib".into(), child.into())];
        assert!(mergeable(&bibs, "b", "a").is_err());
    }
}
