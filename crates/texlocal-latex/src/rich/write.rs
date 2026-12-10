use super::{Block, Inline};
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

/// Blocks as LaTeX, a blank line between each.
pub fn latex(blocks: &[Block], options: &Options) -> String {
    let blocks = blocks.iter().map(|block| self::block(block, options));
    blocks.collect::<Vec<_>>().join("\n\n")
}

fn block(block: &Block, options: &Options) -> String {
    match block {
        Block::Heading { level, inlines } => {
            let command = HEADINGS[(*level).clamp(1, 5) as usize - 1];
            format!("\\{command}{{{}}}", self::inlines(inlines, options))
        }
        Block::Paragraph(inlines) => self::inlines(inlines, options),
        Block::List { ordered, items } => {
            let items = items.iter().map(|blocks| item(blocks, options));
            let name = if *ordered { "enumerate" } else { "itemize" };
            environment(name, &items.collect::<Vec<_>>().join("\n"))
        }
        Block::Quote(blocks) => environment("quote", &latex(blocks, options)),
        Block::Code(code) => format!("\\begin{{verbatim}}\n{code}\n\\end{{verbatim}}"),
        Block::Table(table) => {
            let cells =
                |row: &Vec<Vec<Inline>>| row.iter().map(|cell| inlines(cell, options)).collect();
            let rows: Vec<_> = table.rows.iter().map(cells).collect();
            tabular(&rows, table.header, options.booktabs)
        }
        Block::Math(tex) => format!("\\[\n{INDENT}{}\n\\]", hanging(tex.trim(), INDENT)),
        Block::Image { path, caption } => {
            let mut lines = vec![
                "\\centering".to_owned(),
                format!("\\includegraphics{{{path}}}"),
            ];
            if !caption.is_empty() {
                lines.push(format!("\\caption{{{}}}", inlines(caption, options)));
            }
            environment("figure", &lines.join("\n"))
        }
    }
}

/// An item's paragraphs a blank line apart, a list inside it on the next line.
fn item(blocks: &[Block], options: &Options) -> String {
    let mut item = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            let list = matches!(block, Block::List { .. });
            item.push_str(if list { "\n" } else { "\n\n" });
        }
        item.push_str(&self::block(block, options));
    }
    format!("\\item {}", hanging(&item, INDENT))
}

fn environment(name: &str, body: &str) -> String {
    let body = hanging(body, INDENT);
    format!("\\begin{{{name}}}\n{INDENT}{body}\n\\end{{{name}}}")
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

fn inlines(inlines: &[Inline], options: &Options) -> String {
    inlines
        .iter()
        .map(|inline| self::inline(inline, options))
        .collect()
}

fn inline(inline: &Inline, options: &Options) -> String {
    let command = |name: &str, inner: &[Inline]| format!("\\{name}{{{}}}", inlines(inner, options));
    match inline {
        Inline::Text(text) => escaped(text),
        Inline::Emphasis(inner) => command("emph", inner),
        Inline::Strong(inner) => command("textbf", inner),
        Inline::Underline(inner) => command("underline", inner),
        Inline::Superscript(inner) => command("textsuperscript", inner),
        Inline::Subscript(inner) => command("textsubscript", inner),
        Inline::Code(code) => format!("\\texttt{{{}}}", escaped(code)),
        Inline::Link { url, inlines } => match inlines.as_slice() {
            [Inline::Text(text)] if text == url => format!("\\url{{{}}}", escaped_url(url)),
            _ => command(&format!("href{{{}}}", escaped_url(url)), inlines),
        },
        Inline::Footnote(blocks) => format!("\\footnote{{{}}}", latex(blocks, options)),
        Inline::Math(tex) => format!("${tex}$"),
        Inline::LineBreak => "\\\\\n".to_owned(),
        Inline::Cite(keys) => format!("\\cite{{{}}}", keys.join(",")),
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
