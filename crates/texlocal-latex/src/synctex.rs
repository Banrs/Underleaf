use std::collections::BTreeMap;
use std::io::Read;
use std::num::NonZeroU32;
use std::ops::RangeInclusive;

use crate::syntax::SyncLines;

const FAR: i64 = i32::MAX as i64;
const LISTS: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sheet,
    VBox,
    /// With where in `hboxes` the rest of it is.
    HBox(u32),
    VoidVBox,
    VoidHBox,
    Kern,
    Glue,
    Rule,
    Math,
    Boundary,
    BoxBoundary,
    Ref,
}

impl Kind {
    fn is_box(self) -> bool {
        matches!(
            self,
            Self::HBox(_) | Self::VoidHBox | Self::VBox | Self::VoidVBox
        )
    }

    fn is_hbox(self) -> bool {
        matches!(self, Self::HBox(_) | Self::VoidHBox)
    }
}

#[derive(Clone, Copy, Default)]
struct Extent {
    h: i32,
    v: i32,
    width: i32,
    height: i32,
    depth: i32,
}

type Place = (i32, i32, i32);

/// Where a node is in `nodes`, whose first is a placeholder: a link to no node is then a zero and takes no more space.
type Id = NonZeroU32;

struct Node {
    kind: Kind,
    tag: i32,
    line: i32,
    column: i32,
    at: Extent,
    parent: Option<Id>,
    child: Option<Id>,
    sibling: Option<Id>,
}

/// What only an hbox has, kept apart because nearly every node is something in one.
struct HBox {
    /// Its extent widened to show all it holds.
    seen: Extent,
    mean_line: i32,
    weight: i32,
}

#[derive(Debug)]
pub struct Shown {
    pub page: i32,
    pub h: f32,
    pub v: f32,
    pub width: f32,
    pub height: f32,
}

struct Sheet {
    page: i32,
    node: Id,
    hboxes: Vec<Id>,
}

struct Input {
    tag: i32,
    name: String,
}

pub struct SyncTex {
    nodes: Vec<Node>,
    hboxes: Vec<HBox>,
    sheets: Vec<Sheet>,
    inputs: BTreeMap<i32, Input>,
    friends: Vec<Vec<Id>>,
    magnification: i32,
    unit: f32,
    x_offset: f32,
    y_offset: f32,
}

impl SyncTex {
    pub fn read(bytes: Vec<u8>) -> Option<Self> {
        let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
            let mut unzipped = Vec::new();
            let mut gz = flate2::read::MultiGzDecoder::new(&bytes[..]);
            gz.read_to_end(&mut unzipped).ok()?;
            unzipped
        } else {
            bytes
        };
        Self::parse(&bytes)
    }

    pub fn inputs(&self) -> impl Iterator<Item = (i32, &str)> {
        let inputs = self.inputs.values().rev();
        inputs.map(|input| (input.tag, input.name.as_str()))
    }

    fn node(&self, id: Id) -> &Node {
        &self.nodes[id.get() as usize]
    }

    fn node_mut(&mut self, id: Id) -> &mut Node {
        &mut self.nodes[id.get() as usize]
    }

    fn hbox(&self, id: Id) -> Option<&HBox> {
        match self.node(id).kind {
            Kind::HBox(at) => Some(&self.hboxes[at as usize]),
            _ => None,
        }
    }

    fn seen(&self, id: Id) -> Extent {
        self.hbox(id).map_or(self.node(id).at, |hbox| hbox.seen)
    }

    /// The page a node is on: the last whose sheet was read before it.
    fn page(&self, id: Id) -> i32 {
        let after = self.sheets.partition_point(|sheet| sheet.node <= id);
        self.sheets[after - 1].page
    }

    fn children(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        std::iter::successors(self.node(id).child, |&child| self.node(child).sibling)
    }

    fn visible_h(&self, d: i32) -> f32 {
        d as f32 * self.unit + self.x_offset
    }

    fn visible_v(&self, d: i32) -> f32 {
        d as f32 * self.unit + self.y_offset
    }

    fn visible_size(&self, s: i32) -> f32 {
        s as f32 * self.unit
    }
}

/// The number `text` starts with, wrapped to 32 bits, and what follows it.
fn number(text: &[u8]) -> Option<(i32, &[u8])> {
    let text = text.trim_ascii_start();
    let (negative, digits) = match text {
        [b'-', digits @ ..] => (true, digits),
        [b'+', digits @ ..] => (false, digits),
        _ => (false, text),
    };
    let (mut value, mut rest) = (0_i32, digits);
    while let [digit @ b'0'..=b'9', after @ ..] = rest {
        value = value.wrapping_mul(10).wrapping_add((digit - b'0').into());
        rest = after;
    }
    let value = if negative {
        value.wrapping_neg()
    } else {
        value
    };
    (rest.len() < digits.len()).then_some((value, rest))
}

