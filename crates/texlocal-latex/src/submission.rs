//! A document made ready to send to a journal: one file with what it reads in written into it and its comments taken
//! out, the project's files it uses, and what in it would give an anonymous submission away.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;

use crate::facts::{Input, bibliography, joined, listed};
use crate::message::Message;
use crate::messages;
use crate::project::INPUT_DEPTH;
use crate::syntax::headings::LEVELS;
use crate::syntax::scan::{Group, Scanner, Visit, blank_line, braced, environment_name, tex_space};
use crate::syntax::{Text, command_name_ends, is};
use crate::utf16;

/// The name as given, then the extensions pdfLaTeX's `graphicx` tries, in order.
const GRAPHICS: &[&str] = &[
    "", ".pdf", ".png", ".jpg", ".mps", ".jpeg", ".jbig2", ".jb2", ".eps",
];

static ACKNOWLEDGEMENTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(acknowledge?ments?|acks?)\s*$").unwrap());
static ANONYMOUS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^anonymous(?:\s+author(?:s|\(s\))?)?$").unwrap());
static PDF_AUTHOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"pdfauthor\s*=\s*(\{[^{}]*\}|[^,\]}]*)").unwrap());
static HOME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:/Users|/home)/[^/\s{}\\]+/|(?i:[a-z]:[\\/]Users[\\/][^\\/\s{}]+[\\/])").unwrap()
});

pub struct Flattened {
    pub text: String,
    /// The files read in, the main file first.
    pub files: Vec<String>,
    /// The inputs left as they are written: those that aren't files of the project and those that would read
    /// themselves in.
    pub left: Vec<String>,
}

/// The main file with each `\input`, `\include` and `\subfile` replaced by the text of the file it names, found as
/// the build finds it, and so on in what they read in. An `\include` keeps its page breaks as a `\clearpage` on each
/// side, and one that the main file's `\includeonly` leaves out is a `\clearpage` alone; an `\includeonly` that isn't
/// a list of plain names is ignored. A `\subfile` brings in the body of its document, without its preamble. A file
/// read in ends at its `\endinput`, which here would end the whole document.
///
/// What the `import` package's commands bring in is read in by that package's rules. A graphic or a package that an
/// imported file names from a folder it is read from is then named from the project's folder, as `found` gives a
/// path that is a file; a bibliography is left as written, since BibTeX and Biber look from the project's folder
/// whatever reads the file that names it.
pub fn flattened(
    main: &str,
    read: impl Fn(&str) -> Option<String>,
    found: impl Fn(&str) -> Option<String>,
) -> Flattened {
    let mut flattening = Flattening {
        read,
        found,
        files: vec![main.to_owned()],
        left: Vec::new(),
        only: None,
    };
    let source = (flattening.read)(main).unwrap_or_default();
    let text = flattening.expand(&source, false, &mut vec![main.to_owned()], &[]);
    Flattened {
        text,
        files: flattening.files,
        left: flattening.left,
    }
}

struct Flattening<R, F> {
    read: R,
    found: F,
    files: Vec<String>,
    left: Vec<String>,
    only: Option<Vec<String>>,
}

impl<R: Fn(&str) -> Option<String>, F: Fn(&str) -> Option<String>> Flattening<R, F> {
    /// A file's text with what it reads in, when it is read with `within` as the folders imports around it read
    /// from, the nearest first.
    fn expand(
        &mut self,
        source: &str,
        body: bool,
        reading: &mut Vec<String>,
        within: &[String],
    ) -> String {
        let text = Text::new(source);
        let mut found = Inputs {
            text: &text,
            inputs: Vec::new(),
            named: Vec::new(),
            only: None,
            body: None,
            end: None,
        };
        Scanner::whole(&text.units, &mut found);
        if reading.len() == 1 {
            self.only = found.only;
        }
        let mut span = found.body.filter(|_| body).unwrap_or(0..text.units.len());
        if let Some(end) = found.end.filter(|_| reading.len() > 1) {
            span.end = span.end.min(end);
        }
        let mut changes = Vec::new();
        for (command, input, range) in found.inputs {
            if span.contains(&range.start)
                && let Some(mut content) = self.read_in(&command, &input, reading, within)
            {
                let after = text.units[range.end..].iter().find(|&&u| !tex_space(u));
                if after.is_some_and(|&u| !is(u, '\n')) {
                    content.push('\n');
                }
                changes.push((range, content));
            }
        }
        let named = found.named.into_iter();
        for (at, graphic) in named.filter(|(at, _)| span.contains(&at.start)) {
            let name = utf16::lossy(&text.units[at.clone()]);
            changes.extend(self.moved(&name, graphic, within).map(|path| (at, path)));
        }
        changes.sort_by_key(|(range, _)| range.start);
        let (mut expanded, mut at) = (String::new(), span.start);
        for (range, with) in changes {
            if range.start < at || range.end > span.end {
                continue;
            }
            expanded.push_str(&utf16::lossy(&text.units[at..range.start]));
            expanded.push_str(&with);
            at = range.end;
        }
        expanded.push_str(&utf16::lossy(&text.units[at..span.end]));
        expanded
    }

