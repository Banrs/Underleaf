//! The text of each tool's answer, which is what an agent reads. Each tool also gives its answer as structured JSON;
//! lists long enough to fill an agent's context come a page at a time in both.

use std::fmt::Write;
use std::time::Duration;

use serde_json::{Value, json};

pub(crate) struct Paged {
    pub offset: usize,
    pub limit: usize,
}

impl Paged {
    pub const FIRST: Self = Self {
        offset: 0,
        limit: 100,
    };

    /// The page of a list, with a line saying where it is in the whole and how to read on.
    fn take(&self, all: Vec<Value>) -> (Vec<Value>, Option<String>) {
        let total = all.len();
        let page: Vec<Value> = all.into_iter().skip(self.offset).take(self.limit).collect();
        let end = self.offset + page.len();
        let note = if page.is_empty() && total > 0 {
            Some(format!(
                "There are {total}, so nothing is left from offset {}.",
                self.offset
            ))
        } else if self.offset > 0 || end < total {
            let more = if end < total {
                format!("; call again with offset {end} for the rest")
            } else {
                String::new()
            };
            Some(format!(
                "Showing {}–{end} of {total}{more}.",
                self.offset + 1
            ))
        } else {
            None
        };
        (page, note)
    }
}

fn str(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn plural(count: u64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn at(value: &Value) -> String {
    match (value["file"].as_str(), value["line"].as_u64()) {
        (Some(file), Some(line)) => format!("{file}:{line}"),
        (Some(file), None) => file.to_owned(),
        _ => "the log".to_owned(),
    }
}

pub(crate) fn projects(listed: &[Value]) -> String {
    if listed.is_empty() {
        return "No project is open in TeXLocal.".into();
    }
    let mut text = String::from("Open in TeXLocal:");
    for project in listed {
        let chosen = if project["default"] == true {
            " (used when no project is named)"
        } else {
            ""
        };
        let _ = write!(
            text,
            "\n- “{}” at {}{chosen}",
            str(&project["name"]),
            str(&project["folder"])
        );
    }
    text
}

fn engine(value: &Value) -> &str {
    match str(value) {
        "xelatex" => "XeLaTeX",
        "lualatex" => "LuaLaTeX",
        _ => "pdfLaTeX",
    }
}

fn build(build: &Value) -> String {
    if build["compiling"] == true {
        return "Compiling now.".into();
    }
    let last = &build["last"];
    if last.is_null() {
        return "Not built since the project opened.".into();
    }
    let how = if last["stopped"] == true {
        "stopped"
    } else if last["ok"] == true {
        "succeeded"
    } else {
        "failed"
    };
    let seconds = last["durationMs"].as_u64().unwrap_or_default() as f64 / 1000.0;
    let count = |key| last[key].as_u64().unwrap_or_default();
    let outdated = if build["outdated"] == true {
        " The sources have changed since it began."
    } else {
        ""
    };
    format!(
        "The last build {how} after {seconds:.1} s, with {}, {} and {}.{outdated}",
        plural(count("errors"), "error", "errors"),
        plural(count("warnings"), "warning", "warnings"),
        plural(count("badBoxes"), "bad box", "bad boxes"),
    )
}

pub(crate) fn summary(summary: &Value) -> String {
    let settings = &summary["settings"];
    let yes_no = |value: &Value| if value == true { "on" } else { "off" };
    let mut text = format!("“{}” at {}\n", str(&summary["name"]), str(&summary["root"]));
    let _ = writeln!(
        text,
        "Main file {}, built with {}; shell escape {}; stopping at the first error {}.",
        str(&settings["mainFile"]),
        engine(&settings["engine"]),
        yes_no(&settings["shellEscape"]),
        yes_no(&settings["stopOnFirstError"]),
    );
    match summary["pdf"].as_str() {
        Some(pdf) => _ = writeln!(text, "PDF: {pdf}"),
        None => text.push_str("No PDF yet.\n"),
    }
    let _ = writeln!(text, "{}", build(&summary["build"]));
    let documents = summary["documents"].as_array().cloned().unwrap_or_default();
    if !documents.is_empty() {
        let open: Vec<String> = (documents.iter())
            .map(|doc| match doc["unsaved"] == true {
                true => format!("{} (edits not yet saved)", str(&doc["path"])),
                false => str(&doc["path"]).to_owned(),
            })
            .collect();
        let _ = writeln!(text, "Open in the editor: {}.", open.join(", "));
    }
    if let Some(shown) = summary["shown"].as_object() {
        let line = shown.get("line").and_then(Value::as_u64);
        let line = line
            .map(|line| format!(", with the caret on line {line}"))
            .unwrap_or_default();
        let _ = writeln!(text, "Shown: {}{line}.", str(&shown["path"]));
    }
    let files = summary["files"].as_array().cloned().unwrap_or_default();
    let listed: Vec<&str> = files.iter().take(300).map(str).collect();
    let _ = write!(
        text,
        "{}: {}",
        plural(files.len() as u64, "file", "files"),
        listed.join(", ")
    );
    if files.len() > listed.len() {
        let _ = write!(text, ", and {} more", files.len() - listed.len());
    }
    text
}

pub(crate) fn file(read: &Value) -> String {
    let path = str(&read["path"]);
    let lines = read["lines"].as_u64().unwrap_or_default();
    let (from, to) = (
        read["from"].as_u64().unwrap_or(1),
        read["to"].as_u64().unwrap_or_default(),
    );
    let unsaved = if read["unsaved"] == true {
        ", with edits not yet saved"
    } else {
        ""
    };
    if lines == 0 {
        return format!("{path} is empty{unsaved}.");
    }
    if from > lines {
        return format!("{path} has {}{unsaved}.", plural(lines, "line", "lines"));
    }
    let mut text = format!("{path}, lines {from}–{to} of {lines}{unsaved}:\n");
    let width = to.to_string().len();
    for (number, line) in (from..).zip(str(&read["text"]).lines()) {
        let _ = writeln!(text, "{number:>width$}\t{line}");
    }
    if to < lines {
        let _ = write!(
            text,
            "Lines {}–{lines} follow: read on from line {}.",
            to + 1,
            to + 1
        );
    }
    text.trim_end().to_owned()
}

fn issue(issue: &Value) -> String {
    let kind = match str(&issue["kind"]) {
        "error" => "error",
        "badBox" => "bad box",
        _ => "warning",
    };
    let from = if issue["from"] == "check" {
        " (TeXLocal's check)"
    } else {
        ""
    };
    format!("{}: {kind}{from}: {}", at(issue), str(&issue["message"]))
}

pub(crate) fn issues(list: Value, page: Paged) -> (String, Value) {
    let mut text = build(&list["build"]);
    let all = list["issues"].as_array().cloned().unwrap_or_default();
    let total = all.len();
    let (shown, note) = page.take(all);
    if total == 0 {
        text.push_str("\nNo problems.");
    } else {
        let _ = write!(text, "\n{}:", plural(total as u64, "problem", "problems"));
        for found in &shown {
            let _ = write!(text, "\n{}", issue(found));
        }
    }
    if let Some(note) = note {
        let _ = write!(text, "\n{note}");
    }
    let value =
        json!({ "build": list["build"], "total": total, "offset": page.offset, "issues": shown });
    (text, value)
}

pub(crate) fn built(list: Value) -> (String, Value) {
    issues(list, Paged::FIRST)
}

pub(crate) fn still_building(wait: Duration, list: Value) -> (String, Value) {
    let (_, value) = issues(list, Paged::FIRST);
    let text = format!(
        "The build is still going after {} s. It carries on in TeXLocal: call `compile` again to wait for it, or \
         `diagnostics` to see how it ended.",
        wait.as_secs()
    );
    (text, value)
}

/// The most matches a project search gives, as in the app.
const SEARCH_CAP: usize = 100;

pub(crate) fn search(query: &str, groups: Value, page: Paged) -> (String, Value) {
    let hits: Vec<Value> = (groups.as_array().into_iter().flatten())
        .flat_map(|group| group["hits"].as_array().cloned().unwrap_or_default())
        .collect();
    let total = hits.len();
    let (shown, note) = page.take(hits);
    let mut text = match total {
        0 => format!("Nothing matches “{query}”."),
        SEARCH_CAP.. => format!(
            "The first {total} matches for “{query}”; a search stops there, so narrow it for the rest:"
        ),
        _ => format!(
            "{} for “{query}”:",
            plural(total as u64, "match", "matches")
        ),
    };
    for hit in &shown {
        let line = format!(
            "{}{}{}",
            str(&hit["before"]),
            str(&hit["match"]),
            str(&hit["after"])
        );
        let column = hit["column"].as_u64().unwrap_or_default() + 1;
        let _ = write!(text, "\n{}:{column}: {}", at(hit), line.trim());
    }
    if let Some(note) = note {
        let _ = write!(text, "\n{note}");
    }
    (
        text,
        json!({ "total": total, "offset": page.offset, "matches": shown }),
    )
}

pub(crate) enum Kind {
    Label,
    Citation,
}

fn places(list: &Value) -> Vec<String> {
    list.as_array().into_iter().flatten().map(at).collect()
}

pub(crate) fn indexed(kind: Kind, list: Value, page: Paged) -> (String, Value) {
    let (one, many, used) = match kind {
        Kind::Label => ("label", "labels", "referred to"),
        Kind::Citation => ("citation key", "citation keys", "cited"),
    };
    let all = list.as_array().cloned().unwrap_or_default();
    let total = all.len();
    let (shown, note) = page.take(all);
    let mut text = match total {
        0 => format!("No {many}."),
        _ => format!("{}:", plural(total as u64, one, many)),
    };
    for entry in &shown {
        let detail = entry["detail"]
            .as_str()
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        let defined = places(&entry["defined"]);
        let defined = match defined.as_slice() {
            [] => "never defined".to_owned(),
            [_] => format!("defined at {}", defined[0]),
            _ => format!("defined {} times, at {}", defined.len(), defined.join(", ")),
        };
        let uses = places(&entry["used"]);
        let uses = match uses.as_slice() {
            [] => format!("never {used}"),
            _ => format!("{used} at {}", uses.join(", ")),
        };
        let _ = write!(text, "\n{}{detail}: {defined}; {uses}", str(&entry["name"]));
    }
    if let Some(note) = note {
        let _ = write!(text, "\n{note}");
    }
    let key = match kind {
        Kind::Label => "labels",
        Kind::Citation => "keys",
    };
    (
        text,
        json!({ "total": total, "offset": page.offset, key: shown }),
    )
}

pub(crate) fn outline(outline: &Value) -> String {
    let headings = outline["headings"].as_array().cloned().unwrap_or_default();
    let words = outline["words"].as_u64().unwrap_or_default();
    let mut text = format!("{}.", plural(words, "word", "words"));
    if headings.is_empty() {
        text.push_str(" No headings.");
    }
    let top = (headings.iter())
        .filter_map(|h| h["depth"].as_u64())
        .min()
        .unwrap_or(0);
    for heading in &headings {
        let depth = heading["depth"].as_u64().unwrap_or(top).saturating_sub(top) as usize;
        let _ = write!(
            text,
            "\n{}{} ({}, {})",
            "  ".repeat(depth),
            str(&heading["title"]),
            str(&heading["level"]),
            at(heading)
        );
    }
    text
}

fn place(found: &Value) -> String {
    // SyncTeX places a box by the left end of its baseline, which is its bottom edge here.
    let page = found["page"].as_f64().unwrap_or_default();
    let mut text = format!("page {page}");
    let (x, bottom) = (found["h"].as_f64(), found["v"].as_f64());
    match (x, bottom, found["width"].as_f64(), found["height"].as_f64()) {
        (Some(x), Some(bottom), Some(width), Some(height)) => {
            let top = bottom - height;
            let _ = write!(
                text,
                " in a box {width:.1} wide and {height:.1} high, its top-left corner at x {x:.1}, y {top:.1}"
            );
        }
        (Some(x), Some(bottom), ..) => {
            _ = write!(
                text,
                " on a line whose baseline starts at x {x:.1}, y {bottom:.1}"
            )
        }
        _ => {}
    }
    text
}

pub(crate) fn pdf_location(file: &str, line: u32, found: &Value) -> String {
    let mut text = format!(
        "{file} line {line} is typeset on {}, in points from the page's top-left corner.",
        place(found)
    );
    let all = found["matches"].as_array().cloned().unwrap_or_default();
    if all.len() > 1 {
        let all: Vec<String> = all.iter().map(place).collect();
        let _ = write!(text, "\nEvery place it is typeset: {}.", all.join("; "));
    }
    text
}

pub(crate) fn source_location(found: &Value) -> String {
    let column = found["column"].as_u64();
    let column = column
        .map(|column| format!(", column {}", column + 1))
        .unwrap_or_default();
    format!(
        "It is typeset from {} line {}{column}.",
        str(&found["file"]),
        found["line"]
    )
}

pub(crate) fn page_lines(page: u32, spans: &Value) -> String {
    let spans: Vec<String> = (spans.as_array().into_iter().flatten())
        .map(|span| match (span["from"].as_u64(), span["to"].as_u64()) {
            (Some(from), Some(to)) if from == to => format!("{} line {from}", str(&span["file"])),
            (from, to) => format!(
                "{} lines {}–{}",
                str(&span["file"]),
                from.unwrap_or_default(),
                to.unwrap_or_default()
            ),
        })
        .collect();
    match spans.as_slice() {
        [] => format!("Nothing from the project's files is typeset on page {page}."),
        _ => format!("Page {page} is typeset from {}.", spans.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_says_where_it_is_in_the_whole_and_how_to_read_on() {
        let all = || (0..5).map(Value::from).collect::<Vec<_>>();
        let page = |offset, limit| Paged { offset, limit }.take(all());
        assert_eq!(page(0, 10), (all(), None));
        let (first, note) = page(0, 2);
        assert_eq!(first, [json!(0), json!(1)]);
        assert_eq!(
            note.unwrap(),
            "Showing 1–2 of 5; call again with offset 2 for the rest."
        );
        assert_eq!(page(4, 2).1.unwrap(), "Showing 5–5 of 5.");
        assert_eq!(
            page(9, 2).1.unwrap(),
            "There are 5, so nothing is left from offset 9."
        );
    }

    #[test]
    fn a_file_is_numbered_from_its_first_line_and_says_what_follows() {
        let read = json!({ "path": "a.tex", "lines": 12, "from": 9, "to": 10, "text": "x\ny\n", "unsaved": true });
        assert_eq!(
            file(&read),
            "a.tex, lines 9–10 of 12, with edits not yet saved:\n 9\tx\n10\ty\nLines 11–12 follow: read on from line 11."
        );
    }
}
