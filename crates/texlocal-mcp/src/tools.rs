//! The tools an agent calls, each a request to the session of an open project.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ProgressNotificationParam,
    ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use texlocal_core::agents::Agent;
use texlocal_core::agents::AgentActivity::{Compiling, Working};
use texlocal_core::session::{ProjectOpen, Sessions};
use texlocal_core::{CoreError, messages};

use crate::text;

const INSTRUCTIONS: &str = "These tools work on the LaTeX projects open in TeXLocal as its editor has them, unsaved \
edits included. Paths are relative to the project's folder, and lines and pages count from 1. A tool works on the \
project whose folder the agent runs in, or on the only project open; otherwise name one with `project`. TeXLocal may \
ask its user to let this agent in the first time it works on a project. Besides reading, the tools change the \
project: their edits go through TeXLocal, so a file open in the editor takes the change as an edit that can be \
undone, and History saves a version before an agent's edits, which `restore_version` puts back. Hidden files and \
folders, the build folder and paths through links that lead out of the project are out of reach. Editing the files \
on disk directly also works, and TeXLocal keeps versions of changes made outside it. Read a file before editing it. \
`projects` lists every project TeXLocal knows; `open_project`, `new_project` and `import_document` open one in its \
window, but an agent can't close or remove a project. Shell escape is for the person to turn on: if they have, a \
build can run programs.";

/// What the helper says about the agent that started it.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hello {
    pub texlocal: u32,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    // Where the client says the project is, as Claude Code's CLAUDE_PROJECT_DIR.
    #[serde(default)]
    pub project_dir: Option<PathBuf>,
    #[serde(default)]
    pub program: String,
}

pub(crate) struct Tools {
    sessions: Arc<Sessions>,
    agent: Agent,
    folders: Vec<PathBuf>,
    // When the app started listening.
    started: Instant,
}

/// How long after the app starts a call waits for a project to open. An agent may have opened the app, which then
/// reopens the projects open when it quit.
const RESTORING: Duration = Duration::from_secs(15);

/// How long `open_project`, `new_project` and `import_document` wait for the project's window to open.
const OPENING: Duration = Duration::from_secs(20);

/// A side of a page's region that an agent left out, which reaches the page's edge.
const PAST_THE_EDGE: f64 = 1e6;

impl Tools {
    pub fn new(sessions: Arc<Sessions>, agent: Agent, hello: Hello, started: Instant) -> Self {
        let folders = [hello.project_dir, hello.cwd].into_iter().flatten();
        let folders = folders
            .filter(|dir| dir.is_absolute())
            .map(|dir| real(&dir))
            .collect();
        Self {
            sessions,
            agent,
            folders,
            started,
        }
    }
}