    /// The text an input command is replaced by, or none to leave it as it is.
    fn read_in(
        &mut self,
        command: &str,
        input: &Input,
        reading: &mut Vec<String>,
        within: &[String],
    ) -> Option<String> {
        let (name, _) = input.named(within);
        if name.contains(['\\', '#']) {
            return None;
        }
        let include = matches!(command, "include" | "includefrom" | "subincludefrom");
        let only = self.only.as_ref();
        if include && only.is_some_and(|only| !only.contains(&name)) {
            return Some("\\clearpage".to_owned());
        }
        let read = |rel: &str| {
            let rel = crate::segments(rel)?.join("/");
            (self.read)(&rel).map(|source| (rel, source))
        };
        let Some(((rel, source), folders)) = input
            .resolve(within, read)
            .filter(|((rel, _), _)| reading.len() < INPUT_DEPTH && !reading.contains(rel))
        else {
            self.left.push(name);
            return None;
        };
        if !self.files.contains(&rel) {
            self.files.push(rel.clone());
        }
        reading.push(rel);
        let expanded = self.expand(&source, command == "subfile", reading, &folders);
        reading.pop();
        // A file's last line ends in a space, as every line does: the line end after the command gives it, or the
        // line break put in after the text.
        let body = expanded.strip_suffix('\n').unwrap_or(&expanded);
        let body = body.strip_suffix('\r').unwrap_or(body);
        Some(match include {
            true => format!("\\clearpage\n{body}\n\\clearpage"),
            false => body.to_owned(),
        })
    }

    /// The path from the project's folder of a graphic or a package that an imported file names from a folder it is
    /// read from, or none when the name is right as it is written. TeX tries each name the file may have in turn,
    /// in the folders the imports read from, the nearest first, then in the project's.
    fn moved(&self, name: &str, graphic: bool, within: &[String]) -> Option<String> {
        if within.is_empty() || name.contains(['\\', '#']) {
            return None;
        }
        let extensions = if graphic { GRAPHICS } else { &[".sty"] };
        let folders = within.iter().map(String::as_str).chain([""]);
        let (folder, _) = asset(name, extensions, folders, &self.found)?;
        let path = joined(folder, name);
        let path = crate::segments(&path)?.join("/");
        (!folder.is_empty() && path != name).then_some(path)
    }
}

/// TeX tries each extension in all search folders before moving on to the next.
fn asset<'a>(
    name: &str,
    extensions: &[&str],
    folders: impl Iterator<Item = &'a str> + Clone,
    found: &dyn Fn(&str) -> Option<String>,
) -> Option<(&'a str, String)> {
    extensions.iter().find_map(|extension| {
        let file = format!("{name}{extension}");
        folders
            .clone()
            .find_map(|folder| found(&joined(folder, &file)).map(|path| (folder, path)))
    })
}

struct Inputs<'a> {
    text: &'a Text,
    inputs: Vec<(String, Input, Range<usize>)>,
    // Where each graphic and each package is named, and whether it is a graphic.
    named: Vec<(Range<usize>, bool)>,
    only: Option<Vec<String>>,
    body: Option<Range<usize>>,
    // Where an `\endinput` with nothing after it on its line is.
    end: Option<usize>,
}

impl Visit for Inputs<'_> {
    fn closed(&mut self, group: &Group, close: Range<usize>) {
        if self.body.is_none()
            && group.environment() == Some("document")
            && let Some((_, start)) =
                environment_name(&self.text.units, group.open + r"\begin".len())
        {
            self.body = Some(start..close.start);
        }
    }

    fn command(&mut self, name: &str, start: usize, name_end: usize) {
        if self.body.is_some() {
            return;
        }
        let units = &self.text.units;
        match name {
            _ if let Some((input, end)) = Input::read(self.text, name, name_end) => {
                self.inputs.push((name.to_owned(), input, start..end));
            }
            "includegraphics" | "usepackage" | "RequirePackage" => {
                let graphic = name == "includegraphics";
                let names = listed(units, name_end, !graphic).into_iter();
                self.named.extend(names.map(|at| (at, graphic)));
            }
            "endinput" => {
                let rest = &units[name_end..self.text.around(name_end).end];
                let next = rest.iter().find(|&&u| !tex_space(u));
                if next.is_none_or(|&u| is(u, '%')) {
                    self.end.get_or_insert(start);
                }
            }
            // It was in a condition, which TeX may pass over.
            "fi" => self.end = None,
            "includeonly" => {
                let names = listed(units, name_end, true).into_iter();
                let names: Vec<String> = names.map(|at| utf16::lossy(&units[at])).collect();
                self.only = (!names.iter().any(|name| name.contains(['\\', '#']))).then_some(names);
            }
            _ => {}
        }
    }
}

