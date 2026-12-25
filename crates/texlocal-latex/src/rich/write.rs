use std::collections::BTreeSet;
use std::mem::replace;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use super::glyphs::Script;
use super::glyphs::{in_pdflatex, lacking};
use super::{Block, Document, Inline};
use crate::syntax::INDENT;
use crate::syntax::catalog::CATALOG;
use crate::syntax::table::tabular;

const HEADINGS: [&str; 5] = [
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "subparagraph",
];

/// What the LaTeX written so far uses, for the preamble to load.
#[derive(Default)]
struct Uses {
    maths: bool,
    graphics: bool,
    tables: bool,
    links: bool,
    citations: bool,
}

#[derive(Default)]
struct Writer {
    booktabs: bool,
    uses: Uses,
    /// Whether what is written goes in a command's argument, where verbatim text can't.
    argument: bool,
    /// Whether footnotes are left out of what is written, as for the short form of a heading or caption.
    unnoted: bool,
    /// The texts of the footnotes in the table or float being written, which can hold only their marks.
    marked: Option<Vec<String>>,
}

impl Writer {
    /// What `write` writes where a footnote can only be marked, then a line for each mark's text. The marks are
    /// numbered from the footnote counter, which they leave alone, as LaTeX may typeset a caption twice.
    fn marking(&mut self, write: impl FnOnce(&mut Self) -> String) -> String {
        let around = self.marked.replace(Vec::new());
        let mut written = write(self);
        for text in replace(&mut self.marked, around).unwrap_or_default() {
            written.push_str(&format!(
                "\n\\stepcounter{{footnote}}\\footnotetext{{{text}}}"
            ));
        }
        written
    }

    fn footnote(&mut self, blocks: &[Block]) -> String {
        if self.unnoted {
            return String::new();
        }
        let (around, argument) = (self.marked.take(), replace(&mut self.argument, true));
        let text = self::blocks(blocks, self);
        self.argument = argument;
        let Some(mut marked) = around else {
            return format!("\\footnote{{{text}}}");
        };
        marked.push(text);
        let mark = format!(
            "\\footnotemark[\\numexpr\\value{{footnote}}+{}\\relax]",
            marked.len()
        );
        self.marked = Some(marked);
        mark
    }
}

/// Blocks as LaTeX, a blank line between each.
pub fn latex(blocks: &[Block], booktabs: bool) -> String {
    let mut writer = Writer {
        booktabs,
        ..Writer::default()
    };
    self::blocks(blocks, &mut writer)
}

// The engine a project compiles with, which a main file is written for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Engine {
    #[default]
    #[schemars(title = "pdfLaTeX")]
    Pdflatex,
    #[schemars(title = "XeLaTeX")]
    Xelatex,
    #[schemars(title = "LuaLaTeX")]
    Lualatex,
}

pub struct MainFile {
    pub text: String,
    pub engine: Engine,
    /// What its characters that Latin Modern has no glyph for are part of, each once. Latin Modern is the font
    /// XeLaTeX and LuaLaTeX start with.
    pub lacking: Vec<Script>,
}

/// The font a main file takes where it is installed, for what Latin Modern lacks. It has Greek, Cyrillic, Hebrew
/// and Arabic letters and many symbols, and no Chinese, Japanese or Korean characters.
pub const FALLBACK_FONT: &str = "FreeSerif";

