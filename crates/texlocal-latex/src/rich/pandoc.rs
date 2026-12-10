//! Pandoc's document tree, as `pandoc --to json` writes it for any format it reads, from Pandoc 3 on.

use std::mem::replace;

use serde_json::Value;

use super::{Block, Document, Inline, Table, normalised, trimmed};
use crate::message::Message;
use crate::messages;

/// Reads the tree, `image` giving the path an image's source is written with, or none for an image left out.
pub fn read(json: &str, image: impl FnMut(&str) -> Option<String>) -> Result<Document, Message> {
    // serde_json refuses nesting deeper than 128, which bounds the recursion below.
    let tree: Value = serde_json::from_str(json).map_err(messages::unreadable_tree)?;
    let version: Vec<u64> = list(&tree["pandoc-api-version"])
        .iter()
        .filter_map(Value::as_u64)
        .collect();
    if !version.starts_with(&[1, 23]) {
        let dotted: Vec<String> = version.iter().map(u64::to_string).collect();
        return Err(messages::old_pandoc(dotted.join(".")));
    }
    let mut reader = Reader {
        image,
        left_out: Vec::new(),
        figures: Vec::new(),
        held: 0,
        flat: false,
    };
    let meta = &tree["meta"];
    let mut title = reader.meta_inlines(&meta["title"]);
    let subtitle = reader.meta_inlines(&meta["subtitle"]);
    if !subtitle.is_empty() {
        title.push(Inline::LineBreak);
        title.extend(subtitle);
    }
    let author = &meta["author"];
    let authors: Vec<_> = match author["t"].as_str() {
        Some("MetaList") => list(&author["c"])
            .iter()
            .map(|one| reader.meta_inlines(one))
            .collect(),
        _ => vec![reader.meta_inlines(author)],
    };
    let r#abstract = reader.meta_blocks(&meta["abstract"]);
    Ok(Document {
        title: trimmed(title),
        authors: authors
            .into_iter()
            .map(trimmed)
            .filter(|a| !a.is_empty())
            .collect(),
        date: trimmed(reader.meta_inlines(&meta["date"])),
        r#abstract: normalised(r#abstract),
        blocks: normalised(reader.blocks(&tree["blocks"])),
        left_out: reader.left_out,
    })
}

struct Reader<F> {
    image: F,
    left_out: Vec<(Message, usize)>,
    /// Images read inside paragraphs, each set down as a figure after the block it is in.
    figures: Vec<Block>,
    /// How many footnotes and table cells hold what is being read, where a figure can't go.
    held: usize,
    /// Whether blocks are being run together into a line, as a table cell or a caption holds them, where a line break
    /// or display maths can't go.
    flat: bool,
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// Whether a citation's id can be a BibTeX key in `\cite`.
fn key(id: &str) -> bool {
    !id.is_empty() && !id.contains(|c: char| c.is_whitespace() || "{}%\\,#~".contains(c))
}

fn tex(format: &Value) -> bool {
    matches!(format.as_str(), Some("tex" | "latex"))
}

impl<F: FnMut(&str) -> Option<String>> Reader<F> {
    fn leave_out(&mut self, what: Message) {
        match self.left_out.iter_mut().find(|(kind, _)| *kind == what) {
            Some((_, count)) => *count += 1,
            None => self.left_out.push((what, 1)),
        }
    }

    fn raw(&mut self, format: &Value) {
        let format = format.as_str().unwrap_or_default();
        let named = if format.starts_with("html") {
            "HTML"
        } else {
            format
        };
        self.leave_out(messages::raw(named));
    }

    fn held<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        self.held += 1;
        let read = read(self);
        self.held -= 1;
        read
    }

    fn meta_inlines(&mut self, meta: &Value) -> Vec<Inline> {
        let c = &meta["c"];
        match meta["t"].as_str() {
            Some("MetaInlines") => self.inlines(c),
            Some("MetaString") => vec![Inline::Text(text(c))],
            Some("MetaBlocks") => self.flattened(c),
            Some("MetaMap") => self.meta_inlines(&c["name"]),
            _ => Vec::new(),
        }
    }

    fn meta_blocks(&mut self, meta: &Value) -> Vec<Block> {
        match meta["t"].as_str() {
            Some("MetaBlocks") => self.blocks(&meta["c"]),
            _ => vec![Block::Paragraph(self.meta_inlines(meta))],
        }
    }