/// What is left to read of a record.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn int(&mut self) -> Option<i32> {
        let (value, rest) = match self.0 {
            [b':' | b',', text @ ..] | text => number(text)?,
        };
        self.0 = rest;
        Some(value)
    }

    fn column(&mut self) -> Option<i32> {
        match self.0 {
            [b',', ..] => self.int(),
            _ => Some(-1),
        }
    }

    fn v(&mut self, last: &mut i32) -> Option<i32> {
        if let Some(v) = self.int() {
            *last = v;
        } else {
            self.0 = self.0.strip_prefix(b",=")?;
        }
        Some(*last)
    }
}

fn friends_of(tag: i32, line: i32) -> Option<usize> {
    usize::try_from(i64::from(tag) + i64::from(line))
        .ok()
        .map(|key| key % LISTS)
}

struct Reader {
    s: SyncTex,
    last_v: i32,
    sheet: Option<usize>,
    parent: Option<Id>,
    child: Option<Id>,
    pending: Vec<Vec<Id>>,
    /// The kern just read, and the glue read after it.
    kerned: (Option<Id>, Option<Id>),
    form_depth: u32,
}

impl SyncTex {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let mut lines = bytes.split(|&c| c == b'\n');
        lines.find(|line| line.starts_with(b"SyncTeX Version:"))?;
        let inputs = (lines.by_ref())
            .take_while(|line| !line.starts_with(b"Output:"))
            .filter_map(Input::parse)
            .map(|input| (input.tag, input))
            .collect();
        let mut setting = |name: &[u8]| {
            let value = lines.find_map(|line| line.strip_prefix(name))?;
            number(value).map(|(value, _)| value)
        };
        let (magnification, unit, x_offset, y_offset) = (
            setting(b"Magnification:")?,
            setting(b"Unit:")?,
            setting(b"X Offset:")?,
            setting(b"Y Offset:")?,
        );
        lines.find(|line| line.starts_with(b"Content:"))?;
        let magnification = if magnification > 0 {
            magnification
        } else {
            1000
        };
        let unit = if unit > 0 { unit } else { 8192 };
        let to_points = f64::from(unit) / 65781.76;
        let mut reader = Reader {
            s: Self {
                nodes: vec![Node::new(Kind::Sheet)],
                hboxes: Vec::new(),
                sheets: Vec::new(),
                inputs,
                friends: vec![Vec::new(); LISTS],
                magnification,
                unit: ((to_points as f32) as f64 * (f64::from(magnification) / 1000.0)) as f32,
                x_offset: (f64::from(x_offset) * to_points) as f32,
                y_offset: (f64::from(y_offset) * to_points) as f32,
            },
            last_v: -1,
            sheet: None,
            parent: None,
            child: None,
            pending: vec![Vec::new()],
            kerned: (None, None),
            form_depth: 0,
        };
        for line in lines {
            if !reader.record(line) {
                break;
            }
            if reader.pending.len() > 513 {
                return None;
            }
        }
        let mut s = reader.s;
        s.unlink_refs();
        s.nodes.shrink_to_fit();
        Some(s)
    }

    fn unlink_refs(&mut self) {
        for id in (1..self.nodes.len() as u32).filter_map(Id::new) {
            let mut link = self.node(id).child;
            let mut previous: Option<Id> = None;
            while let Some(child) = link {
                link = self.node(child).sibling;
                if self.node(child).kind == Kind::Ref {
                    match previous {
                        Some(previous) => self.node_mut(previous).sibling = link,
                        None => self.node_mut(id).child = link,
                    }
                } else {
                    previous = Some(child);
                }
            }
        }
    }
}

impl Input {
    fn parse(line: &[u8]) -> Option<Self> {
        let rest = line.strip_prefix(b"Input:")?;
        let (tag, rest) = number(rest)?;
        let name = String::from_utf8_lossy(rest.get(1..)?);
        Some(Self {
            tag,
            name: name.trim_end_matches(['\r', ' ']).to_owned(),
        })
    }
}

impl Reader {
    fn record(&mut self, line: &[u8]) -> bool {
        let (kern, glue) = std::mem::take(&mut self.kerned);
        // Only refs reach a form's content, and refs are unlinked, so forms are skipped.
        if self.form_depth > 0 || line.starts_with(b"<") {
            match line.first() {
                Some(b'<') => self.form_depth += 1,
                Some(b'>') => self.form_depth -= 1,
                _ => {}
            }
            return true;
        }
        if self.sheet.is_none() {
            return self.outside(line);
        }
        let open = self.parent.map(|parent| self.s.node(parent).kind);
        match line.first().copied().unwrap_or(b'\n') {
            b'[' => drop(self.begin_box(line, Kind::VBox)),
            b'(' => self.begin_hbox(line),
            b']' if open == Some(Kind::VBox) => self.end_vbox(),
            b')' if matches!(open, Some(Kind::HBox(_))) => self.end_hbox(kern, glue),
            b'k' => self.kerned = (self.leaf(line, Kind::Kern), None),
            b'g' => {
                let glue = self.leaf(line, Kind::Glue);
                if glue.is_some() && kern.is_some() {
                    self.kerned = (kern, glue);
                }
            }
            b'v' => drop(self.leaf(line, Kind::VoidVBox)),
            b'h' => drop(self.leaf(line, Kind::VoidHBox)),
            b'r' => drop(self.leaf(line, Kind::Rule)),
            b'$' => drop(self.leaf(line, Kind::Math)),
            b'x' => drop(self.leaf(line, Kind::Boundary)),
            b'f' => self.form_ref(line),
            b'}' if self.parent == self.sheet.map(|i| self.s.sheets[i].node) => {
                (self.sheet, self.parent) = (None, None);
            }
            _ => {}
        }
        true
    }

