//! HTML as pasteboards hold it, written by Word, browsers, Google Docs and AppKit, rather than any web page.

use std::iter::Peekable;
use std::mem::take;
use std::vec::IntoIter;

use super::{Block, Inline, Table, covered, flattened, normalised};

pub fn read(html: &str) -> Vec<Block> {
    normalised(blocks(&parse(html), Style::default()))
}

#[derive(Default)]
struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
}

enum Node {
    Element(Element),
    Text(String),
}

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// How deep elements may nest; one deeper is read as closed, so reading and dropping the tree can't exhaust the stack.
const DEPTH: usize = 128;

const DROPPED: [&str; 8] = [
    "head",
    "style",
    "script",
    "title",
    "o:p",
    "annotation",
    "template",
    "noscript",
];

/// Word's `<![if !supportLists]>` block, read as an element, which holds a list paragraph's marker.
const MARKER: &str = "[if !supportlists]";

const ENTITIES: [(&str, char); 16] = [
    ("nbsp", '\u{a0}'),
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("ndash", '–'),
    ("mdash", '—'),
    ("minus", '−'),
    ("hellip", '…'),
    ("shy", '\u{ad}'),
    ("times", '×'),
];

impl Element {
    fn attribute(&self, name: &str) -> Option<&str> {
        let mut attributes = self.attributes.iter();
        attributes
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// The declarations of the element's `style`, lowercased.
    fn declarations(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let style = self.attribute("style").unwrap_or_default().split(';');
        style.filter_map(|declaration| {
            let (property, value) = declaration.split_once(':')?;
            let lower = |text: &str| text.trim().to_ascii_lowercase();
            let value = value.split_once('!').map_or(value, |(value, _)| value);
            Some((lower(property), lower(value)))
        })
    }

    fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|child| match child {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        })
    }

    fn find(&self, matches: &impl Fn(&Element) -> bool) -> Option<&Element> {
        let mut elements = self.elements();
        elements.find_map(|element| {
            matches(element)
                .then_some(element)
                .or_else(|| element.find(matches))
        })
    }

    /// The text inside, a line break as a newline.
    fn text(&self) -> String {
        let text = self.children.iter().map(|child| match child {
            Node::Text(text) => text.clone(),
            Node::Element(element) if hidden(element) => String::new(),
            Node::Element(element) if element.name == "br" => "\n".to_owned(),
            Node::Element(element) => element.text(),
        });
        text.collect()
    }
}

/// The elements open as a tag soup is read, an end tag closing the innermost element of its name and any inside it.
#[derive(Default)]
struct Tree {
    root: Element,
    open: Vec<Element>,
}

impl Tree {
    fn top(&mut self) -> &mut Element {
        self.open.last_mut().unwrap_or(&mut self.root)
    }

    fn text(&mut self, text: &str) {
        if !text.is_empty() {
            let text = decoded(text);
            self.top().children.push(Node::Text(text));
        }
    }

    fn close(&mut self, name: &str) {
        if let Some(at) = self.open.iter().rposition(|element| element.name == name) {
            while self.open.len() > at {
                self.end();
            }
        }
    }

    fn end(&mut self) {
        if let Some(element) = self.open.pop() {
            self.top().children.push(Node::Element(element));
        }
    }

    /// Opens an element, or adds it as closed when it closes itself or is as deep as elements may nest.
    fn start(&mut self, element: Element, closed: bool) {
        if closed || self.open.len() >= DEPTH {
            self.top().children.push(Node::Element(element));
        } else {
            self.open.push(element);
        }
    }

    /// Word's conditional comments: the content of `[if !supportLists]` is a list marker.
    fn conditional(&mut self, comment: &str) {
        match comment.trim().to_ascii_lowercase().as_str() {
            MARKER => {
                let marker = Element {
                    name: MARKER.to_owned(),
                    ..Element::default()
                };
                self.start(marker, false);
            }
            "[endif]" => self.close(MARKER),
            _ => {}
        }
    }
}

