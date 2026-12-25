//! The text of each tool's answer, which is what an agent reads. Each tool also gives its answer as structured JSON;
//! lists long enough to fill an agent's context come a page at a time in both.

use std::fmt::Write;
use std::time::Duration;

use serde_json::{Value, json};

#[derive(Clone, Copy)]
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
    fn take(self, all: Vec<Value>) -> (Vec<Value>, Option<String>) {
        let total = all.len();
        let page: Vec<Value> = all.into_iter().skip(self.offset).take(self.limit).collect();
        let end = self.offset + page.len();
        let note = if total == 0 {
            None
        } else if page.is_empty() {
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

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn owned_items(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        _ => Vec::new(),
    }
}

/// A page of a list: a heading saying how many there are, a line for each shown, and where the page is in the whole;
/// in JSON the page is under `key`.
fn paged(
    page: Paged,
    all: Vec<Value>,
    key: &str,
    heading: impl FnOnce(usize) -> String,
    line: impl Fn(&Value) -> String,
) -> (String, Value) {
    let total = all.len();
    let (shown, note) = page.take(all);
    let mut text = heading(total);
    for item in &shown {
        let _ = write!(text, "\n{}", line(item));
    }
    if let Some(note) = note {
        let _ = write!(text, "\n{note}");
    }
    let mut result = json!({ "total": total, "offset": page.offset });
    result[key] = Value::Array(shown);
    (text, result)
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

/// A count beside the limit set for it: `7 words, 2 over the limit of 5`.
fn against(count: u64, one: &str, many: &str, limit: &Value) -> String {
    let counted = plural(count, one, many);
    match (limit["limit"].as_u64(), limit["over"].as_u64()) {
        (Some(limit), Some(0)) => format!("{counted}, within the limit of {limit}"),
        (Some(limit), Some(over)) => format!("{counted}, {over} over the limit of {limit}"),
        _ => counted,
    }
}

fn engine(value: &Value) -> &str {
    match str(value) {
        "xelatex" => "XeLaTeX",
        "lualatex" => "LuaLaTeX",
        _ => "pdfLaTeX",
    }
}

fn build(build: &Value) -> String {
    let pages = match build["pages"].as_u64() {
        Some(pages) => {
            let pages = against(pages, "page", "pages", &build["pageLimit"]);
            format!(" The PDF has {pages}.")
        }
        None => String::new(),
    };
    if build["compiling"] == true {
        return format!("Compiling now.{pages}");
    }
    let last = &build["last"];
    if last.is_null() {
        return format!("Not built since the project opened.{pages}");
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
        "The last build {how} after {seconds:.1} s, with {}, {} and {}.{outdated}{pages}",
        plural(count("errors"), "error", "errors"),
        plural(count("warnings"), "warning", "warnings"),
        plural(count("badBoxes"), "bad box", "bad boxes"),
    )
}

fn settings(settings: &Value) -> String {
    let yes_no = |value: &Value| if value == true { "on" } else { "off" };
    let limit = |key: &str, one, many| Some(plural(settings[key].as_u64()?, one, many));
    let limits = [
        limit("wordLimit", "word", "words"),
        limit("pageLimit", "page", "pages"),
    ];
    let limits = match and(limits.into_iter().flatten()).as_str() {
        "" => String::new(),
        limits => format!(" Limited to {limits}."),
    };
    format!(
        "Main file {}, built with {}; shell escape {}; stopping at the first error {}.{limits}",
        str(&settings["mainFile"]),
        engine(&settings["engine"]),
        yes_no(&settings["shellEscape"]),
        yes_no(&settings["stopOnFirstError"]),
    )
}

pub(crate) fn settings_changed(now: &Value) -> String {
    format!("Changed. {}", settings(now))
}

pub(crate) fn summary(summary: &Value) -> String {
    let mut text = format!("“{}” at {}\n", str(&summary["name"]), str(&summary["root"]));
    let _ = writeln!(text, "{}", settings(&summary["settings"]));
    if let Some(words) = summary["words"].as_u64() {
        let words = against(words, "word", "words", &summary["wordLimit"]);
        let _ = writeln!(text, "{words}.");
    }
    match summary["pdf"].as_str() {
        Some(pdf) => _ = writeln!(text, "PDF: {pdf}"),
        None => text.push_str("No PDF yet.\n"),
    }
    let _ = writeln!(text, "{}", build(&summary["build"]));
    let documents = items(&summary["documents"]);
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
    let files = items(&summary["files"]);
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
    let mut text = format!("{path}, lines {from}–{to} of {lines}{unsaved}:");
    let width = to.to_string().len();
    for (number, line) in (from..).zip(str(&read["text"]).lines()) {
        let _ = write!(text, "\n{number:>width$}\t{line}");
    }
    if to < lines {
        let _ = write!(
            text,
            "\nLines {}–{lines} follow: read on from line {}.",
            to + 1,
            to + 1
        );
    }
    text
}

fn fix_hint(fix: &Value, title: &Value, for_agents: bool) -> String {
    match (fix["id"].as_str(), for_agents) {
        (Some(id), true) => format!(" [fix: apply_fix {id}, “{}”]", str(title)),
        (Some(_), false) => " [fix: shell escape, which only the person can turn on]".to_owned(),
        (None, _) => String::new(),
    }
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
    let fix = &issue["fix"];
    let fix = fix_hint(fix, &fix["title"], fix["forAgents"] == true);
    format!(
        "{}: {kind}{from}: {}{fix}",
        at(issue),
        str(&issue["message"])
    )
}

pub(crate) fn issues(mut list: Value, page: Paged) -> (String, Value) {
    let build = build(&list["build"]);
    let heading = |total| match total {
        0 => format!("{build}\nNo problems."),
        _ => format!("{build}\n{}:", plural(total as u64, "problem", "problems")),
    };
    let (text, mut value) = paged(
        page,
        owned_items(list["issues"].take()),
        "issues",
        heading,
        issue,
    );
    value["build"] = list["build"].take();
    (text, value)
}

/// The answer of a tool that takes no offset, naming the one that gives the rest of a long list.
fn rest_from(tool: &str, (text, value): (String, Value)) -> (String, Value) {
    let text = text.replace("; call again with", &format!("; call `{tool}` with"));
    (text, value)
}

/// What `compile` answers once the build ends.
pub(crate) fn built(list: Value) -> (String, Value) {
    rest_from("diagnostics", issues(list, Paged::FIRST))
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

pub(crate) fn search(query: &str, groups: Value, page: Paged) -> (String, Value) {
    let hits = owned_items(groups)
        .into_iter()
        .flat_map(|mut group| owned_items(group["hits"].take()));
    let heading = |total| match total {
        0 => format!("Nothing matches “{query}”."),
        texlocal_core::session::SEARCH_MAX.. => {
            format!(
                "The first {total} matches for “{query}”; a search stops there, so narrow it for the rest:"
            )
        }
        _ => format!(
            "{} for “{query}”:",
            plural(total as u64, "match", "matches")
        ),
    };
    let line = |hit: &Value| {
        let line = format!(
            "{}{}{}",
            str(&hit["before"]),
            str(&hit["match"]),
            str(&hit["after"])
        );
        let column = hit["column"].as_u64().unwrap_or_default() + 1;
        format!("{}:{column}: {}", at(hit), line.trim())
    };
    paged(page, hits.collect(), "matches", heading, line)
}

pub(crate) enum Kind {
    Label,
    Citation,
}

pub(crate) fn indexed(kind: Kind, list: Value, page: Paged) -> (String, Value) {
    let (one, many, used, key) = match kind {
        Kind::Label => ("label", "labels", "referred to", "labels"),
        Kind::Citation => ("citation key", "citation keys", "cited", "keys"),
    };
    let heading = |total| match total {
        0 => format!("No {many}."),
        _ => format!("{}:", plural(total as u64, one, many)),
    };
    let line = |entry: &Value| {
        let detail = entry["detail"]
            .as_str()
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        let defined: Vec<String> = items(&entry["defined"]).iter().map(at).collect();
        let defined = match defined.as_slice() {
            [] => "never defined".to_owned(),
            [one] => format!("defined at {one}"),
            _ => format!("defined {} times, at {}", defined.len(), defined.join(", ")),
        };
        let uses: Vec<String> = items(&entry["used"]).iter().map(at).collect();
        let uses = match uses.as_slice() {
            [] => format!("never {used}"),
            _ => format!("{used} at {}", uses.join(", ")),
        };
        format!("{}{detail}: {defined}; {uses}", str(&entry["name"]))
    };
    paged(page, owned_items(list), key, heading, line)
}

/// The comment threads of the project's files, each with where it is, what it is about, and its entries under it.
pub(crate) fn comments(files: Value, page: Paged) -> (String, Value) {
    let threads = owned_items(files).into_iter().flat_map(|mut file| {
        let name = file["file"].take();
        owned_items(file["threads"].take())
            .into_iter()
            .map(move |mut thread| {
                thread["file"] = name.clone();
                thread
            })
    });
    let heading = |total| match total {
        0 => "No comments.".to_owned(),
        _ => format!(
            "{}:",
            plural(total as u64, "comment thread", "comment threads")
        ),
    };
    let line = |thread: &Value| {
        let anchor = thread["anchor"].as_u64().unwrap_or_default();
        let mut text = match str(&thread["about"]) {
            "" => format!("{}, about line {anchor}", at(thread)),
            about => format!("{}, about line {anchor}: {about}", at(thread)),
        };
        for entry in items(&thread["entries"]) {
            let kind = str(&entry["kind"]).to_uppercase();
            let by = match (entry["author"].as_str(), entry["date"].as_str()) {
                (Some(author), Some(date)) => format!(" {author}, {date}"),
                (None, Some(date)) => format!(" {date}"),
                _ => String::new(),
            };
            let _ = write!(text, "\n  {kind}{by}: {}", str(&entry["text"]));
        }
        text
    };
    paged(page, threads.collect(), "threads", heading, line)
}

pub(crate) fn outline(outline: &Value) -> String {
    let headings = items(&outline["headings"]);
    let words = outline["words"].as_u64().unwrap_or_default();
    let mut text = format!(
        "{}.",
        against(words, "word", "words", &outline["wordLimit"])
    );
    if headings.is_empty() {
        text.push_str(" No headings.");
    }
    let top = (headings.iter())
        .filter_map(|h| h["depth"].as_u64())
        .min()
        .unwrap_or(0);
    for heading in headings {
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
    let all = items(&found["matches"]);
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
    let spans: Vec<String> = (items(spans).iter())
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

/// Said when a move or a trash finds edits the editor couldn't save first.
pub(crate) const UNSAVED: &str = "The editor has edits it couldn’t save, so nothing was done. Ask the person using \
TeXLocal to look at the open documents, then try again.";

pub(crate) const STOPPED: &str = "Stopped the build, if one was going.";

pub(crate) const CLEANED: &str =
    "Removed the build output and the PDF; the next build starts from nothing.";

/// What an agent's change was, for its answer.
pub(crate) enum Change {
    Write,
    Edit,
    Rename(Kind, String, String),
    Merge(String, String),
    Replace(String, String),
    Restore(String),
    Commented(String, u32),
    Replied(String, u32),
    Resolved(String, u32),
    Noted(String, u32),
    Tagging(bool),
}

/// `a`, `a and b`, `a, b and c`.
fn and(items: impl Iterator<Item = impl AsRef<str>>) -> String {
    let mut text = String::new();
    let mut items = items.enumerate().peekable();
    while let Some((i, item)) = items.next() {
        if i > 0 {
            let separator = if items.peek().is_some() {
                ", "
            } else {
                " and "
            };
            text.push_str(separator);
        }
        text.push_str(item.as_ref());
    }
    text
}

/// The files a change wrote, each with how many places changed in it when they were counted.
fn files_written(written: &[Value]) -> String {
    and(written
        .iter()
        .map(|w| match w["count"].as_u64().unwrap_or_default() {
            0 => str(&w["file"]).to_owned(),
            count => format!("{} ({})", str(&w["file"]), plural(count, "place", "places")),
        }))
}

fn file_names(written: &[Value]) -> String {
    and(written.iter().map(|w| str(&w["file"])))
}

pub(crate) fn changed(what: &Change, change: &Value) -> String {
    let written = items(&change["written"]);
    let places: u64 = written.iter().filter_map(|w| w["count"].as_u64()).sum();
    let first = written.first().map(|w| str(&w["file"])).unwrap_or_default();
    let done = match what {
        Change::Write => format!("Wrote {first}."),
        Change::Edit => format!("Replaced {} in {first}.", plural(places, "place", "places")),
        Change::Rename(kind, from, to) => {
            let kind = match kind {
                Kind::Label => "label",
                Kind::Citation => "citation key",
            };
            format!(
                "Renamed the {kind} “{from}” to “{to}” in {}.",
                files_written(written)
            )
        }
        Change::Merge(remove, keep) => format!(
            "Took out “{remove}” and cited “{keep}” in its place, in {}.",
            files_written(written)
        ),
        Change::Replace(query, _) if written.is_empty() => {
            return format!("Nothing matches “{query}”, so nothing changed.");
        }
        Change::Replace(query, replacement) => format!(
            "Replaced {} of “{query}” with “{replacement}”, in {}.",
            plural(places, "match", "matches"),
            files_written(written)
        ),
        Change::Restore(id) if written.is_empty() => {
            return format!("The files are already as version {id} has them, so nothing changed.");
        }
        Change::Tagging(on) if written.is_empty() => {
            let now = if *on { "on" } else { "off" };
            return format!("Tagging is {now} already, so nothing changed.");
        }
        Change::Tagging(true) => format!(
            "Turned tagging on in {first}: its \\DocumentMetadata, above \\documentclass, now has tagging=on. \
             Compile, then read `tagging` for what tagging doesn’t cover."
        ),
        Change::Tagging(false) => format!(
            "Turned tagging off in {first}, taking tagging=on out of its \\DocumentMetadata."
        ),
        Change::Commented(path, line) => format!("Added a comment above line {line} of {path}."),
        Change::Replied(path, line) => format!("Replied to the comment at {path}:{line}."),
        Change::Resolved(path, line) => {
            format!("Resolved the comment at {path}:{line}, taking its lines out.")
        }
        Change::Noted(path, line) => {
            let package = match (change["addedTo"].as_str(), &change["needsPackage"]) {
                (Some(file), _) => format!(" and added \\usepackage{{todonotes}} to {file}"),
                (None, Value::Bool(true)) => {
                    ". No file of the document has a preamble, so \\usepackage{todonotes} is still to add".into()
                }
                _ => String::new(),
            };
            format!("Turned the comment at {path}:{line} into todonotes notes{package}.")
        }
        Change::Restore(id) => {
            format!("Put back {} as version {id} has them.", file_names(written))
        }
    };
    format!("{done}\n{}", before(change))
}

/// What undoes an agent's change: the version saved before it, or before the burst of edits it is part of.
fn before(change: &Value) -> String {
    match change["snapshot"].as_str() {
        Some(id) => format!("Version {id} holds the files as they were; restore_version undoes this."),
        None => "Part of this agent's current burst of edits: the version saved before the first of them undoes \
                 them all."
            .into(),
    }
}

pub(crate) fn reference(added: &Value) -> String {
    let (key, file) = (str(&added["key"]), str(&added["file"]));
    match &added["edits"] {
        Value::Null => {
            format!("{file} has this reference already, as “{key}”: cite it with \\cite{{{key}}}.")
        }
        edits => format!(
            "Added it to {file} as “{key}”: cite it with \\cite{{{key}}}.\n{}",
            before(edits)
        ),
    }
}

/// What tidying the bibliography would change, one finding a line with its fix.
pub(crate) fn tidied(findings: Value, page: Paged) -> (String, Value) {
    let heading = |total| match total {
        0 => "The bibliography has nothing to tidy.".to_owned(),
        _ => format!(
            "{} in the bibliography. Nothing changes until a fix is passed to `apply_bibliography_fix`:",
            plural(total as u64, "finding", "findings")
        ),
    };
    let line = |finding: &Value| {
        let message = format!("{}: {}", at(finding), str(&finding["message"]["text"]));
        let fix = &finding["fix"];
        let value = &fix["value"];
        let does = match str(&fix["type"]) {
            "merge" => format!(
                "takes out “{}” and cites “{}” in its place",
                str(&value["remove"]),
                str(&value["keep"])
            ),
            "rename" => format!("renames it “{}”", str(&value["to"])),
            _ => return message,
        };
        format!("{message} Fix {fix}: {does}.")
    };
    paged(page, owned_items(findings), "findings", heading, line)
}

/// Whether the main file asks for a tagged PDF, and what tagging doesn't cover in the project.
pub(crate) fn tagging(report: &Value) -> String {
    let mut text = match str(&report["tagging"]) {
        "on" => "Tagging is on: the main file asks LaTeX to tag the PDF.",
        "ownKeys" => {
            "The main file sets tagging with its own testphase or tagging-setup keys, which TeXLocal leaves as \
             they are."
        }
        _ => "Tagging is off: `set_tagging` turns it on in the main file.",
    }
    .to_owned();
    for problem in items(&report["problems"]) {
        let _ = write!(text, "\n{}", str(&problem["text"]));
    }
    let read = str(&report["listRead"]);
    let packages = items(&report["packages"]);
    let _ = match packages.len() as u64 {
        0 => write!(
            text,
            "\nNo package the document loads is in TeXLocal’s copy of the LaTeX Project’s tagging-status list, \
             read on {read}."
        ),
        count => write!(
            text,
            "\n{} the document loads {} work with tagging, by TeXLocal’s copy of the LaTeX Project’s \
             tagging-status list, read on {read}:",
            plural(count, "package", "packages"),
            if count == 1 { "doesn’t" } else { "don’t" },
        ),
    };
    for package in packages {
        let status = match str(&package["status"]) {
            "noSupport" => "not supported, and not expected to be",
            _ => "not compatible yet; an update is expected",
        };
        let _ = write!(
            text,
            "\n  {} ({}): {status}",
            str(&package["name"]),
            at(package)
        );
    }
    if let Some(through) = report["listThrough"].as_str() {
        let _ = write!(
            text,
            "\nThe copy holds the list’s packages in name order only as far as “{through}”: a package named after \
             that isn’t checked here. The whole list is at https://latex3.github.io/tagging-project/tagging-status/."
        );
    }
    let figures = items(&report["figures"]);
    let _ = match figures.len() as u64 {
        0 => write!(
            text,
            "\nEvery graphic has alternative text or is marked as decoration."
        ),
        count => write!(
            text,
            "\n{} no alternative text. Give each `alt={{…}}` in its options, or `artifact` if it is decoration:",
            match count {
                1 => "1 graphic has".to_owned(),
                count => format!("{count} graphics have"),
            }
        ),
    };
    for figure in figures {
        let kind = match str(&figure["kind"]) {
            "tikz" => "a TikZ picture",
            "picture" => "a picture environment",
            _ => "\\includegraphics",
        };
        let _ = write!(text, "\n  {}: {kind}", at(figure));
    }
    text
}

/// The most names shown from a long list. The structured answer still includes them all.
const FILES_NAMED: usize = 10;

fn limited(items: &[Value], show: impl Fn(&Value) -> String) -> impl Iterator<Item = String> {
    let more = (items.len() > FILES_NAMED).then(|| format!("{} more", items.len() - FILES_NAMED));
    items.iter().take(FILES_NAMED).map(show).chain(more)
}

/// What importing a library added, under which keys, and what it left out as there already.
pub(crate) fn references_imported(path: &str, imported: &Value) -> String {
    let file = str(&imported["file"]);
    let listed = |key: &str, line: &dyn Fn(&Value) -> String| {
        let all = items(&imported[key]);
        (all.len() as u64, and(limited(all, line)))
    };
    let mut text = match listed("added", &|key| str(key).to_owned()) {
        (0, _) => format!("Added nothing from {path}."),
        (added, keys) => format!(
            "Added {} to {file}, to cite by these keys: {keys}.",
            plural(added, "reference", "references")
        ),
    };
    let became = |renamed: &Value| format!("{} to {}", str(&renamed["from"]), str(&renamed["to"]));
    if let (1.., renamed) = listed("renamed", &became) {
        let _ = write!(
            text,
            "\nKeys the bibliography used already were changed: {renamed}."
        );
    }
    let had = |had: &Value| format!("{} as {}", str(&had["key"]), str(&had["inBibliography"]));
    if let (skipped @ 1.., had) = listed("skipped", &had) {
        let _ = write!(
            text,
            "\n{file} has {skipped} of them already, under its own keys: {had}."
        );
    }
    if !imported["edits"].is_null() {
        let _ = write!(text, "\n{}", before(&imported["edits"]));
    }
    text
}

/// The references found, one a line, with the key of those the bibliography has already.
pub(crate) fn found(query: &str, found: &Value) -> String {
    let found = items(found);
    if found.is_empty() {
        return format!(
            "Nothing was found for “{query}”. Try fewer words, or the title as it is written."
        );
    }
    let line = |found: &Value| {
        let authors = match items(&found["authors"]) {
            [first, _, _, _, ..] => format!("{} et al.", str(first)),
            authors => and(authors.iter().map(str)),
        };
        let parts = [
            Some(format!("“{}”", str(&found["title"]))),
            Some(authors).filter(|authors| !authors.is_empty()),
            found["year"].as_u64().map(|year| year.to_string()),
            found["venue"].as_str().map(str::to_owned),
            Some(format!("DOI {}", str(&found["id"]))),
            (found["inBibliography"].as_str())
                .map(|key| format!("in the bibliography already, as “{key}”")),
        ];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        format!("\n- {}", parts.join(" · "))
    };
    let lines: String = found.iter().map(line).collect();
    format!(
        "{} for “{query}” in Crossref and PubMed. Add the one meant with `add_reference` and its DOI:{lines}",
        plural(found.len() as u64, "match", "matches")
    )
}

/// What a paper's PDF gives to look it up by.
pub(crate) fn in_pdf(path: &str, found: &Value) -> String {
    let id = found["id"].as_str();
    let kind = match id {
        Some(id) if id.starts_with("10.") => "the DOI",
        _ => "the arXiv identifier",
    };
    let title = found["title"].as_str().map(|title| format!("“{title}”"));
    match (id, title) {
        (Some(id), Some(title)) => format!(
            "{path} gives {kind} {id} and the title {title}. Add it with `add_reference` and {id}."
        ),
        (Some(id), None) => {
            format!("{path} gives {kind} {id}. Add it with `add_reference` and {id}.")
        }
        (None, Some(title)) => format!(
            "{path} gives no DOI or arXiv identifier, but its title is {title}: find it with `find_reference`."
        ),
        (None, None) => format!(
            "{path} gives no DOI or arXiv identifier, and no title in its metadata. Find it with `find_reference` and \
             the title and authors its first page shows."
        ),
    }
}

pub(crate) fn moved(renamed: &Value) -> String {
    format!(
        "Moved {} to {}. Sources that name it aren't changed: edit any \\input, \\include or \\includegraphics of it.",
        str(&renamed["from"]),
        str(&renamed["to"])
    )
}

pub(crate) fn trashed(path: &str, trashed: &Value) -> String {
    format!(
        "Moved {path} to the Trash as {}. `put_back` with that path puts it back, as the person can in Finder.",
        str(trashed)
    )
}

pub(crate) fn shown(path: &Value) -> String {
    match path.as_str() {
        Some(path) => format!("TeXLocal shows {path}."),
        None => "TeXLocal was asked to show another file meanwhile, and shows that.".into(),
    }
}

pub(crate) fn projects(listed: &[Value]) -> String {
    if listed.is_empty() {
        return "TeXLocal's library has no projects.".into();
    }
    let mut text = String::from("Projects TeXLocal knows:");
    for project in listed {
        let mut notes = Vec::new();
        if project["inLibrary"] != true {
            notes.push("opened where it is");
        }
        if project["open"] == true {
            notes.push("open now");
        }
        if project["default"] == true {
            notes.push("used when no project is named");
        }
        if project["missing"] == true {
            notes.push("its folder is missing");
        }
        let notes = match notes.as_slice() {
            [] => String::new(),
            _ => format!(" ({})", notes.join(", ")),
        };
        let _ = write!(
            text,
            "\n- “{}” at {}{notes}",
            str(&project["name"]),
            str(&project["folder"])
        );
    }
    text
}

pub(crate) fn not_in_library(name: &str) -> String {
    format!(
        "No project in TeXLocal's library is named “{name}”. `projects` lists them; give a folder's full path to open \
         one that isn't listed."
    )
}

pub(crate) fn named_often(name: &str, folders: impl Iterator<Item = impl ToString>) -> String {
    let folders: Vec<_> = folders.map(|folder| folder.to_string()).collect();
    format!(
        "More than one project is named “{name}”: give the full path of one of {}.",
        folders.join(", ")
    )
}

pub(crate) fn open_already(name: &str) -> String {
    format!("“{name}” is open in TeXLocal already.")
}

pub(crate) fn opened(name: &str, root: &std::path::Path, made: bool) -> String {
    let done = if made { "Made and opened" } else { "Opened" };
    format!(
        "{done} “{name}” at {} in TeXLocal. Name it with `project` when more than one is open; TeXLocal may ask the \
         person to let this agent in at its first call about it.",
        root.display()
    )
}

pub(crate) fn not_opened_yet(name: &str, made: bool) -> String {
    let made = if made { "made it and " } else { "" };
    format!(
        "TeXLocal {made}was asked to open “{name}”, but its window hasn't opened yet. Call `projects` to see whether \
         it has; if not, the person using TeXLocal may need to open it."
    )
}

pub(crate) fn page_image(rendered: &Value) -> String {
    let number = |key: &str| rendered[key].as_f64().unwrap_or_default();
    let region = &rendered["region"];
    let side = |key: &str| region[key].as_f64().unwrap_or_default();
    let whole = side("x") == 0.0
        && side("y") == 0.0
        && side("width") == number("pageWidth")
        && side("height") == number("pageHeight");
    let what = match whole {
        true => format!(
            "Page {}, {:.0} by {:.0} points",
            rendered["page"],
            number("pageWidth"),
            number("pageHeight")
        ),
        false => format!(
            "The region of page {} at x {:.1}, y {:.1}, {:.1} wide and {:.1} high, in points from its top-left corner",
            rendered["page"],
            side("x"),
            side("y"),
            side("width"),
            side("height")
        ),
    };
    format!(
        "{what}, as a {} by {} pixel image, {:.2} pixels to a point.",
        rendered["width"],
        rendered["height"],
        number("scale")
    )
}

pub(crate) fn looked_up(path: &str, line: u32, column: u32, found: &Value) -> String {
    if found.is_null() {
        return format!(
            "TeXLocal knows nothing about what is at {path}:{line}:{column}: put the place on a command, environment, \
             label or citation key."
        );
    }
    let kind = match str(&found["kind"]) {
        "command" => "The command",
        "environment" => "The environment",
        "label" => "The label",
        "citation" => "The citation key",
        _ => "",
    };
    let title = str(&found["title"]);
    let mut text = match kind {
        "" => format!("“{title}”"),
        kind => format!("{kind} “{title}”"),
    };
    if found["place"].is_object() {
        let _ = write!(text, ", defined at {}", at(&found["place"]));
    }
    match str(&found["detail"]).trim() {
        "" => text.push('.'),
        detail => _ = write!(text, ":\n{detail}"),
    }
    text
}

pub(crate) fn fixed(id: &str, fixed: &Value) -> String {
    if let Some(package) = fixed["installed"].as_str() {
        return format!(
            "Installed the TeX Live package “{package}”. Compile to see whether the error is gone."
        );
    }
    let edits = &fixed["edits"];
    if edits.is_null() {
        return format!("Applied {id}. Compile to see whether the error is gone.");
    }
    let written = items(&edits["written"]);
    match written {
        [] => format!("Nothing to change for {id}: the main file loads the package already."),
        _ => format!(
            "Applied {id} in {}. Compile to see whether the error is gone.\n{}",
            file_names(written),
            before(edits)
        ),
    }
}

pub(crate) fn clashes(imported: &Value) -> String {
    let clashes = items(&imported["existing"]);
    format!(
        "Nothing was copied: the project has {} already. Call again with `conflict` `replace` to replace them, \
         keeping a version before, or `keep_both` to number the new ones.",
        and(clashes.iter().map(|clash| str(&clash["path"])))
    )
}

pub(crate) fn imported(imported: &Value, replacing: bool) -> String {
    let paths = items(&imported["paths"]);
    let listed = and(paths.iter().take(FILES_NAMED).map(str));
    let mut text = match paths.len() {
        0 => return "Nothing was copied: the folders given hold no files.".into(),
        count if count > FILES_NAMED => {
            format!("Copied {count} files into the project, among them {listed}.")
        }
        _ => format!("Copied {listed} into the project."),
    };
    let clashes = items(&imported["existing"]);
    if clashes.is_empty() {
        return text;
    }
    if replacing {
        let _ = write!(
            text,
            "\nReplaced files that were there. {}",
            before(imported)
        );
    } else {
        let kept = and(clashes
            .iter()
            .map(|clash| format!("{} as {}", str(&clash["path"]), str(&clash["keepBoth"]))));
        let _ = write!(text, "\nNamed apart from files already there: {kept}.");
    }
    text
}

pub(crate) fn put_back(path: &str) -> String {
    format!("Put {path} back from the Trash.")
}

pub(crate) fn exported(dest: &str, for_arxiv: bool) -> String {
    let arxiv = if for_arxiv { ", ready for arXiv" } else { "" };
    format!("Wrote the project to {dest}{arxiv}.")
}

pub(crate) fn exported_docx(path: &str, warnings: &Value) -> String {
    let mut text = format!("Wrote the project to {path} as a Word file.");
    for (i, warning) in items(warnings).iter().filter_map(Value::as_str).enumerate() {
        if i == 0 {
            text.push_str(" What Pandoc said didn't convert:");
        }
        let _ = write!(text, "\n- {warning}");
    }
    text
}

pub(crate) fn exported_submission(path: &str, anonymous: bool, exported: &Value) -> String {
    let files = and(items(&exported["files"]).iter().map(str));
    let mut text = format!("Wrote a copy for submission to {path}, holding {files}.");
    for warning in items(&exported["warnings"]) {
        let _ = write!(text, "\n- {}", str(&warning["text"]));
    }
    let findings = items(&exported["findings"]);
    if anonymous && findings.is_empty() {
        text.push_str("\nNothing found gives the authors away.");
    } else if anonymous {
        text.push_str("\nWhat gives the authors away, to change in the project before sending it:");
        for finding in findings {
            let _ = write!(
                text,
                "\n{}: {}",
                at(finding),
                str(&finding["message"]["text"])
            );
        }
    }
    text
}

pub(crate) fn changes_pdf(version: &str, path: &str, made: &Value) -> String {
    if made["written"] == true {
        return format!(
            "Wrote what changed since version {version} to {path}, marked up by latexdiff."
        );
    }
    let mut text = "No PDF was written:".to_owned();
    for issue in items(&made["issues"]) {
        let fix = &issue["fix"];
        let fix = fix_hint(fix, &fix["title"]["text"], fix["id"] != "shellEscape");
        let _ = write!(text, "\n- {}{fix}", str(&issue["message"]["text"]));
    }
    text
}

/// What an import left out, each with how many times.
pub(crate) fn left_out(left_out: &[Value]) -> String {
    let check = "Read `main.tex` and compile to check the rest.";
    if left_out.is_empty() {
        return format!("Nothing was left out of the conversion. {check}");
    }
    let mut text = String::from("Left out of the conversion:");
    for left in left_out {
        let _ = write!(text, "\n- {} ({})", str(&left["what"]), left["count"]);
    }
    let _ = write!(text, "\n{check}");
    text
}

/// A time in milliseconds since 1970 as a UTC date and time, to the minute.
fn utc(ms: i64) -> String {
    let (days, minute) = (
        ms.div_euclid(86_400_000),
        ms.rem_euclid(86_400_000) / 60_000,
    );
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02} UTC",
        minute / 60,
        minute % 60
    )
}

fn why_saved(version: &Value) -> String {
    match (version["name"].as_str(), version["reasonTitle"].as_str()) {
        (Some(name), _) => format!("“{name}”"),
        (None, Some(title)) => title.to_owned(),
        (None, None) => "saved automatically".to_owned(),
    }
}

pub(crate) fn versions(list: Value, page: Paged) -> (String, Value) {
    let heading = |total| match total {
        0 => "History has no versions of this project yet.".to_owned(),
        _ => format!(
            "{}, newest first:",
            plural(total as u64, "version", "versions")
        ),
    };
    let line = |version: &Value| {
        let change = |file: &Value| format!("{} {}", str(&file["change"]), str(&file["path"]));
        let files = match items(&version["changed"]) {
            [] => "no files changed".to_owned(),
            files => limited(files, change).collect::<Vec<_>>().join(", "),
        };
        let time = utc(version["time"].as_i64().unwrap_or_default());
        format!(
            "{}: {time}, {}; {files}",
            str(&version["id"]),
            why_saved(version)
        )
    };
    paged(page, owned_items(list), "versions", heading, line)
}

pub(crate) fn saved_version(saved: &Value) -> String {
    match saved["id"].as_str() {
        Some(id) => format!("Saved version {id}, {}.", why_saved(saved)),
        None => "Saved.".into(),
    }
}

/// The most lines a comparison shows.
const COMPARED_MAX: usize = 1000;

pub(crate) fn compared(id: &str, path: &str, lines: &Value) -> String {
    let same = format!("{path} is as version {id} has it.");
    let heading = format!("{path} from version {id} to now");
    difference(same, &heading, lines)
}

pub(crate) fn git_diff(path: &str, staged: bool, lines: &Value) -> String {
    let (same, sides) = match staged {
        true => (
            "Nothing is staged of",
            "from the last commit to what is staged",
        ),
        false => ("Nothing is left to stage of", "from what is staged to now"),
    };
    difference(format!("{same} {path}."), &format!("{path} {sides}"), lines)
}

fn difference(same: String, heading: &str, lines: &Value) -> String {
    let lines = items(lines);
    if (lines.iter()).all(|line| matches!(str(&line["type"]), "same" | "skipped")) {
        return same;
    }
    let mut text = format!("{heading}, with - for lines taken out and + for lines put in:");
    for line in lines.iter().take(COMPARED_MAX) {
        let value = &line["value"];
        let _ = match str(&line["type"]) {
            "removed" => write!(text, "\n- {}", str(value)),
            "added" => write!(text, "\n+ {}", str(value)),
            "skipped" => {
                let count = value.as_u64().unwrap_or_default();
                write!(text, "\n  … {} the same", plural(count, "line", "lines"))
            }
            _ => write!(text, "\n  {}", str(value)),
        };
    }
    if lines.len() > COMPARED_MAX {
        let rest = lines.len() - COMPARED_MAX;
        let _ = write!(
            text,
            "\n{} more of the comparison are left out.",
            plural(rest as u64, "line", "lines")
        );
    }
    text
}

pub(crate) const PUSHED: &str = "Pushed the branch's commits to its remote.";

/// What a tool that changed where the project is in Git answers.
pub(crate) fn git_changed(state: Value) -> (String, Value) {
    rest_from("git_status", git(state, Paged::FIRST))
}

/// Where the project is in Git, then a line for each changed file.
pub(crate) fn git(mut state: Value, page: Paged) -> (String, Value) {
    if state["repository"] != true {
        let none = "The project isn't in a Git repository: `git_init` makes it one.";
        return (none.into(), state);
    }
    let mut about = match state["branch"].as_str() {
        Some(branch) => format!("On the branch {branch}"),
        None => "No branch is checked out".into(),
    };
    if let Some(upstream) = state["upstream"].as_str() {
        let commits = |key: &str| plural(state[key].as_u64().unwrap_or(0), "commit", "commits");
        let (ahead, behind) = (commits("ahead"), commits("behind"));
        let _ = write!(
            about,
            ", {ahead} to push to {upstream} and {behind} to pull"
        );
    }
    about.push('.');
    if let Some(remote) = state["remote"].as_str() {
        let _ = write!(about, " Its remote is {remote}.");
    }
    if let Some(inside) = state["inside"].as_str() {
        let _ = write!(
            about,
            " The repository is the folder {inside}; only the project's files are listed."
        );
    }
    if state["merging"] == true {
        about.push_str(
            " A merge is under way: resolve and stage the files with conflicts, then `git_commit`, or go back with \
             `git_abort_merge`.",
        );
    }
    let heading = |total| match total {
        0 => format!("{about}\nNo files changed since the last commit."),
        _ => format!(
            "{about}\n{}:",
            plural(total as u64, "file changed", "files changed")
        ),
    };
    let line = |file: &Value| {
        let from = file["from"]
            .as_str()
            .map_or(String::new(), |from| format!(" (from {from})"));
        let changes = [("staged", "staged"), ("unstaged", "not staged")];
        let changes: Vec<_> = (changes.iter())
            .filter_map(|(key, place)| Some(format!("{} {place}", file[key].as_str()?)))
            .collect();
        format!("- {}{from}: {}", str(&file["path"]), changes.join(", "))
    };
    let (text, mut listed) = paged(
        page,
        owned_items(state["files"].take()),
        "files",
        heading,
        line,
    );
    for key in ["files", "total", "offset"] {
        state[key] = listed[key].take();
    }
    (text, state)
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
        let beyond = Paged {
            offset: usize::MAX,
            limit: 1,
        };
        assert_eq!(beyond.take(Vec::new()), (Vec::new(), None));
    }

    #[test]
    fn a_submission_says_what_it_holds_what_to_see_to_and_what_gives_the_authors_away() {
        let exported = json!({
            "files": ["main.tex", "refs.bib"],
            "warnings": [{ "text": "The last build left no .bbl." }],
            "findings": [{ "file": "main.tex", "line": 3, "message": { "text": "\\author names the authors." } }],
        });
        assert_eq!(
            exported_submission("/tmp/s.zip", true, &exported),
            "Wrote a copy for submission to /tmp/s.zip, holding main.tex and refs.bib.\n- The last build left no \
             .bbl.\nWhat gives the authors away, to change in the project before sending it:\nmain.tex:3: \\author \
             names the authors."
        );
    }

    #[test]
    fn a_pdf_of_what_changed_that_wasnt_written_gives_why_and_its_fixes() {
        let made = json!({ "written": false, "issues": [
            { "message": { "text": "latexdiff isn’t installed." }, "fix": { "id": "install:latexdiff.pl", "title": { "text": "Install" } } },
        ] });
        assert_eq!(
            changes_pdf("3", "/tmp/c.pdf", &made),
            "No PDF was written:\n- latexdiff isn’t installed. [fix: apply_fix install:latexdiff.pl, “Install”]"
        );
        let made = json!({ "written": true, "issues": [] });
        assert!(
            changes_pdf("3", "/tmp/c.pdf", &made)
                .starts_with("Wrote what changed since version 3 to /tmp/c.pdf")
        );
    }

    #[test]
    fn a_tool_that_takes_no_offset_says_which_gives_the_rest_of_a_long_list() {
        let list = vec![json!({}); 101];
        let built = built(json!({ "build": {}, "issues": list }));
        let staged = git_changed(json!({ "repository": true, "files": list }));
        for ((text, _), tool) in [(built, "diagnostics"), (staged, "git_status")] {
            let rest = format!("Showing 1–100 of 101; call `{tool}` with offset 100 for the rest.");
            assert_eq!(text.lines().last(), Some(rest.as_str()));
        }
    }

    #[test]
    fn a_file_is_numbered_from_its_first_line_and_says_what_follows() {
        let read = json!({ "path": "a.tex", "lines": 12, "from": 9, "to": 10, "text": "x\ny\n", "unsaved": true });
        assert_eq!(
            file(&read),
            "a.tex, lines 9–10 of 12, with edits not yet saved:\n 9\tx\n10\ty\nLines 11–12 follow: read on from line 11."
        );
        let read = json!({ "path": "a.tex", "lines": 1, "to": 1, "text": "last line \t\n" });
        assert!(file(&read).ends_with("1\tlast line \t"));
    }

    #[test]
    fn a_version_reads_with_its_time_in_utc_its_reason_and_its_files() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc(951_782_400_000 + 61_000), "2000-02-29 00:01 UTC");
        let list = json!([
            { "id": "2", "time": 1_796_900_000_000_i64, "name": "Draft", "changed": [] },
            { "id": "1", "time": 1_796_896_195_600_i64, "reasonTitle": "Before an Agent’s Edits", "changed": [
                { "path": "a.tex", "change": "changed" },
                { "path": "b.tex", "change": "added" },
            ] },
        ]);
        assert_eq!(
            versions(list, Paged::FIRST).0,
            "2 versions, newest first:\n2: 2026-12-10 10:53 UTC, “Draft”; no files changed\n1: 2026-12-10 09:49 UTC, \
             Before an Agent’s Edits; changed a.tex, added b.tex"
        );
    }

    #[test]
    fn references_found_read_one_a_line_with_the_key_of_those_cited() {
        let list = json!([
            {
                "id": "10.1038/171737a0", "title": "Molecular Structure of Nucleic Acids",
                "authors": ["J. D. Watson", "F. H. C. Crick"], "year": 1953, "venue": "Nature",
                "source": "crossref", "inBibliography": "watson",
            },
            {
                "id": "10.1103/x", "title": "Observation", "authors": ["A", "B", "C", "D"], "year": null,
                "venue": null, "source": "pubmed", "inBibliography": null,
            },
        ]);
        assert_eq!(
            found("dna", &list),
            "2 matches for “dna” in Crossref and PubMed. Add the one meant with `add_reference` and its DOI:\n\
             - “Molecular Structure of Nucleic Acids” · J. D. Watson and F. H. C. Crick · 1953 · Nature · DOI \
             10.1038/171737a0 · in the bibliography already, as “watson”\n- “Observation” · A et al. · DOI 10.1103/x"
        );
        assert!(found("dna", &json!([])).starts_with("Nothing was found for “dna”."));
    }

    #[test]
    fn findings_read_one_a_line_with_what_each_fix_does() {
        let list = json!([
            {
                "kind": "duplicate", "key": "b", "file": "refs.bib", "line": 4,
                "message": { "text": "“b” is the same work as “a”, on line 1 of refs.bib." },
                "fix": { "type": "merge", "value": { "remove": "b", "keep": "a" } },
            },
            {
                "kind": "neverCited", "key": "c", "file": "refs.bib", "line": 9,
                "message": { "text": "“c” is never cited." }, "fix": null,
            },
        ]);
        assert_eq!(
            tidied(list, Paged::FIRST).0,
            "2 findings in the bibliography. Nothing changes until a fix is passed to `apply_bibliography_fix`:\n\
             refs.bib:4: “b” is the same work as “a”, on line 1 of refs.bib. Fix \
             {\"type\":\"merge\",\"value\":{\"remove\":\"b\",\"keep\":\"a\"}}: takes out “b” and cites “a” in its \
             place.\nrefs.bib:9: “c” is never cited."
        );
    }

    #[test]
    fn a_tagging_report_reads_with_what_stands_in_the_way_its_packages_and_its_graphics() {
        let report = json!({
            "tagging": "ownKeys",
            "problems": [{ "text": "This LaTeX is too old." }],
            "packages": [
                { "name": "bidi", "status": "noSupport", "file": "main.tex", "line": 3 },
                { "name": "caption", "status": "currentlyIncompatible", "file": "pre.tex", "line": 1 },
            ],
            "figures": [
                { "kind": "tikz", "file": "fig.tex", "line": 2 },
                { "kind": "picture", "file": "fig.tex", "line": 9 },
            ],
            "listRead": "2026-12-10",
            "listThrough": "esint",
        });
        assert_eq!(
            tagging(&report),
            "The main file sets tagging with its own testphase or tagging-setup keys, which TeXLocal leaves as they \
             are.\nThis LaTeX is too old.\n2 packages the document loads don’t work with tagging, by TeXLocal’s copy \
             of the LaTeX Project’s tagging-status list, read on 2026-12-10:\n  bidi (main.tex:3): not supported, and \
             not expected to be\n  caption (pre.tex:1): not compatible yet; an update is expected\nThe copy holds the \
             list’s packages in name order only as far as “esint”: a package named after that isn’t checked here. \
             The whole list is at https://latex3.github.io/tagging-project/tagging-status/.\n2 graphics have no \
             alternative text. Give each `alt={…}` in its options, or `artifact` if it is decoration:\n  fig.tex:2: a \
             TikZ picture\n  fig.tex:9: a picture environment"
        );
        let clear = json!({ "tagging": "on", "problems": [], "packages": [], "figures": [], "listRead": "2027-01-05" });
        assert_eq!(
            tagging(&clear),
            "Tagging is on: the main file asks LaTeX to tag the PDF.\nNo package the document loads is in TeXLocal’s \
             copy of the LaTeX Project’s tagging-status list, read on 2027-01-05.\nEvery graphic has alternative text \
             or is marked as decoration."
        );
    }

    #[test]
    fn a_page_count_reads_beside_the_build_against_its_limit() {
        let last = json!({ "ok": true, "stopped": false, "durationMs": 1200, "errors": 0, "warnings": 1, "badBoxes": 0 });
        let over = json!({
            "compiling": false, "outdated": false, "last": last,
            "pages": 12, "pageLimit": { "limit": 10, "over": 2 },
        });
        assert_eq!(
            build(&over),
            "The last build succeeded after 1.2 s, with 0 errors, 1 warning and 0 bad boxes. The PDF has 12 pages, 2 \
             over the limit of 10."
        );
        let reopened = json!({
            "compiling": false, "outdated": false, "last": null,
            "pages": 1, "pageLimit": { "limit": 10, "over": 0 },
        });
        assert_eq!(
            build(&reopened),
            "Not built since the project opened. The PDF has 1 page, within the limit of 10."
        );
        let unlimited = json!({ "compiling": true, "pages": 3, "pageLimit": null });
        assert_eq!(build(&unlimited), "Compiling now. The PDF has 3 pages.");
    }

    #[test]
    fn an_import_says_what_it_added_under_which_keys_and_what_was_there() {
        let imported = json!({
            "file": "refs.bib", "added": ["knuth1984a"], "edits": null,
            "renamed": [{ "from": "knuth1984", "to": "knuth1984a" }],
            "skipped": [{ "key": "w", "inBibliography": "watson" }],
        });
        assert_eq!(
            references_imported("/lib.ris", &imported),
            "Added 1 reference to refs.bib, to cite by these keys: knuth1984a.\nKeys the bibliography used \
             already were changed: knuth1984 to knuth1984a.\nrefs.bib has 1 of them already, under its own keys: \
             w as watson."
        );
    }

    #[test]
    fn a_pdf_says_what_to_add_or_find_it_by() {
        let both = json!({ "id": "2106.01234", "title": "A Paper" });
        assert_eq!(
            in_pdf("/p.pdf", &both),
            "/p.pdf gives the arXiv identifier 2106.01234 and the title “A Paper”. Add it with `add_reference` and \
             2106.01234."
        );
        let titled = json!({ "id": null, "title": "A Paper" });
        assert_eq!(
            in_pdf("/p.pdf", &titled),
            "/p.pdf gives no DOI or arXiv identifier, but its title is “A Paper”: find it with `find_reference`."
        );
    }

    #[test]
    fn a_comparison_marks_lines_taken_out_and_put_in() {
        let lines = json!([
            { "type": "skipped", "value": 4 },
            { "type": "same", "value": "a" },
            { "type": "removed", "value": "b" },
            { "type": "added", "value": "c" },
        ]);
        assert_eq!(
            compared("1", "x.tex", &lines),
            "x.tex from version 1 to now, with - for lines taken out and + for lines put in:\n  … 4 lines the \
             same\n  a\n- b\n+ c"
        );
        let same = json!([{ "type": "same", "value": "a" }]);
        assert_eq!(
            compared("1", "x.tex", &same),
            "x.tex is as version 1 has it."
        );
    }
}
