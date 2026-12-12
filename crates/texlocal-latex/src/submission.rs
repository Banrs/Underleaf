//! A document made ready to send to a journal: one file with what it reads in written into it and its comments taken
//! out, the project's files it uses, and what in it would give an anonymous submission away.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;

use crate::facts::{INPUTS, Input, joined, listed};
use crate::message::Message;
use crate::messages;
use crate::project::INPUT_DEPTH;
use crate::syntax::headings::LEVELS;
use crate::syntax::scan::{Scanner, Visit, braced, environment_name, tex_space};
use crate::syntax::{Text, is, letter};
use crate::utf16;

/// The extensions pdfLaTeX's `graphicx` tries, in its order, for a graphic named without one.
const GRAPHICS: [&str; 8] = ["pdf", "png", "jpg", "mps", "jpeg", "jbig2", "jb2", "eps"];

static ACKNOWLEDGEMENTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(acknowledge?ments?|acks?)\s*$").unwrap());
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
/// a list of plain names is ignored. A `\subfile` brings in the body of its document, without its preamble.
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
        let mut found = Inputs::new(&text);
        Scanner::default().run(&text.units, text.units.len(), &[], &mut found);
        if reading.len() == 1 {
            self.only = found.only;
        }
        let span = (found.body.filter(|_| body)).unwrap_or(0..text.units.len());
        let mut changes = Vec::new();
        let inputs = found.inputs.iter();
        for (command, input, range) in inputs.filter(|(.., range)| span.contains(&range.start)) {
            let rest = &text.units[range.end..];
            let after = rest.iter().find(|&&u| !tex_space(u));
            let tail = if after.is_none_or(|&u| is(u, '\n')) {
                ""
            } else {
                "\n"
            };
            if let Some(read_in) = self.read_in(command, input, reading, within) {
                changes.push((range.clone(), read_in + tail));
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
        let mut source = None;
        let found = input.resolve(within, |rel| {
            source = (self.read)(rel);
            source.as_ref().map(|_| rel.to_owned())
        });
        let readable = |((rel, _), _): &((String, Vec<String>), String)| {
            !reading.contains(rel) && reading.len() < INPUT_DEPTH
        };
        let Some(((rel, folders), source)) = found.zip(source).filter(readable) else {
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
        if name.contains(['\\', '#']) {
            return None;
        }
        let names = match graphic {
            true => graphic_names(name),
            false => vec![format!("{name}.sty")],
        };
        let folders = within.iter().map(String::as_str).chain([""]);
        let has = |name: &String| {
            let mut folders = folders.clone();
            folders.find(|folder| (self.found)(&joined(folder, name)).is_some())
        };
        let folder = names.iter().find_map(has)?;
        let path = joined(folder, name);
        let path = crate::segments(&path)?.join("/");
        (!folder.is_empty() && path != name).then_some(path)
    }
}

/// The names a graphic's file may have, the name as written first, then with each extension pdfLaTeX tries.
fn graphic_names(graphic: &str) -> Vec<String> {
    let extended = GRAPHICS.map(|extension| format!("{graphic}.{extension}"));
    [graphic.to_owned()].into_iter().chain(extended).collect()
}

struct Inputs<'a> {
    text: &'a Text,
    inputs: Vec<(String, Input, Range<usize>)>,
    // Where each graphic and each package is named, and whether it is a graphic.
    named: Vec<(Range<usize>, bool)>,
    only: Option<Vec<String>>,
    begun: Option<usize>,
    body: Option<Range<usize>>,
}

impl<'a> Inputs<'a> {
    fn new(text: &'a Text) -> Self {
        Self {
            text,
            inputs: Vec::new(),
            named: Vec::new(),
            only: None,
            begun: None,
            body: None,
        }
    }
}