    fn blocks(&mut self, blocks: &Value) -> Vec<Block> {
        let mut read = Vec::new();
        for block in list(blocks) {
            self.block(block, &mut read);
            if self.held == 0 {
                read.append(&mut self.figures);
            }
        }
        read
    }

    fn block(&mut self, block: &Value, read: &mut Vec<Block>) {
        let c = &block["c"];
        let blocks = |reader: &mut Self, items: &Value| {
            let items = list(items).iter();
            items.map(|item| reader.blocks(item)).collect()
        };
        match block["t"].as_str().unwrap_or_default() {
            "Plain" | "Para" => read.push(Block::Paragraph(self.inlines(c))),
            "LineBlock" => {
                let lines = list(c).iter().map(|line| self.inlines(line));
                let lines: Vec<_> = lines.collect();
                read.push(Block::Paragraph(lines.join(&Inline::LineBreak)));
            }
            "CodeBlock" => read.push(Block::Code(text(&c[1]))),
            "RawBlock" if tex(&c[0]) => read.push(Block::Raw(text(&c[1]))),
            "RawBlock" => self.raw(&c[0]),
            "BlockQuote" => read.push(Block::Quote(self.blocks(c))),
            "OrderedList" | "BulletList" => {
                let ordered = block["t"] == "OrderedList";
                let items = if ordered { &c[1] } else { c };
                let items = blocks(self, items);
                read.push(Block::List { ordered, items });
            }
            "DefinitionList" => {
                for item in list(c) {
                    let term = vec![Inline::Strong(self.inlines(&item[0]))];
                    read.push(Block::Paragraph(term));
                    let definitions: Vec<Vec<Block>> = blocks(self, &item[1]);
                    read.extend(definitions.into_iter().flatten());
                }
            }
            "Header" => {
                let level = c[0].as_u64().unwrap_or(1).min(6) as u8;
                let inlines = self.inlines(&c[2]);
                read.push(Block::Heading { level, inlines });
            }
            "HorizontalRule" => {}
            "Table" => read.push(self.table(c)),
            "Figure" => {
                let caption = self.flattened(&c[1][1]);
                let mut inner = self.blocks(&c[2]);
                inner.retain(
                    |block| !matches!(block, Block::Paragraph(inlines) if inlines.is_empty()),
                );
                match inner.as_mut_slice() {
                    [Block::Image { caption: slot, .. }] => *slot = caption,
                    _ => inner.push(Block::Paragraph(caption)),
                }
                read.extend(inner);
            }
            "Div" => read.extend(self.blocks(&c[1])),
            name => self.leave_out(messages::unknown_content(name)),
        }
    }

    fn inlines(&mut self, inlines: &Value) -> Vec<Inline> {
        let mut read = Vec::new();
        for inline in list(inlines) {
            self.inline(inline, &mut read);
        }
        read
    }

    fn inline(&mut self, inline: &Value, read: &mut Vec<Inline>) {
        let c = &inline["c"];
        match inline["t"].as_str().unwrap_or_default() {
            "Str" => read.push(Inline::Text(text(c))),
            "Space" | "SoftBreak" => read.push(Inline::Text(" ".into())),
            "LineBreak" if self.flat => read.push(Inline::Text(" ".into())),
            "LineBreak" => read.push(Inline::LineBreak),
            "Emph" => read.push(Inline::Emphasis(self.inlines(c))),
            "Strong" => read.push(Inline::Strong(self.inlines(c))),
            "Underline" => read.push(Inline::Underline(self.inlines(c))),
            "Superscript" => read.push(Inline::Superscript(self.inlines(c))),
            "Subscript" => read.push(Inline::Subscript(self.inlines(c))),
            "Strikeout" | "SmallCaps" => read.extend(self.inlines(c)),
            "Span" => read.extend(self.inlines(&c[1])),
            "Quoted" => {
                let (open, close) = match c[0]["t"].as_str() {
                    Some("SingleQuote") => ("‘", "’"),
                    _ => ("“", "”"),
                };
                read.push(Inline::Text(open.into()));
                read.extend(self.inlines(&c[1]));
                read.push(Inline::Text(close.into()));
            }
            "Cite" => {
                let citations = list(&c[0]);
                let ids: Vec<String> = citations
                    .iter()
                    .map(|cited| text(&cited["citationId"]))
                    .collect();
                if ids.is_empty() || !ids.iter().all(|id| key(id)) {
                    return read.extend(self.inlines(&c[1]));
                }
                let noted = |cited: &Value| {
                    ["citationPrefix", "citationSuffix"]
                        .iter()
                        .any(|side| !list(&cited[side]).is_empty())
                };
                if citations.iter().any(noted) {
                    self.leave_out(messages::citation_notes());
                }
                read.push(Inline::Cite(ids));
            }
            "Code" => read.push(Inline::Code(text(&c[1]))),
            "Math" if c[0]["t"] == "DisplayMath" && !self.flat => {
                read.push(Inline::DisplayMath(text(&c[1])))
            }
            "Math" => read.push(Inline::Math(text(&c[1]))),
            "RawInline" if tex(&c[0]) => read.push(Inline::Raw(text(&c[1]))),
            "RawInline" => self.raw(&c[0]),
            "Link" => {
                let inlines = self.inlines(&c[1]);
                let url = text(&c[2][0]);
                // A link within the document goes to a place a LaTeX file has no name for.
                if url.starts_with('#') {
                    read.extend(inlines);
                } else {
                    read.push(Inline::Link { url, inlines });
                }
            }
            "Image" => match (self.image)(c[2][0].as_str().unwrap_or_default()) {
                Some(path) => self.figures.push(Block::Image {
                    path,
                    caption: Vec::new(),
                }),
                None => self.leave_out(messages::unstored_images()),
            },
            "Note" => read.push(Inline::Footnote(self.held(|reader| reader.blocks(c)))),
            name => self.leave_out(messages::unknown_content(name)),
        }
    }