/// A document as a main file: the packages it uses, its title, its abstract and its body, and when it cites and
/// `bibliography` is so, the bibliography in `references.bib`.
///
/// It is written for pdfLaTeX while pdfLaTeX's fonts have every character in it. Otherwise it is written for
/// XeLaTeX, or for LuaLaTeX when it has Hebrew or Arabic letters, which babel puts in their order there: it loads
/// `fontspec`, breaks lines of Chinese, Japanese and Korean, and takes `FALLBACK_FONT` where that is installed.
pub fn document(document: &Document, bibliography: bool) -> MainFile {
    let w = &mut Writer {
        booktabs: true,
        ..Writer::default()
    };
    let mut parts = Vec::new();
    let titled =
        !document.title.is_empty() || !document.authors.is_empty() || !document.date.is_empty();
    if titled {
        let title = inlines(&document.title, w);
        let authors = document.authors.iter().map(|author| inlines(author, w));
        let authors = authors.collect::<Vec<_>>().join(" \\and ");
        let date = inlines(&document.date, w);
        parts.push(format!(
            "\\title{{{title}}}\n\\author{{{authors}}}\n\\date{{{date}}}"
        ));
    }
    parts.push("\\begin{document}".to_owned());
    if titled {
        parts.push("\\maketitle".to_owned());
    }
    if !document.r#abstract.is_empty() {
        parts.push(environment("abstract", &blocks(&document.r#abstract, w)));
    }
    if !document.blocks.is_empty() {
        parts.push(blocks(&document.blocks, w));
    }
    if bibliography && w.uses.citations {
        parts.push("\\bibliographystyle{plain}\n\\bibliography{references}".to_owned());
    }
    parts.push("\\end{document}\n".to_owned());

    let written = || parts.iter().flat_map(|part| part.chars());
    let mut scripts = BTreeSet::new();
    let engine = if written().all(in_pdflatex) {
        Engine::Pdflatex
    } else {
        scripts.extend(written().filter_map(lacking));
        if scripts.contains(&Script::Hebrew) || scripts.contains(&Script::Arabic) {
            Engine::Lualatex
        } else {
            Engine::Xelatex
        }
    };
    let scripts: Vec<_> = scripts.into_iter().collect();
    let packages = [
        (w.uses.maths, "{amsmath, amssymb}"),
        (w.uses.graphics, "{graphicx}"),
        (w.uses.tables, "{booktabs}"),
        (w.uses.links, "{hyperref}"),
    ];
    let packages = packages.iter().filter(|(used, _)| *used);
    let mut preamble = vec!["\\documentclass{article}".to_owned()];
    preamble.extend(fonts(engine, &scripts));
    preamble.extend(packages.map(|(_, package)| format!("\\usepackage{package}")));
    parts.insert(0, preamble.join("\n"));
    MainFile {
        text: parts.join("\n\n"),
        engine,
        lacking: scripts,
    }
}

/// The preamble's lines that set up the engine's fonts for a text that lacks glyphs for `scripts` in Latin Modern.
fn fonts(engine: Engine, scripts: &[Script]) -> Vec<String> {
    if engine == Engine::Pdflatex {
        return vec!["\\usepackage[T1]{fontenc}".to_owned()];
    }
    let has = |script: Script| scripts.contains(&script);
    let mut lines = vec!["\\usepackage{fontspec}".to_owned()];
    // The language whose rules break lines of text written without spaces: Japanese when there is kana, as it
    // is written with Chinese characters too.
    let unspaced = [
        (Script::Kana, "ja", "japanese"),
        (Script::Hangul, "ko", "korean"),
        (Script::Han, "zh", "chinese"),
    ];
    let unspaced = unspaced.iter().find(|(script, ..)| has(*script));
    if engine == Engine::Lualatex {
        // babel orders text written from right to left among the rest, and changes language at its letters.
        lines.push("\\usepackage[bidi=basic]{babel}".to_owned());
        let named = [(Script::Hebrew, "hebrew"), (Script::Arabic, "arabic")];
        let named = named.iter().filter(|(script, _)| has(*script));
        let languages = named.map(|(_, name)| *name);
        for language in languages.chain(unspaced.map(|(.., name)| *name)) {
            lines.push(format!(
                "\\babelprovide[import, onchar=ids fonts]{{{language}}}"
            ));
        }
    } else if let Some((_, locale, _)) = unspaced {
        lines.push(format!("\\XeTeXlinebreaklocale \"{locale}\""));
        lines.push("\\XeTeXlinebreakskip = 0pt plus 1pt".to_owned());
    }
    let spaced = |script: &Script| !matches!(script, Script::Han | Script::Kana | Script::Hangul);
    if scripts.iter().any(spaced) {
        lines.push(
            "% Latin Modern lacks some of this text's characters: name a font that has them."
                .to_owned(),
        );
        lines.push(format!(
            "\\IfFontExistsTF{{{FALLBACK_FONT}}}{{\\setmainfont{{{FALLBACK_FONT}}}}}{{%\n  \\IfFontExistsTF{{{FALLBACK_FONT}.otf}}{{\\setmainfont{{{FALLBACK_FONT}.otf}}}}{{}}}}"
        ));
    } else if !scripts.is_empty() {
        lines.push(
            "% Latin Modern lacks this text's characters: name a font that has them.".to_owned(),
        );
        lines.push("% \\setmainfont{}".to_owned());
    }
    lines
}

fn blocks(blocks: &[Block], w: &mut Writer) -> String {
    let blocks = blocks.iter().map(|block| self::block(block, w));
    blocks.collect::<Vec<_>>().join("\n\n")
}

fn block(block: &Block, w: &mut Writer) -> String {
    match block {
        Block::Heading { level, inlines } => {
            let command = HEADINGS[(*level).clamp(1, 5) as usize - 1];
            titled(command, inlines, w)
        }
        Block::Paragraph(inlines) => self::inlines(inlines, w).trim_matches('\n').to_owned(),
        Block::List { ordered, items } => {
            let items = items.iter().map(|blocks| item(blocks, w));
            let name = if *ordered { "enumerate" } else { "itemize" };
            environment(name, &items.collect::<Vec<_>>().join("\n"))
        }
        Block::Quote(blocks) => environment("quote", &self::blocks(blocks, w)),
        Block::Code(code) if w.argument => typed(code),
        Block::Code(code) => verbatim(code),
        Block::Table(table) => w.marking(|w| {
            w.uses.tables = w.booktabs;
            let caption = titled("caption", &table.caption, w);
            let cells = |row: &Vec<Vec<Inline>>| row.iter().map(|cell| inlines(cell, w)).collect();
            let rows: Vec<_> = table.rows.iter().map(cells).collect();
            let tabular = tabular(&rows, table.header, w.booktabs);
            if table.caption.is_empty() {
                return tabular;
            }
            environment("table", &format!("\\centering\n{caption}\n{tabular}"))
        }),
        Block::Math(tex) => display(tex, w),
        Block::Image { path, caption } => w.marking(|w| {
            w.uses.graphics = true;
            let mut lines = vec![
                "\\centering".to_owned(),
                format!("\\includegraphics{{{path}}}"),
            ];
            if !caption.is_empty() {
                lines.push(titled("caption", caption, w));
            }
            environment("figure", &lines.join("\n"))
        }),
        Block::Raw(tex) => tex.clone(),
    }
}

/// A heading or caption. One with a footnote gives its short form too, without it, as the footnote can't go where
/// that form does: the contents, a list of figures or a running head.
fn titled(command: &str, inlines: &[Inline], w: &mut Writer) -> String {
    let title = self::inlines(inlines, w);
    let unnoted = replace(&mut w.unnoted, true);
    let short = self::inlines(inlines, w);
    w.unnoted = unnoted;
    if short == title {
        format!("\\{command}{{{title}}}")
    } else {
        format!("\\{command}[{{{short}}}]{{{title}}}")
    }
}

const VERBATIM_END: &str = "\\end{verbatim}";

/// Code as verbatim text. A line holding `\end{verbatim}` would end that text where it stands, so it is set with
/// `\verb` between two runs of the rest.
fn verbatim(code: &str) -> String {
    let lines: Vec<&str> = code.split('\n').collect();
    let ends = |line: &&str| line.contains(VERBATIM_END);
    let runs = lines.chunk_by(|a, b| !ends(a) && !ends(b));
    let written = runs.map(|run| match run {
        [line] if ends(line) => {
            let pieces = line.split('|').map(|piece| match piece {
                "" => String::new(),
                piece => format!("\\verb|{piece}|"),
            });
            let line = pieces.collect::<Vec<_>>().join("\\verb+|+");
            format!("\\noindent{line}\\par")
        }
        run => format!("\\begin{{verbatim}}\n{}\n{VERBATIM_END}", run.join("\n")),
    });
    written.collect::<Vec<_>>().join("\n")
}

/// Code as lines of typewriter text, for a command's argument, where verbatim text can't go.
fn typed(code: &str) -> String {
    let lines = code.split('\n').map(|line| {
        let text = match line {
            "" => String::new(),
            line => typewriter(&line.replace([' ', '\t'], "\u{a0}")),
        };
        // TeX drops the spaces a line starts with after `\\`, and a line with nothing on it is underfull.
        let held = if line.is_empty() || line.starts_with([' ', '\t']) {
            "\\mbox{}"
        } else {
            ""
        };
        format!("{held}{text}")
    });
    format!("\\noindent{}", lines.collect::<Vec<_>>().join("\\\\\n"))
}

/// Code as typewriter text, with characters T1's fonts join when doubled kept apart: `--` as a dash, `<<` as a
/// guillemet.
fn typewriter(code: &str) -> String {
    let mut text = String::new();
    for c in escaped(code).chars() {
        if "-<>,'`".contains(c) && text.ends_with(c) {
            text.push_str("{}");
        }
        text.push(c);
    }
    format!("\\texttt{{{text}}}")
}

/// An item's paragraphs a blank line apart, a list inside it on the next line.
fn item(blocks: &[Block], w: &mut Writer) -> String {
    let mut item = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            let list = matches!(block, Block::List { .. });
            item.push_str(if list { "\n" } else { "\n\n" });
        }
        item.push_str(&self::block(block, w));
    }
    // `\item` would take a `[` after it as the start of its label.
    let gap = if item.starts_with('[') { "{} " } else { " " };
    format!("\\item{gap}{}", hanging(&item, INDENT))
}