fn parse(html: &str) -> Element {
    let mut tree = Tree::default();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        tree.text(&rest[..at]);
        rest = &rest[at..];
        let letter = |text: &str| text.starts_with(|c: char| c.is_ascii_alphabetic());
        if let Some(comment) = rest.strip_prefix("<!--") {
            let (comment, after) = comment.split_once("-->").unwrap_or((comment, ""));
            tree.conditional(comment);
            rest = after;
        } else if let Some(declaration) = rest.strip_prefix("<!").or(rest.strip_prefix("<?")) {
            let (declaration, after) = declaration.split_once('>').unwrap_or((declaration, ""));
            tree.conditional(declaration);
            rest = after;
        } else if let Some(tag) = rest.strip_prefix("</").filter(|tag| letter(tag)) {
            let (tag, after) = tag.split_once('>').unwrap_or((tag, ""));
            let name = tag
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next();
            tree.close(&name.unwrap_or_default().to_ascii_lowercase());
            rest = after;
        } else if letter(&rest[1..]) {
            let (element, closed, after) = start_tag(&rest[1..]);
            rest = after;
            if matches!(element.name.as_str(), "script" | "style") {
                let end = format!("</{}", element.name);
                let ends = |tag: &[u8]| tag.eq_ignore_ascii_case(end.as_bytes());
                let mut tags = rest.as_bytes().windows(end.len());
                rest = &rest[tags.position(ends).unwrap_or(rest.len())..];
            }
            let closed = closed || VOID.contains(&element.name.as_str());
            tree.start(element, closed);
        } else {
            tree.text("<");
            rest = &rest[1..];
        }
    }
    tree.text(rest);
    while !tree.open.is_empty() {
        tree.end();
    }
    tree.root
}

/// A start tag after its `<`: the element, whether it closes itself, and what follows the tag.
fn start_tag(tag: &str) -> (Element, bool, &str) {
    let ends_name = |c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>' | '=');
    let length = tag.find(ends_name).unwrap_or(tag.len());
    let mut element = Element {
        name: tag[..length].to_ascii_lowercase(),
        ..Element::default()
    };
    let mut rest = &tag[length..];
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if let Some(after) = rest.strip_prefix("/>") {
            return (element, true, after);
        }
        if let Some(after) = rest.strip_prefix('>') {
            return (element, false, after);
        }
        if rest.is_empty() {
            return (element, false, rest);
        }
        if let Some(after) = rest.strip_prefix(['/', '=']) {
            rest = after;
            continue;
        }
        let length = rest.find(ends_name).unwrap_or(rest.len());
        let name = rest[..length].to_ascii_lowercase();
        rest = rest[length..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let unquoted = after.find(|c: char| c.is_ascii_whitespace() || c == '>');
            (value, rest) = match after.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    after[1..].split_once(quote).unwrap_or((&after[1..], ""))
                }
                _ => after.split_at(unquoted.unwrap_or(after.len())),
            };
        }
        element.attributes.push((name, decoded(value)));
    }
}

/// Text with its character references replaced, those it doesn't know left as they are.
pub(crate) fn decoded(text: &str) -> String {
    let mut decoded = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        decoded.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let length = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '#')
            .unwrap_or(rest.len());
        let name = &rest[..length];
        if let Some(c) = rest[length..].strip_prefix(';').and(character(name)) {
            decoded.push(c);
            rest = &rest[length + 1..];
        } else {
            decoded.push('&');
        }
    }
    decoded.push_str(rest);
    decoded
}

fn character(name: &str) -> Option<char> {
    let Some(number) = name.strip_prefix('#') else {
        let mut entities = ENTITIES.iter();
        return entities
            .find(|(entity, _)| *entity == name)
            .map(|&(_, c)| c);
    };
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => number.parse(),
    };
    code.ok().and_then(char::from_u32)
}

/// The formatting an element and those around it give its text.
#[derive(Clone, Copy, Default)]
struct Style<'a> {
    strong: bool,
    emphasis: bool,
    underline: bool,
    superscript: bool,
    subscript: bool,
    code: bool,
    link: Option<&'a str>,
}

impl<'a> Style<'a> {
    fn with(mut self, element: &'a Element) -> Self {
        match element.name.as_str() {
            "b" | "strong" => self.strong = true,
            "i" | "em" | "cite" | "var" => self.emphasis = true,
            "u" | "ins" => self.underline = true,
            "sup" => (self.superscript, self.subscript) = (true, false),
            "sub" => (self.superscript, self.subscript) = (false, true),
            "code" | "tt" | "kbd" => self.code = true,
            "a" => {
                let web = |url: &&str| {
                    let url = url.to_ascii_lowercase();
                    ["http:", "https:", "mailto:"]
                        .iter()
                        .any(|scheme| url.starts_with(scheme))
                };
                self.link = element.attribute("href").map(str::trim).filter(web);
            }
            _ => {}
        }
        for (property, value) in element.declarations() {
            match (property.as_str(), value.as_str()) {
                ("font-weight", "bold" | "bolder") => self.strong = true,
                ("font-weight", "normal" | "lighter") => self.strong = false,
                ("font-weight", weight) => {
                    if let Ok(weight) = weight.parse::<u16>() {
                        self.strong = weight >= 600;
                    }
                }
                ("font-style", "italic" | "oblique") => self.emphasis = true,
                ("font-style", "normal") => self.emphasis = false,
                ("text-decoration" | "text-decoration-line", value)
                    if value.contains("underline") =>
                {
                    self.underline = true;
                }
                ("vertical-align", "super") => (self.superscript, self.subscript) = (true, false),
                ("vertical-align", "sub") => (self.superscript, self.subscript) = (false, true),
                _ => {}
            }
        }
        self
    }