/// The text without its comments, as the scanner finds them: not `\%`, nor in verbatim. A line that is only a comment
/// goes whole. A comment after text leaves its `%`, which keeps TeX from reading the line's end as a space, unless a
/// space or a command's name comes before it, after which TeX reads no space there anyway. A `comment` environment
/// goes too, with what follows it on its last line, unless the text defines its own.
pub fn without_comments(source: &str) -> String {
    let text = Text::new(source);
    let mut comments = Comments {
        text: &text,
        cuts: Vec::new(),
        own: false,
    };
    Scanner::whole(&text.units, &mut comments);
    let (mut kept, mut at) = (String::new(), 0);
    for cut in comments.cuts {
        // A comment can follow a `comment` environment on its last line.
        if cut.start < at {
            continue;
        }
        kept.push_str(&utf16::lossy(&text.units[at..cut.start]));
        at = cut.end;
    }
    kept.push_str(&utf16::lossy(&text.units[at..]));
    kept
}

struct Comments<'a> {
    text: &'a Text,
    cuts: Vec<Range<usize>>,
    // Whether the text defines a `comment` environment.
    own: bool,
}

impl Visit for Comments<'_> {
    fn command(&mut self, name: &str, _: usize, name_end: usize) {
        let named = || braced(&self.text.units, name_end).0;
        self.own |= name.ends_with("nvironment") && named().is_some_and(|(of, _)| of == "comment");
    }

    fn comment(&mut self, from: usize, _: usize) {
        let line = self.text.around(from);
        let before = &self.text.units[line.start..from];
        let code = before.len() - before.iter().rev().take_while(|&&u| tex_space(u)).count();
        self.cuts.push(if code == 0 {
            line.start..line.next
        } else if code < before.len() || command_name_ends(&before[..code]) {
            line.start + code..line.end
        } else {
            from + 1..line.end
        });
    }

    fn literal(&mut self, open: usize, close: Range<usize>) {
        let units = &self.text.units;
        let named = environment_name(units, open + r"\begin".len());
        if !self.own && named.is_some_and(|(name, _)| utf16::lossy(name) == "comment") {
            let (first, last) = (self.text.around(open), self.text.around(close.start));
            self.cuts.push(match blank_line(&units[first.start..open]) {
                true => first.start..last.next,
                false => open..last.end,
            });
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(rename = "AnonymityFinding")]
pub struct Finding {
    // The file it is in, which `anonymity` leaves to its caller.
    pub file: String,
    pub line: u32,
    pub message: Message,
}

/// What in a file would give an anonymous submission away, outside its comments: authors named, `\thanks`, where the
/// authors are or how to reach them, acknowledgements, the authors in the PDF's properties and a home folder's name.
pub fn anonymity(source: &str) -> Vec<Finding> {
    let text = Text::new(source);
    let mut found = Giveaways {
        text: &text,
        found: Vec::new(),
        comments: Vec::new(),
    };
    Scanner::whole(&text.units, &mut found);
    let mut findings = found.found;
    let comments = found.comments;
    let mut code = text.units;
    for comment in comments {
        code[comment].fill(u16::from(b' '));
    }
    findings.extend(written_out(&utf16::lossy(&code)));
    findings.sort_by_key(|finding| finding.line);
    findings
}

/// What in a file the copy takes as it is would give an anonymous submission away, in its comments too, which go
/// with it: the authors in the PDF's properties and a home folder's name. Its commands aren't read: a class or a
/// package defines `\author` and `\thanks`, and the authors a bibliography names are those of the works it lists.
pub fn anonymity_as_is(source: &str) -> Vec<Finding> {
    written_out(source).collect()
}

/// The authors in the PDF's properties and a home folder's name, on each line that has one.
fn written_out(text: &str) -> impl Iterator<Item = Finding> {
    text.lines().enumerate().flat_map(|(index, line)| {
        let named = PDF_AUTHOR
            .captures_iter(line)
            .filter(|found| !found[1].trim_matches(['{', '}', ' ', '\t']).is_empty());
        let named = named.map(|_| messages::pdf_author());
        // A path that starts inside a word is the rest of a web address: example.org/home/news/.
        let apart = |home: &regex::Match| {
            !line[..home.start()]
                .ends_with(|before: char| before.is_alphanumeric() || before == '.')
        };
        let homes = HOME.find_iter(line).filter(apart);
        let homes = homes.map(|home| messages::home_folder(home.as_str()));
        named
            .chain(homes)
            .map(move |message| finding(index, message))
    })
}

fn finding(index: usize, message: Message) -> Finding {
    Finding {
        file: String::new(),
        line: index as u32 + 1,
        message,
    }
}

struct Giveaways<'a> {
    text: &'a Text,
    found: Vec<Finding>,
    comments: Vec<Range<usize>>,
}

