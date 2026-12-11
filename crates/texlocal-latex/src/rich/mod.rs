//! Rich text as a small document model, shaped after Pandoc's, between the readers of other formats and the LaTeX
//! writer.

mod glyphs;
pub mod html;
pub mod pandoc;
pub mod write;

use std::mem::{discriminant, take};

use crate::message::Message;

/// A whole document: its body, what its metadata gives, and the kinds of thing in it the model has no place for, each
/// with how many were left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub title: Vec<Inline>,
    pub authors: Vec<Vec<Inline>>,
    pub date: Vec<Inline>,
    pub r#abstract: Vec<Block>,
    pub blocks: Vec<Block>,
    pub left_out: Vec<(Message, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    List {
        ordered: bool,
        items: Vec<Vec<Block>>,
    },
    Quote(Vec<Block>),
    Code(String),
    Table(Table),
    /// Display maths, as TeX.
    Math(String),
    Image {
        path: String,
        caption: Vec<Inline>,
    },
    /// LaTeX, written as it is.
    Raw(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String),
    Emphasis(Vec<Inline>),
    Strong(Vec<Inline>),
    Underline(Vec<Inline>),
    Superscript(Vec<Inline>),
    Subscript(Vec<Inline>),
    Code(String),
    Link {
        url: String,
        inlines: Vec<Inline>,
    },
    Footnote(Vec<Block>),
    /// Inline maths, as TeX.
    Math(String),
    /// Display maths inside a paragraph, as TeX.
    DisplayMath(String),
    LineBreak,
    /// Citation keys.
    Cite(Vec<String>),
    /// LaTeX, written as it is.
    Raw(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub rows: Vec<Vec<Vec<Inline>>>,
    pub header: bool,
    pub caption: Vec<Inline>,
}

impl Inline {
    fn children(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Inline::Emphasis(inlines)
            | Inline::Strong(inlines)
            | Inline::Underline(inlines)
            | Inline::Superscript(inlines)
            | Inline::Subscript(inlines)
            | Inline::Link { inlines, .. } => Some(inlines),
            _ => None,
        }
    }

    fn same_wrapper(&self, other: &Inline) -> bool {
        match (self, other) {
            (Inline::Link { url: a, .. }, Inline::Link { url: b, .. }) => a == b,
            _ => discriminant(self) == discriminant(other),
        }
    }
}

/// Blocks as a reader hands them over: with no empty blocks or wrappers, adjacent text and identical wrappers merged,
/// spaces moved out of wrappers, and none at the ends of a paragraph or before a line break.
pub fn normalised(blocks: Vec<Block>) -> Vec<Block> {
    blocks.into_iter().filter_map(block).collect()
}

fn block(block: Block) -> Option<Block> {
    let block = match block {
        Block::Heading { level, inlines } => Block::Heading {
            level,
            inlines: trimmed(inlines),
        },
        Block::Paragraph(inlines) => Block::Paragraph(trimmed(inlines)),
        Block::List { ordered, items } => {
            let items = items.into_iter().map(normalised);
            Block::List {
                ordered,
                items: items.filter(|item| !item.is_empty()).collect(),
            }
        }
        Block::Quote(blocks) => Block::Quote(normalised(blocks)),
        Block::Table(Table {
            rows,
            header,
            caption,
        }) => {
            let rows = rows
                .into_iter()
                .map(|row| row.into_iter().map(trimmed).collect());
            Block::Table(Table {
                rows: rows.collect(),
                header,
                caption: trimmed(caption),
            })
        }
        Block::Image { path, caption } => Block::Image {
            path,
            caption: trimmed(caption),
        },
        block => block,
    };
    let empty = match &block {
        Block::Heading { inlines, .. } | Block::Paragraph(inlines) => inlines.is_empty(),
        Block::List { items, .. } => items.is_empty(),
        Block::Quote(blocks) => blocks.is_empty(),
        Block::Code(text) | Block::Math(text) | Block::Raw(text) => text.trim().is_empty(),
        Block::Table(table) => table.rows.iter().flatten().all(Vec::is_empty),
        Block::Image { .. } => false,
    };
    (!empty).then_some(block)
}