    /// An inline in the formatting, a link's own underline not counting as one.
    fn wrap(&self, inline: Inline) -> Inline {
        let wrappers = [
            (self.superscript, Inline::Superscript as fn(_) -> _),
            (self.subscript, Inline::Subscript),
            (self.underline && self.link.is_none(), Inline::Underline),
            (self.emphasis, Inline::Emphasis),
            (self.strong, Inline::Strong),
        ];
        let wrappers = wrappers.into_iter().filter(|(on, _)| *on);
        let inline = wrappers.fold(inline, |inline, (_, wrap)| wrap(vec![inline]));
        match self.link {
            Some(url) => Inline::Link {
                url: url.to_owned(),
                inlines: vec![inline],
            },
            None => inline,
        }
    }
}

/// A Word list paragraph, in the list `mso-list` names, its marker a number or letter when it's `ordered`.
struct Item {
    list: String,
    level: u8,
    ordered: bool,
    inlines: Vec<Inline>,
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
    items: Vec<Item>,
    /// Whether the paragraph so far ends in a word, so that white space after it is a space.
    word: bool,
}

impl Reader {
    fn finish(mut self) -> Vec<Block> {
        self.flush();
        self.end_list();
        self.blocks
    }

    fn children(&mut self, element: &Element, style: Style) {
        for child in &element.children {
            self.node(child, style);
        }
    }

    fn node(&mut self, node: &Node, style: Style) {
        match node {
            Node::Text(text) => self.text(text, style),
            Node::Element(element) => self.element(element, style),
        }
    }

    fn element(&mut self, element: &Element, style: Style) {
        if hidden(element) || marker(element) {
            return;
        }
        let style = style.with(element);
        let name = element.name.as_str();
        match name {
            "br" => {
                self.inlines.push(Inline::LineBreak);
                self.word = false;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let inlines = flattened(blocks(element, style), false);
                let level = name[1..].parse().unwrap_or(1);
                self.push(Block::Heading { level, inlines });
            }
            "p" if let Some((list, level)) = word_list_paragraph(element) => {
                let marker = element.find(&marker).map(Element::text).unwrap_or_default();
                let marker = marker.trim();
                self.flush();
                if self.items.last().is_some_and(|item| item.list != list) {
                    self.end_list();
                }
                self.items.push(Item {
                    list,
                    level,
                    ordered: marker.starts_with(char::is_alphanumeric)
                        && marker.ends_with(['.', ')']),
                    inlines: flattened(blocks(element, style), false),
                });
            }
            "p" | "div" | "section" | "article" | "figure" | "figcaption" | "dt" | "dd" => {
                self.flush();
                self.children(element, style);
                self.flush();
            }
            "ul" | "ol" => self.push(list(element, style)),
            "blockquote" => self.push(Block::Quote(blocks(element, style))),
            "pre" => {
                let code = element.text();
                let code = code.strip_prefix('\n').unwrap_or(&code).trim_end();
                self.push(Block::Code(code.to_owned()));
            }
            "table" => self.push(table(element, style)),
            "math" if let Some(annotation) = element.find(&tex) => {
                let tex = annotation.text().trim().to_owned();
                if element.attribute("display") == Some("block") {
                    self.push(Block::Math(tex));
                } else {
                    self.inlines.push(style.wrap(Inline::Math(tex)));
                    self.word = true;
                }
            }
            _ => self.children(element, style),
        }
    }

    fn text(&mut self, text: &str, style: Style) {
        let mut collapsed = String::new();
        for c in text.chars() {
            if !c.is_ascii_whitespace() {
                collapsed.push(c);
                self.word = true;
            } else if self.word {
                collapsed.push(' ');
                self.word = false;
            }
        }
        if !collapsed.is_empty() {
            let leaf = if style.code {
                Inline::Code(collapsed)
            } else {
                Inline::Text(collapsed)
            };
            self.inlines.push(style.wrap(leaf));
        }
    }

    /// Ends the paragraph so far.
    fn flush(&mut self) {
        self.word = false;
        if !self.inlines.is_empty() {
            self.end_list();
            self.blocks.push(Block::Paragraph(take(&mut self.inlines)));
        }
    }

    fn push(&mut self, block: Block) {
        self.flush();
        self.end_list();
        self.blocks.push(block);
    }

