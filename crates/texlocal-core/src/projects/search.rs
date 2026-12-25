use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::facts::Place;
use texlocal_latex::{FileKind, file_kind, utf16};

use super::files::{Planned, write_all};
use super::history::MAX_KEPT;
use super::read_capped;
use super::tree::{Entry, shown_files};
use crate::error::CoreError;
use crate::messages;
use crate::paths::Project;
use crate::{file_text, lf, newline};

const SEARCH_FILE_MAX: u64 = 8 << 20;

#[derive(Debug, Serialize, JsonSchema)]
pub struct SearchHit {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub length: u32,
    pub before: String,
    #[serde(rename = "match")]
    pub matched: String,
    pub after: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SearchGroup {
    pub file: String,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Written {
    pub file: String,
    pub count: usize,
}

impl Written {
    /// A file written whole.
    pub(crate) fn whole(file: String) -> Self {
        Self { file, count: 0 }
    }
}

fn cap(rel: &str) -> u64 {
    match file_kind(rel) {
        FileKind::Tex | FileKind::Bib => u64::MAX,
        _ => SEARCH_FILE_MAX,
    }
}

pub fn search_project(
    project: &Project,
    open: &HashMap<String, String>,
    chosen: &dyn Fn(&str) -> bool,
    found: &dyn Fn(&str, &str) -> Vec<Place>,
    limit: usize,
) -> Result<Vec<SearchGroup>, CoreError> {
    let mut groups = Vec::new();
    let mut count = 0;
    for entry in shown_files(project) {
        let Entry { path, rel, .. } = entry?;
        if !chosen(&rel) {
            continue;
        }
        let text = match open.get(&rel) {
            Some(text) => Cow::Borrowed(text.as_str()),
            None => match read_capped(&path, cap(&rel))? {
                Some(bytes) => Cow::Owned(file_text(bytes)),
                None => continue,
            },
        };
        let places = found(&rel, &text);
        let mut hits = Vec::new();
        let mut lines = text.split('\n');
        let mut last = 0;
        for place in places {
            if count >= limit {
                break;
            }
            if place.line == last {
                continue;
            }
            let line = lines
                .nth((place.line - last - 1) as usize)
                .expect("matches follow the lines of the file");
            last = place.line;
            let byte = |units: u32| utf16::byte_offset(line, units as usize).unwrap_or(line.len());
            let (start, end) = (byte(place.column), byte(place.column + place.length));
            let from = line[..start]
                .char_indices()
                .rev()
                .nth(23)
                .map_or(0, |(at, _)| at);
            let to = line[end..]
                .char_indices()
                .nth(60)
                .map_or(line.len(), |(at, _)| end + at);
            let ellipsis = if from > 0 { "…" } else { "" };
            count += 1;
            hits.push(SearchHit {
                file: rel.clone(),
                line: place.line,
                column: place.column,
                length: place.length,
                before: format!("{ellipsis}{}", &line[from..start])
                    .trim_start()
                    .to_owned(),
                matched: line[start..end].to_owned(),
                after: line[end..to].trim_end().to_owned(),
            });
        }
        if !hits.is_empty() {
            groups.push(SearchGroup { file: rel, hits });
        }
        if count >= limit {
            break;
        }
    }
    groups.sort_by(|a, b| a.file.cmp(&b.file));
    Ok(groups)
}

/// The text put in place of each place in a file, in order.
pub(crate) type Replacements = Vec<(Place, String)>;

pub(crate) fn replace_in_files(
    project: &Project,
    open: Option<&str>,
    chosen: &dyn Fn(&str) -> bool,
    found: &dyn Fn(&str, &str) -> Replacements,
) -> Result<Vec<Written>, CoreError> {
    let replace = |abs: &Path, rel: &str| -> Result<Option<(String, usize, String)>, CoreError> {
        let Some(bytes) = read_capped(abs, cap(rel))? else {
            return Ok(None);
        };
        let (file, utf8) = match String::from_utf8(bytes) {
            Ok(file) => (file, true),
            Err(err) => (String::from_utf8_lossy(err.as_bytes()).into_owned(), false),
        };
        let places = if file.contains('\r') {
            found(rel, &lf(file.clone()))
        } else {
            found(rel, &file)
        };
        if places.is_empty() {
            return Ok(None);
        }
        if !utf8 {
            return Err(CoreError::bad_request(messages::not_utf8_file(rel)));
        }
        let now = replaced(&file, &places);
        if file.len().max(now.len()) as u64 > MAX_KEPT {
            return Err(CoreError::bad_request(messages::too_large_to_keep(rel)));
        }
        Ok(Some((now, places.len(), file)))
    };
    // A file reached by two paths is replaced once, and the open document's not at all: the editor takes its edits.
    let real = |abs: &Path| fs::canonicalize(abs).ok();
    let mut seen: HashSet<PathBuf> = open
        .and_then(|open| real(&project.root.join(open)))
        .into_iter()
        .collect();
    let mut edited = BTreeMap::new();
    for entry in shown_files(project) {
        let Entry { path, rel, .. } = entry?;
        let inside = || real(&path).filter(|real| real.starts_with(&project.root));
        if chosen(&rel)
            && inside().is_some_and(|real| seen.insert(real))
            && replace(&path, &rel)?.is_some()
        {
            edited.insert(rel, path);
        }
    }
    write_all(edited, |(rel, abs)| {
        let planned = replace(&abs, &rel)?.map(|(file, count, was)| Planned {
            abs,
            bytes: file.into_bytes(),
            was: Some(was.into_bytes()),
            done: Written { file: rel, count },
        });
        Ok(planned)
    })
}

fn replaced(file: &str, places: &[(Place, String)]) -> String {
    let ending = newline(file);
    let ends = file.match_indices(['\r', '\n']);
    let mut ends = ends.filter(|&(at, end)| end == "\n" || !file[at..].starts_with("\r\n"));
    let mut out = String::with_capacity(file.len());
    let mut copied = 0;
    // Advance from the previous match. Counting UTF-16 from the start for each match is quadratic on long lines.
    let (mut line, mut column, mut at) = (1, 0, 0);
    for (place, to) in places {
        if place.line != line {
            let (end, _) = ends
                .nth((place.line - line - 1) as usize)
                .expect("edits follow the lines of the file");
            (line, column, at) = (place.line, 0, end + 1);
        }
        at += spanned(&file[at..], place.column - column);
        column = place.column;
        out.push_str(&file[copied..at]);
        if ending == "\n" || !to.contains('\n') {
            out.push_str(to);
        } else {
            out.push_str(&to.replace('\n', ending));
        }
        copied = at + spanned(&file[at..], place.length);
    }
    out.push_str(&file[copied..]);
    out
}

/// The bytes `units` UTF-16 units of LF text span in `text`, whose line endings may be CRLF.
fn spanned(text: &str, units: u32) -> usize {
    let mut counted = 0;
    for (at, c) in text.char_indices() {
        if counted >= units as usize {
            return at;
        }
        if c != '\r' || !text[at..].starts_with("\r\n") {
            counted += c.len_utf16();
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use texlocal_latex::search::Query;

    use super::*;

    #[test]
    fn many_matches_on_one_line_keep_utf16_columns_and_the_files_line_endings() {
        let query = Query::new("🐱", true, false);
        for ending in ["\n", "\r", "\r\n"] {
            let file = ["", &"é🐱🐱 ".repeat(4096), "", "🔎🐱"].join(ending);
            let edits: Replacements = query
                .places(&lf(file.clone()))
                .into_iter()
                .map(|place| (place, "x\ny".into()))
                .collect();
            assert_eq!(
                replaced(&file, &edits),
                file.replace('🐱', &format!("x{ending}y"))
            );
        }
    }

    #[test]
    fn a_replacement_over_lines_keeps_crlf_endings_and_the_places_after_it() {
        let place = |line, column, length| Place {
            line,
            column,
            length,
        };
        let file = "@a{x}\r\n\r\n@b{y}\r\n\r\n@c{z, crossref={y}}\r\n";
        let edits = [
            (place(3, 0, 7), String::new()),
            (place(5, 16, 1), "x".into()),
        ];
        assert_eq!(
            replaced(file, &edits),
            "@a{x}\r\n\r\n@c{z, crossref={x}}\r\n"
        );
    }

    #[test]
    fn groups_are_sorted_after_the_global_limit_and_one_hit_per_line_are_applied() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("a")).unwrap();
        for (name, text) in [
            ("a/b.tex", "🔎 cat cat\ncat"),
            ("a.tex", "cat"),
            ("z.tex", "cat"),
        ] {
            fs::write(root.join(name), text).unwrap();
        }
        let project = Project {
            root: root.into(),
            settings: root.join("settings"),
            ui: root.join("ui"),
            build: root.join("build"),
            history: root.join("history"),
        };
        let query = Query::new("cat", true, false);
        let find = |_: &str, text: &str| query.places(text);
        let search = |limit| {
            search_project(
                &project,
                &HashMap::new(),
                &texlocal_latex::is_text,
                &find,
                limit,
            )
            .unwrap()
        };
        let groups = search(3);
        assert_eq!(
            groups
                .iter()
                .map(|group| group.file.as_str())
                .collect::<Vec<_>>(),
            ["a.tex", "a/b.tex"]
        );
        let hits = &groups[1].hits;
        assert_eq!(
            hits.iter()
                .map(|hit| (hit.line, hit.column))
                .collect::<Vec<_>>(),
            [(1, 3), (2, 0)]
        );
        assert_eq!(hits[0].matched, "cat");
        assert_eq!(hits[0].file, groups[1].file);
        assert_eq!(search(1)[0].file, "a/b.tex");
        assert!(search(0).is_empty());
    }
}
