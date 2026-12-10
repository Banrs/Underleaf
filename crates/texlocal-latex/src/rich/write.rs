use std::cell::Cell;

use super::{Block, Document, Inline};
use crate::syntax::INDENT;
use crate::syntax::table::tabular;

pub struct Options {
    pub booktabs: bool,
}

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
    maths: Cell<bool>,
    graphics: Cell<bool>,
    tables: Cell<bool>,
    links: Cell<bool>,
    citations: Cell<bool>,
}

struct Writer {
    booktabs: bool,
    uses: Uses,
}

/// Blocks as LaTeX, a blank line between each.
pub fn latex(blocks: &[Block], options: &Options) -> String {
    let writer = Writer {
        booktabs: options.booktabs,
        uses: Uses::default(),
    };
    self::blocks(blocks, &writer)
}

/// A document as a main file: the packages it uses, its title, its abstract and its body, and when it cites and
/// `bibliography` is so, the bibliography in `references.bib`.
pub fn document(document: &Document, bibliography: bool) -> String {
    let writer = Writer {
        booktabs: true,
        uses: Uses::default(),
    };
    let w = &writer;
    let mut front = Vec::new();
    if !document.title.is_empty() {
        let authors = document.authors.iter().map(|author| inlines(author, w));
        front.push(format!("\\title{{{}}}", inlines(&document.title, w)));
        front.push(format!(
            "\\author{{{}}}",
            authors.collect::<Vec<_>>().join(" \\and ")
        ));
        front.push(format!("\\date{{{}}}", inlines(&document.date, w)));
    }
    let mut body = Vec::new();
    if !document.title.is_empty() {
        body.push("\\maketitle".to_owned());
    }
    if !document.r#abstract.is_empty() {
        body.push(environment("abstract", &blocks(&document.r#abstract, w)));
    }
    body.push(blocks(&document.blocks, w));
    if bibliography && w.uses.citations.get() {
        body.push("\\bibliographystyle{plain}\n\\bibliography{references}".to_owned());
    }
    let packages = [
        (true, "[T1]{fontenc}"),
        (w.uses.maths.get(), "{amsmath, amssymb}"),
        (w.uses.graphics.get(), "{graphicx}"),
        (w.uses.tables.get(), "{booktabs}"),
        (w.uses.links.get(), "{hyperref}"),
    ];
    let packages = packages.iter().filter(|(used, _)| *used);
    let mut preamble = vec!["\\documentclass{article}".to_owned()];
    preamble.extend(packages.map(|(_, package)| format!("\\usepackage{package}")));
    let mut parts = vec![preamble.join("\n")];
    if !front.is_empty() {
        parts.push(front.join("\n"));
    }
    parts.push("\\begin{document}".to_owned());
    parts.extend(body.into_iter().filter(|part| !part.is_empty()));
    parts.push("\\end{document}\n".to_owned());
    parts.join("\n\n")
}

fn blocks(blocks: &[Block], w: &Writer) -> String {
    let blocks = blocks.iter().map(|block| self::block(block, w));
    blocks.collect::<Vec<_>>().join("\n\n")
}

fn block(block: &Block, w: &Writer) -> String {
    match block {
        Block::Heading { level, inlines } => {
            let command = HEADINGS[(*level).clamp(1, 5) as usize - 1];
            format!("\\{command}{{{}}}", self::inlines(inlines, w))
        }
        Block::Paragraph(inlines) => self::inlines(inlines, w).trim_matches('\n').to_owned(),
        Block::List { ordered, items } => {
            let items = items.iter().map(|blocks| item(blocks, w));
            let name = if *ordered { "enumerate" } else { "itemize" };
            environment(name, &items.collect::<Vec<_>>().join("\n"))
        }
        Block::Quote(blocks) => environment("quote", &self::blocks(blocks, w)),
        Block::Code(code) => format!("\\begin{{verbatim}}\n{code}\n\\end{{verbatim}}"),
        Block::Table(table) => {
            w.uses.tables.set(w.booktabs);
            let cells = |row: &Vec<Vec<Inline>>| row.iter().map(|cell| inlines(cell, w)).collect();
            let rows: Vec<_> = table.rows.iter().map(cells).collect();
            let tabular = tabular(&rows, table.header, w.booktabs);
            if table.caption.is_empty() {
                return tabular;
            }
            let caption = format!("\\caption{{{}}}", inlines(&table.caption, w));
            environment("table", &format!("\\centering\n{caption}\n{tabular}"))
        }
        Block::Math(tex) => display(tex, w),
        Block::Image { path, caption } => {
            w.uses.graphics.set(true);
            let mut lines = vec![
                "\\centering".to_owned(),
                format!("\\includegraphics{{{path}}}"),
            ];
            if !caption.is_empty() {
                lines.push(format!("\\caption{{{}}}", inlines(caption, w)));
            }
            environment("figure", &lines.join("\n"))
        }
        Block::Raw(tex) => tex.clone(),
    }
}

/// An item's paragraphs a blank line apart, a list inside it on the next line.
fn item(blocks: &[Block], w: &Writer) -> String {
    let mut item = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            let list = matches!(block, Block::List { .. });
            item.push_str(if list { "\n" } else { "\n\n" });
        }
        item.push_str(&self::block(block, w));
    }
    format!("\\item {}", hanging(&item, INDENT))
}

fn environment(name: &str, body: &str) -> String {
    let body = hanging(body, INDENT);
    format!("\\begin{{{name}}}\n{INDENT}{body}\n\\end{{{name}}}")
}

fn display(tex: &str, w: &Writer) -> String {
    w.uses.maths.set(true);
    format!("\\[\n{INDENT}{}\n\\]", hanging(tex.trim(), INDENT))
}

/// `text` with `indent` before every line after its first, blank lines left empty.
pub(crate) fn hanging(text: &str, indent: &str) -> String {
    let lines = text.split('\n').enumerate().map(|(index, line)| {
        if index == 0 || line.is_empty() {
            line.to_owned()
        } else {
            format!("{indent}{line}")
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn inlines(inlines: &[Inline], w: &Writer) -> String {
    inlines
        .iter()
        .map(|inline| self::inline(inline, w))
        .collect()
}

fn inline(inline: &Inline, w: &Writer) -> String {
    let command = |name: &str, inner: &[Inline]| format!("\\{name}{{{}}}", inlines(inner, w));
    match inline {
        Inline::Text(text) => escaped(text),
        Inline::Emphasis(inner) => command("emph", inner),
        Inline::Strong(inner) => command("textbf", inner),
        Inline::Underline(inner) => command("underline", inner),
        Inline::Superscript(inner) => command("textsuperscript", inner),
        Inline::Subscript(inner) => command("textsubscript", inner),
        Inline::Code(code) => format!("\\texttt{{{}}}", escaped(code)),
        Inline::Link { url, inlines } => {
            w.uses.links.set(true);
            match inlines.as_slice() {
                [Inline::Text(text)] if text == url => format!("\\url{{{}}}", escaped_url(url)),
                _ => command(&format!("href{{{}}}", escaped_url(url)), inlines),
            }
        }
        Inline::Footnote(blocks) => format!("\\footnote{{{}}}", self::blocks(blocks, w)),
        Inline::Math(tex) => {
            w.uses.maths.set(true);
            format!("${tex}$")
        }
        Inline::DisplayMath(tex) => format!("\n{}\n", display(tex, w)),
        Inline::LineBreak => "\\\\\n".to_owned(),
        Inline::Cite(keys) => {
            w.uses.citations.set(true);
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
