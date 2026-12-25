use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Serialize;

use crate::facts::{Facts, Heading, Input, Kind, Named, Slip};
use crate::logparse::{LogItem, Severity, Topic};
use crate::message::Message;
use crate::messages;
use crate::syntax::comments::Thread;
use crate::syntax::{Installed, SymbolKind, Symbols, headings};

#[derive(Default)]
pub struct Scan {
    pub facts: BTreeMap<String, Arc<Facts>>,
    pub symbols: Arc<Symbols>,
}

impl Scan {
    pub fn new(
        facts: BTreeMap<String, Arc<Facts>>,
        files: Vec<String>,
        installed: Arc<Installed>,
    ) -> Self {
        let by_file = facts
            .iter()
            .map(|(file, facts)| (file.clone(), Arc::clone(&facts.defined)));
        let symbols = Symbols {
            files,
            by_file: by_file.collect(),
            installed,
        };
        Self {
            facts,
            symbols: Arc::new(symbols),
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OutlineNode {
    index: usize,
    heading: Heading,
    fold_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    children: Option<Vec<Self>>,
}

fn outline_tree(outline: &[Heading]) -> Vec<OutlineNode> {
    fn nest(
        outline: &[Heading],
        next: &mut usize,
        above: Option<usize>,
        seen: &mut HashMap<String, usize>,
    ) -> Vec<OutlineNode> {
        let mut nodes = Vec::new();
        while let Some(heading) = outline.get(*next)
            && above.is_none_or(|depth| heading.depth > depth)
        {
            let index = *next;
            *next += 1;
            let file = &heading.file;
            let title = if heading.untitled {
                "(untitled)"
            } else {
                &heading.title
            };
            let key = format!("{file}\t{}:{title}", heading.depth);
            let count = seen.entry(key.clone()).or_default();
            *count += 1;
            let fold_key = format!("{key}#{count}");
            let children = nest(outline, next, Some(heading.depth), seen);
            nodes.push(OutlineNode {
                index,
                heading: heading.clone(),
                fold_key,
                children: (!children.is_empty()).then_some(children),
            });
        }
        nodes
    }
    nest(outline, &mut 0, None, &mut HashMap::new())
}

// A limit a person set for a count, and how far the count runs over it: nothing while it is within.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Limit {
    pub limit: u32,
    pub over: u32,
}

impl Limit {
    pub fn of(limit: u32, count: usize) -> Self {
        let over = count.saturating_sub(limit as usize);
        Self {
            limit,
            over: u32::try_from(over).unwrap_or(u32::MAX),
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    #[serde(skip)]
    pub outline: Vec<Heading>,
    #[serde(skip)]
    pub files: Vec<String>,
    tree: Vec<OutlineNode>,
    words: usize,
    // The project's word limit beside `words`, when they count the main file's document.
    word_limit: Option<Limit>,
    heading_styles: Vec<headings::HeadingStyle>,
    packages: Vec<String>,
    #[serde(skip)]
    main: bool,
}

impl Analysis {
    pub fn words(&self) -> usize {
        self.words
    }

    pub fn word_limit(&self) -> Option<Limit> {
        self.word_limit
    }

    /// Sets the project's word limit beside the count. The limit is for the document the main file makes, so the
    /// count of a shown file the main file doesn't reach goes without it.
    pub fn against(mut self, limit: Option<u32>) -> Self {
        let limit = limit.filter(|_| self.main);
        self.word_limit = limit.map(|limit| Limit::of(limit, self.words));
        self
    }
}

pub fn analyze(scan: &Scan, main: Option<&str>, shown: Option<&str>) -> Analysis {
    let walk = Walk::containing(scan, main, shown);
    let class = main.and_then(|main| scan.facts.get(main)?.class.as_deref());
    let packages: BTreeSet<&String> = walk.files.iter().flat_map(|(_, f)| &f.packages).collect();
    Analysis {
        tree: outline_tree(&walk.outline),
        words: walk.words,
        word_limit: None,
        main: walk
            .files
            .first()
            .is_some_and(|(file, _)| Some(*file) == main),
        heading_styles: headings::heading_styles(class),
        packages: packages.into_iter().cloned().collect(),
        files: walk
            .files
            .into_iter()
            .map(|(file, _)| file.to_owned())
            .collect(),
        outline: walk.outline,
    }
}

/// Whether the document a file is part of loads a package, and else the file whose preamble would.
#[derive(Debug, PartialEq, Eq)]
pub enum Loading {
    Loaded,
    AddTo(String),
    NoPreamble,
}

/// Looks for `package` in what the main file reads, when that reaches `file`, else in what `file` itself reads. A
/// package none of them loads goes in the first of them that has a `\documentclass` or a `\usepackage`.
pub fn loading(scan: &Scan, main: Option<&str>, file: &str, package: &str) -> Loading {
    let mut preamble = None;
    for (path, facts) in Walk::containing(scan, main, Some(file)).files {
        if facts.packages.iter().any(|loaded| loaded == package) {
            return Loading::Loaded;
        }
        if facts.new_package.is_some() {
            preamble.get_or_insert(path);
        }
    }
    preamble.map_or(Loading::NoPreamble, |path| Loading::AddTo(path.to_owned()))
}

/// The words of the document the main file makes, as the outline counts them.
pub fn words(scan: &Scan, main: &str) -> usize {
    Walk::from(scan, main).words
}

/// The source files the main file reaches, in the order it reads them.
pub(crate) fn reached<'a>(scan: &'a Scan, main: &str) -> Vec<(&'a str, &'a Facts)> {
    Walk::from(scan, main).files
}

pub(crate) const INPUT_DEPTH: usize = 15;

fn literal(name: &str) -> bool {
    !name.is_empty() && !name.contains(['\\', '#'])
}

fn read<'a>(facts: &'a Facts, names: &'a [Named]) -> impl Iterator<Item = &'a Named> {
    names
        .iter()
        .filter(|n| facts.end.is_none_or(|end| n.place < end))
}

struct Walk<'a> {
    scan: &'a Scan,
    files: Vec<(&'a str, &'a Facts)>,
    labels: Vec<(&'a str, &'a Named)>,
    slips: Vec<(&'a str, &'a Slip)>,
    missing: Vec<(&'a str, &'a Input)>,
    /// Whether an input is a file whose facts aren't read, such as a `.bbl`.
    unread: bool,
    outline: Vec<Heading>,
    words: usize,
}

impl<'a> Walk<'a> {
    fn containing(scan: &'a Scan, main: Option<&str>, shown: Option<&str>) -> Self {
        let walk = Self::from(scan, main.unwrap_or_default());
        match shown {
            Some(file) if !walk.files.iter().any(|(read, _)| *read == file) => {
                Self::from(scan, file)
            }
            _ => walk,
        }
    }

    fn from(scan: &'a Scan, file: &str) -> Self {
        let mut walk = Self {
            scan,
            files: Vec::new(),
            labels: Vec::new(),
            slips: Vec::new(),
            missing: Vec::new(),
            unread: false,
            outline: Vec::new(),
            words: 0,
        };
        walk.read(file, &[], 0);
        walk
    }

    fn read(&mut self, file: &str, within: &[String], depth: usize) {
        let scan = self.scan;
        if depth == INPUT_DEPTH {
            return;
        }
        let Some((file, facts)) = scan.facts.get_key_value(file) else {
            self.unread = true;
            return;
        };
        let file = file.as_str();
        if self.files.iter().any(|(read, ..)| *read == file) {
            return;
        }
        self.files.push((file, facts));
        let mut labels = read(facts, &facts.defined.labels).peekable();
        let mut slips = facts.slips.iter().peekable();
        let headings = &facts.headings;
        let placed = |heading: &Heading| Heading {
            file: file.to_owned(),
            ..heading.clone()
        };
        let mut at = 0;
        let inputs = facts.inputs.iter();
        for input in inputs.filter(|i| facts.end.is_none_or(|end| i.place < end)) {
            while let Some(label) = labels.next_if(|label| label.place < input.place) {
                self.labels.push((file, label));
            }
            while let Some(slip) = slips.next_if(|slip| slip.place < input.place) {
                self.slip(file, slip);
            }
            self.outline
                .extend(headings[at..input.before].iter().map(placed));
            at = input.before;
            match input.resolve(within, |rel| scan.symbols.spelt(rel)) {
                Some((input, within)) => self.read(&input, &within, depth + 1),
                None => self.missing.push((file, input)),
            }
        }
        self.outline.extend(headings[at..].iter().map(placed));
        self.words += facts.words;
        self.labels.extend(labels.map(|label| (file, label)));
        slips.for_each(|slip| self.slip(file, slip));
    }

    fn slip(&mut self, file: &'a str, slip: &'a Slip) {
        let begun = self
            .slips
            .iter()
            .rposition(|(_, open)| match (&open.kind, &slip.kind) {
                (Kind::Unended(a), Kind::Unbegun(b)) => a == b,
                _ => false,
            });
        match begun {
            Some(begun) => drop(self.slips.remove(begun)),
            None => self.slips.push((file, slip)),
        }
    }
}

fn twice<'a>(
    defined: impl IntoIterator<Item = (&'a str, &'a Named)>,
    said: fn(&str, u32, &str) -> Message,
) -> Vec<LogItem> {
    let mut first = HashMap::new();
    let mut twice = Vec::new();
    for (file, named) in defined.into_iter().filter(|(_, n)| literal(&n.name)) {
        match first.entry(named.name.as_str()) {
            Entry::Vacant(entry) => {
                entry.insert((file, named.place.line));
            }
            Entry::Occupied(entry) => {
                let (at, line) = entry.get();
                let message = said(&named.name, *line, at);
                twice.push(warning(file, named.place.line, message));
            }
        }
    }
    twice
}

fn warning(file: &str, line: u32, message: Message) -> LogItem {
    LogItem::new(Severity::Warning, Some(file.into()), Some(line), message)
}

/// Whether the project has every `.bib` a bibliography command names, and those it has, as it spells them, each once.
fn named_bibliographies(walk: &Walk) -> (bool, Vec<String>) {
    let (mut all, mut bibs) = (true, Vec::new());
    for name in walk
        .files
        .iter()
        .flat_map(|(_, facts)| &facts.bibliographies)
    {
        match walk.scan.symbols.spelt(name) {
            Some(bib) if !bibs.contains(&bib) => bibs.push(bib),
            None => all = false,
            _ => {}
        }
    }
    (all, bibs)
}

/// The project's `.bib` files that the main file's bibliography commands name, each once.
pub fn bibliographies(scan: &Scan, main: &str) -> Vec<String> {
    named_bibliographies(&Walk::from(scan, main)).1
}

pub fn check(scan: &Scan, main: &str) -> Vec<LogItem> {
    let (walk, symbols) = (Walk::from(scan, main), &scan.symbols);
    let reached = || walk.files.iter().copied();
    let undefined = |kind, said: fn(&str) -> Message, defined: &HashSet<&str>| -> Vec<LogItem> {
        let uses =
            reached().flat_map(|(file, facts)| read(facts, &facts.uses).map(move |u| (file, u)));
        let uses = uses.filter(|(_, used)| used.kind == kind && literal(&used.name));
        let undefined = uses.filter(|(_, used)| !defined.contains(&*used.name));
        let item = |(file, used): (&str, &Named)| LogItem {
            topic: Some(Topic::UndefinedReference),
            ..warning(file, used.place.line, said(&used.name))
        };
        undefined.map(item).collect()
    };
    let packages: HashSet<&str> = reached()
        .flat_map(|(_, facts)| &facts.packages)
        .map(String::as_str)
        .collect();
    let mut items = twice(walk.labels.iter().copied(), |name, line, file| {
        messages::label_defined_twice(name, line, file)
    });

    // A label a macro makes from its argument has a name only TeX knows.
    let labels_known = walk.labels.iter().all(|(_, label)| literal(&label.name));
    if labels_known && !packages.contains("xr") && !packages.contains("xr-hyperref") {
        let mut labels: HashSet<&str> = walk.labels.iter().map(|(_, l)| l.name.as_str()).collect();
        if packages.contains("lastpage") {
            labels.extend(["LastPage", "VeryLastPage"]);
        }
        items.extend(undefined(
            SymbolKind::Label,
            |name| messages::no_label(name),
            &labels,
        ));
    }

    let (every_bib_found, bibs) = named_bibliographies(&walk);
    let entries = bibs.iter().filter_map(|bib| scan.facts.get_key_value(bib));
    let entries: Vec<(&str, &Named)> = entries
        .flat_map(|(bib, facts)| {
            facts
                .defined
                .citations
                .iter()
                .map(move |c| (bib.as_str(), c))
        })
        .collect();
    items.extend(twice(entries.iter().copied(), |name, line, file| {
        messages::citation_defined_twice(name, line, file)
    }));
    if every_bib_found && !walk.unread {
        let bibitems = reached().flat_map(|(_, facts)| read(facts, &facts.defined.citations));
        let mut keys: HashSet<&str> = bibitems.map(|c| c.name.as_str()).collect();
        keys.extend(entries.iter().map(|(_, c)| c.name.as_str()));
        keys.insert("*");
        items.extend(undefined(
            SymbolKind::Citation,
            |name| messages::no_citation(name),
            &keys,
        ));
    }

    let in_tex = |name: &str| {
        let name = name.rsplit('/').next().unwrap_or(name);
        let name = name.strip_suffix(".tex").unwrap_or(name);
        let inputs = &symbols.installed.inputs;
        inputs.is_empty() || inputs.binary_search_by(|i| i.as_str().cmp(name)).is_ok()
    };
    let unread = walk.missing.iter();
    let unread: Vec<_> = unread
        .filter(|(_, input)| !literal(&input.name) || !in_tex(&input.name))
        .collect();
    let missing = unread.iter().filter(|(_, input)| literal(&input.name));
    items.extend(
        missing
            .map(|(file, input)| warning(file, input.place.line, messages::no_file(&input.name))),
    );

    let slips = walk.slips.iter().filter(|(_, slip)| {
        unread.is_empty() || !matches!(slip.kind, Kind::Unbegun(_) | Kind::Unended(_))
    });
    items.extend(slips.map(|&(file, slip)| {
        let kind = if slip.kind == Kind::Unbalanced {
            Severity::Warning
        } else {
            Severity::Error
        };
        let message = slip.message.clone();
        LogItem::new(kind, Some(file.into()), Some(slip.place.line), message)
    }));
    items.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    items
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
pub struct FileLine {
    pub file: String,
    pub line: u32,
}

// A label or citation key across the project: where it is defined and where it is used.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Indexed {
    pub name: String,
    // For a bibliography entry, its authors, year and title.
    pub detail: Option<String>,
    pub defined: Vec<FileLine>,
    pub used: Vec<FileLine>,
}

/// Every label or citation key the project's sources define or use, by name. Unlike the checks, this reads every
/// source file, not only those the main file reaches, so a file not yet included still shows what it holds.
pub fn index(scan: &Scan, kind: SymbolKind) -> Vec<Indexed> {
    if !matches!(kind, SymbolKind::Label | SymbolKind::Citation) {
        return Vec::new();
    }
    let mut names: BTreeMap<&str, Indexed> = BTreeMap::new();
    for (file, facts) in &scan.facts {
        let at = |named: &Named| FileLine {
            file: file.clone(),
            line: named.place.line,
        };
        let defined = match kind {
            SymbolKind::Label => &facts.defined.labels,
            _ => &facts.defined.citations,
        };
        for named in read(facts, defined).filter(|named| literal(&named.name)) {
            let indexed = indexed(&mut names, &named.name);
            indexed.defined.push(at(named));
            if indexed.detail.is_none() {
                indexed.detail.clone_from(&named.detail);
            }
        }
        let uses = read(facts, &facts.uses).filter(|used| used.kind == kind);
        for used in uses.filter(|used| literal(&used.name) && used.name != "*") {
            indexed(&mut names, &used.name).used.push(at(used));
        }
    }
    names.into_values().collect()
}

#[derive(Serialize, JsonSchema)]
pub struct FileThreads {
    pub file: String,
    pub threads: Vec<Thread>,
}

/// The comment threads of every source file that has any. As for the index, every file is read, not only those the
/// main file reaches.
pub fn threads(facts: &BTreeMap<String, Arc<Facts>>) -> Vec<FileThreads> {
    let files = facts.iter().filter(|(_, facts)| !facts.threads.is_empty());
    let files = files.map(|(file, facts)| FileThreads {
        file: file.clone(),
        threads: facts.threads.clone(),
    });
    files.collect()
}

/// Every citation key the project's sources cite, `*` among them when one cites every entry.
pub fn cited(scan: &Scan) -> HashSet<String> {
    let uses = scan
        .facts
        .values()
        .flat_map(|facts| read(facts, &facts.uses));
    let cited = uses.filter(|used| used.kind == SymbolKind::Citation);
    cited.map(|used| used.name.clone()).collect()
}

fn indexed<'a, 'n>(names: &'a mut BTreeMap<&'n str, Indexed>, name: &'n str) -> &'a mut Indexed {
    names.entry(name).or_insert_with(|| Indexed {
        name: name.to_owned(),
        detail: None,
        defined: Vec::new(),
        used: Vec::new(),
    })
}