    fn outside(&mut self, line: &[u8]) -> bool {
        (self.parent, self.child) = (None, None);
        if let Some(input) = Input::parse(line) {
            self.s.inputs.insert(input.tag, input);
        } else if let Some(page) = line.strip_prefix(b"{").and_then(number) {
            let node = self.add(Node::new(Kind::Sheet));
            self.s.sheets.push(Sheet {
                page: page.0,
                node,
                hboxes: Vec::new(),
            });
            self.sheet = Some(self.s.sheets.len() - 1);
            self.parent = Some(node);
        } else if line.starts_with(b"Postamble:") {
            return false;
        }
        true
    }

    fn add(&mut self, node: Node) -> Id {
        self.s.nodes.push(node);
        Id::new(self.s.nodes.len() as u32 - 1).expect("the first is a placeholder")
    }

    fn append(&mut self, mut node: Node) -> Id {
        node.parent = self.parent;
        let id = self.add(node);
        match (self.child, self.parent) {
            (Some(child), _) => self.s.node_mut(child).sibling = Some(id),
            (None, Some(parent)) => self.s.node_mut(parent).child = Some(id),
            (None, None) => {}
        }
        self.child = Some(id);
        id
    }

    fn decode(&mut self, line: &[u8], kind: Kind) -> Option<Node> {
        let mut fields = Fields(line.get(1..)?);
        let (tag, line, column) = (fields.int()?, fields.int()?, fields.column()?);
        let (h, v) = (fields.int()?, fields.v(&mut self.last_v)?);
        let (width, height, depth) = match kind {
            Kind::Glue | Kind::Math | Kind::Boundary => (0, 0, 0),
            Kind::Kern => (fields.int()?, 0, 0),
            _ => (fields.int()?, fields.int()?, fields.int()?),
        };
        let at = Extent {
            h,
            v,
            width,
            height,
            depth,
        };
        Some(Node {
            tag,
            line,
            column,
            at,
            ..Node::new(kind)
        })
    }

    fn make_friend(&mut self, id: Id) {
        let node = self.s.node(id);
        if let Some(list) = friends_of(node.tag, node.line) {
            self.s.friends[list].push(id);
        }
    }

    fn settle_pending(&mut self, from: Id) {
        let pending = std::mem::take(self.pending.last_mut().expect("the outermost level stays"));
        let place = self.s.node(from).place();
        for id in pending.into_iter().rev() {
            self.s.node_mut(id).set_place(place);
            self.make_friend(id);
        }
    }

    fn begin_box(&mut self, line: &[u8], kind: Kind) -> Option<Id> {
        let node = self.decode(line, kind)?;
        let id = self.append(node);
        self.pending.push(Vec::new());
        self.parent = Some(id);
        self.child = None;
        Some(id)
    }

    fn begin_hbox(&mut self, line: &[u8]) {
        let kind = Kind::HBox(self.s.hboxes.len() as u32);
        if let Some(id) = self.begin_box(line, kind) {
            let node = self.s.node(id);
            let (place, seen) = (node.place(), node.at);
            self.s.hboxes.push(HBox {
                seen,
                mean_line: 0,
                weight: 0,
            });
            let start = self.append(Node::boundary(place, seen));
            self.make_friend(start);
        }
    }

    fn close(&mut self) -> Id {
        let closed = self.parent.expect("a box is open");
        self.child = Some(closed);
        self.parent = self.s.node(closed).parent;
        let pending = self.pending.pop().unwrap_or_default();
        if self.pending.is_empty() {
            self.pending.push(Vec::new());
        }
        for id in pending.into_iter().rev() {
            self.make_friend(id);
        }
        self.settle_pending(closed);
        closed
    }

    fn end_vbox(&mut self) {
        let vbox = self.parent.expect("a vbox is open");
        if self.s.node(vbox).child.is_none() {
            self.make_friend(vbox);
        }
        self.close();
    }