impl Visit for Inputs<'_> {
    fn command(&mut self, name: &str, start: usize, name_end: usize) {
        let units = &self.text.units;
        match name {
            _ if INPUTS.contains(&name) => {
                if let Some((input, end)) = Input::read(self.text, name, name_end) {
                    self.inputs.push((name.to_owned(), input, start..end));
                }
            }
            "includegraphics" | "usepackage" | "RequirePackage" => {
                let graphic = name == "includegraphics";
                let names = listed(units, name_end, !graphic).into_iter();
                self.named.extend(names.map(|at| (at, graphic)));
            }
            "includeonly" => {
                let names = listed(units, name_end, true).into_iter();
                let names: Vec<String> = names.map(|at| utf16::lossy(&units[at])).collect();
                self.only = (!names.iter().any(|name| name.contains(['\\', '#']))).then_some(names);
            }
            "begin" | "end" => {
                let Some((environment, after)) = environment_name(units, name_end) else {
                    return;
                };
                if utf16::lossy(environment).trim() != "document" {
                    return;
                }
                match (name, self.begun) {
                    ("begin", None) => self.begun = Some(after),
                    ("end", Some(begun)) if self.body.is_none() => self.body = Some(begun..start),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Comments(Vec<Range<usize>>);

impl Visit for Comments {
    fn comment(&mut self, from: usize, to: usize) {
        self.0.push(from..to);
    }
}

fn comments(text: &Text) -> Vec<Range<usize>> {
    let mut comments = Comments::default();
    Scanner::default().run(&text.units, text.units.len(), &[], &mut comments);
    comments.0
}

/// The text without its comments, as the scanner finds them: not `\%`, nor in verbatim. A line that is only a comment
/// goes whole. A comment after text leaves its `%`, which keeps TeX from reading the line's end as a space, unless a
/// space or a command's name comes before it, after which TeX reads no space there anyway.
pub fn without_comments(source: &str) -> String {
    let text = Text::new(source);
    let units = &text.units;
    let (mut kept, mut at) = (String::new(), 0);
    for comment in comments(&text) {
        let line = text.around(comment.start);
        let before = &units[line.start..comment.start];
        let code = before.len() - before.iter().rev().take_while(|&&u| tex_space(u)).count();
        let (cut, resume) = if code == 0 {
            (line.start, line.next)
        } else if code < before.len() || command_name_ends(&before[..code]) {
            (line.start + code, line.end)
        } else {
            (comment.start + 1, line.end)
        };
        kept.push_str(&utf16::lossy(&units[at..cut]));
        at = resume;
    }
    kept.push_str(&utf16::lossy(&units[at..]));
    kept
}

fn command_name_ends(code: &[u16]) -> bool {
    let letters = code.iter().rev().take_while(|&&u| letter(u)).count();
    let rest = &code[..code.len() - letters];
    let slashes = rest.iter().rev().take_while(|&&u| is(u, '\\')).count();
    letters > 0 && slashes % 2 == 1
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
    };
    Scanner::default().run(&text.units, text.units.len(), &[], &mut found);
    let mut findings: Vec<Finding> = (found.found.into_iter())
        .map(|(at, message)| finding(text.line_index(at as u32), message))
        .collect();
    let mut code = text.units.clone();
    for comment in comments(&text) {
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
        let author = PDF_AUTHOR
            .captures_iter(line)
            .map(|found| found[1].to_owned());
        let named = author.filter(|value| !value.trim_matches(['{', '}', ' ']).is_empty());
        let named = named.map(|_| messages::pdf_author());
        let homes = HOME
            .find_iter(line)
            .map(|home| messages::home_folder(home.as_str()));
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
    found: Vec<(usize, Message)>,
}

impl Visit for Giveaways<'_> {
    fn command(&mut self, name: &str, start: usize, name_end: usize) {
        let units = &self.text.units;
        let argument = || {
            braced(units, name_end)
                .0
                .map(|(text, _)| text.trim().to_owned())
        };
        let given = || argument().is_some_and(|text| !text.is_empty());
        let message = match name {
            "author" => argument()
                .filter(|author| !author.is_empty() && !author.to_lowercase().contains("anonym"))
                .map(|_| messages::authors_named()),
            "thanks" => given().then(messages::thanks_note),
            "affiliation" | "affil" | "address" | "email" | "institute" | "institution"
            | "orcid" => given().then(|| messages::where_authors_are(name)),
            "acknowledgments" | "acknowledgements" => Some(messages::acknowledgements()),
            "begin" => environment_name(units, name_end)
                .filter(|(environment, _)| ACKNOWLEDGEMENTS.is_match(&utf16::lossy(environment)))
                .map(|_| messages::acknowledgements()),
            _ if LEVELS.iter().any(|(level, _)| *level == name) => argument()
                .filter(|title| ACKNOWLEDGEMENTS.is_match(title))
                .map(|_| messages::acknowledgements()),
            _ => None,
        };
        self.found.extend(message.map(|message| (start, message)));
    }
}

/// The project's files a document uses, each once, as `found` gives a path that is one: the classes, packages and
/// bibliography styles it loads that are files of the project, its bibliographies, and the graphics it shows, looked
/// for in the project's folder, then where `\graphicspath` says, with the extensions pdfLaTeX tries.
pub fn used_files(source: &str, found: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let text = Text::new(source);
    let mut uses = Uses {
        text: &text,
        graphics: Vec::new(),
        folders: vec![String::new()],
        named: Vec::new(),
    };
    Scanner::default().run(&text.units, text.units.len(), &[], &mut uses);
    let Uses {
        graphics,
        folders,
        mut named,
        ..
    } = uses;
    for graphic in graphics {
        let names = graphic_names(&graphic);
        let candidates = folders
            .iter()
            .flat_map(|folder| names.iter().map(|name| joined(folder, name)));
        named.push(candidates.collect());
    }
    let mut files: Vec<String> = Vec::new();
    for candidates in named {
        let file = candidates.iter().find_map(|candidate| found(candidate));
        if let Some(file) = file.filter(|file| !files.contains(file)) {
            files.push(file);
        }
    }
    files
}

struct Uses<'a> {
    text: &'a Text,
    graphics: Vec<String>,
    folders: Vec<String>,
    // For each file named, the paths it may be, first first.
    named: Vec<Vec<String>>,
}

impl Visit for Uses<'_> {
    fn command(&mut self, command: &str, _: usize, name_end: usize) {
        let list = match command {
            "bibliography" | "usepackage" | "RequirePackage" => true,
            "includegraphics" | "graphicspath" | "addbibresource" | "bibliographystyle"
            | "documentclass" => false,
            _ => return,
        };
        let units = &self.text.units;
        let names = listed(units, name_end, list).into_iter();
        let names = names.map(|at| utf16::lossy(&units[at]));
        for name in names.filter(|name| !name.contains(['\\', '#'])) {
            let named = match command {
                "includegraphics" => {
                    self.graphics.push(name);
                    continue;
                }
                "graphicspath" => {
                    let folders = name.split(['{', '}']).map(str::trim);
                    let folders = folders.filter(|folder| !folder.is_empty());
                    self.folders.extend(folders.map(str::to_owned));
                    continue;
                }
                "bibliography" => vec![format!("{name}.bib"), name],
                "addbibresource" => vec![name],
                "bibliographystyle" => vec![format!("{name}.bst")],
                "documentclass" => vec![format!("{name}.cls")],
                _ => vec![format!("{name}.sty")],
            };
            self.named.push(named);
        }
    }
}