    /// Blocks run together as inlines, a space between them.
    fn flattened(&mut self, blocks: &Value) -> Vec<Inline> {
        let flat = replace(&mut self.flat, true);
        let blocks = self.held(|reader| reader.blocks(blocks));
        self.flat = flat;
        let mut inlines = Vec::new();
        flatten(blocks, &mut inlines);
        inlines
    }

    /// The rows of the head, then of each body, then of the foot, a merged cell's content in its first cell and the
    /// cells it covers left empty.
    fn table(&mut self, c: &Value) -> Block {
        let caption = self.flattened(&c[1][1]);
        let width = list(&c[2]).len();
        let head = list(&c[3][1]);
        let bodies = list(&c[4]).iter();
        let body = bodies.flat_map(|body| list(&body[2]).iter().chain(list(&body[3])));
        let foot = list(&c[5][1]);
        let mut below = vec![0_u64; width];
        let mut rows = Vec::new();
        for row in head.iter().chain(body).chain(foot) {
            let mut cells = Vec::new();
            for cell in list(&row[1]) {
                covered(&mut cells, &mut below);
                let span = |at: usize| cell[at].as_u64().unwrap_or(1).max(1);
                let (down, across) = (span(2), span(3));
                if down > 1 || across > 1 {
                    self.leave_out(messages::merged_cells());
                }
                let at = cells.len();
                let across = (across as usize).min(width.saturating_sub(at)).max(1);
                for spanned in below.iter_mut().skip(at).take(across) {
                    *spanned = down - 1;
                }
                cells.push(self.flattened(&cell[4]));
                cells.resize(at + across, Vec::new());
            }
            covered(&mut cells, &mut below);
            rows.push(cells);
        }
        Block::Table(Table {
            rows,
            header: !head.is_empty(),
            caption,
        })
    }
}

/// Leaves empty the cells a merged cell in a row above covers, from where the row has got to.
fn covered(cells: &mut Vec<Vec<Inline>>, below: &mut [u64]) {
    while let Some(spanned) = below.get_mut(cells.len()).filter(|spanned| **spanned > 0) {
        *spanned -= 1;
        cells.push(Vec::new());
    }
}

fn flatten(blocks: Vec<Block>, inlines: &mut Vec<Inline>) {
    for block in blocks {
        if !inlines.is_empty() {
            inlines.push(Inline::Text(" ".into()));
        }
        match block {
            Block::Heading { inlines: more, .. } | Block::Paragraph(more) => inlines.extend(more),
            Block::Image { caption, .. } => inlines.extend(caption),
            Block::List { items, .. } => flatten(items.into_iter().flatten().collect(), inlines),
            Block::Quote(blocks) => flatten(blocks, inlines),
            Block::Table(table) => {
                let cells = table.rows.into_iter().flatten().map(Block::Paragraph);
                flatten(cells.collect(), inlines);
            }
            Block::Code(code) => inlines.push(Inline::Code(code)),
            Block::Math(tex) => inlines.push(Inline::Math(tex)),
            Block::Raw(tex) => inlines.push(Inline::Raw(tex)),
        }
    }
}