    fn end_hbox(&mut self, kern: Option<Id>, glue: Option<Id>) {
        let hbox = self.parent.expect("an hbox is open");
        let Kind::HBox(at) = self.s.node(hbox).kind else {
            unreachable!("the open box is an hbox")
        };
        if let Some(sheet) = self.sheet {
            self.s.sheets[sheet].hboxes.push(hbox);
        }
        let first = (self.s.node(hbox).child).expect("an hbox starts with its boundary");
        let (mut weight, mut lines, mut source) = (0u32, 0u32, first);
        for id in self.s.children(hbox).skip(1) {
            let node = self.s.node(id);
            let (w, line) = (self.s.hbox(id)).map_or((1, node.line), |inner| {
                (inner.weight.max(1), inner.mean_line)
            });
            weight = weight.wrapping_add(w as u32);
            lines = lines.wrapping_add(line.wrapping_mul(w) as u32);
            if node.kind != Kind::Ref {
                source = id;
            }
        }
        let (mean_line, weight) = match self.s.node(first).sibling {
            Some(next) => {
                self.s.node_mut(first).line = self.s.node(next).line;
                let mean = lines.wrapping_add(weight / 2) / weight.max(1);
                (mean as i32, weight as i32)
            }
            None => (self.s.node(hbox).line, 1),
        };
        let line = &mut self.s.hboxes[at as usize];
        (line.mean_line, line.weight) = (mean_line, weight);
        let seen = line.seen;
        let end = Extent {
            h: seen.h.wrapping_add(seen.width),
            ..seen
        };
        self.append(Node::boundary(self.s.node(source).place(), end));
        self.s.node_mut(first).at = seen.start();
        if let (Some(kern), Some(glue)) = (kern, glue) {
            let before = self
                .s
                .children(hbox)
                .find(|&id| self.s.node(id).sibling == Some(kern));
            if let Some(before) = before {
                let place = self.s.node(before).place();
                for id in [kern, glue] {
                    self.s.node_mut(id).set_place(place);
                }
            }
        }
        self.close();
        self.contain(self.s.hboxes[at as usize].seen);
    }

    fn leaf(&mut self, line: &[u8], kind: Kind) -> Option<Id> {
        let node = self.decode(line, kind)?;
        let previous = self.child.map(|child| self.s.node(child).kind);
        let id = self.append(node);
        let at = self.s.node(id).at;
        if kind == Kind::Boundary {
            let pending = self.pending.last_mut().expect("the outermost level stays");
            if previous == Some(Kind::BoxBoundary) || !pending.is_empty() {
                pending.push(id);
            } else {
                self.make_friend(id);
            }
        } else {
            if matches!(kind, Kind::Kern | Kind::Glue | Kind::Rule | Kind::Math) {
                self.make_friend(id);
            }
            self.settle_pending(id);
        }
        match kind {
            Kind::VoidHBox | Kind::Glue | Kind::Math | Kind::Boundary => self.contain(at),
            // A kern's place is where it ends.
            Kind::Kern => self.contain(Extent {
                h: at.h.wrapping_sub(at.width),
                ..at
            }),
            _ => {}
        }
        Some(id)
    }

    fn form_ref(&mut self, line: &[u8]) {
        let mut fields = Fields(&line[1..]);
        let mut decode = || Some((fields.int()?, fields.int()?, fields.v(&mut self.last_v)?));
        let Some((tag, h, v)) = decode() else {
            return;
        };
        let at = Extent {
            h,
            v,
            ..Extent::default()
        };
        self.append(Node {
            tag,
            line: 0,
            column: 0,
            at,
            ..Node::new(Kind::Ref)
        });
    }

    /// Widens the hbox being read to show what it holds.
    fn contain(&mut self, inner: Extent) {
        let Some(Kind::HBox(at)) = self.parent.map(|parent| self.s.node(parent).kind) else {
            return;
        };
        let seen = &mut self.s.hboxes[at as usize].seen;
        let ((min, max), (inner_min, inner_max)) = (seen.sides(), inner.sides());
        if seen.width < 0 {
            if inner_min < min {
                seen.width = (inner_min - max) as i32;
            } else if inner_max > max {
                seen.h = inner_max as i32;
                seen.width = (min - inner_max) as i32;
            }
        } else if inner_min < min {
            seen.h = inner_min as i32;
            seen.width = (max - inner_min) as i32;
        } else if inner_max > max {
            seen.width = (inner_max - min) as i32;
        }
        let (v, inner_v) = (i64::from(seen.v), i64::from(inner.v));
        let (top, bottom) = (
            inner_v - i64::from(inner.height),
            inner_v + i64::from(inner.depth),
        );
        if top < v - i64::from(seen.height) {
            seen.height = (v - top) as i32;
        } else if bottom > v + i64::from(seen.depth) {
            seen.depth = (bottom - v) as i32;
        }
    }
}

impl Extent {
    /// Its place alone.
    fn start(self) -> Self {
        Self {
            h: self.h,
            v: self.v,
            ..Self::default()
        }
    }

