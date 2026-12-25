//! Tagged PDF. LaTeX tags a PDF itself once `\DocumentMetadata` asks for it above `\documentclass`. What is here
//! writes and removes that request in a main file's text, and lists what in a project tagging doesn't cover:
//! packages the LaTeX Project's tagging-status list says don't work with it, and graphics with no alternative text.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::Serialize;

use crate::facts::Place;
use crate::message::Message;
use crate::messages;
use crate::project::{self, Scan};
use crate::syntax::scan::{self, Scanner, Visit};
use crate::syntax::{Text, is};

/// The LaTeX release whose `\DocumentMetadata` first takes the `tagging` key, as LaTeX News 41 says. The usage
/// guidelines at https://latex3.github.io/tagging-project/documentation/usage-instructions, read on 2026-12-10, give
/// `tagging=on` as the key that enables tagging; a LaTeX before this release stops at it as an unknown key.
pub const NEEDS_LATEX: &str = "2025-06-01";

const KEY: &str = "tagging";

/// The line the switch writes. The guidelines' example also sets `lang` and `pdfstandard`, which say what the
/// document is and which standard it claims to meet, so they are left for its author to add.
const LINE: &str = "\\DocumentMetadata{tagging=on}\n";

/// The keys that turned tagging on before `tagging` did, and the one that sets it up and turns it on with that.
const OWN_KEYS: [&str; 2] = ["testphase", "tagging-setup"];

/// When the list in `tagging_status.txt` was read.
pub const LIST_READ: &str = "2026-12-10";

/// The last name the kept copy reaches, of a list read in name order: a package named after it isn't checked. None
/// once the copy holds the whole list.
pub const LIST_THROUGH: Option<&str> = Some("esint");

static UNSUPPORTED: LazyLock<HashMap<&str, TaggingSupport>> = LazyLock::new(|| {
    let lines = include_str!("tagging_status.txt").lines();
    let listed = lines.filter_map(|line| match line.split_once(' ')? {
        ("currently-incompatible", name) => Some((name, TaggingSupport::CurrentlyIncompatible)),
        ("no-support", name) => Some((name, TaggingSupport::NoSupport)),
        _ => None,
    });
    listed.collect()
});