fn environment(name: &str, body: &str) -> String {
    let body = hanging(body, INDENT);
    format!("\\begin{{{name}}}\n{INDENT}{body}\n\\end{{{name}}}")
}

fn display(tex: &str, w: &mut Writer) -> String {
    w.uses.maths = true;
    format!("\\[\n{INDENT}{}\n\\]", hanging(tex.trim(), INDENT))
}

/// `text` with `indent` before every line after its first, blank lines left empty. Lines of verbatim text, and the
/// line that ends it, are left as they are, since spaces before them would be set as part of that text.
pub(crate) fn hanging(text: &str, indent: &str) -> String {
    let mut literal: Option<String> = None;
    let lines = text.split('\n').enumerate().map(|(index, line)| {
        let kept = index == 0 || line.is_empty() || literal.is_some();
        let (from, end) = match literal.take() {
            Some(end) => (0, Some(end)),
            None => match verbatim_begun(line) {
                Some((name, after)) => (after, Some(format!("\\end{{{name}}}"))),
                None => (0, None),
            },
        };
        literal = end.filter(|end| !line[from..].contains(end.as_str()));
        if kept {
            line.to_owned()
        } else {
            format!("{indent}{line}")
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The verbatim environment a line begins, and where in the line its text starts.
fn verbatim_begun(line: &str) -> Option<(&str, usize)> {
    let begins = line.match_indices("\\begin{").filter_map(|(at, begin)| {
        let name = at + begin.len();
        let length = line[name..].find('}')?;
        Some((&line[name..name + length], name + length + 1))
    });
    let mut verbatim = begins.filter(|(name, _)| CATALOG.verbatim_environments.contains(*name));
    verbatim.next()
}

const LINE_BREAK: &str = "\\\\\n";

fn inlines(inlines: &[Inline], w: &mut Writer) -> String {
    let mut written = String::new();
    for inline in inlines {
        let next = self::inline(inline, w);
        // `\\` would take a `*` or a `[` after it, even on the next line, as its own.
        if written.ends_with(LINE_BREAK) && next.trim_start().starts_with(['*', '[']) {
            written.insert_str(written.len() - 1, "{}");
        }
        written.push_str(&next);
    }
    written
}

fn inline(inline: &Inline, w: &mut Writer) -> String {
    let mut command = |name: &str, inner: &[Inline]| format!("\\{name}{{{}}}", inlines(inner, w));
    match inline {
        Inline::Text(text) => escaped(text),
        Inline::Emphasis(inner) => command("emph", inner),
        Inline::Strong(inner) => command("textbf", inner),
        Inline::Underline(inner) => command("underline", inner),
        Inline::Superscript(inner) => command("textsuperscript", inner),
        Inline::Subscript(inner) => command("textsubscript", inner),
        Inline::Code(code) => typewriter(code),
        Inline::Link { url, inlines } => {
            w.uses.links = true;
            match inlines.as_slice() {
                [Inline::Text(text)] if text == url => format!("\\url{{{}}}", escaped_url(url)),
                _ => format!(
                    "\\href{{{}}}{{{}}}",
                    escaped_url(url),
                    self::inlines(inlines, w)
                ),
            }
        }
        Inline::Footnote(blocks) => w.footnote(blocks),
        Inline::Math(tex) => {
            w.uses.maths = true;
            format!("${tex}$")
        }
        Inline::DisplayMath(tex) => format!("\n{}\n", display(tex, w)),
        Inline::LineBreak => LINE_BREAK.to_owned(),
        Inline::Cite(keys) => {
            w.uses.citations = true;
            format!("\\cite{{{}}}", keys.join(","))
        }
        Inline::Raw(tex) => tex.clone(),
    }
}

/// Text with LaTeX's special characters escaped, and a non-breaking space as a tie.
pub(crate) fn escaped(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        match c {
            '&' | '%' | '$' | '#' | '_' | '{' | '}' => {
                escaped.push('\\');
                escaped.push(c);
            }
            '~' => escaped.push_str("\\textasciitilde{}"),
            '^' => escaped.push_str("\\textasciicircum{}"),
            '\\' => escaped.push_str("\\textbackslash{}"),
            '\u{a0}' => escaped.push('~'),
            // Spaces and breaks no font has a glyph for, as the commands that make them.
            '\u{ad}' => escaped.push_str("\\-"),
            '\u{2002}' => escaped.push_str("\\enspace{}"),
            '\u{2003}' => escaped.push_str("\\quad{}"),
            '\u{2009}' | '\u{202f}' => escaped.push_str("\\,"),
            '\u{200b}' => escaped.push_str("\\hspace{0pt}"),
            '\u{feff}' => {}
            c => escaped.push(c),
        }
    }
    escaped
}

fn escaped_url(url: &str) -> String {
    let mut escaped = String::new();
    for c in url.chars() {
        if matches!(c, '%' | '#' | '\\' | '{' | '}') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}