    fn end_list(&mut self) {
        let level = self.items.iter().map(|item| item.level).min();
        if let Some(level) = level {
            let mut items = take(&mut self.items).into_iter().peekable();
            self.blocks.push(word_list(&mut items, level));
        }
    }
}

/// Whether the page an element is from doesn't show it.
fn hidden(element: &Element) -> bool {
    let unshown = |(property, value): (String, String)| {
        matches!(
            (property.as_str(), value.as_str()),
            ("display", "none") | ("mso-hide", "all")
        )
    };
    DROPPED.contains(&element.name.as_str())
        || element.attribute("hidden").is_some()
        || element.attribute("aria-hidden") == Some("true")
        || element.declarations().any(unshown)
}

fn tex(element: &Element) -> bool {
    element.name == "annotation" && element.attribute("encoding") == Some("application/x-tex")
}

fn marker(element: &Element) -> bool {
    let mut declarations = element.declarations();
    element.name == MARKER
        || declarations.any(|(property, value)| property == "mso-list" && value == "ignore")
}

/// The list and level of a Word list paragraph, from the `mso-list: l0 level1 lfo1` in its style.
fn word_list_paragraph(element: &Element) -> Option<(String, u8)> {
    let mut declarations = element.declarations();
    let (_, value) = declarations.find(|(property, _)| property == "mso-list")?;
    let mut words = value.split_whitespace();
    let list = words.next()?.to_owned();
    let level = words.find_map(|word| word.strip_prefix("level")?.parse().ok())?;
    Some((list, level))
}

/// Word's list paragraphs as a list, those deeper than `level` nested in the item before them.
fn word_list(items: &mut Peekable<IntoIter<Item>>, level: u8) -> Block {
    let ordered = items
        .peek()
        .is_some_and(|item| item.level == level && item.ordered);
    let mut list: Vec<Vec<Block>> = Vec::new();
    loop {
        if let Some(item) = items.next_if(|item| item.level == level) {
            list.push(vec![Block::Paragraph(item.inlines)]);
        } else if let Some(deeper) = items.peek().map(|item| item.level).filter(|&at| at > level) {
            let nested = word_list(items, deeper);
            match list.last_mut() {
                Some(item) => item.push(nested),
                None => list.push(vec![nested]),
            }
        } else {
            return Block::List {
                ordered,
                items: list,
            };
        }
    }
}

fn blocks(element: &Element, style: Style) -> Vec<Block> {
    let mut reader = Reader::default();
    reader.children(element, style);
    reader.finish()
}

/// A list's items, anything else inside it, such as a list nested beside its item rather than in it, joining the item
/// before.
fn list(element: &Element, style: Style) -> Block {
    let mut items: Vec<Vec<Block>> = Vec::new();
    for child in &element.children {
        match child {
            Node::Element(item) if item.name == "li" && !hidden(item) => {
                items.push(blocks(item, style.with(item)));
            }
            other => {
                let mut reader = Reader::default();
                reader.node(other, style);
                let blocks = reader.finish();
                match items.last_mut() {
                    Some(item) => item.extend(blocks),
                    None => items.push(blocks),
                }
            }
        }
    }
    Block::List {
        ordered: element.name == "ol",
        items,
    }
}

/// A table's rows, the first a header when it has a `th` or sits in a `thead`. Tables inside it are read as text.
fn table(element: &Element, style: Style) -> Block {
    fn rows(element: &Element, style: Style, head: bool, table: &mut Table, below: &mut Vec<u64>) {
        for child in element.elements().filter(|child| !hidden(child)) {
            let style = style.with(child);
            match child.name.as_str() {
                "table" => {}
                "tr" => {
                    let mut row = Vec::new();
                    for cell in child.elements().filter(|cell| !hidden(cell)) {
                        if matches!(cell.name.as_str(), "th" | "td") {
                            if table.rows.is_empty() && (head || cell.name == "th") {
                                table.header = true;
                            }
                            covered(&mut row, below);
                            let span =
                                |name| cell.attribute(name).and_then(|span| span.parse().ok());
                            let span = |name| span(name).unwrap_or(1_u64).clamp(1, 1000);
                            let end = row.len() + span("colspan") as usize;
                            below.resize(below.len().max(end), 0);
                            below[row.len()..end].fill(span("rowspan") - 1);
                            row.push(flattened(blocks(cell, style.with(cell)), true));
                            row.resize(end, Vec::new());
                        }
                    }
                    covered(&mut row, below);
                    if !row.is_empty() {
                        table.rows.push(row);
                    }
                }
                name => rows(child, style, head || name == "thead", table, below),
            }
        }
    }
    let mut table = Table {
        rows: Vec::new(),
        header: false,
        caption: Vec::new(),
    };
    rows(element, style, false, &mut table, &mut Vec::new());
    Block::Table(table)
}