fn trimmed(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut inlines = self::inlines(inlines);
    let breaks = |inline: &Inline| matches!(inline, Inline::LineBreak);
    inlines.drain(..inlines.iter().take_while(|inline| breaks(inline)).count());
    while inlines.last().is_some_and(breaks) {
        inlines.pop();
    }
    if let Some(Inline::Text(text)) = inlines.first_mut() {
        *text = text.trim_start().to_owned();
    }
    if let Some(Inline::Text(text)) = inlines.last_mut() {
        text.truncate(text.trim_end().len());
    }
    inlines.retain(|inline| !matches!(inline, Inline::Text(text) if text.is_empty()));
    inlines
}

fn inlines(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut merged = Vec::new();
    for inline in inlines {
        push(&mut merged, inline);
    }
    merged
}

fn push(merged: &mut Vec<Inline>, mut inline: Inline) {
    let Some(children) = inline.children() else {
        return push_leaf(merged, inline);
    };
    let mut inner = self::inlines(take(children));
    let leading = strip(inner.first_mut(), str::strip_prefix);
    let trailing = strip(inner.last_mut(), str::strip_suffix);
    inner.retain(|inline| !matches!(inline, Inline::Text(text) if text.is_empty()));
    if leading {
        push_leaf(merged, Inline::Text(" ".into()));
    }
    // A space between identical wrappers goes inside them.
    if !inner.is_empty()
        && matches!(merged.as_slice(), [.., last, Inline::Text(space)] if space == " " && last.same_wrapper(&inline))
    {
        merged.pop();
        inner.insert(0, Inline::Text(" ".into()));
    }
    let last = merged.last_mut().filter(|last| last.same_wrapper(&inline));
    if let Some(before) = last.and_then(Inline::children) {
        before.append(&mut inner);
        *before = self::inlines(take(before));
    } else if let Some(children) = inline.children()
        && !inner.is_empty()
    {
        *children = inner;
        merged.push(inline);
    }
    if trailing {
        push_leaf(merged, Inline::Text(" ".into()));
    }
}

fn push_leaf(merged: &mut Vec<Inline>, inline: Inline) {
    match (merged.last_mut(), inline) {
        (_, Inline::Text(text) | Inline::Code(text)) if text.is_empty() => {}
        // Something left out between two spaces leaves one.
        (Some(Inline::Text(last)), Inline::Text(text)) if last.ends_with(' ') => {
            last.push_str(text.strip_prefix(' ').unwrap_or(&text));
        }
        (Some(Inline::Text(last)), Inline::Text(text)) => last.push_str(&text),
        (Some(Inline::Code(last)), Inline::Code(text)) => last.push_str(&text),
        (_, Inline::Footnote(blocks)) => {
            let blocks = normalised(blocks);
            if !blocks.is_empty() {
                merged.push(Inline::Footnote(blocks));
            }
        }
        (last, inline @ (Inline::LineBreak | Inline::DisplayMath(_))) => {
            if let Some(Inline::Text(text)) = last {
                text.truncate(text.trim_end().len());
                if text.is_empty() {
                    merged.pop();
                }
            }
            merged.push(inline);
        }
        (Some(Inline::LineBreak | Inline::DisplayMath(_)), Inline::Text(text)) => {
            let text = text.trim_start();
            if !text.is_empty() {
                merged.push(Inline::Text(text.to_owned()));
            }
        }
        (_, inline) => merged.push(inline),
    }
}

/// Takes a space off one end of a text, saying whether there was one.
fn strip(inline: Option<&mut Inline>, end: fn(&str, char) -> Option<&str>) -> bool {
    let Some(Inline::Text(text)) = inline else {
        return false;
    };
    let Some(rest) = end(text, ' ') else {
        return false;
    };
    *text = rest.to_owned();
    true
}