/// Whether a LaTeX release, by the date its log gives, is before the one that takes `tagging=on`.
pub fn too_old(release: &str) -> bool {
    release < NEEDS_LATEX
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Tagging {
    Off,
    On,
    // The main file's own `testphase` or `tagging-setup` keys decide, which the switch leaves as they are.
    OwnKeys,
}

// What the tagging-status list says of a package: that it doesn't work with tagging yet and is expected to be
// updated, or that it isn't expected to be supported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TaggingSupport {
    CurrentlyIncompatible,
    NoSupport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GraphicKind {
    // `\includegraphics`.
    Image,
    // `\tikz` or a `tikzpicture`.
    Tikz,
    // A `picture` environment.
    Picture,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct UnsupportedPackage {
    pub name: String,
    pub status: TaggingSupport,
    pub file: String,
    pub line: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct UndescribedGraphic {
    pub kind: GraphicKind,
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Untagged {
    pub packages: Vec<UnsupportedPackage>,
    pub figures: Vec<UndescribedGraphic>,
}

/// What the document the main file makes has that tagging doesn't cover: each package it loads that the kept list
/// names, where it is first loaded, and each graphic with no alternative text.
pub fn untagged(scan: &Scan, main: &str) -> Untagged {
    let (mut found, mut seen) = (Untagged::default(), HashSet::new());
    for (file, facts) in project::reached(scan, main) {
        for (name, &line) in facts.packages.iter().zip(&facts.package_lines) {
            if let Some(&status) = UNSUPPORTED.get(name.as_str())
                && seen.insert(name)
            {
                found.packages.push(UnsupportedPackage {
                    name: name.clone(),
                    status,
                    file: file.to_owned(),
                    line,
                });
            }
        }
        let read = (facts.undescribed.iter())
            .filter(|(_, place)| facts.end.is_none_or(|end| *place < end));
        found
            .figures
            .extend(read.map(|&(kind, place)| UndescribedGraphic {
                kind,
                file: file.to_owned(),
                line: place.line,
            }));
    }
    found
}

/// The kind of graphic a command draws, if its options neither describe it nor mark it as decoration.
pub(crate) fn undescribed(units: &[u16], command: &str, name_end: usize) -> Option<GraphicKind> {
    let (graphic, options) = match command {
        "includegraphics" => (GraphicKind::Image, name_end),
        "tikz" => (GraphicKind::Tikz, name_end),
        "begin" => {
            let (environment, after) = scan::environment_name(units, name_end)?;
            match String::from_utf16_lossy(environment).trim() {
                "tikzpicture" => (GraphicKind::Tikz, after),
                "picture" => (GraphicKind::Picture, after),
                _ => return None,
            }
        }
        _ => return None,
    };
    let mut described = false;
    scan::arguments(units, options, |piece, braced| {
        if braced {
            return;
        }
        // Each of these keys selects the graphic's mode in latex-lab, so the last one wins.
        for key in entries(units, piece) {
            match key.name.as_str() {
                "alt" | "actualtext" => described = !key.value(units).is_empty(),
                "artifact" => described = true,
                "tag" if key.value(units) == "artifact" => described = true,
                _ => {}
            }
        }
    });
    (!described).then_some(graphic)
}

pub(crate) struct Entry {
    pub(crate) name: String,
    /// From the key's first character to its value's last.
    core: Range<usize>,
    pub(crate) value: Option<Range<usize>>,
    comma: Option<usize>,
}

impl Entry {
    fn value(&self, units: &[u16]) -> String {
        let value = self
            .value
            .clone()
            .map(|at| String::from_utf16_lossy(&units[at]));
        let value = value.as_deref().unwrap_or_default().trim();
        let bare = value.strip_prefix('{').and_then(|v| v.strip_suffix('}'));
        bare.unwrap_or(value).trim().to_owned()
    }
}

#[derive(Default)]
struct Reading {
    first: Option<usize>,
    last: usize,
    equals: Option<usize>,
    value: Option<usize>,
}

impl Reading {
    fn mark(&mut self, at: usize, len: usize) {
        self.first.get_or_insert(at);
        if self.equals.is_some() {
            self.value.get_or_insert(at);
        }
        self.last = at + len;
    }

    fn take(&mut self, units: &[u16], comma: Option<usize>) -> Option<Entry> {
        let read = std::mem::take(self);
        let first = read.first?;
        let name = &units[first..read.equals.unwrap_or(read.last)];
        Some(Entry {
            name: String::from_utf16_lossy(name).trim().to_owned(),
            core: first..read.last,
            value: read.value.map(|value| value..read.last),
            comma,
        })
    }
}

fn character(units: &[u16], at: usize) -> char {
    char::from_u32(units[at].into()).unwrap_or_default()
}

fn line_end(units: &[u16], from: usize, end: usize) -> usize {
    (from..end).find(|&i| is(units[i], '\n')).unwrap_or(end)
}

/// The keys of a `key=value` list, split at the commas outside braces, without its comments.
pub(crate) fn entries(units: &[u16], list: Range<usize>) -> Vec<Entry> {
    let (mut entries, mut reading) = (Vec::new(), Reading::default());
    let (mut depth, mut i) = (0_usize, list.start);
    while i < list.end {
        match character(units, i) {
            '%' => {
                i = line_end(units, i, list.end);
                continue;
            }
            '\\' => {
                let length = (list.end - i).min(2);
                reading.mark(i, length);
                i += length;
                continue;
            }
            '{' => {
                depth += 1;
                reading.mark(i, 1);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                reading.mark(i, 1);
            }
            ',' if depth == 0 => entries.extend(reading.take(units, Some(i))),
            '=' if depth == 0 && reading.equals.is_none() => {
                reading.first.get_or_insert(i);
                (reading.equals, reading.last) = (Some(i), i + 1);
            }
            c if c.is_whitespace() => {}
            _ => reading.mark(i, 1),
        }
        i += 1;
    }
    entries.extend(reading.take(units, None));
    entries
}

#[derive(Default)]
struct Preamble {
    metadata: Option<(usize, usize)>,
    class: Option<usize>,
}

impl Visit for Preamble {
    fn command(&mut self, name: &str, start: usize, name_end: usize) {
        if self.class.is_some() {
            return;
        }
        match name {
            "DocumentMetadata" if self.metadata.is_none() => {
                self.metadata = Some((start, name_end));
            }
            "documentclass" => self.class = Some(start),
            _ => {}
        }
    }
}

struct Metadata {
    command: Range<usize>,
    keys: Range<usize>,
    entries: Vec<Entry>,
}

impl Metadata {
    fn tagging(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries.iter().filter(|entry| entry.name == KEY)
    }

    fn state(&self, units: &[u16]) -> Tagging {
        let own = |entry: &Entry| OWN_KEYS.contains(&&*entry.name);
        match self.tagging().next_back() {
            Some(tagging) if tagging.value(units) == "off" => Tagging::Off,
            Some(_) => Tagging::On,
            None if self.entries.iter().any(own) => Tagging::OwnKeys,
            None => Tagging::Off,
        }
    }
}

/// The `\DocumentMetadata` above `\documentclass`, and where `\documentclass` is.
fn preamble(text: &Text) -> Result<(Option<Metadata>, Option<usize>), Message> {
    let units = &text.units;
    let mut preamble = Preamble::default();
    Scanner::whole(units, &mut preamble);
    let metadata = preamble.metadata.map(|(start, name_end)| {
        let (_, keys) = scan::braced(units, name_end)
            .0
            .filter(|(_, keys)| {
                units[name_end..keys.start - 1]
                    .iter()
                    .all(|&u| scan::tex_space(u) || is(u, '\n'))
            })
            .ok_or_else(messages::metadata_unread)?;
        Ok(Metadata {
            command: start..keys.end + 1,
            entries: entries(units, keys.clone()),
            keys,
        })
    });
    Ok((metadata.transpose()?, preamble.class))
}

/// Whether a main file's `\DocumentMetadata` turns tagging on.
pub fn state(text: &str) -> Tagging {
    let text = Text::new(text);
    match preamble(&text) {
        Ok((Some(metadata), _)) => metadata.state(&text.units),
        _ => Tagging::Off,
    }
}

/// The edits to a main file that turn tagging on or off: none when it is that way already.
///
/// On writes `\DocumentMetadata{tagging=on}` on a line above `\documentclass`, or adds the key to the
/// `\DocumentMetadata` the file has, since LaTeX takes only one. Off takes the key out again, and the whole line
/// when the key was all it held.
pub fn switch(text: &str, on: bool) -> Result<Vec<(Place, String)>, Message> {
    let text = Text::new(text);
    let units = &text.units;
    let (metadata, class) = preamble(&text)?;
    let state = (metadata.as_ref()).map_or(Tagging::Off, |metadata| metadata.state(units));
    let edit = |at: Range<usize>, to: &str| (Place::of(&text, at), to.to_owned());
    match (on, state, metadata) {
        (_, Tagging::OwnKeys, _) => Err(messages::tagging_by_own_keys()),
        (true, Tagging::On, _) | (false, Tagging::Off, _) => Ok(Vec::new()),
        (true, _, None) => {
            let class = class.ok_or_else(messages::no_documentclass)?;
            let start = text.around(class).start;
            Ok(vec![edit(start..start, LINE)])
        }
        (true, _, Some(metadata)) => {
            let off = metadata.tagging().next_back();
            Ok(vec![match off.and_then(|off| off.value.clone()) {
                Some(value) => edit(value, "on"),
                None => {
                    let at = metadata.keys.start;
                    edit(at..at, &added(&text, &metadata))
                }
            }])
        }
        (false, _, None) => Ok(Vec::new()),
        (false, _, Some(metadata)) => {
            let removed = removed(&text, &metadata).into_iter();
            Ok(removed.map(|at| edit(at, "")).collect())
        }
    }
}

/// The key as it goes in first among a `\DocumentMetadata`'s keys: on a line of its own, indented as they are, when
/// they each have their own line.
fn added(text: &Text, metadata: &Metadata) -> String {
    let (units, keys) = (&text.units, &metadata.keys);
    let Some(first) = metadata.entries.first() else {
        return "tagging=on".to_owned();
    };
    let line = text.around(first.core.start);
    let own_lines =
        line.start > keys.start && scan::blank_line(&units[line.start..first.core.start]);
    if own_lines && scan::blank_line(&units[keys.start..text.around(keys.start).end]) {
        let indent = String::from_utf16_lossy(&units[line.start..first.core.start]);
        format!("\n{indent}tagging=on,")
    } else {
        "tagging=on, ".to_owned()
    }
}

/// What turning tagging off takes out: the line itself when the key is all it holds, as the switch wrote it, or else
/// each `tagging` key with its comma, and its line when it has one to itself.
fn removed(text: &Text, metadata: &Metadata) -> Vec<Range<usize>> {
    let units = &text.units;
    let alone = |at: &Range<usize>| {
        let (first, last) = (text.around(at.start), text.around(at.end));
        let alone = scan::blank_line(&units[first.start..at.start])
            && scan::blank_line(&units[at.end..last.end]);
        alone.then_some(first.start..last.next)
    };
    if metadata.entries.iter().all(|key| key.name == KEY)
        && !units[metadata.command.clone()].contains(&u16::from(b'%'))
        && let Some(line) = alone(&metadata.command)
    {
        return vec![line];
    }
    let mut cuts: Vec<Range<usize>> = Vec::new();
    for entry in metadata.tagging() {
        let mut cut = entry.core.clone();
        if let Some(comma) = entry.comma {
            if units[cut.end..comma].contains(&u16::from(b'%')) {
                cuts.push(cut);
                cut = comma..comma;
            }
            cut.end = comma + 1;
        }
        if let Some(line) = alone(&cut) {
            cuts.push(line);
            continue;
        }
        // Adjacent keys share a comma. Treat the run as one deletion before taking a
        // preceding comma, and never cross a line or a comment to reach it.
        if let Some(last) =
            cuts.pop_if(|last| last.end == cut.start && !is(units[last.end - 1], '\n'))
        {
            cut.start = last.start;
        }
        if entry.comma.is_some() {
            cut.end += units[cut.end..]
                .iter()
                .take_while(|&&u| scan::tex_space(u))
                .count();
        } else if let Some(at) = units[..cut.start]
            .iter()
            .rposition(|&u| !scan::tex_space(u))
            && is(units[at], ',')
        {
            cut.start = at;
        }
        cuts.push(cut);
    }
    cuts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn switched(text: &str, on: bool) -> String {
        let lines = Text::new(text).lines;
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let mut limit = units.len();
        for (place, to) in switch(text, on).unwrap().into_iter().rev() {
            let start = (lines[place.line as usize - 1] + place.column) as usize;
            assert!(start + place.length as usize <= limit, "overlapping edits");
            limit = start;
            units.splice(start..start + place.length as usize, to.encode_utf16());
        }
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn off_removes_repeated_keys_without_ever_taking_the_same_comma_twice() {
        let tagged =
            "\\DocumentMetadata{lang=en, tagging=off, tagging=on}\n\\documentclass{article}\n";
        assert_eq!(state(tagged), Tagging::On);
        assert_eq!(
            switched(tagged, false),
            "\\DocumentMetadata{lang=en}\n\\documentclass{article}\n"
        );
    }

    #[test]
    fn off_leaves_comments_beside_the_key_in_place() {
        let tagged = "\\DocumentMetadata{lang=en, % English\n  tagging=on}\n";
        assert_eq!(
            switched(tagged, false),
            "\\DocumentMetadata{lang=en, % English\n  }\n"
        );
        let tagged = "\\DocumentMetadata{tagging=on% keep\n, lang=en}\n";
        assert_eq!(
            switched(tagged, false),
            "\\DocumentMetadata{% keep\nlang=en}\n"
        );
    }

    #[test]
    fn empty_descriptions_still_need_alternative_text() {
        for (options, missing) in [
            ("alt={}", true),
            ("alt={A cat}, alt={ }", true),
            ("tag=artifact, alt={}", true),
            ("alt={}, artifact", false),
            ("actualtext=", true),
            ("alt={A cat, asleep}", false),
            ("tag=artifact", false),
        ] {
            let text = Text::new(&format!("[{options}]{{cat}}"));
            assert_eq!(
                undescribed(&text.units, "includegraphics", 0).is_some(),
                missing,
                "{options}"
            );
        }
    }

    #[test]
    fn on_writes_the_line_above_documentclass_and_off_takes_it_out_again() {
        let plain = "% !TeX program = lualatex\n\\documentclass{article}\n\\begin{document}\nText.\n\\end{document}\n";
        let tagged = switched(plain, true);
        assert_eq!(
            tagged,
            "% !TeX program = lualatex\n\\DocumentMetadata{tagging=on}\n\\documentclass{article}\n\\begin{document}\nText.\n\\end{document}\n"
        );
        assert_eq!(state(&tagged), Tagging::On);
        assert_eq!(switched(&tagged, true), tagged);
        assert_eq!(switched(&tagged, false), plain);
        assert_eq!(state(plain), Tagging::Off);
        assert_eq!(switched(plain, false), plain);
    }

    #[test]
    fn on_adds_the_key_to_the_metadata_a_file_has_and_off_leaves_the_rest() {
        let own = "\\DocumentMetadata{lang=de, pdfstandard=ua-2}\n\\documentclass{article}\n";
        let tagged = switched(own, true);
        assert_eq!(
            tagged,
            "\\DocumentMetadata{tagging=on, lang=de, pdfstandard=ua-2}\n\\documentclass{article}\n"
        );
        assert_eq!(switched(&tagged, false), own);
        let last = "\\DocumentMetadata{lang=de, tagging=on}\n\\documentclass{article}\n";
        assert_eq!(
            switched(last, false),
            "\\DocumentMetadata{lang=de}\n\\documentclass{article}\n"
        );
        let empty = "\\DocumentMetadata{}\\documentclass{article}\n";
        let tagged = switched(empty, true);
        assert_eq!(
            tagged,
            "\\DocumentMetadata{tagging=on}\\documentclass{article}\n"
        );
        assert_eq!(switched(&tagged, false), empty);
    }

    #[test]
    fn keys_on_their_own_lines_get_the_key_on_a_line_of_its_own() {
        let own = "\\DocumentMetadata{\n  lang        = de,\n  pdfstandard = a-4f, %or a-4\n}\n\\documentclass{article}\n";
        let tagged = switched(own, true);
        assert_eq!(
            tagged,
            "\\DocumentMetadata{\n  tagging=on,\n  lang        = de,\n  pdfstandard = a-4f, %or a-4\n}\n\\documentclass{article}\n"
        );
        assert_eq!(switched(&tagged, false), own);
        let theirs = "\\DocumentMetadata{\n  lang = de, % German\n  tagging = on\n}\n\\documentclass{article}\n";
        assert_eq!(
            switched(theirs, false),
            "\\DocumentMetadata{\n  lang = de, % German\n}\n\\documentclass{article}\n"
        );
    }

    #[test]
    fn a_tagging_key_set_to_off_is_set_to_on_and_counts_as_off() {
        let off = "\\DocumentMetadata{lang=en, tagging = off}\n\\documentclass{article}\n";
        assert_eq!(state(off), Tagging::Off);
        assert_eq!(switched(off, false), off);
        let on = switched(off, true);
        assert_eq!(
            on,
            "\\DocumentMetadata{lang=en, tagging = on}\n\\documentclass{article}\n"
        );
        assert_eq!(
            state("\\DocumentMetadata{tagging=draft}\n\\documentclass{article}"),
            Tagging::On
        );
    }

    #[test]
    fn metadata_in_a_comment_or_below_documentclass_doesnt_count() {
        let commented = "% \\DocumentMetadata{tagging=on}\n\\documentclass{article}\n";
        assert_eq!(state(commented), Tagging::Off);
        assert_eq!(
            switched(commented, true),
            "% \\DocumentMetadata{tagging=on}\n\\DocumentMetadata{tagging=on}\n\\documentclass{article}\n"
        );
        let below = "\\documentclass{article}\n\\DocumentMetadata{tagging=on}\n";
        assert_eq!(state(below), Tagging::Off);
    }

    #[test]
    fn a_file_that_sets_tagging_with_its_own_keys_is_left_as_it_is() {
        for keys in [
            "testphase=phase-III",
            "lang=en, tagging-setup={math/setup=mathml-SE}",
        ] {
            let own = format!("\\DocumentMetadata{{{keys}}}\n\\documentclass{{article}}\n");
            assert_eq!(state(&own), Tagging::OwnKeys);
            for on in [true, false] {
                assert_eq!(switch(&own, on).unwrap_err().id, "tagging_by_own_keys");
            }
        }
    }

    #[test]
    fn a_file_without_documentclass_or_with_unclosed_metadata_is_refused() {
        let refused = |text: &str| switch(text, true).unwrap_err().id;
        assert_eq!(
            refused("\\input{preamble}\n\\begin{document}\n"),
            "no_documentclass"
        );
        assert_eq!(
            refused("\\DocumentMetadata{lang=en\n\\documentclass{article}\n"),
            "metadata_unread"
        );
        assert_eq!(
            refused("\\DocumentMetadata[options]{lang=en}\n\\documentclass{article}\n"),
            "metadata_unread"
        );
        assert!(switch("\\input{preamble}\n", false).unwrap().is_empty());
    }

    #[test]
    fn a_release_before_the_tagging_key_is_too_old() {
        assert!(too_old("2023-11-01"));
        assert!(too_old("2025-05-31"));
        assert!(!too_old("2025-06-01"));
        assert!(!too_old("2026-06-01"));
    }

    #[test]
    fn the_kept_list_reads_as_packages_with_one_of_its_two_statuses() {
        assert_eq!(UNSUPPORTED.get("bidi"), Some(&TaggingSupport::NoSupport));
        assert_eq!(
            UNSUPPORTED.get("caption"),
            Some(&TaggingSupport::CurrentlyIncompatible)
        );
        assert_eq!(UNSUPPORTED.get("amsmath"), None);
        let listed = include_str!("tagging_status.txt").lines();
        let listed = listed.filter(|line| !line.starts_with('#') && !line.is_empty());
        assert_eq!(listed.count(), UNSUPPORTED.len());
    }
}