    /// The left and right edges, whichever way the width runs.
    fn sides(self) -> (i64, i64) {
        let (h, end) = (i64::from(self.h), i64::from(self.h) + i64::from(self.width));
        (h.min(end), h.max(end))
    }
}

impl Node {
    fn boundary(place: Place, at: Extent) -> Self {
        let mut node = Self {
            at: at.start(),
            ..Self::new(Kind::BoxBoundary)
        };
        node.set_place(place);
        node
    }

    fn place(&self) -> Place {
        (self.tag, self.line, self.column)
    }

    fn set_place(&mut self, (tag, line, column): Place) {
        (self.tag, self.line, self.column) = (tag, line, column);
    }

    fn new(kind: Kind) -> Self {
        Self {
            kind,
            tag: 0,
            line: 0,
            column: -1,
            at: Extent::default(),
            parent: None,
            child: None,
            sibling: None,
        }
    }
}

struct Near {
    node: Option<Id>,
    distance: i64,
}

impl Near {
    fn at(node: Id, distance: i64) -> Self {
        Self {
            node: Some(node),
            distance,
        }
    }
}

const NOWHERE: Near = Near {
    node: None,
    distance: FAR,
};

#[derive(Clone, Copy)]
struct Point {
    h: i64,
    v: i64,
}

fn outside(at: i64, min: i64, max: i64) -> i64 {
    if at < min {
        min - at
    } else if at > max {
        max - at
    } else {
        0
    }
}

impl SyncTex {
    pub fn forward(&self, tag: i32, lines: &SyncLines) -> Vec<Shown> {
        let shown = |ids: Vec<Id>| ids.into_iter().map(|id| self.shown(id));
        match lines {
            SyncLines::Nowhere => Vec::new(),
            SyncLines::Within { line, range } => {
                let mut tried = (*line..=*range.end()).chain((*range.start()..*line).rev());
                let found = tried.find_map(|line| self.hits(tag, line));
                found.map(|ids| shown(ids).collect()).unwrap_or_default()
            }
            SyncLines::Whole(range) => {
                let found = range.clone().filter_map(|line| self.hits(tag, line));
                let area = |at: &Shown| at.width.abs() * at.height.abs();
                let first = found
                    .flat_map(shown)
                    .min_by(|a, b| (a.page.cmp(&b.page)).then_with(|| area(b).total_cmp(&area(a))));
                first.into_iter().collect()
            }
        }
    }

    /// Everything typeset from `lines`, as one box on each page it's on, the first page first, with how far the lines
    /// there run past the width TeX set them to, as an overfull one's contents do. Only lines of type that show
    /// something count, and only those mostly set from `lines`, unless none is: a line that a paragraph runs into, as
    /// one before a display does, takes the paragraph's lines along, and an environment's first line can bring an
    /// empty box from before a float. What TeX set as it shipped a page from one of `lines`, a foot or a running head,
    /// isn't theirs, and nor is a footnote in a `paragraph` they are all of.
    pub fn areas(
        &self,
        tag: i32,
        lines: RangeInclusive<u32>,
        paragraph: bool,
    ) -> Vec<(Shown, f32)> {
        let ids: Vec<Id> = (lines.clone())
            .filter_map(|line| self.hits(tag, line))
            .flatten()
            .collect();
        // The page's own box has the line TeX was on as it shipped the page, and so has all it set then.
        let shipped = |mut id: Id| {
            let boxed = |up: &Id| self.node(*up).kind != Kind::Sheet;
            while let Some(parent) = self.node(id).parent.filter(boxed) {
                id = parent;
            }
            (self.node(id).tag, self.node(id).line)
        };
        let held = |id: &&Id| {
            let node = self.settled(**id);
            let (line, at) = (self.mean_line(node), self.node(node).at);
            let shows = at.width != 0 && at.height.saturating_add(at.depth) != 0;
            shows
                && self.node(node).kind.is_hbox()
                && u32::try_from(line).is_ok_and(|line| lines.contains(&line))
                && (self.node(node).tag, line) != shipped(node)
        };
        let mut boxes: Vec<Id> = ids.iter().filter(held).copied().collect();
        // TeX sets a paragraph's lines as it ends, on the last of `lines`; a footnote in it was set before.
        let ended =
            |id: &Id| u32::try_from(self.node(self.settled(*id)).line).ok() == Some(*lines.end());
        if paragraph && boxes.iter().any(ended) {
            boxes.retain(ended);
        }
        if boxes.is_empty() {
            boxes = ids;
        }
        let edges = |at: &Shown| {
            let (left, right) = (at.h.min(at.h + at.width), at.h.max(at.h + at.width));
            (left, at.v - at.height.abs(), right, at.v)
        };
        let right = |at: Extent| self.visible_h(at.h.saturating_add(at.width));
        type Edges = (f32, f32, f32, f32);
        let mut pages: BTreeMap<i32, (Edges, f32)> = BTreeMap::new();
        for id in boxes {
            let (shown, line) = (self.shown(id), self.settled(id));
            let (l, t, r, b) = edges(&shown);
            let over = right(self.seen(line)) - right(self.node(line).at);
            let ((left, top, right, bottom), most) =
                pages.entry(shown.page).or_insert(((l, t, r, b), over));
            (*left, *top) = (left.min(l), top.min(t));
            (*right, *bottom) = (right.max(r), bottom.max(b));
            *most = most.max(over);
        }
        let area = |(page, ((left, top, right, bottom), over)): (i32, (Edges, f32))| {
            let shown = Shown {
                page,
                h: left,
                v: bottom,
                width: right - left,
                height: bottom - top,
            };
            (shown, over.max(0.0))
        };
        pages.into_iter().map(area).collect()
    }