impl Visit for Giveaways<'_> {
    fn comment(&mut self, from: usize, to: usize) {
        self.comments.push(from..to);
    }

    fn command(&mut self, name: &str, start: usize, name_end: usize) {
        let units = &self.text.units;
        let argument = || {
            braced(units, name_end)
                .0
                .map(|(text, _)| text.trim().to_owned())
        };
        let given = || argument().is_some_and(|text| !text.is_empty());
        let message = match name {
            "author" | "authorsnames" | "authorrunning" => argument()
                .filter(|author| !author.is_empty() && !ANONYMOUS.is_match(author))
                .map(|_| messages::authors_named()),
            "thanks" => given().then(messages::thanks_note),
            "affiliation"
            | "affil"
            | "address"
            | "email"
            | "institute"
            | "institution"
            | "orcid"
            | "ead"
            | "authorsaffiliations"
            | "authornote" => given().then(|| messages::where_authors_are(name)),
            "acknowledgments" | "acknowledgements" => Some(messages::acknowledgements()),
            "begin" => environment_name(units, name_end)
                .filter(|(environment, _)| ACKNOWLEDGEMENTS.is_match(&utf16::lossy(environment)))
                .map(|_| messages::acknowledgements()),
            _ if LEVELS.iter().any(|(level, _)| *level == name) => argument()
                .filter(|title| ACKNOWLEDGEMENTS.is_match(title))
                .map(|_| messages::acknowledgements()),
            _ => None,
        };
        if let Some(message) = message {
            self.found
                .push(finding(self.text.line_index(start as u32), message));
        }
    }
}

/// The project's files a document uses, each once, as `found` gives a path that is one: the classes, packages and
/// bibliography styles it loads that are files of the project, its bibliographies, the files it sets as code, and the
/// graphics it shows, looked for in the project's folder, then where `\graphicspath` says, with the extensions
/// pdfLaTeX tries.
pub fn used_files(source: &str, found: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let text = Text::new(source);
    let mut uses = Uses {
        text: &text,
        found: &found,
        ended: false,
        graphics: Vec::new(),
        folders: Vec::new(),
        named: Vec::new(),
    };
    Scanner::whole(&text.units, &mut uses);
    let mut seen = std::collections::HashSet::new();
    uses.named
        .into_iter()
        .chain(uses.graphics)
        .filter(|file| seen.insert(file.clone()))
        .collect()
}

struct Uses<'a> {
    text: &'a Text,
    found: &'a dyn Fn(&str) -> Option<String>,
    ended: bool,
    graphics: Vec<String>,
    folders: Vec<String>,
    named: Vec<String>,
}

impl Visit for Uses<'_> {
    fn closed(&mut self, group: &Group, _: Range<usize>) {
        self.ended |= group.environment() == Some("document");
    }

    fn command(&mut self, command: &str, _: usize, name_end: usize) {
        if self.ended {
            return;
        }
        let list = match command {
            "bibliography" | "usepackage" | "RequirePackage" => true,
            "graphicspath" => {
                self.folders.clear();
                false
            }
            "includegraphics" | "includepdf" | "addbibresource" | "bibliographystyle"
            | "documentclass" | "lstinputlisting" | "verbatiminput" | "VerbatimInput" => false,
            _ => return,
        };
        let units = &self.text.units;
        let names = listed(units, name_end, list).into_iter();
        let names = names.map(|at| utf16::lossy(&units[at]));
        for name in names.filter(|name| !name.contains(['\\', '#'])) {
            let named = match command {
                "includegraphics" | "includepdf" => {
                    let folders = [""]
                        .into_iter()
                        .chain(self.folders.iter().map(String::as_str));
                    let graphic = asset(&name, GRAPHICS, folders, self.found);
                    self.graphics.extend(graphic.map(|(_, path)| path));
                    continue;
                }
                "graphicspath" => {
                    let folders = name.split(['{', '}']).map(str::trim);
                    let folders = folders.filter(|folder| !folder.is_empty());
                    self.folders.extend(folders.map(str::to_owned));
                    continue;
                }
                "bibliography" => (self.found)(&bibliography(name)),
                "bibliographystyle" => (self.found)(&format!("{name}.bst")),
                "documentclass" => (self.found)(&format!("{name}.cls")),
                "usepackage" | "RequirePackage" => (self.found)(&format!("{name}.sty")),
                _ => (self.found)(&name),
            };
            self.named.extend(named);
        }
    }
}