/// The server's name, version, instructions and capabilities.
pub(crate) fn info() -> ServerConfig {
    let mut server = Implementation::new("texlocal", env!("CARGO_PKG_VERSION"));
    server.title = Some("TeXLocal".into());
    ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
        .with_server_info(server)
        .with_instructions(INSTRUCTIONS)
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

// The arguments of each tool. Their doc comments are the descriptions the agent reads.

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

/// Leaves a field out of what is sent, without marking it write-only in the tool's schema, as `skip_serializing` does.
fn always<T>(_: &T) -> bool {
    true
}

/// Structs of a tool's arguments, each with `project` first. Without it, those that match a request serialise to it.
macro_rules! on_project {
    ($($name:ident { $($(#[doc = $doc:literal])* $field:ident: $ty:ty,)* })*) => {$(
        #[derive(Deserialize, Serialize, JsonSchema)]
        #[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
        struct $name {
            /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
            #[serde(skip_serializing_if = "always")]
            project: Option<String>,
            $($(#[doc = $doc])* $field: $ty,)*
        }
    )*};
}

on_project! {
    OnProject {}
    ReadFile {
        /// The file, relative to the project's folder, such as `chapters/intro.tex`.
        path: String,
        /// The first line to read, from 1. Defaults to 1.
        from: Option<u32>,
        /// The last line to read. Defaults to 400 lines on from `from`.
        to: Option<u32>,
    }
    Compile {
        /// How many seconds to wait for the build, from 1 to 600; 50 if left out. A build still going then carries on,
        /// and `diagnostics` shows how it ended.
        wait_seconds: Option<u32>,
    }
    Page {
        /// Which of the results to start from, counting from 0.
        offset: Option<usize>,
        /// How many results to give, up to 500; 100 if left out.
        limit: Option<usize>,
    }
    Search {
        /// The text to find, taken literally.
        query: String,
        /// Whether upper and lower case must match. Defaults to false.
        match_case: Option<bool>,
        /// Whether to match whole words only. Defaults to false.
        whole_word: Option<bool>,
        /// Which of the matches to start from, counting from 0.
        offset: Option<usize>,
        /// How many matches to give, up to 100, the most a search finds; 100 if left out.
        limit: Option<usize>,
    }
    Labels {
        /// One label to look up. Leave it out for every label.
        name: Option<String>,
        /// Which of the labels to start from, counting from 0.
        offset: Option<usize>,
        /// How many labels to give, up to 500; 100 if left out.
        limit: Option<usize>,
    }
    Citations {
        /// One citation key to look up. Leave it out for every key.
        key: Option<String>,
        /// Which of the keys to start from, counting from 0.
        offset: Option<usize>,
        /// How many keys to give, up to 500; 100 if left out.
        limit: Option<usize>,
    }
    Comments {
        /// One file to list the comments of, relative to the project's folder. Leave it out for every file.
        path: Option<String>,
        /// Which of the threads to start from, counting from 0.
        offset: Option<usize>,
        /// How many threads to give, up to 500; 100 if left out.
        limit: Option<usize>,
    }
    AddComment {
        /// The LaTeX file, relative to the project's folder.
        path: String,
        /// The line, from 1, that the new thread goes above; with `reply`, a line of the thread to reply to.
        line: u32,
        /// What to say, on one line: line breaks become spaces.
        text: String,
        /// Whether to reply to the thread at `line` rather than start one above it. Defaults to false.
        reply: Option<bool>,
    }
    ResolveComment {
        /// The LaTeX file, relative to the project's folder.
        path: String,
        /// A line of the thread, from 1, as `comments` gives it.
        line: u32,
    }
    CommentAsTodo {
        /// The LaTeX file, relative to the project's folder.
        path: String,
        /// A line of the thread, from 1, as `comments` gives it.
        line: u32,
    }
    PdfLocation {
        /// The source file, relative to the project's folder.
        file: String,
        /// The line in it, from 1.
        line: u32,
    }
    SourceLocation {
        /// The PDF page, from 1.
        page: u32,
        /// Points from the page's left edge.
        x: f64,
        /// Points from the page's top edge.
        y: f64,
    }
    PageLines {
        /// The PDF page, from 1.
        page: u32,
    }
    WriteFile {
        /// The file, relative to the project's folder, such as `chapters/intro.tex`.
        path: String,
        /// The whole of the file's new text.
        text: String,
    }
    EditFile {
        /// The file, relative to the project's folder.
        path: String,
        /// The text to replace, exactly as the file has it, with its spaces and line breaks.
        old_text: String,
        /// The text to put in its place.
        new_text: String,
        /// Whether to replace every place the text is, rather than the one place. Defaults to false.
        replace_all: Option<bool>,
    }
    RenameSymbol {
        /// What to rename.
        kind: SymbolArg,
        /// The name it has now.
        from: String,
        /// The new name, without spaces, braces, commas, `%` or `\`.
        to: String,
    }
    ReplaceAll {
        /// The text to find, taken literally.
        query: String,
        /// The text to put in place of each match.
        replacement: String,
        /// Whether upper and lower case must match. Defaults to false.
        match_case: Option<bool>,
        /// Whether to match whole words only. Defaults to false.
        whole_word: Option<bool>,
    }
    AddReference {
        /// A DOI, such as `10.1145/3290605.3300857`, or an arXiv identifier, such as `2101.00001`; a doi.org or
        /// arxiv.org link works too.
        id: String,
    }
    FindReference {
        /// Words of its title, its authors' names, or both, such as `Vaswani attention is all you need`.
        query: String,
    }
    ReferenceInPdf {
        /// The full path of the paper's PDF on this computer.
        path: String,
    }
    ApplyBibliographyFix {
        /// The fix, exactly as `tidy_bibliography` gave it.
        fix: FixArg,
    }
    ImportReferences {
        /// The full path of the library on this computer: a BibTeX (`.bib`), RIS (`.ris`), EndNote XML (`.xml`) or CSL
        /// JSON (`.json`) file.
        path: String,
    }
    Move {
        /// The file or folder, relative to the project's folder.
        from: String,
        /// Its new path, relative to the project's folder, such as `chapters/intro.tex`. Folders it needs are made.
        to: String,
    }
    OnPath {
        /// The file or folder, relative to the project's folder.
        path: String,
    }
    SaveVersion {
        /// A name for the version, such as `Before restructuring`.
        name: String,
    }
    CompareVersion {
        /// The version's id, from `versions`.
        id: String,
        /// The file, relative to the project's folder.
        path: String,
    }
    RestoreVersion {
        /// The version's id, from `versions`.
        id: String,
        /// The files to put back, relative to the project's folder. Leave it out for every file the version has.
        paths: Option<Vec<String>>,
    }
    Settings {
        /// The file the PDF is built from, relative to the project's folder.
        main_file: Option<String>,
        /// The TeX engine to build with.
        engine: Option<EngineArg>,
        /// Whether a build stops at its first error rather than carrying on.
        stop_on_first_error: Option<bool>,
        /// The most words the document may have, counted as `outline` counts them. 0 takes the limit off.
        word_limit: Option<u32>,
        /// The most pages the built PDF may have. 0 takes the limit off.
        page_limit: Option<u32>,
    }
    SetTagging {
        /// True to have LaTeX tag the PDF, false to take that back.
        on: bool,
    }
    PageImage {
        /// The PDF page, from 1.
        page: u32,
        /// The left edge of the region to show, in points from the page's left edge. Leave out x, y, width and height
        /// for the whole page.
        x: Option<f64>,
        /// The top edge of the region, in points from the page's top edge.
        y: Option<f64>,
        /// The region's width in points; to the page's right edge if left out.
        width: Option<f64>,
        /// The region's height in points; to the page's bottom edge if left out.
        height: Option<f64>,
        /// Pixels to a point. Left out, a whole page comes about 1200 pixels wide. An image is at most 2000 pixels on
        /// its long side.
        scale: Option<f64>,
    }
    ApplyFix {
        /// The fix's id, as `diagnostics` gives it, such as `package:graphicx`.
        id: String,
    }
    ImportFiles {
        /// The files or folders to copy in, as full paths on this computer.
        paths: Vec<String>,
        /// The project's folder to copy them into, such as `figures`; the project's own folder if left out.
        folder: Option<String>,
        /// What to do when a file of the same name is there: `replace` it, or `keep_both`, numbering the new one. Left
        /// out, nothing is copied and the answer names the clashes.
        conflict: Option<ConflictArg>,
    }
    PutBack {
        /// Where the file or folder was in the project, relative to the project's folder.
        path: String,
        /// Where it is in the Trash, as `trash` answered.
        trashed: String,
    }
    ExportZip {
        /// The full path of the zip to make, ending in `.zip`. Nothing may be there yet.
        dest: String,
        /// Whether to make it ready for arXiv: with a `00README.json` naming the main file and engine, the index and
        /// glossary files the build made, and the `.tex` files without their comment threads. Defaults to false.
        for_arxiv: Option<bool>,
    }
    ExportDocx {
        /// The full path of the Word file to make, ending in `.docx`. Nothing may be there yet.
        path: String,
    }
    ExportSubmission {
        /// The full path of the zip to make, ending in `.zip`. Nothing may be there yet.
        path: String,
        /// Whether the submission is anonymous, so that the answer lists what gives the authors away. Defaults to
        /// false.
        anonymous: Option<bool>,
    }
    ChangesPdf {
        /// The version's id, from `versions`: the changes are those made since it.
        version: String,
        /// The full path of the PDF to make, ending in `.pdf`. Nothing may be there yet.
        path: String,
    }
    LookUp {
        /// The file, relative to the project's folder.
        path: String,
        /// The line, from 1.
        line: u32,
        /// The column in characters, from 1.
        column: u32,
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OpenProject {
    /// The project's name or folder, as `projects` lists it, or the full path of a folder or `.tex` file on this
    /// computer to open where it is.
    project: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NewProject {
    /// The new project's name, which is also its folder's in TeXLocal's library.
    name: String,
    /// What it starts from; `blank` if left out.
    template: Option<TemplateArg>,
    /// The TeX engine to build with; pdfLaTeX if left out.
    engine: Option<EngineArg>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ImportDocument {
    /// The full path of the document on this computer, such as a `.docx`, `.odt`, `.md` or `.html` file.
    path: String,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all(deserialize = "snake_case", serialize = "camelCase"))]
#[schemars(inline)]
enum ConflictArg {
    Replace,
    KeepBoth,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum TemplateArg {
    /// A main file with an empty document.
    Blank,
    /// An article, with a bibliography.
    Article,
    /// A report with chapters, with a bibliography.
    Report,
    /// Beamer slides in the Madrid theme.
    #[serde(rename(serialize = "beamer"))]
    Presentation,
    /// Widescreen Beamer slides in Beamer's default theme, with a list, steps, a figure, a table and maths.
    #[serde(rename(serialize = "beamerPlain"))]
    PresentationPlain,
    /// The same slides in the Berlin theme, which shows the sections along the top.
    #[serde(rename(serialize = "beamerBerlin"))]
    PresentationBerlin,
    /// The same slides in the Berkeley theme, which lists the sections down the side.
    #[serde(rename(serialize = "beamerBerkeley"))]
    PresentationBerkeley,
    /// An A0 portrait poster in two columns of blocks, in the `tikzposter` class.
    Poster,
    /// A thesis in the `report` class: a title page, front matter, a file to a chapter, an appendix and a
    /// bibliography.
    Thesis,
    /// A one-page CV in the `article` class.
    Cv,
    /// A letter in the `letter` class.
    Letter,
    /// A two-column conference paper in the `IEEEtran` class.
    Ieee,
    /// A conference paper in the `acmart` class, in its `sigconf` format.
    Acm,
    /// A paper for Springer's Lecture Notes in Computer Science, in the `llncs` class.
    Springer,
    /// A journal manuscript in the `elsarticle` class.
    Elsevier,
    /// A manuscript in APA 7 style in the `apa7` class, with its reference list made by biber.
    Apa,
    /// A first project for a person new to LaTeX or to TeXLocal, which teaches by being edited.
    Tour,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
enum SymbolArg {
    /// A `\label`, referred to by `\ref` and the like.
    Label,
    /// A bibliography key, cited by `\cite` and the like.
    Citation,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "lowercase",
    deny_unknown_fields
)]
#[schemars(inline)]
enum FixArg {
    /// Takes the entry `remove` out of the bibliography and cites `keep` wherever `remove` was cited.
    Merge { remove: String, keep: String },
    /// Renames the citation key `from` to `to`, in the bibliography and wherever it is cited.
    Rename { from: String, to: String },
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
enum EngineArg {
    Pdflatex,
    Xelatex,
    Lualatex,
}

/// What a tool does to the project, which its annotations tell the client.
#[derive(Clone, Copy, PartialEq)]
enum Does {
    Reads,
    /// Changes the project, adding to it or changing what can be changed back without loss.
    Adds,
    /// Overwrites or removes what is there.
    Overwrites,
}

/// The tools that change nothing more when called again with the same arguments.
const IDEMPOTENT: [&str; 10] = [
    "write_file",
    "add_reference",
    "import_references",
    "restore_version",
    "set_tagging",
    "settings",
    "stop_compile",
    "clean",
    "show",
    "open_project",
];

/// The tools that reach outside the project and TeXLocal: doi.org and arxiv.org, Crossref and PubMed, and TeX Live's
/// repository.
const OPEN_WORLD: [&str; 3] = ["add_reference", "find_reference", "apply_fix"];

fn tool<T: JsonSchema + 'static>(
    name: &'static str,
    title: &str,
    does: Does,
    description: &'static str,
) -> Tool {
    let mut annotations = ToolAnnotations::with_title(title).read_only(does == Does::Reads);
    if does != Does::Reads {
        annotations.destructive_hint = Some(does == Does::Overwrites);
        if IDEMPOTENT.contains(&name) {
            annotations.idempotent_hint = Some(true);
        }
    }
    annotations.open_world_hint = Some(OPEN_WORLD.contains(&name));
    let tool = Tool::new(name, description, Arc::new(JsonObject::new())).with_input_schema::<T>();
    tool.with_annotations(annotations)
}

/// Every tool, in the order an agent reads them.
pub(crate) fn list() -> Vec<Tool> {
    vec![
        tool::<NoArgs>(
            "projects",
            "Projects",
            Does::Reads,
            "Lists every project TeXLocal knows: those in its library and folders opened where they are, with their \
             folders, which are open, and which one the tools use when no project is named.",
        ),
        tool::<OpenProject>(
            "open_project",
            "Open a project",
            Does::Adds,
            "Opens a project in a TeXLocal window without bringing TeXLocal forward: one `projects` lists, or a folder \
             or `.tex` file on this computer, which then stays in the library, opened where it is. A zip isn't \
             opened: importing one is for the person using TeXLocal.",
        ),
        tool::<NewProject>(
            "new_project",
            "New project",
            Does::Adds,
            "Makes a project in TeXLocal's library from a template and opens it. A template is a document to start \
             from: `blank`, `article`, `report` or `thesis`; slides, `presentation` or the same in another theme as \
             `presentation_plain`, `presentation_berlin` or `presentation_berkeley`; `poster`, `cv` or `letter`; a \
             paper in a publisher's class, `ieee`, `acm`, `springer` (LNCS), `elsevier` or `apa`; or `tour`, a \
             first project that teaches by being edited. Each builds as it is made where the person's TeX has its \
             class, and `compile` names a class that is missing.",
        ),
        tool::<ImportDocument>(
            "import_document",
            "Import a document",
            Does::Adds,
            "Makes a project in TeXLocal's library from a document in a format Pandoc reads, such as Word (`.docx`), \
             OpenDocument (`.odt`), RTF, HTML, Markdown or a Jupyter notebook, and opens it. Its text becomes \
             `main.tex`, its images go to `figures`, and the citations Zotero, Mendeley or EndNote left in it go to \
             `references.bib`. The answer lists what the conversion left out, such as comments and tracked changes; \
             read `main.tex` and compile to check the rest. A document with characters pdfLaTeX's fonts lack \
             compiles with XeLaTeX or LuaLaTeX, and the answer's `notes` say so and which of them still need a font \
             named in `main.tex`. Needs Pandoc 3.1.6 or later, which the person using \
             TeXLocal can install from it. A `.tex` file is opened with `open_project` instead.",
        ),
        tool::<OnProject>(
            "project",
            "Project",
            Does::Reads,
            "Describes a project: its main file, engine and settings, its files, its word count and its PDF's page \
             count, each against the limit the project sets with what is over, how its last build went, and which \
             files are open in the editor with unsaved edits.",
        ),
        tool::<ReadFile>(
            "read_file",
            "Read a file",
            Does::Reads,
            "Reads a text file of a project, numbering its lines. Gives 400 lines unless asked for more, and at most \
             2000.",
        ),
        tool::<Compile>(
            "compile",
            "Compile",
            Does::Adds,
            "Saves the project's open documents, builds its PDF as TeXLocal does, waits for the build, and gives \
             its errors, warnings and bad boxes. If a build is going already, builds again once it ends.",
        ),
        tool::<Page>(
            "diagnostics",
            "Diagnostics",
            Does::Reads,
            "Gives the errors, warnings and bad boxes of the project's last build, with TeXLocal's own checks, such \
             as undefined references and citations, which follow the sources as they change.",
        ),
        tool::<Search>(
            "search",
            "Search",
            Does::Reads,
            "Finds text in the project's text files, as TeXLocal's Find in Project does.",
        ),
        tool::<Labels>(
            "labels",
            "Labels",
            Does::Reads,
            "Lists the project's labels with where each is defined and where it is referred to, including \
             references to labels never defined.",
        ),
        tool::<Citations>(
            "citations",
            "Citations",
            Does::Reads,
            "Lists the project's bibliography keys with each entry's authors, year and title, where it is defined \
             and where it is cited, including citations of keys no bibliography defines.",
        ),
        tool::<OnProject>(
            "outline",
            "Outline",
            Does::Reads,
            "Gives the document's parts, chapters and sections in order, with where each is, and its word count, \
             against the project's word limit when it has one. The count is of the text a reader sees: running text, \
             headings, captions, footnotes, the abstract and table cells, through the files the main file inputs. \
             Commands, maths, comments, verbatim text, labels, citation keys, file names and the bibliography are \
             left out, so it can differ from a journal's own count.",
        ),
        tool::<Comments>(
            "comments",
            "Comments",
            Does::Reads,
            "Lists the comments written in the project's LaTeX files, a thread at a time: where it is, the line it is \
             about, and each entry with who wrote it and when. A comment is a line of the source, such as `% \
             NOTE(Ada, 2026-12-10): Is this the right citation?`, with `% REPLY(…)` lines under it, written above what \
             it is about, so co-authors see it in TeXLocal, on Overleaf and in Git; `% TODO:` and `% FIXME:` lines are \
             threads too. When a comment asks for a change, make it, then reply to the comment or resolve it as the \
             person asked.",
        ),
        tool::<AddComment>(
            "add_comment",
            "Add a comment",
            Does::Adds,
            "Writes a comment into a LaTeX file, as a line the person and their co-authors see beside the text: a new \
             thread above `line`, or with `reply` a reply under the thread at `line`, signed with this agent's name \
             and today's date. Use it to ask or answer about the text, not for notes to yourself.",
        ),
        tool::<ResolveComment>(
            "resolve_comment",
            "Resolve a comment",
            Does::Overwrites,
            "Resolves the thread at `line` by taking its lines out of the file. History keeps the version before, so \
             it can be read and put back. Resolve a comment only when the person asked, or when it asked for a change \
             now made and the person wants it closed.",
        ),
        tool::<CommentAsTodo>(
            "comment_as_todo",
            "Show a comment in the PDF",
            Does::Overwrites,
            "Turns the thread at `line` into notes the PDF shows in its margin: a `\\todo{…}` of the `todonotes` \
             package for each of its entries, with its author, in place of the thread's lines. When the document \
             doesn't load `todonotes`, `\\usepackage{todonotes}` is added to its preamble in the same change, so it \
             still compiles. Do it only when the person asked to see a comment in the PDF.",
        ),
        tool::<PdfLocation>(
            "pdf_location",
            "Find in PDF",
            Does::Reads,
            "Finds where a source line is typeset in the PDF, through SyncTeX: its page and its place there in \
             points from the page's top-left corner. Needs a build.",
        ),
        tool::<SourceLocation>(
            "source_location",
            "Find in source",
            Does::Reads,
            "Finds the source line typeset at a place on a PDF page, through SyncTeX, in points from the page's \
             top-left corner. Needs a build.",
        ),
        tool::<PageLines>(
            "page_lines",
            "Lines on a page",
            Does::Reads,
            "Gives the source lines a PDF page is typeset from, by file, through SyncTeX. Needs a build.",
        ),
        tool::<WriteFile>(
            "write_file",
            "Write a file",
            Does::Overwrites,
            "Writes a whole text file of a project: makes it, with any folders it needs, or replaces all it holds. To \
             change part of a file, use `edit_file`.",
        ),
        tool::<EditFile>(
            "edit_file",
            "Edit a file",
            Does::Overwrites,
            "Replaces `old_text` (exactly as the file has it, unsaved edits included) with `new_text`. Refused \
             unless it is found once, or `replace_all` is set.",
        ),
        tool::<RenameSymbol>(
            "rename_symbol",
            "Rename a label or citation key",
            Does::Overwrites,
            "Renames a label or a citation key everywhere: where it is defined, by `\\label` or in the bibliography, \
             and every `\\ref`, `\\cite` and the like that uses it, in all the project's sources. Refused when nothing \
             defines the old name, or something defines the new one already.",
        ),
        tool::<ReplaceAll>(
            "replace_all",
            "Replace all",
            Does::Overwrites,
            "Replaces every match of some text in the project's text files, as TeXLocal's Replace All does. `search` with the same query shows what it will change.",
        ),
        tool::<AddReference>(
            "add_reference",
            "Add a reference",
            Does::Adds,
            "Adds a reference to the project's bibliography from its DOI or arXiv identifier: TeXLocal fetches its \
             BibTeX from doi.org or arxiv.org, adds the entry, and gives the key to cite it by. If the bibliography \
             has the reference already, gives the key it has. Never write a bibliography entry from memory: look the \
             reference up with this. Without its DOI, find it by its title or authors with `find_reference` first, \
             or read a paper's PDF with `reference_in_pdf`.",
        ),
        tool::<FindReference>(
            "find_reference",
            "Find a reference",
            Does::Reads,
            "Finds papers, articles and books by words of their title or their authors' names, in Crossref and \
             PubMed, and lists the matches: each one's title, authors, year, where it was published and DOI, and the \
             key of those the project's bibliography has already. Use this rather than writing an entry from memory, \
             or guessing a DOI: pick the match meant, then add it with `add_reference` and its DOI. Only the words \
             given are sent, nothing about the project.",
        ),
        tool::<ReferenceInPdf>(
            "reference_in_pdf",
            "Reference from a PDF",
            Does::Reads,
            "Reads what identifies a paper from its PDF on this computer: the DOI or arXiv identifier printed on its \
             first page or in its file's name, and the title its metadata gives. Add it with `add_reference` and the \
             identifier, or find it with `find_reference` and the title. Nothing is sent anywhere.",
        ),
        tool::<Page>(
            "tidy_bibliography",
            "Tidy the bibliography",
            Does::Reads,
            "Looks through the bibliography for entries that are the same work, by DOI or by title and year; entries \
             missing a field BibTeX needs for their type; keys written unlike most of the others; and entries nothing \
             cites. Each finding is a proposal, and some come with a fix: merging a duplicate into the entry kept, or \
             a key in the shape most have. Nothing changes until a fix is passed to `apply_bibliography_fix`, so show \
             the person what is proposed, and apply only what they want.",
        ),
        tool::<ApplyBibliographyFix>(
            "apply_bibliography_fix",
            "Apply a bibliography fix",
            Does::Overwrites,
            "Applies one fix `tidy_bibliography` proposed, passed exactly as it gave it. A merge takes the duplicate \
             entry out and cites the kept one wherever the duplicate was cited; a rename changes the key in the \
             bibliography and wherever it is cited. Refused if the bibliography has changed so that the fix no longer \
             applies: tidy it again to see what it proposes now.",
        ),
        tool::<ImportReferences>(
            "import_references",
            "Import references",
            Does::Adds,
            "Adds the references of another reference manager's library to the project's bibliography: a BibTeX \
             file as it is, and a RIS file, an EndNote XML library or CSL JSON as Pandoc converts them, which needs \
             Pandoc 3.1.6 or later. Entries the bibliography has already, by DOI, by title and year, or by their fields \
             when they have neither, are left out, and a key it uses already, in any case, gets a letter added. The \
             answer gives the keys to cite the new entries by.",
        ),
        tool::<Move>(
            "move",
            "Move or rename",
            Does::Overwrites,
            "Moves or renames a file or folder of the project. `to` is its whole new path: `figures/plot.pdf` to \
             `figures/old/plot.pdf` moves it into a folder, and to `figures/graph.pdf` renames it. Refused when \
             something is at `to` already. If it is or holds the main file, the settings follow it. Sources that name \
             it, in `\\input`, `\\includegraphics` and the like, aren't changed: edit them after.",
        ),
        tool::<OnPath>(
            "create_folder",
            "New folder",
            Does::Adds,
            "Makes a folder in the project, with any folders it is in. If the name is taken, the new folder gets a \
             number, as `figures-2`, and the answer gives its path.",
        ),
        tool::<OnPath>(
            "trash",
            "Move to Trash",
            Does::Overwrites,
            "Moves a file or folder of the project to the Trash, saving the open documents first. The person can \
             put it back from the Trash in Finder. The main file can't be moved to the Trash.",
        ),
        tool::<Page>(
            "versions",
            "Versions",
            Does::Reads,
            "Lists the versions of the project that History keeps, newest first: each one's id, when it was saved, \
             its name or why it was saved, such as before an agent's edits, and the files changed since the version \
             before it.",
        ),
        tool::<CompareVersion>(
            "compare_version",
            "Compare with a version",
            Does::Reads,
            "Compares a file as a version has it with the file now, line by line.",
        ),
        tool::<SaveVersion>(
            "save_version",
            "Save a version",
            Does::Adds,
            "Saves the open documents, then the project's files as a version in History under a name, to mark a \
             point to come back to.",
        ),
        tool::<RestoreVersion>(
            "restore_version",
            "Restore a version",
            Does::Overwrites,
            "Puts back the files as a version has them: every file it has, or the ones named, as History's Restore \
             does. Files made since the version are kept. A version is saved first, so this can be undone in turn.",
        ),
        tool::<Settings>(
            "settings",
            "Project settings",
            Does::Adds,
            "Changes the project's settings: its main file, its engine, whether a build stops at its first error, \
             and its word limit and page limit, which `project` and `outline` show the counts against. Give only \
             what changes; 0 takes a limit off. Shell escape, which lets TeX run programs, is for the person to turn \
             on in TeXLocal, not for an agent.",
        ),
        tool::<OnProject>(
            "tagging",
            "Tagged PDF report",
            Does::Reads,
            "Says whether the main file asks LaTeX to tag the PDF, as an accessible PDF needs, and what tagging \
             doesn't cover: a LaTeX too old for it or an engine it doesn't run on, the packages the document loads \
             that the LaTeX Project's tagging-status list says don't work with tagging, and each graphic with no \
             alternative text, by file and line. TeXLocal reports these and repairs none: give a graphic `alt={…}` \
             in its options, or `artifact` if it is decoration.",
        ),
        tool::<SetTagging>(
            "set_tagging",
            "Turn tagging on or off",
            Does::Adds,
            "Turns LaTeX's own PDF tagging on or off in the main file. On writes `\\DocumentMetadata{tagging=on}` \
             on a line above `\\documentclass`, or adds the key to the `\\DocumentMetadata` the file has; off takes \
             the key out again, and the line when the key was all it held. Needs LaTeX 2025-06-01 or later, with \
             pdfLaTeX or LuaLaTeX. Refused when the file sets tagging with its own `testphase` or `tagging-setup` \
             keys, which are left as they are. Compile afterwards, and read `tagging` for what tagging doesn't cover.",
        ),
        tool::<OnProject>(
            "stop_compile",
            "Stop compiling",
            Does::Adds,
            "Stops the project's build, if one is going.",
        ),
        tool::<OnProject>(
            "clean",
            "Clean build output",
            Does::Overwrites,
            "Removes the project's build output, the PDF with it, so that the next build starts from nothing. Stops \
             a build that is going.",
        ),
        tool::<OnPath>(
            "show",
            "Show in TeXLocal",
            Does::Adds,
            "Shows a file of the project in TeXLocal, in the editor or, when it isn't text, the viewer, so that the \
             person sees it.",
        ),
        tool::<PageImage>(
            "page_image",
            "Page image",
            Does::Reads,
            "Gives a page of the last build's PDF, or a region of it in points from the page's top-left corner, as a \
             PNG image, to see a figure, a table or the layout. Needs a build.",
        ),
        tool::<LookUp>(
            "look_up",
            "Quick help",
            Does::Reads,
            "Says what is at a place in a file: a command or environment and its package, a label with its number \
             and where it is defined, or a citation with its entry.",
        ),
        tool::<ApplyFix>(
            "apply_fix",
            "Apply a fix",
            Does::Adds,
            "Applies a fix `diagnostics` offers for a problem: installs the missing TeX Live package, adds the \
             `\\usepackage` it needs, or switches to XeLaTeX. Compile afterwards to see the result. Never turns shell \
             escape on.",
        ),
        tool::<ImportFiles>(
            "import_files",
            "Import files",
            Does::Overwrites,
            "Copies files or folders from this computer, such as images or data, into the project.",
        ),
        tool::<PutBack>(
            "put_back",
            "Put back from the Trash",
            Does::Adds,
            "Puts a file or folder that `trash` moved to the Trash back where it was.",
        ),
        tool::<ExportZip>(
            "export_zip",
            "Export as zip",
            Does::Adds,
            "Saves the open documents, then writes the project's files, without its build output, to a new zip \
             file, as TeXLocal's Export does.",
        ),
        tool::<ExportDocx>(
            "export_docx",
            "Export as Word",
            Does::Adds,
            "Saves the open documents, then converts the project to a new Word file through Pandoc, with its \
             citations and bibliography resolved, for someone who wants a `.docx`. It isn't for round trips: custom \
             macros, TikZ and fine layout don't survive, and the answer lists what Pandoc said didn't convert. Needs \
             Pandoc 3.1.6 or later, which the person using TeXLocal can install from it.",
        ),
        tool::<ExportSubmission>(
            "export_submission",
            "Export for submission",
            Does::Adds,
            "Saves the open documents, then writes a copy of the project for a journal to a new zip file: the main \
             file with what it inputs and includes written into it and its comments taken out, the last build's \
             `.bbl` beside it, and only the figures, bibliographies, classes and packages it uses. Compile first, so \
             that the `.bbl` is current. With `anonymous`, the answer also lists by file and line what gives the \
             authors away, such as their names, affiliations, acknowledgements and `pdfauthor`; the zip is written \
             either way. A finding in the `.bbl` names the zip's file, which the build writes from the bibliography.",
        ),
        tool::<ChangesPdf>(
            "changes_pdf",
            "PDF of what changed",
            Does::Adds,
            "Saves the open documents, then makes a PDF of what changed since a version, as journals ask for with a \
             revision: `latexdiff` marks the text added and taken out, and the marked-up copy is built as the \
             project is, in a folder of its own. If that copy doesn't compile, no PDF is written and the answer \
             gives TeX's errors; a change inside a table, an equation or a command's argument is the usual cause. \
             If `latexdiff` isn't installed, the answer gives the fix for `apply_fix` that installs it.",
        ),
    ]
}

/// Why a tool gave no answer: what went wrong for the agent to read, or a protocol error for its client.
enum Failed {
    Refused(String),
    Protocol(McpError),
}

impl From<McpError> for Failed {
    fn from(err: McpError) -> Self {
        Self::Protocol(err)
    }
}

impl From<String> for Failed {
    fn from(refusal: String) -> Self {
        Self::Refused(refusal)
    }
}

impl From<texlocal_core::CoreError> for Failed {
    fn from(err: texlocal_core::CoreError) -> Self {
        Self::Refused(err.to_string())
    }
}

/// A tool's text and structured answer.
type Answer = Result<(String, Value), Failed>;

fn args<T: DeserializeOwned>(request: &CallToolRequestParams) -> Result<T, McpError> {
    let args = Value::Object(request.arguments.clone().unwrap_or_default());
    serde_json::from_value(args).map_err(|err| McpError::invalid_params(err.to_string(), None))
}

fn page(offset: Option<usize>, limit: Option<usize>) -> text::Paged {
    text::Paged {
        offset: offset.unwrap_or(0),
        limit: limit.unwrap_or(100).clamp(1, 500),
    }
}

impl Tools {
    /// The open project a call is about: the one named, else the one the agent's folder is in, else the only one.
    fn project(&self, named: Option<&str>) -> Result<(ProjectOpen, Option<String>), String> {
        let open = self.sessions.open_projects();
        let names = || {
            let names: Vec<String> = open.iter().map(|p| format!("“{}”", p.name)).collect();
            names.join(", ")
        };
        if open.is_empty() {
            return Err(
                "No project is open in TeXLocal. Ask the person using TeXLocal to open one.".into(),
            );
        }
        let within = |dir: &Path| (open.iter()).find(|p| dir.starts_with(real(&p.root)));
        if let Some(named) = named {
            let by_name = open.iter().find(|p| p.name == named);
            let path = Path::new(named);
            let found =
                by_name.or_else(|| path.is_absolute().then(|| within(&real(path))).flatten());
            return match found {
                Some(project) => Ok((project.clone(), None)),
                None => Err(format!(
                    "“{named}” isn’t open in TeXLocal. Open now: {}.",
                    names()
                )),
            };
        }
        if let Some(project) = self.folders.iter().find_map(|dir| within(dir)) {
            return Ok((project.clone(), None));
        }
        match open.as_slice() {
            [only] => {
                let note = (!self.folders.is_empty()).then(|| {
                    format!(
                        "The agent's folder isn't in a project open in TeXLocal, so this is about “{}”, the only one \
                         open, at {}.",
                        only.name,
                        only.root.display()
                    )
                });
                Ok((only.clone(), note))
            }
            _ => Err(format!(
                "More than one project is open in TeXLocal: {}. Name one with `project`.",
                names()
            )),
        }
    }

    /// Finds the project and waits until the agent is let in to it. Gives its session, and a note to say first when
    /// it is the only one open rather than the agent's own.
    async fn on(&self, named: Option<String>) -> Result<(ProjectOpen, Option<String>), Failed> {
        while self.sessions.open_projects().is_empty() && self.started.elapsed() < RESTORING {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (project, note) = self.project(named.as_deref())?;
        self.agent
            .allowed(project.session, &project.name, &real(&project.root))
            .await?;
        Ok((project, note))
    }

    async fn ask(&self, session: u64, command: &str, input: Value) -> Result<Value, Failed> {
        Ok(self.sessions.ask(session, command, input).await?)
    }

    async fn call(
        &self,
        request: &CallToolRequestParams,
        context: &RequestContext<RoleServer>,
    ) -> Result<Reply, Failed> {
        let (project, ask) = match request.name.as_ref() {
            "projects" => {
                args::<NoArgs>(request)?;
                return Ok(self.projects()?.into());
            }
            "open_project" => {
                let a: OpenProject = args(request)?;
                return Ok(self.open_project(&a.project).await?.into());
            }
            "new_project" => {
                let a: NewProject = args(request)?;
                return Ok(self.new_project(a).await?.into());
            }
            "import_document" => {
                let a: ImportDocument = args(request)?;
                return Ok(self.import_document(&a.path).await?.into());
            }
            "project" => {
                let a: OnProject = args(request)?;
                ask(a.project, "ProjectSummary", json!({}), |v| {
                    (text::summary(&v), v)
                })
            }
            "read_file" => {
                let a: ReadFile = args(request)?;
                let from = a.from.unwrap_or(1).max(1);
                let to = (a.to.unwrap_or(from.saturating_add(399))).min(from.saturating_add(1999));
                let input = json!({ "path": a.path, "from": from, "to": to });
                ask(a.project, "ReadText", input, |v| (text::file(&v), v))
            }
            "compile" => {
                let a: Compile = args(request)?;
                let wait = a.wait_seconds.unwrap_or(50).clamp(1, 600);
                (a.project, Ask::Compile(Duration::from_secs(wait.into())))
            }
            "diagnostics" => {
                let a: Page = args(request)?;
                let paged = page(a.offset, a.limit);
                ask(a.project, "Issues", json!({}), move |v| {
                    text::issues(v, paged)
                })
            }
            "search" => {
                let a: Search = args(request)?;
                let input = json!({
                    "query": a.query,
                    "matchCase": a.match_case.unwrap_or(false),
                    "wholeWord": a.whole_word.unwrap_or(false),
                });
                let paged = page(a.offset, a.limit);
                ask(a.project, "Search", input, move |v| {
                    text::search(&a.query, v, paged)
                })
            }
            "labels" => {
                let a: Labels = args(request)?;
                let paged = page(a.offset, a.limit);
                let show = move |v| text::indexed(text::Kind::Label, v, paged);
                ask(a.project, "LabelIndex", json!({ "name": a.name }), show)
            }
            "citations" => {
                let a: Citations = args(request)?;
                let paged = page(a.offset, a.limit);
                let show = move |v| text::indexed(text::Kind::Citation, v, paged);
                ask(a.project, "CitationIndex", json!({ "key": a.key }), show)
            }
            "outline" => {
                let a: OnProject = args(request)?;
                ask(a.project, "Headings", json!({}), |v| (text::outline(&v), v))
            }
            "comments" => {
                let a: Comments = args(request)?;
                let paged = page(a.offset, a.limit);
                ask(a.project, "Comments", json!({ "path": a.path }), move |v| {
                    text::comments(v, paged)
                })
            }
            "add_comment" => {
                let a: AddComment = args(request)?;
                let input = json!({
                    "path": a.path,
                    "line": a.line,
                    "text": a.text,
                    "author": self.agent.program(),
                });
                let (command, change) = match a.reply.unwrap_or(false) {
                    true => ("AgentReplyComment", text::Change::Replied(a.path, a.line)),
                    false => ("AgentAddComment", text::Change::Commented(a.path, a.line)),
                };
                ask(a.project, command, input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "resolve_comment" => {
                let a: ResolveComment = args(request)?;
                let input = json!(a);
                let change = text::Change::Resolved(a.path, a.line);
                ask(a.project, "AgentResolveComment", input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "comment_as_todo" => {
                let a: CommentAsTodo = args(request)?;
                let input = json!(a);
                let change = text::Change::Noted(a.path, a.line);
                ask(a.project, "AgentCommentAsTodo", input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "pdf_location" => {
                let a: PdfLocation = args(request)?;
                let input = json!(a);
                let show = move |v| (text::pdf_location(&a.file, a.line, &v), v);
                ask(a.project, "SynctexForward", input, show)
            }
            "source_location" => {
                let a: SourceLocation = args(request)?;
                let input = json!(a);
                ask(a.project, "SynctexInverse", input, |v| {
                    (text::source_location(&v), v)
                })
            }
            "page_lines" => {
                let a: PageLines = args(request)?;
                let (page, input) = (a.page, json!(a));
                let show = move |v| {
                    (
                        text::page_lines(page, &v),
                        json!({ "page": page, "files": v }),
                    )
                };
                ask(a.project, "PageLines", input, show)
            }
            "write_file" => {
                let a: WriteFile = args(request)?;
                let input = json!(a);
                ask(a.project, "WriteText", input, |v| {
                    (text::changed(&text::Change::Write, &v), v)
                })
            }
            "edit_file" => {
                let a: EditFile = args(request)?;
                let input = json!({
                    "path": a.path,
                    "old": a.old_text,
                    "new": a.new_text,
                    "all": a.replace_all.unwrap_or(false),
                });
                ask(a.project, "EditText", input, |v| {
                    (text::changed(&text::Change::Edit, &v), v)
                })
            }
            "rename_symbol" => {
                let a: RenameSymbol = args(request)?;
                let input = json!(a);
                let kind = match a.kind {
                    SymbolArg::Label => text::Kind::Label,
                    SymbolArg::Citation => text::Kind::Citation,
                };
                let change = text::Change::Rename(kind, a.from, a.to);
                ask(a.project, "AgentRename", input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "replace_all" => {
                let a: ReplaceAll = args(request)?;
                let input = json!({
                    "query": a.query,
                    "replacement": a.replacement,
                    "matchCase": a.match_case.unwrap_or(false),
                    "wholeWord": a.whole_word.unwrap_or(false),
                });
                let change = text::Change::Replace(a.query, a.replacement);
                ask(a.project, "AgentReplace", input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "add_reference" => {
                let a: AddReference = args(request)?;
                let input = json!(a);
                ask(a.project, "AgentAddReference", input, |v| {
                    (text::reference(&v), v)
                })
            }
            "find_reference" => {
                let a: FindReference = args(request)?;
                let input = json!(a);
                ask(a.project, "FindReferences", input, move |v| {
                    let text = text::found(&a.query, &v);
                    (text, json!({ "query": a.query, "found": v }))
                })
            }
            "reference_in_pdf" => {
                let a: ReferenceInPdf = args(request)?;
                let input = json!(a);
                ask(a.project, "ReferenceInPdf", input, move |v| {
                    (text::in_pdf(&a.path, &v), v)
                })
            }
            "tidy_bibliography" => {
                let a: Page = args(request)?;
                let paged = page(a.offset, a.limit);
                ask(a.project, "TidyBibliography", json!({}), move |v| {
                    text::tidied(v, paged)
                })
            }
            "apply_bibliography_fix" => {
                let a: ApplyBibliographyFix = args(request)?;
                let input = json!(a);
                let change = match a.fix {
                    FixArg::Merge { remove, keep } => text::Change::Merge(remove, keep),
                    FixArg::Rename { from, to } => {
                        text::Change::Rename(text::Kind::Citation, from, to)
                    }
                };
                ask(a.project, "AgentApplyTidyFix", input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "import_references" => {
                let a: ImportReferences = args(request)?;
                let input = json!(a);
                ask(a.project, "AgentImportReferences", input, move |v| {
                    (text::references_imported(&a.path, &v), v)
                })
            }
            "move" => {
                let a: Move = args(request)?;
                let input = json!(a);
                let show = unless_unsaved(|v| (text::moved(&v), v));
                (a.project, Ask::Session("AgentMove", input, show))
            }
            "create_folder" => {
                let a: OnPath = args(request)?;
                let path = a.path.trim_matches('/').to_owned();
                let input = json!({ "path": path });
                let show = move |v: Value| {
                    let made = v.as_str().unwrap_or_default();
                    (text::folder_made(&path, made), json!({ "path": made }))
                };
                ask(a.project, "AgentCreateFolder", input, show)
            }
            "trash" => {
                let a: OnPath = args(request)?;
                let input = json!(a);
                let show = unless_unsaved(move |v| {
                    (
                        text::trashed(&a.path),
                        json!({ "path": a.path, "trashed": v }),
                    )
                });
                (a.project, Ask::Session("AgentTrash", input, show))
            }
            "versions" => {
                let a: Page = args(request)?;
                let paged = page(a.offset, a.limit);
                ask(a.project, "ListVersions", json!({}), move |v| {
                    text::versions(v, paged)
                })
            }
            "compare_version" => {
                let a: CompareVersion = args(request)?;
                let input = json!(a);
                let show = move |v: Value| {
                    let text = text::compared(&a.id, &a.path, &v);
                    (text, json!({ "id": a.id, "path": a.path, "lines": v }))
                };
                ask(a.project, "CompareVersion", input, show)
            }
            "save_version" => {
                let a: SaveVersion = args(request)?;
                let input = json!(a);
                ask(a.project, "SaveVersion", input, |v| {
                    (text::saved_version(&v), v)
                })
            }
            "restore_version" => {
                let a: RestoreVersion = args(request)?;
                let input = json!(a);
                let change = text::Change::Restore(a.id);
                ask(a.project, "AgentRestore", input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "settings" => {
                let a: Settings = args(request)?;
                let build =
                    a.main_file.is_none() && a.engine.is_none() && a.stop_on_first_error.is_none();
                if build && a.word_limit.is_none() && a.page_limit.is_none() {
                    let nothing = "Nothing to change: give `main_file`, `engine`, `stop_on_first_error`, \
                                   `word_limit` or `page_limit`.";
                    return Err(nothing.to_owned().into());
                }
                let patch = json!(a);
                (a.project, Ask::Settings(patch))
            }
            "tagging" => {
                let a: OnProject = args(request)?;
                ask(a.project, "TaggingReport", json!({}), |v| {
                    (text::tagging(&v), v)
                })
            }
            "set_tagging" => {
                let a: SetTagging = args(request)?;
                let (input, change) = (json!(a), text::Change::Tagging(a.on));
                ask(a.project, "AgentSetTagging", input, move |v| {
                    (text::changed(&change, &v), v)
                })
            }
            "stop_compile" => {
                let a: OnProject = args(request)?;
                ask(a.project, "StopCompile", json!({}), |_| {
                    (text::STOPPED.into(), json!({}))
                })
            }
            "clean" => {
                let a: OnProject = args(request)?;
                ask(a.project, "Clean", json!({}), |_| {
                    (text::CLEANED.into(), json!({}))
                })
            }
            "show" => {
                let a: OnPath = args(request)?;
                let input = json!(a);
                ask(a.project, "Open", input, |v| {
                    (text::shown(&v), json!({ "shown": v }))
                })
            }
            "page_image" => {
                let a: PageImage = args(request)?;
                let sides = [a.x, a.y, a.width, a.height];
                // A side left out reaches the page's edge, to which the region is cut.
                let region = sides.iter().any(Option::is_some).then(|| {
                    json!({
                        "x": a.x.unwrap_or(0.0),
                        "y": a.y.unwrap_or(0.0),
                        "width": a.width.unwrap_or(PAST_THE_EDGE),
                        "height": a.height.unwrap_or(PAST_THE_EDGE),
                    })
                });
                let input = json!({ "page": a.page, "region": region, "scale": a.scale });
                (a.project, Ask::Image(input))
            }
            "look_up" => {
                let a: LookUp = args(request)?;
                let input = json!(a);
                let show = move |v: Value| {
                    let text = text::looked_up(&a.path, a.line, a.column, &v);
                    (text, json!({ "found": v }))
                };
                ask(a.project, "AgentLookUp", input, show)
            }
            "apply_fix" => {
                let a: ApplyFix = args(request)?;
                let input = json!(a);
                ask(a.project, "AgentApplyFix", input, move |v| {
                    (text::fixed(&a.id, &v), v)
                })
            }
            "import_files" => {
                let a: ImportFiles = args(request)?;
                let conflict = a.conflict;
                let input = json!({
                    "folder": a.folder.unwrap_or_default(),
                    "paths": a.paths,
                    "conflict": conflict,
                });
                let replacing = conflict == Some(ConflictArg::Replace);
                let show: Show = Box::new(move |v: Value| {
                    let any = |key: &str| v[key].as_array().is_some_and(|list| !list.is_empty());
                    match conflict {
                        None if any("existing") => Err(text::clashes(&v).into()),
                        _ => Ok((text::imported(&v, replacing), v)),
                    }
                });
                (a.project, Ask::Session("AgentImportFiles", input, show))
            }
            "put_back" => {
                let a: PutBack = args(request)?;
                let input = json!(a);
                ask(a.project, "AgentPutBack", input, move |_| {
                    (text::put_back(&a.path), json!({ "path": a.path }))
                })
            }
            "export_zip" => {
                let a: ExportZip = args(request)?;
                let for_arxiv = a.for_arxiv.unwrap_or(false);
                let input = json!({ "dest": a.dest, "forArxiv": for_arxiv });
                ask(a.project, "AgentExportZip", input, move |_| {
                    (
                        text::exported(&a.dest, for_arxiv),
                        json!({ "dest": a.dest }),
                    )
                })
            }
            "export_docx" => {
                let a: ExportDocx = args(request)?;
                ask(
                    a.project,
                    "AgentExportDocx",
                    json!({ "to": a.path }),
                    move |v| {
                        let warnings = &v["warnings"];
                        (
                            text::exported_docx(&a.path, warnings),
                            json!({ "path": a.path, "warnings": warnings }),
                        )
                    },
                )
            }
            "export_submission" => {
                let a: ExportSubmission = args(request)?;
                let anonymous = a.anonymous.unwrap_or(false);
                let input = json!({ "dest": a.path, "anonymous": anonymous });
                ask(a.project, "AgentExportSubmission", input, move |mut v| {
                    v["path"] = json!(a.path);
                    (text::exported_submission(&a.path, anonymous, &v), v)
                })
            }
            "changes_pdf" => {
                let a: ChangesPdf = args(request)?;
                let input = json!({ "from": a.version, "to": a.path });
                ask(a.project, "AgentChangesPdf", input, move |mut v| {
                    v["version"] = json!(a.version);
                    v["path"] = json!(a.path);
                    (text::changes_pdf(&a.version, &a.path, &v), v)
                })
            }
            name => {
                let unknown = McpError::invalid_params(format!("There's no tool “{name}”."), None);
                return Err(unknown.into());
            }
        };
        let (project, note) = self.on(project).await?;
        let session = project.session;
        let mut image = None;
        let (text, value) = match ask {
            Ask::Session(command, input, show) => show(self.ask(session, command, input).await?)?,
            Ask::Compile(wait) => self.compile(session, wait, context).await?,
            Ask::Settings(patch) => {
                self.ask(session, "SetSettings", json!({ "patch": patch }))
                    .await?;
                let mut summary = self.ask(session, "ProjectSummary", json!({})).await?;
                let settings = summary["settings"].take();
                (text::settings_changed(&settings), settings)
            }
            Ask::Image(input) => {
                let mut rendered = self.ask(session, "PageImage", input).await?;
                // The image goes once, as an image; the structured answer describes it.
                let png = rendered.as_object_mut().and_then(|page| page.remove("png"));
                image = png.as_ref().and_then(Value::as_str).map(str::to_owned);
                (text::page_image(&rendered), rendered)
            }
        };
        let text = match note {
            Some(note) => format!("{note}\n\n{text}"),
            None => text,
        };
        Ok(Reply { text, value, image })
    }

    /// Every project TeXLocal knows, which are open, and which one a call that names none uses.
    fn projects(&self) -> Answer {
        let open = self.sessions.open_projects();
        let chosen = self
            .project(None)
            .ok()
            .map(|(project, _)| real(&project.root));
        let listed: Vec<Value> = (self.sessions.service().projects()?.into_iter())
            .map(|project| {
                let root = real(Path::new(&project.path));
                json!({
                    "name": project.name,
                    "folder": project.path,
                    "inLibrary": !project.opened,
                    "open": open.iter().any(|p| real(&p.root) == root),
                    "default": chosen.as_ref() == Some(&root),
                    "missing": project.missing,
                })
            })
            .collect();
        Ok((text::projects(&listed), json!({ "projects": listed })))
    }

    /// Opens a project of the library by name or folder, or a folder or `.tex` file by its path, and waits for its
    /// window. A zip or another file isn't imported.
    async fn open_project(&self, asked: &str) -> Answer {
        let service = self.sessions.service();
        let path = Path::new(asked);
        let projects = service.projects()?;
        let found: Vec<_> = (projects.iter())
            .filter(|project| match path.is_absolute() {
                true => real(Path::new(&project.path)) == real(path),
                false => project.name == asked,
            })
            .collect();
        let id = match found.as_slice() {
            [one] => one.id.clone(),
            [] if path.is_absolute() => {
                let tex = (path.extension()).is_some_and(|ext| ext.eq_ignore_ascii_case("tex"));
                if path.is_file() && !tex {
                    let refused = messages::not_opened_for_agents(asked);
                    return Err(CoreError::bad_request(refused).into());
                }
                let opening = service.call("OpenPath", json!({ "path": path })).await?;
                str_of(&opening["project"]["id"])
            }
            [] => return Err(text::not_in_library(asked).into()),
            many => {
                let folders: Vec<&str> = many.iter().map(|p| p.path.as_str()).collect();
                return Err(text::named_often(asked, &folders).into());
            }
        };
        self.show_project(&id, false).await
    }

    async fn new_project(&self, asked: NewProject) -> Answer {
        let template = asked.template.unwrap_or(TemplateArg::Blank);
        let input = json!({ "name": asked.name, "template": template, "engine": asked.engine });
        let made = self.sessions.service().call("CreateProject", input).await?;
        self.show_project(&str_of(&made["id"]), true).await
    }

    /// Makes a project of a document through Pandoc and opens it, answering with what the conversion left out.
    async fn import_document(&self, path: &str) -> Answer {
        if !Path::new(path).is_absolute() {
            return Err(CoreError::bad_request(messages::not_absolute(path)).into());
        }
        let service = self.sessions.service();
        let imported = service
            .call("ImportDocument", json!({ "path": path }))
            .await?;
        let id = str_of(&imported["project"]["id"]);
        let (opened, mut value) = self.show_project(&id, true).await?;
        let left_out: Vec<Value> = (imported["leftOut"].as_array().into_iter().flatten())
            .map(|left| json!({ "what": left["what"]["text"], "count": left["count"] }))
            .collect();
        let notes = imported["notes"].as_array().into_iter().flatten();
        let notes: Vec<&str> = notes.filter_map(|note| note["text"].as_str()).collect();
        let mut said = format!("{opened}\n\n{}", text::left_out(&left_out));
        for note in &notes {
            said.push('\n');
            said.push_str(note);
        }
        value["leftOut"] = json!(left_out);
        value["notes"] = json!(notes);
        Ok((said, value))
    }

    /// Asks the app to open a project's window, unless it is open, and waits for it to open.
    async fn show_project(&self, id: &str, made: bool) -> Answer {
        let service = self.sessions.service();
        let project = service.project(id)?;
        let root = real(&project.root);
        let opened = || {
            let open = self.sessions.open_projects();
            open.into_iter().find(|p| real(&p.root) == root)
        };
        let answer = |open: &ProjectOpen, said: String| {
            let value = json!({ "name": open.name, "folder": open.root, "made": made });
            Ok((said, value))
        };
        if let Some(open) = opened() {
            return answer(&open, text::open_already(&open.name));
        }
        service.open_for_agent(id)?;
        let deadline = Instant::now() + OPENING;
        while Instant::now() < deadline {
            if let Some(open) = opened() {
                let said = text::opened(&open.name, &open.root, made);
                return answer(&open, said);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(text::not_opened_yet(&project.name(), made).into())
    }

    /// Builds and waits, telling the client every few seconds that the build is still going, so that a client that
    /// gives up on a quiet call waits on.
    async fn compile(
        &self,
        session: u64,
        wait: Duration,
        context: &RequestContext<RoleServer>,
    ) -> Answer {
        let build = self.ask(session, "BuildAndWait", json!({}));
        tokio::pin!(build);
        let deadline = tokio::time::sleep(wait);
        tokio::pin!(deadline);
        let mut ticks = tokio::time::interval(Duration::from_secs(5));
        ticks.tick().await;
        let token = context.meta.get_progress_token();
        let mut ticked = 0;
        loop {
            tokio::select! {
                built = &mut build => return Ok(text::issues(built?, text::Paged::FIRST)),
                () = &mut deadline => {
                    let issues = self.ask(session, "Issues", json!({})).await?;
                    return Ok(text::still_building(wait, issues));
                }
                _ = ticks.tick() => {
                    let Some(token) = token.clone() else { continue };
                    ticked += 5;
                    let note = ProgressNotificationParam::new(token, f64::from(ticked))
                        .with_message(format!("Building, {ticked} s so far"));
                    let _ = context.peer.notify_progress(note).await;
                }
            }
        }
    }
}

/// How a session's answer reads, or why it refuses the call.
type Show = Box<dyn FnOnce(Value) -> Answer + Send>;

/// What a call asks its project's session, once the agent is let in, and how the answer reads.
enum Ask {
    Session(&'static str, Value, Show),
    Compile(Duration),
    /// Changes the settings, then gives them as they are now.
    Settings(Value),
    /// Renders a page, answered with the image.
    Image(Value),
}

/// A tool's answer: its text, its structured answer, and an image as base64 PNG.
struct Reply {
    text: String,
    value: Value,
    image: Option<String>,
}

impl From<(String, Value)> for Reply {
    fn from((text, value): (String, Value)) -> Self {
        Self {
            text,
            value,
            image: None,
        }
    }
}

fn str_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn ask(
    project: Option<String>,
    command: &'static str,
    input: Value,
    show: impl FnOnce(Value) -> (String, Value) + Send + 'static,
) -> (Option<String>, Ask) {
    (
        project,
        Ask::Session(command, input, Box::new(move |v| Ok(show(v)))),
    )
}

/// Refuses a move or a trash that the session answers with nothing: the editor had edits it couldn't save first.
fn unless_unsaved(show: impl FnOnce(Value) -> (String, Value) + Send + 'static) -> Show {
    Box::new(|answer| match answer {
        Value::Null => Err(text::UNSAVED.to_owned().into()),
        answer => Ok(show(answer)),
    })
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        info()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(listed())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        // The menu bar shows what the agent is doing until the call is answered.
        let building = request.name == "compile";
        let _calling = (self.agent).calling(if building { Compiling } else { Working });
        // A cancelled call, or one whose client went away, stops waiting, on the app's question or on a build.
        let answer = tokio::select! {
            answer = self.call(&request, &context) => answer,
            () = context.ct.cancelled() => return Err(McpError::internal_error("The call was cancelled.", None)),
        };
        let result = match answer {
            Ok(Reply { text, value, image }) => {
                let mut result = CallToolResult::structured(value);
                result.content = vec![ContentBlock::text(text)];
                if let Some(png) = image {
                    result.content.push(ContentBlock::image(png, "image/png"));
                }
                result
            }
            Err(Failed::Refused(refusal)) => {
                CallToolResult::error(vec![ContentBlock::text(refusal)])
            }
            Err(Failed::Protocol(err)) => return Err(err),
        };
        Ok(result.into())
    }
}

/// The tools as `tools/list` gives them. They don't change while the app runs, but the app can be updated.
pub(crate) fn listed() -> ListToolsResult {
    ListToolsResult::with_all_items(list())
        .with_ttl_ms(0)
        .with_cache_scope(CacheScope::Private)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(schema: &Value) -> Vec<Value> {
        let named = schema["oneOf"].as_array().unwrap().iter();
        named.map(|one| one["const"].clone()).collect()
    }

    #[test]
    fn an_agent_can_name_each_of_the_apps_templates_and_is_told_what_each_is() {
        let asked = json!(schemars::schema_for!(TemplateArg));
        let said = |one: &Value| {
            one["description"]
                .as_str()
                .is_some_and(|line| !line.is_empty())
        };
        assert!(asked["oneOf"].as_array().unwrap().iter().all(said));
        let sent = |name: Value| json!(serde_json::from_value::<TemplateArg>(name).unwrap());
        let sent: Vec<Value> = names(&asked).into_iter().map(sent).collect();
        let protocol = texlocal_core::protocol::protocol();
        assert_eq!(sent, names(&protocol.inbound["ProjectTemplate"]));
        let tool = list().into_iter().find(|tool| tool.name == "new_project");
        let text = tool.unwrap().description.unwrap();
        for name in names(&asked) {
            let name = format!("`{}`", name.as_str().unwrap());
            assert!(text.contains(&name), "{name}");
        }
    }
}