    fn hits(&self, tag: i32, line: u32) -> Option<Vec<Id>> {
        let line = i32::try_from(line).ok()?;
        let list = friends_of(tag, line).map(|i| &self.friends[i])?;
        let groups = self.on_line(list, tag, line, true);
        let groups = groups.or_else(|| self.on_line(list, tag, line, false))?;
        Some(self.ordered(groups))
    }

    fn on_line(&self, list: &[Id], tag: i32, line: i32, no_boxes: bool) -> Option<Vec<Vec<Id>>> {
        let mut found = list.iter().rev().copied().filter(|&id| {
            let node = self.node(id);
            node.tag == tag && node.line == line && !(no_boxes && node.kind.is_box())
        });
        let first = found.next()?;
        let mut groups = vec![vec![first]];
        while let Some(id) = found.next() {
            if self.page(id) == self.page(first) {
                groups[0].insert(0, id);
                continue;
            }
            groups.push(vec![id]);
            for id in found.by_ref() {
                let page = self.page(id);
                match groups.iter_mut().find(|group| self.page(group[0]) == page) {
                    Some(group) => group.insert(1, id),
                    None => groups.insert(0, vec![id]),
                }
            }
        }
        Some(groups)
    }

    fn ordered(&self, groups: Vec<Vec<Id>>) -> Vec<Id> {
        let page = |chain: &[Id]| self.page(chain[0]).unsigned_abs();
        let mut groups = groups.into_iter();
        let first = groups.next().expect("a match makes a group");
        let mut best = page(&first);
        let mut chains = vec![self.weighed(first)];
        for group in groups {
            let chain = self.weighed(group);
            if page(&chain) < best {
                best = page(&chain);
                chains.insert(0, chain);
            } else {
                chains.insert(1, chain);
            }
        }
        chains.concat()
    }

    fn weighed(&self, group: Vec<Id>) -> Vec<Id> {
        let (tag, line) = (self.node(group[0]).tag, self.node(group[0]).line);
        let mut weighed_hboxes = std::collections::HashSet::new();
        let mut chain: Vec<(Id, usize)> = Vec::new();
        for id in group {
            let parent = self.node(id).parent;
            let weight = match parent {
                Some(parent) if !weighed_hboxes.contains(&parent) => {
                    if self.hbox(parent).is_some() {
                        weighed_hboxes.insert(parent);
                    }
                    self.children(parent)
                        .filter(|&c| self.node(c).tag == tag && self.node(c).line == line)
                        .count()
                }
                _ => 0,
            };
            if chain.is_empty() || weight > chain[0].1 {
                chain.insert(0, (id, weight));
            } else if weight > 0 {
                let at = (1..chain.len())
                    .find(|&k| weight >= chain[k].1)
                    .unwrap_or(chain.len() - 1);
                chain.insert(at + 1, (id, weight));
            }
        }
        chain.into_iter().map(|(id, _)| id).collect()
    }

    fn shown(&self, id: Id) -> Shown {
        let seen = self.seen(self.settled(id));
        Shown {
            page: self.page(id),
            h: self.visible_h(seen.h),
            v: self.visible_v(seen.v) + self.visible_size(seen.depth),
            width: self.visible_size(seen.width),
            height: self.visible_size(seen.height) + self.visible_size(seen.depth),
        }
    }

    /// The box that shows a node: its own, or the line's it's set in.
    fn settled(&self, id: Id) -> Id {
        let mut node = id;
        if !self.node(node).kind.is_box() {
            node = self.node(node).parent.unwrap_or(node);
        }
        let bound = (1_500_000.0 / (f64::from(self.magnification) / 1000.0)) as i32;
        let mean = self.mean_line(node);
        let mut up = node;
        while let Some(parent) = self.node(up).parent {
            up = parent;
            let at = self.node(parent).at;
            if self.node(parent).kind.is_hbox() {
                if mean.abs_diff(self.mean_line(parent)) > 1 {
                    break;
                }
                if at.width > bound || at.height.saturating_add(at.depth) > bound {
                    node = parent;
                    break;
                }
                node = parent;
            }
        }
        node
    }

    fn mean_line(&self, id: Id) -> i32 {
        let node = self.node(id);
        let hbox = self.hbox(id).or_else(|| self.hbox(node.parent?));
        hbox.map_or(node.line, |hbox| hbox.mean_line)
    }

    /// The source lines a page typesets: for each input, the first and last line of its boxes on the page, inputs in
    /// the order the page first reaches them. None for a page the file doesn't have.
    pub fn page_lines(&self, page: i32) -> Option<Vec<(&str, i32, i32)>> {
        let sheet = self.sheets.iter().find(|sheet| sheet.page == page)?;
        let mut spans: Vec<(i32, i32, i32)> = Vec::new();
        let mut stack = vec![sheet.node];
        while let Some(id) = stack.pop() {
            let node = self.node(id);
            if node.line > 0 && self.inputs.contains_key(&node.tag) {
                match spans.iter_mut().find(|(tag, ..)| *tag == node.tag) {
                    Some((_, first, last)) => {
                        (*first, *last) = ((*first).min(node.line), (*last).max(node.line))
                    }
                    None => spans.push((node.tag, node.line, node.line)),
                }
            }
            let children: Vec<Id> = self.children(id).collect();
            stack.extend(children.into_iter().rev());
        }
        let named =
            |(tag, first, last): (i32, i32, i32)| (self.inputs[&tag].name.as_str(), first, last);
        Some(spans.into_iter().map(named).collect())
    }

    pub fn inverse(&self, page: i32, h: f32, v: f32) -> Option<(&str, i32)> {
        let sheet = self.sheets.iter().find(|sheet| sheet.page == page)?;
        let hit = Point {
            h: i64::from(((h - self.x_offset) / self.unit) as i32),
            v: i64::from(((v - self.y_offset) / self.unit) as i32),
        };
        let mut hboxes = sheet.hboxes.iter().rev().copied();
        let ((mut left, right), container) =
            match hboxes.by_ref().find(|&id| self.contains(hit, id)) {
                Some(first) => {
                    let mut node = first;
                    for other in hboxes.filter(|&other| self.contains(hit, other)) {
                        node = self.smallest(other, node);
                    }
                    let node = self.deepest(hit, node, false).node?;
                    (self.closest_children(hit, node), node)
                }
                None => {
                    let top = self.node(sheet.node).child?;
                    ((self.closest_deep_child(hit, top), NOWHERE), top)
                }
            };
        match (left.node, right.node) {
            (Some(l), Some(r)) => {
                let (ln, rn) = (self.node(l), self.node(r));
                if ln.place() != rn.place() {
                    if rn.line < ln.line || (rn.line == ln.line && left.distance > right.distance) {
                        left.node = Some(r);
                    }
                } else if left.distance > right.distance {
                    left.node = Some(r);
                }
            }
            (None, Some(_)) => left = right,
            (None, None) => left.node = Some(container),
            (Some(_), None) => {}
        }
        let node = self.node(left.node?);
        let input = self.inputs.get(&node.tag)?;
        Some((&input.name, node.line))
    }

    fn contains(&self, hit: Point, id: Id) -> bool {
        self.h_ordered(hit, id) == 0 && self.v_ordered(hit, id) == 0
    }

    fn smallest(&self, node: Id, other: Id) -> Id {
        let measure = |id: Id| {
            let seen = self.seen(id);
            let height =
                u64::from(seen.depth.unsigned_abs()) + u64::from(seen.height.unsigned_abs());
            (
                height * u64::from(seen.width.unsigned_abs()),
                self.node(id).at.width.unsigned_abs(),
                height,
            )
        };
        let ((area, width, height), (other_area, other_width, other_height)) =
            (measure(node), measure(other));
        if area != other_area {
            return if area < other_area { node } else { other };
        }
        if width != other_width {
            return if width > other_width { node } else { other };
        }
        if height > other_height { other } else { node }
    }

    fn h_ordered(&self, hit: Point, id: Id) -> i64 {
        let node = self.node(id);
        match node.kind {
            kind if kind.is_box() => {
                let seen = self.seen(id);
                let min = i64::from(seen.h);
                outside(hit.h, min, min + i64::from(seen.width).abs())
            }
            Kind::Kern => {
                let (h, width) = (i64::from(node.at.h), i64::from(node.at.width));
                let (min, max) = if width < 0 {
                    (h, h - width)
                } else {
                    (h - width, h)
                };
                let middle = (min + max) / 2;
                if hit.h < min {
                    min - hit.h + 1
                } else if hit.h > max {
                    max - hit.h - 1
                } else if hit.h > middle {
                    max - hit.h + 1
                } else {
                    min - hit.h - 1
                }
            }
            Kind::Rule | Kind::Glue | Kind::Math | Kind::Boundary | Kind::BoxBoundary => {
                i64::from(node.at.h) - hit.h
            }
            _ => FAR,
        }
    }

    fn v_ordered(&self, hit: Point, id: Id) -> i64 {
        let node = self.node(id);
        let (v, height, depth) = match node.kind {
            kind if kind.is_box() => {
                let seen = self.seen(id);
                (seen.v, seen.height, seen.depth)
            }
            Kind::Rule | Kind::Kern | Kind::Glue | Kind::Math => {
                let parent = node.parent.map(|p| self.node(p).at).unwrap_or_default();
                (node.at.v, parent.height, parent.depth)
            }
            _ => return FAR,
        };
        let v = i64::from(v);
        let (min, max) = (v - i64::from(height).abs(), v + i64::from(depth).abs());
        outside(hit.v, min, max)
    }

    fn distance(&self, hit: Point, id: Id) -> i64 {
        let node = self.node(id);
        let at = node.at;
        let parent_height = || i64::from(node.parent.map_or(0, |p| self.node(p).at.height)).abs();
        let (h, v) = (i64::from(at.h), i64::from(at.v));
        let to_box = |min_h: i64, max_h: i64, min_v: i64, max_v: i64| {
            outside(hit.h, min_h, max_h).abs() + outside(hit.v, min_v, max_v).abs()
        };
        match node.kind {
            Kind::VBox | Kind::HBox(_) => {
                self.h_ordered(hit, id).abs() + self.v_ordered(hit, id).abs()
            }
            Kind::VoidVBox | Kind::VoidHBox => {
                let (top, bottom) = (
                    v - i64::from(at.height).abs(),
                    v + i64::from(at.depth).abs(),
                );
                let right = h + i64::from(at.width).abs();
                to_box(h, h, top, bottom).min(to_box(right, right, top, bottom))
            }
            Kind::Kern => {
                let (other, top) = (h - i64::from(at.width), v - parent_height());
                to_box(h, h, top, v).min(to_box(other, other, top, v))
            }
            Kind::Glue | Kind::Math | Kind::Boundary | Kind::BoxBoundary => {
                to_box(h, h, v - parent_height(), v)
            }
            _ => FAR,
        }
    }

    fn deepest(&self, hit: Point, id: Id, anywhere: bool) -> Near {
        if self.node(id).child.is_none() {
            return NOWHERE;
        }
        let near = self.children(id);
        let near = near.filter(|&child| anywhere || self.contains(hit, child));
        let mut deep = near.map(|child| self.deepest(hit, child, anywhere));
        if let Some(deep) = deep.find(|deep| deep.node.is_some()) {
            return deep;
        }
        if self.node(id).kind == Kind::VBox {
            let mut best = NOWHERE;
            for child in self.children(id).filter(|&c| self.node(c).child.is_some()) {
                let distance = self.distance(hit, child);
                if distance < best.distance || (!anywhere && distance == best.distance) {
                    best = Near::at(child, distance);
                }
            }
            if best.node.is_some() {
                return best;
            }
        }
        if self.contains(hit, id) {
            Near::at(id, 0)
        } else {
            NOWHERE
        }
    }

    fn closest_deep_child(&self, hit: Point, id: Id) -> Near {
        let mut best = NOWHERE;
        for child in self.children(id) {
            let near = if self.node(child).kind.is_box() {
                self.closest_deep_child(hit, child)
            } else {
                Near::at(child, self.distance(hit, child))
            };
            let kern = near.node.is_some_and(|n| self.node(n).kind == Kind::Kern);
            if near.distance < best.distance || (near.distance == best.distance && !kern) {
                best = near;
            }
        }
        best
    }

    fn closest_children(&self, hit: Point, id: Id) -> (Near, Near) {
        if self.hbox(id).is_none() || self.node(id).child.is_none() {
            return (NOWHERE, NOWHERE);
        }
        let (mut left, mut right) = (NOWHERE, NOWHERE);
        let earlier = |node: Id, than: Id| {
            let (n, t) = (self.node(node), self.node(than));
            t.tag == n.tag && (t.line > n.line || (t.line == n.line && t.column > n.column))
        };
        for child in self.children(id) {
            let distance = self.h_ordered(hit, child);
            if distance == 0 {
                if self.node(child).child.is_some() {
                    return self.closest_children(hit, child);
                }
                left = Near::at(child, 0);
                continue;
            }
            let side = if distance > 0 { &mut right } else { &mut left };
            let distance = distance.abs();
            if side.distance > distance
                || (side.distance == distance && side.node.is_some_and(|than| earlier(child, than)))
            {
                *side = Near::at(child, distance);
            }
        }
        for side in [&mut left, &mut right] {
            if let Some(node) = side.node {
                let deep = self.deepest(hit, node, true);
                if deep.node.is_some() {
                    *side = deep;
                }
                if let Some(child) = self.closest_deep_child(hit, side.node.unwrap_or(node)).node {
                    side.node = Some(child);
                }
            }
        }
        (left, right)
    }
}
