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
window, as `clone_project` does a Git repository, but an agent can't close or remove a project. The `git_` tools use \
the computer's own Git as the person using TeXLocal: commits are in their name, and `git_push` sends them where others \
may see them, so commit and push only what they asked for. Shell escape is for the person to turn on: if they have, a \
build can run programs.";

/// What the helper says about the agent that started it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hello {
    pub texlocal: u32,
    pub cwd: Option<PathBuf>,
    // Where the client says the project is, as Claude Code's CLAUDE_PROJECT_DIR.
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
    GitDiff {
        /// The file, relative to the project's folder.
        path: String,
        /// Compare the last commit with what is staged, rather than what is staged with the file now.
        staged: Option<bool>,
    }
    GitStage {
        /// The files, as `git_status` lists them.
        paths: Vec<String>,
        /// Take them back out of the next commit instead.
        unstage: Option<bool>,
    }
    GitDiscard {
        /// The files, as `git_status` lists them.
        paths: Vec<String>,
    }
    GitCommit {
        /// The commit's message.
        message: String,
    }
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
    CommentAt {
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

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CloneProject {
    /// The repository's URL, over https or ssh, such as `https://github.com/name/paper.git`.
    url: String,
    /// The new project's name; the repository's if left out.
    name: Option<String>,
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

/// The advertised schema and the decoder for each tool must use the same argument type.
/// An exhaustive match on Invocation below makes a missing handler a compile error.
macro_rules! tools {
    ($($name:literal => $variant:ident($input:ty), $effect:ident $(+ $hint:ident)*, $title:literal, $description:literal;)*) => {
        enum Invocation { $($variant($input)),* }

        impl Invocation {
            fn parse(name: &str, params: Value) -> Result<Self, McpError> {
                match name {
                    $($name => args(params).map(Self::$variant),)*
                    _ => Err(McpError::invalid_params(format!("There's no tool “{name}”."), None)),
                }
            }
        }

        fn list() -> Vec<Tool> {
            vec![$({
                let effect = Does::$effect;
                let annotations = ToolAnnotations::with_title($title)
                    .read_only(effect == Does::Reads).open_world(false)$(.$hint(true))*;
                let annotations = match effect {
                    Does::Reads => annotations,
                    Does::Adds => annotations.destructive(false),
                    Does::Overwrites => annotations.destructive(true),
                };
                Tool::new($name, $description, Arc::new(JsonObject::new()))
                    .with_input_schema::<$input>().with_annotations(annotations)
            }),*]
        }
    };
}

tools! {
    "projects" => Projects(NoArgs), Reads, "Projects",
        "Lists every project TeXLocal knows: those in its library and folders opened where they are, with their \
         folders, which are open, and which one the tools use when no project is named.";
    "open_project" => OpenProject(OpenProject), Adds + idempotent, "Open a project",
        "Opens a project in a TeXLocal window without bringing TeXLocal forward: one `projects` lists, or a folder \
         or `.tex` file on this computer, which then stays in the library, opened where it is. A zip isn't \
         opened: importing one is for the person using TeXLocal.";
    "new_project" => NewProject(NewProject), Adds, "New project",
        "Makes a project in TeXLocal's library from a template and opens it. A template is a document to start \
         from: `blank`, `article`, `report` or `thesis`; slides, `presentation` or the same in another theme as \
         `presentation_plain`, `presentation_berlin` or `presentation_berkeley`; `poster`, `cv` or `letter`; a \
         paper in a publisher's class, `ieee`, `acm`, `springer` (LNCS), `elsevier` or `apa`; or `tour`, a \
         first project that teaches by being edited. Each builds as it is made where the person's TeX has its \
         class, and `compile` names a class that is missing.";
    "import_document" => ImportDocument(ImportDocument), Adds, "Import a document",
        "Makes a project in TeXLocal's library from a document in a format Pandoc reads, such as Word (`.docx`), \
         OpenDocument (`.odt`), RTF, HTML, Markdown or a Jupyter notebook, and opens it. Its text becomes \
         `main.tex`, its images go to `figures`, and the citations Zotero, Mendeley or EndNote left in it go to \
         `references.bib`. The answer lists what the conversion left out, such as comments and tracked changes; \
         read `main.tex` and compile to check the rest. A document with characters pdfLaTeX's fonts lack \
         compiles with XeLaTeX or LuaLaTeX, and the answer's `notes` say so and which of them still need a font \
         named in `main.tex`. Needs Pandoc 3.1.6 or later, which the person using \
         TeXLocal can install from it. A `.tex` file is opened with `open_project` instead.";
    "clone_project" => CloneProject(CloneProject), Adds + open_world, "Clone a repository",
        "Makes a project in TeXLocal's library of a Git repository, from GitHub or Overleaf for example, and opens \
         it. Git signs in as it does for the person in Terminal; TeXLocal asks for no password. Refused when the \
         repository has no `.tex` file.";
    "project" => Project(OnProject), Reads, "Project",
        "Describes a project: its main file, engine and settings, its files, its word count and its PDF's page \
         count, each against the limit the project sets with what is over, how its last build went, and which \
         files are open in the editor with unsaved edits.";
    "read_file" => ReadFile(ReadFile), Reads, "Read a file",
        "Reads a text file of a project, numbering its lines. Gives 400 lines unless asked for more, and at most \
         2000.";
    "compile" => Compile(Compile), Adds, "Compile",
        "Saves the project's open documents, builds its PDF as TeXLocal does, waits for the build, and gives \
         its errors, warnings and bad boxes. If a build is going already, builds again once it ends.";
    "diagnostics" => Diagnostics(Page), Reads, "Diagnostics",
        "Gives the errors, warnings and bad boxes of the project's last build, with TeXLocal's own checks, such \
         as undefined references and citations, which follow the sources as they change.";
    "search" => Search(Search), Reads, "Search",
        "Finds text in the project's text files, as TeXLocal's Find in Project does.";
    "labels" => Labels(Labels), Reads, "Labels",
        "Lists the project's labels with where each is defined and where it is referred to, including \
         references to labels never defined.";
    "citations" => Citations(Citations), Reads, "Citations",
        "Lists the project's bibliography keys with each entry's authors, year and title, where it is defined \
         and where it is cited, including citations of keys no bibliography defines.";
    "outline" => Outline(OnProject), Reads, "Outline",
        "Gives the document's parts, chapters and sections in order, with where each is, and its word count, \
         against the project's word limit when it has one. The count is of the text a reader sees: running text, \
         headings, captions, footnotes, the abstract and table cells, through the files the main file inputs. \
         Commands, maths, comments, verbatim text, labels, citation keys, file names and the bibliography are \
         left out, so it can differ from a journal's own count.";
    "comments" => Comments(Comments), Reads, "Comments",
        "Lists the comments written in the project's LaTeX files, a thread at a time: where it is, the line it is \
         about, and each entry with who wrote it and when. A comment is a line of the source, such as `% \
         NOTE(Ada, 2026-12-10): Is this the right citation?`, with `% REPLY(…)` lines under it, written above what \
         it is about, so co-authors see it in TeXLocal, on Overleaf and in Git; `% TODO:` and `% FIXME:` lines are \
         threads too. When a comment asks for a change, make it, then reply to the comment or resolve it as the \
         person asked.";
    "add_comment" => AddComment(AddComment), Adds, "Add a comment",
        "Writes a comment into a LaTeX file, as a line the person and their co-authors see beside the text: a new \
         thread above `line`, or with `reply` a reply under the thread at `line`, signed with this agent's name \
         and today's date. Use it to ask or answer about the text, not for notes to yourself.";
    "resolve_comment" => ResolveComment(CommentAt), Overwrites, "Resolve a comment",
        "Resolves the thread at `line` by taking its lines out of the file. History keeps the version before, so \
         it can be read and put back. Resolve a comment only when the person asked, or when it asked for a change \
         now made and the person wants it closed.";
    "comment_as_todo" => CommentAsTodo(CommentAt), Overwrites, "Show a comment in the PDF",
        "Turns the thread at `line` into notes the PDF shows in its margin: a `\\todo{…}` of the `todonotes` \
         package for each of its entries, with its author, in place of the thread's lines. When the document \
         doesn't load `todonotes`, `\\usepackage{todonotes}` is added to its preamble in the same change, so it \
         still compiles. Do it only when the person asked to see a comment in the PDF.";
    "pdf_location" => PdfLocation(PdfLocation), Reads, "Find in PDF",
        "Finds where a source line is typeset in the PDF, through SyncTeX: its page and its place there in \
         points from the page's top-left corner. Needs a build.";
    "source_location" => SourceLocation(SourceLocation), Reads, "Find in source",
        "Finds the source line typeset at a place on a PDF page, through SyncTeX, in points from the page's \
         top-left corner. Needs a build.";
    "page_lines" => PageLines(PageLines), Reads, "Lines on a page",
        "Gives the source lines a PDF page is typeset from, by file, through SyncTeX. Needs a build.";
    "write_file" => WriteFile(WriteFile), Overwrites + idempotent, "Write a file",
        "Writes a whole text file of a project: makes it, with any folders it needs, or replaces all it holds. To \
         change part of a file, use `edit_file`.";
    "edit_file" => EditFile(EditFile), Overwrites, "Edit a file",
        "Replaces `old_text` (exactly as the file has it, unsaved edits included) with `new_text`. Refused \
         unless it is found once, or `replace_all` is set.";
    "rename_symbol" => RenameSymbol(RenameSymbol), Overwrites, "Rename a label or citation key",
        "Renames a label or a citation key everywhere: where it is defined, by `\\label` or in the bibliography, \
         and every `\\ref`, `\\cite` and the like that uses it, in all the project's sources. Refused when nothing \
         defines the old name, or something defines the new one already.";
    "replace_all" => ReplaceAll(ReplaceAll), Overwrites, "Replace all",
        "Replaces every match of some text in the project's text files, as TeXLocal's Replace All does. `search` with the same query shows what it will change.";
    "add_reference" => AddReference(AddReference), Adds + idempotent + open_world, "Add a reference",
        "Adds a reference to the project's bibliography from its DOI or arXiv identifier: TeXLocal fetches its \
         BibTeX from doi.org or arxiv.org, adds the entry, and gives the key to cite it by. If the bibliography \
         has the reference already, gives the key it has. Never write a bibliography entry from memory: look the \
         reference up with this. Without its DOI, find it by its title or authors with `find_reference` first, \
         or read a paper's PDF with `reference_in_pdf`.";
    "find_reference" => FindReference(FindReference), Reads + open_world, "Find a reference",
        "Finds papers, articles and books by words of their title or their authors' names, in Crossref and \
         PubMed, and lists the matches: each one's title, authors, year, where it was published and DOI, and the \
         key of those the project's bibliography has already. Use this rather than writing an entry from memory, \
         or guessing a DOI: pick the match meant, then add it with `add_reference` and its DOI. Only the words \
         given are sent, nothing about the project.";
    "reference_in_pdf" => ReferenceInPdf(ReferenceInPdf), Reads, "Reference from a PDF",
        "Reads what identifies a paper from its PDF on this computer: the DOI or arXiv identifier printed on its \
         first page or in its file's name, and the title its metadata gives. Add it with `add_reference` and the \
         identifier, or find it with `find_reference` and the title. Nothing is sent anywhere.";
    "tidy_bibliography" => TidyBibliography(Page), Reads, "Tidy the bibliography",
        "Looks through the bibliography for entries that are the same work, by DOI or by title and year; entries \
         missing a field BibTeX needs for their type; keys written unlike most of the others; and entries nothing \
         cites. Each finding is a proposal, and some come with a fix: merging a duplicate into the entry kept, or \
         a key in the shape most have. Nothing changes until a fix is passed to `apply_bibliography_fix`, so show \
         the person what is proposed, and apply only what they want.";
    "apply_bibliography_fix" => ApplyBibliographyFix(ApplyBibliographyFix), Overwrites, "Apply a bibliography fix",
        "Applies one fix `tidy_bibliography` proposed, passed exactly as it gave it. A merge takes the duplicate \
         entry out and cites the kept one wherever the duplicate was cited; a rename changes the key in the \
         bibliography and wherever it is cited. Refused if the bibliography has changed so that the fix no longer \
         applies: tidy it again to see what it proposes now.";
    "import_references" => ImportReferences(ImportReferences), Adds + idempotent, "Import references",
        "Adds the references of another reference manager's library to the project's bibliography: a BibTeX \
         file as it is, and a RIS file, an EndNote XML library or CSL JSON as Pandoc converts them, which needs \
         Pandoc 3.1.6 or later. Entries the bibliography has already, by DOI, by title and year, or by their fields \
         when they have neither, are left out, and a key it uses already, in any case, gets a letter added. The \
         answer gives the keys to cite the new entries by.";
    "move" => Move(Move), Overwrites, "Move or rename",
        "Moves or renames a file or folder of the project. `to` is its whole new path: `figures/plot.pdf` to \
         `figures/old/plot.pdf` moves it into a folder, and to `figures/graph.pdf` renames it. Refused when \
         something is at `to` already. If it is or holds the main file, the settings follow it. Sources that name \
         it, in `\\input`, `\\includegraphics` and the like, aren't changed: edit them after.";
    "create_folder" => CreateFolder(OnPath), Adds, "New folder",
        "Makes a folder in the project, with any folders it is in. If the name is taken, the new folder gets a \
         number, as `figures-2`, and the answer gives its path.";
    "trash" => Trash(OnPath), Overwrites, "Move to Trash",
        "Moves a file or folder of the project to the Trash, saving the open documents first. The person can \
         put it back from the Trash in Finder. The main file can't be moved to the Trash.";
    "versions" => Versions(Page), Reads, "Versions",
        "Lists the versions of the project that History keeps, newest first: each one's id, when it was saved, \
         its name or why it was saved, such as before an agent's edits, and the files changed since the version \
         before it.";
    "compare_version" => CompareVersion(CompareVersion), Reads, "Compare with a version",
        "Compares a file as a version has it with the file now, line by line.";
    "save_version" => SaveVersion(SaveVersion), Adds, "Save a version",
        "Saves the open documents, then the project's files as a version in History under a name, to mark a \
         point to come back to.";
    "restore_version" => RestoreVersion(RestoreVersion), Overwrites + idempotent, "Restore a version",
        "Puts back the files as a version has them: every file it has, or the ones named, as History's Restore \
         does. Files made since the version are kept. A version is saved first, so this can be undone in turn.";
    "settings" => Settings(Settings), Adds + idempotent, "Project settings",
        "Changes the project's settings: its main file, its engine, whether a build stops at its first error, \
         and its word limit and page limit, which `project` and `outline` show the counts against. Give only \
         what changes; 0 takes a limit off. Shell escape, which lets TeX run programs, is for the person to turn \
         on in TeXLocal, not for an agent.";
    "tagging" => Tagging(OnProject), Reads, "Tagged PDF report",
        "Says whether the main file asks LaTeX to tag the PDF, as an accessible PDF needs, and what tagging \
         doesn't cover: a LaTeX too old for it or an engine it doesn't run on, the packages the document loads \
         that the LaTeX Project's tagging-status list says don't work with tagging, and each graphic with no \
         alternative text, by file and line. TeXLocal reports these and repairs none: give a graphic `alt={…}` \
         in its options, or `artifact` if it is decoration.";
    "set_tagging" => SetTagging(SetTagging), Adds + idempotent, "Turn tagging on or off",
        "Turns LaTeX's own PDF tagging on or off in the main file. On writes `\\DocumentMetadata{tagging=on}` \
         on a line above `\\documentclass`, or adds the key to the `\\DocumentMetadata` the file has; off takes \
         the key out again, and the line when the key was all it held. Needs LaTeX 2025-06-01 or later, with \
         pdfLaTeX or LuaLaTeX. Refused when the file sets tagging with its own `testphase` or `tagging-setup` \
         keys, which are left as they are. Compile afterwards, and read `tagging` for what tagging doesn't cover.";
    "stop_compile" => StopCompile(OnProject), Adds + idempotent, "Stop compiling",
        "Stops the project's build, if one is going.";
    "clean" => Clean(OnProject), Overwrites + idempotent, "Clean build output",
        "Removes the project's build output, the PDF with it, so that the next build starts from nothing. Stops \
         a build that is going.";
    "show" => Show(OnPath), Adds + idempotent, "Show in TeXLocal",
        "Shows a file of the project in TeXLocal, in the editor or, when it isn't text, the viewer, so that the \
         person sees it.";
    "page_image" => PageImage(PageImage), Reads, "Page image",
        "Gives a page of the last build's PDF, or a region of it in points from the page's top-left corner, as a \
         PNG image, to see a figure, a table or the layout. Needs a build.";
    "look_up" => LookUp(LookUp), Reads, "Quick help",
        "Says what is at a place in a file: a command or environment and its package, a label with its number \
         and where it is defined, or a citation with its entry.";
    "apply_fix" => ApplyFix(ApplyFix), Adds + open_world, "Apply a fix",
        "Applies a fix `diagnostics` offers for a problem: installs the missing TeX Live package, adds the \
         `\\usepackage` it needs, or switches to XeLaTeX. Compile afterwards to see the result. Never turns shell \
         escape on.";
    "import_files" => ImportFiles(ImportFiles), Overwrites, "Import files",
        "Copies files or folders from this computer, such as images or data, into the project.";
    "put_back" => PutBack(PutBack), Adds, "Put back from the Trash",
        "Puts a file or folder that `trash` moved to the Trash back where it was.";
    "export_zip" => ExportZip(ExportZip), Adds, "Export as zip",
        "Saves the open documents, then writes the project's files, without its build output, to a new zip \
         file, as TeXLocal's Export does.";
    "export_docx" => ExportDocx(ExportDocx), Adds, "Export as Word",
        "Saves the open documents, then converts the project to a new Word file through Pandoc, with its \
         citations and bibliography resolved, for someone who wants a `.docx`. It isn't for round trips: custom \
         macros, TikZ and fine layout don't survive, and the answer lists what Pandoc said didn't convert. Needs \
         Pandoc 3.1.6 or later, which the person using TeXLocal can install from it.";
    "export_submission" => ExportSubmission(ExportSubmission), Adds, "Export for submission",
        "Saves the open documents, then writes a copy of the project for a journal to a new zip file: the main \
         file with what it inputs and includes written into it and its comments taken out, the last build's \
         `.bbl` beside it, and only the figures, bibliographies, classes and packages it uses. Compile first, so \
         that the `.bbl` is current. With `anonymous`, the answer also lists by file and line what gives the \
         authors away, such as their names, affiliations, acknowledgements and `pdfauthor`; the zip is written \
         either way. A finding in the `.bbl` names the zip's file, which the build writes from the bibliography.";
    "changes_pdf" => ChangesPdf(ChangesPdf), Adds, "PDF of what changed",
        "Saves the open documents, then makes a PDF of what changed since a version, as journals ask for with a \
         revision: `latexdiff` marks the text added and taken out, and the marked-up copy is built as the \
         project is, in a folder of its own. If that copy doesn't compile, no PDF is written and the answer \
         gives TeX's errors; a change inside a table, an equation or a command's argument is the usual cause. \
         If `latexdiff` isn't installed, the answer gives the fix for `apply_fix` that installs it.";
    "git_status" => GitStatus(Page), Reads, "Git status",
        "Says where the project is in Git: its branch and remote, the commits still to push and to pull as of the \
         last pull, whether a merge is under way, and each file that changed, staged or not. Saves the open \
         documents first, as every `git_` tool does.";
    "git_diff" => GitDiff(GitDiff), Reads, "Git diff",
        "Compares a file line by line with what is staged of it, or with `staged` what is staged with the last \
         commit.";
    "git_stage" => GitStage(GitStage), Adds + idempotent, "Stage files",
        "Stages files for the next commit, or with `unstage` takes them back out of it. Give files, not folders. \
         Staging a file with conflicts says they are resolved: edit the conflict marks out of it first.";
    "git_commit" => GitCommit(GitCommit), Adds, "Commit",
        "Commits what is staged, what the person staged themselves included, in their name: read `git_status` \
         first. It also concludes a merge once its conflicts are resolved and staged.";
    "git_discard" => GitDiscard(GitDiscard), Overwrites + idempotent, "Discard changes",
        "Puts files back as the last commit has them, staged changes too; a file it hasn't goes to the Trash. \
         History saves a version first, which `restore_version` puts back.";
    "git_pull" => GitPull(OnProject), Overwrites + open_world, "Pull",
        "Fetches the branch's new commits from its remote and merges them. History saves a version first. When \
         both sides changed the same lines the merge stops, and the answer lists the files with conflicts: resolve, \
         stage and commit them, or go back with `git_abort_merge`.";
    "git_push" => GitPush(OnProject), Adds + open_world, "Push",
        "Sends the branch's commits to its remote, where others may see them, never by force. Use it only when the \
         person asked for it. Refused when the remote has commits to pull first.";
    "git_abort_merge" => GitAbortMerge(OnProject), Overwrites, "Abort the merge",
        "Puts the files back as they were before the merge a pull began. History saves a version first.";
    "git_init" => GitInit(OnProject), Adds + idempotent, "Make a repository",
        "Makes the project's folder a Git repository, with nothing committed yet.";
}

/// A refusal to show the agent. Invalid arguments are protocol errors handled before dispatch.
struct Refused(String);

impl From<String> for Refused {
    fn from(reason: String) -> Self {
        Self(reason)
    }
}

impl From<CoreError> for Refused {
    fn from(err: CoreError) -> Self {
        Self(err.to_string())
    }
}

/// A tool's text and structured answer.
type Answer = Result<(String, Value), Refused>;

fn args<T: DeserializeOwned>(args: Value) -> Result<T, McpError> {
    serde_json::from_value(args).map_err(|err| McpError::invalid_params(err.to_string(), None))
}

fn page(offset: Option<usize>, limit: Option<usize>) -> text::Paged {
    text::Paged {
        offset: offset.unwrap_or(0),
        limit: limit.unwrap_or(100).clamp(1, 500),
    }
}

/// Each tool that reads or changes a project must first have the agent's grant for that session.
struct Call<'a> {
    tools: &'a Tools,
    note: Option<String>,
}

impl Call<'_> {
    async fn session(&mut self, named: Option<String>) -> Result<u64, Refused> {
        let tools = self.tools;
        let mut open = tools.sessions.open_projects();
        while open.is_empty() && tools.started.elapsed() < RESTORING {
            tokio::time::sleep(Duration::from_millis(100)).await;
            open = tools.sessions.open_projects();
        }
        let (project, note) = tools.project(&open, named.as_deref())?;
        tools
            .agent
            .allowed(project.session, &project.name, &real(&project.root))
            .await?;
        self.note = note;
        Ok(project.session)
    }

    async fn ask(
        &mut self,
        command: &str,
        input: Value,
        named: Option<String>,
    ) -> Result<Value, Refused> {
        let session = self.session(named).await?;
        Ok(self.tools.sessions.ask(session, command, input).await?)
    }
}

impl Tools {
    /// An explicit name or root must identify one open project. Only the agent's working folder can
    /// default to a containing project or, failing that, the only open one.
    fn project<'a>(
        &self,
        open: &'a [ProjectOpen],
        named: Option<&str>,
    ) -> Result<(&'a ProjectOpen, Option<String>), String> {
        let names = || {
            open.iter()
                .map(|p| format!("“{}”", p.name))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if open.is_empty() {
            return Err(
                "No project is open in TeXLocal. Ask the person using TeXLocal to open one.".into(),
            );
        }
        if let Some(named) = named {
            let path = Path::new(named);
            let root = path.is_absolute().then(|| real(path));
            let matches: Vec<_> = open
                .iter()
                .filter(|p| match &root {
                    Some(root) => p.root == *root,
                    None => p.name == named,
                })
                .collect();
            return match matches.as_slice() {
                [one] => Ok((one, None)),
                [] => Err(format!(
                    "“{named}” isn’t open in TeXLocal. Open now: {}.",
                    names()
                )),
                many => Err(text::named_often(
                    named,
                    many.iter().map(|p| p.root.display()),
                )),
            };
        }
        for dir in &self.folders {
            if let Some(project) = open.iter().find(|p| dir.starts_with(&p.root)) {
                return Ok((project, None));
            }
        }
        match open {
            [only] => {
                let note = (!self.folders.is_empty()).then(|| {
                    format!(
                        "The agent's folder isn't in a project open in TeXLocal, so this is about “{}”, the only one \
                         open, at {}.",
                        only.name,
                        only.root.display()
                    )
                });
                Ok((only, note))
            }
            _ => Err(format!(
                "More than one project is open in TeXLocal: {}. Name one with `project`.",
                names()
            )),
        }
    }

    async fn call(
        &self,
        request: Invocation,
        context: &RequestContext<RoleServer>,
    ) -> Result<CallToolResult, Refused> {
        let mut call = Call {
            tools: self,
            note: None,
        };
        let mut image = None;
        let (text, value) = match request {
            Invocation::Projects(_) => self.projects()?,
            Invocation::OpenProject(a) => self.open_project(&a.project).await?,
            Invocation::NewProject(a) => self.new_project(a).await?,
            Invocation::ImportDocument(a) => self.import_document(&a.path).await?,
            Invocation::CloneProject(a) => {
                let made = self
                    .sessions
                    .service()
                    .call("CloneProject", json!(a))
                    .await?;
                self.show_project(&str_of(&made["id"]), true).await?
            }
            Invocation::Project(a) => {
                let v = call.ask("ProjectSummary", json!({}), a.project).await?;
                (text::summary(&v), v)
            }
            Invocation::ReadFile(a) => {
                let from = a.from.unwrap_or(1).max(1);
                let to =
                    a.to.unwrap_or(from.saturating_add(399))
                        .min(from.saturating_add(1999));
                let input = json!({ "path": a.path, "from": from, "to": to });
                let v = call.ask("ReadText", input, a.project).await?;
                (text::file(&v), v)
            }
            Invocation::Compile(a) => {
                let wait = a.wait_seconds.unwrap_or(50).clamp(1, 600);
                let session = call.session(a.project).await?;
                self.compile(session, Duration::from_secs(wait.into()), context)
                    .await?
            }
            Invocation::Diagnostics(a) => {
                let v = call.ask("Issues", json!({}), a.project).await?;
                text::issues(v, page(a.offset, a.limit))
            }
            Invocation::Search(a) => {
                let input = json!({
                    "query": a.query,
                    "matchCase": a.match_case.unwrap_or(false),
                    "wholeWord": a.whole_word.unwrap_or(false),
                });
                let v = call.ask("Search", input, a.project).await?;
                text::search(&a.query, v, page(a.offset, a.limit))
            }
            Invocation::Labels(a) => {
                let v = call
                    .ask("LabelIndex", json!({ "name": a.name }), a.project)
                    .await?;
                text::indexed(text::Kind::Label, v, page(a.offset, a.limit))
            }
            Invocation::Citations(a) => {
                let v = call
                    .ask("CitationIndex", json!({ "key": a.key }), a.project)
                    .await?;
                text::indexed(text::Kind::Citation, v, page(a.offset, a.limit))
            }
            Invocation::Outline(a) => {
                let v = call.ask("Headings", json!({}), a.project).await?;
                (text::outline(&v), v)
            }
            Invocation::Comments(a) => {
                let v = call
                    .ask("Comments", json!({ "path": a.path }), a.project)
                    .await?;
                text::comments(v, page(a.offset, a.limit))
            }
            Invocation::AddComment(a) => {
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
                let v = call.ask(command, input, a.project).await?;
                (text::changed(&change, &v), v)
            }
            Invocation::ResolveComment(a) => {
                let v = call.ask("AgentResolveComment", json!(a), a.project).await?;
                (
                    text::changed(&text::Change::Resolved(a.path, a.line), &v),
                    v,
                )
            }
            Invocation::CommentAsTodo(a) => {
                let v = call.ask("CommentAsTodo", json!(a), a.project).await?;
                (text::changed(&text::Change::Noted(a.path, a.line), &v), v)
            }
            Invocation::PdfLocation(a) => {
                let v = call.ask("SynctexForward", json!(a), a.project).await?;
                (text::pdf_location(&a.file, a.line, &v), v)
            }
            Invocation::SourceLocation(a) => {
                let v = call.ask("SynctexInverse", json!(a), a.project).await?;
                (text::source_location(&v), v)
            }
            Invocation::PageLines(a) => {
                let v = call.ask("PageLines", json!(a), a.project).await?;
                (
                    text::page_lines(a.page, &v),
                    json!({ "page": a.page, "files": v }),
                )
            }
            Invocation::WriteFile(a) => {
                let v = call.ask("WriteText", json!(a), a.project).await?;
                (text::changed(&text::Change::Write, &v), v)
            }
            Invocation::EditFile(a) => {
                let input = json!({
                    "path": a.path,
                    "old": a.old_text,
                    "new": a.new_text,
                    "all": a.replace_all.unwrap_or(false),
                });
                let v = call.ask("EditText", input, a.project).await?;
                (text::changed(&text::Change::Edit, &v), v)
            }
            Invocation::RenameSymbol(a) => {
                let input = json!(a);
                let kind = match a.kind {
                    SymbolArg::Label => text::Kind::Label,
                    SymbolArg::Citation => text::Kind::Citation,
                };
                let change = text::Change::Rename(kind, a.from, a.to);
                let v = call.ask("RenameSymbol", input, a.project).await?;
                (text::changed(&change, &v), v)
            }
            Invocation::ReplaceAll(a) => {
                let input = json!({
                    "query": a.query,
                    "replacement": a.replacement,
                    "matchCase": a.match_case.unwrap_or(false),
                    "wholeWord": a.whole_word.unwrap_or(false),
                });
                let change = text::Change::Replace(a.query, a.replacement);
                let v = call.ask("Replace", input, a.project).await?;
                (text::changed(&change, &v), v)
            }
            Invocation::AddReference(a) => {
                let v = call.ask("AddReference", json!(a), a.project).await?;
                (text::reference(&v), v)
            }
            Invocation::FindReference(a) => {
                let v = call.ask("FindReferences", json!(a), a.project).await?;
                (
                    text::found(&a.query, &v),
                    json!({ "query": a.query, "found": v }),
                )
            }
            Invocation::ReferenceInPdf(a) => {
                let v = call.ask("ReferenceInPdf", json!(a), a.project).await?;
                (text::in_pdf(&a.path, &v), v)
            }
            Invocation::TidyBibliography(a) => {
                let v = call.ask("TidyBibliography", json!({}), a.project).await?;
                text::tidied(v, page(a.offset, a.limit))
            }
            Invocation::ApplyBibliographyFix(a) => {
                let input = json!(a);
                let change = match a.fix {
                    FixArg::Merge { remove, keep } => text::Change::Merge(remove, keep),
                    FixArg::Rename { from, to } => {
                        text::Change::Rename(text::Kind::Citation, from, to)
                    }
                };
                let v = call.ask("ApplyTidyFix", input, a.project).await?;
                (text::changed(&change, &v), v)
            }
            Invocation::ImportReferences(a) => {
                let v = call.ask("ImportReferences", json!(a), a.project).await?;
                (text::references_imported(&a.path, &v), v)
            }
            Invocation::Move(a) => {
                let v = saved(call.ask("AgentMove", json!(a), a.project).await?)?;
                (text::moved(&v), v)
            }
            Invocation::CreateFolder(a) => {
                let v = call.ask("AgentCreateFolder", json!(a), a.project).await?;
                let made = v.as_str().unwrap_or_default();
                (format!("Made the folder {made}."), json!({ "path": made }))
            }
            Invocation::Trash(a) => {
                let v = saved(call.ask("Trash", json!(a), a.project).await?)?;
                (
                    text::trashed(&a.path, &v),
                    json!({ "path": a.path, "trashed": v }),
                )
            }
            Invocation::Versions(a) => {
                let v = call.ask("ListVersions", json!({}), a.project).await?;
                text::versions(v, page(a.offset, a.limit))
            }
            Invocation::CompareVersion(a) => {
                let v = call.ask("CompareVersion", json!(a), a.project).await?;
                let text = text::compared(&a.id, &a.path, &v);
                (text, json!({ "id": a.id, "path": a.path, "lines": v }))
            }
            Invocation::SaveVersion(a) => {
                let v = call.ask("SaveVersion", json!(a), a.project).await?;
                (text::saved_version(&v), v)
            }
            Invocation::RestoreVersion(a) => {
                let v = call.ask("RestoreVersion", json!(a), a.project).await?;
                (text::changed(&text::Change::Restore(a.id), &v), v)
            }
            Invocation::Settings(a) => {
                let patch = json!(a);
                if patch
                    .as_object()
                    .is_some_and(|fields| fields.values().all(Value::is_null))
                {
                    return Err(
                        "Nothing to change: give `main_file`, `engine`, `stop_on_first_error`, \
                                   `word_limit` or `page_limit`."
                            .to_owned()
                            .into(),
                    );
                }
                let session = call.session(a.project).await?;
                self.sessions
                    .ask(session, "SetSettings", json!({ "patch": patch }))
                    .await?;
                let mut summary = self
                    .sessions
                    .ask(session, "ProjectSummary", json!({}))
                    .await?;
                let settings = summary["settings"].take();
                (text::settings_changed(&settings), settings)
            }
            Invocation::Tagging(a) => {
                let v = call.ask("TaggingReport", json!({}), a.project).await?;
                (text::tagging(&v), v)
            }
            Invocation::SetTagging(a) => {
                let v = call.ask("SetTagging", json!(a), a.project).await?;
                (text::changed(&text::Change::Tagging(a.on), &v), v)
            }
            Invocation::StopCompile(a) => {
                call.ask("StopCompile", json!({}), a.project).await?;
                (text::STOPPED.into(), json!({}))
            }
            Invocation::Clean(a) => {
                call.ask("Clean", json!({}), a.project).await?;
                (text::CLEANED.into(), json!({}))
            }
            Invocation::Show(a) => {
                let v = call.ask("Open", json!(a), a.project).await?;
                (text::shown(&v), json!({ "shown": v }))
            }
            Invocation::PageImage(a) => {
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
                let mut rendered = call.ask("PageImage", input, a.project).await?;
                // The image goes once, as an image; the structured answer describes it.
                if let Some(Value::String(png)) =
                    rendered.as_object_mut().and_then(|page| page.remove("png"))
                {
                    image = Some(png);
                }
                (text::page_image(&rendered), rendered)
            }
            Invocation::LookUp(a) => {
                let v = call.ask("AgentLookUp", json!(a), a.project).await?;
                (
                    text::looked_up(&a.path, a.line, a.column, &v),
                    json!({ "found": v }),
                )
            }
            Invocation::ApplyFix(a) => {
                let v = call.ask("AgentApplyFix", json!(a), a.project).await?;
                (text::fixed(&a.id, &v), v)
            }
            Invocation::ImportFiles(a) => {
                let input = json!({
                    "folder": a.folder.unwrap_or_default(),
                    "paths": a.paths,
                    "conflict": a.conflict,
                });
                let v = call.ask("AgentImportFiles", input, a.project).await?;
                if a.conflict.is_none()
                    && v["existing"]
                        .as_array()
                        .is_some_and(|list| !list.is_empty())
                {
                    return Err(text::clashes(&v).into());
                }
                (
                    text::imported(&v, a.conflict == Some(ConflictArg::Replace)),
                    v,
                )
            }
            Invocation::PutBack(a) => {
                let input = json!(a);
                call.ask("PutBack", input, a.project).await?;
                (text::put_back(&a.path), json!({ "path": a.path }))
            }
            Invocation::ExportZip(a) => {
                let for_arxiv = a.for_arxiv.unwrap_or(false);
                let input = json!({ "dest": a.dest, "forArxiv": for_arxiv });
                call.ask("ExportZip", input, a.project).await?;
                (
                    text::exported(&a.dest, for_arxiv),
                    json!({ "dest": a.dest }),
                )
            }
            Invocation::ExportDocx(a) => {
                let input = json!({ "to": a.path });
                let v = call.ask("ExportDocx", input, a.project).await?;
                let warnings = &v["warnings"];
                (
                    text::exported_docx(&a.path, warnings),
                    json!({ "path": a.path, "warnings": warnings }),
                )
            }
            Invocation::ExportSubmission(a) => {
                let anonymous = a.anonymous.unwrap_or(false);
                let input = json!({ "dest": a.path, "anonymous": anonymous });
                let mut v = call.ask("ExportSubmission", input, a.project).await?;
                v["path"] = json!(a.path);
                (text::exported_submission(&a.path, anonymous, &v), v)
            }
            Invocation::ChangesPdf(a) => {
                let input = json!({ "from": a.version, "to": a.path });
                let mut v = call.ask("ChangesPdf", input, a.project).await?;
                v["version"] = json!(a.version);
                v["path"] = json!(a.path);
                (text::changes_pdf(&a.version, &a.path, &v), v)
            }
            Invocation::GitStatus(a) => {
                let v = call.ask("GitStatus", json!({}), a.project).await?;
                text::git(v, page(a.offset, a.limit))
            }
            Invocation::GitDiff(a) => {
                let staged = a.staged.unwrap_or(false);
                let input = json!({ "path": a.path, "staged": staged });
                let v = call.ask("GitDiff", input, a.project).await?;
                (
                    text::git_diff(&a.path, staged, &v),
                    json!({ "path": a.path, "staged": staged, "lines": v }),
                )
            }
            Invocation::GitStage(a) => {
                let command = match a.unstage {
                    Some(true) => "GitUnstage",
                    _ => "GitStage",
                };
                let v = call
                    .ask(command, json!({ "paths": a.paths }), a.project)
                    .await?;
                text::git(v, text::Paged::FIRST)
            }
            Invocation::GitCommit(a) => {
                let v = call.ask("GitCommit", json!(a), a.project).await?;
                (
                    format!("Committed as {}.", str_of(&v)),
                    json!({ "commit": v }),
                )
            }
            Invocation::GitDiscard(a) => {
                let v = call.ask("GitDiscard", json!(a), a.project).await?;
                text::git(v, text::Paged::FIRST)
            }
            Invocation::GitPull(a) => {
                let v = call.ask("GitPull", json!({}), a.project).await?;
                text::git(v, text::Paged::FIRST)
            }
            Invocation::GitPush(a) => {
                call.ask("GitPush", json!({}), a.project).await?;
                (text::PUSHED.into(), json!({}))
            }
            Invocation::GitAbortMerge(a) => {
                let v = call.ask("GitAbortMerge", json!({}), a.project).await?;
                text::git(v, text::Paged::FIRST)
            }
            Invocation::GitInit(a) => {
                let v = call.ask("GitInit", json!({}), a.project).await?;
                text::git(v, text::Paged::FIRST)
            }
        };
        let text = match call.note {
            Some(note) => format!("{note}\n\n{text}"),
            None => text,
        };
        let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
        result.structured_content = Some(value);
        if let Some(png) = image {
            result.content.push(ContentBlock::image(png, "image/png"));
        }
        Ok(result)
    }

    /// Every project TeXLocal knows, which are open, and which one a call that names none uses.
    fn projects(&self) -> Answer {
        let open = self.sessions.open_projects();
        let chosen = self
            .project(&open, None)
            .ok()
            .map(|(project, _)| &project.root);
        let listed: Vec<Value> = (self.sessions.service().projects()?.into_iter())
            .map(|project| {
                let root = Path::new(&project.path);
                json!({
                    "name": project.name,
                    "folder": project.path,
                    "inLibrary": !project.opened,
                    "open": open.iter().any(|p| p.root == root),
                    "default": chosen.is_some_and(|chosen| chosen == root),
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
        let absolute = path.is_absolute().then(|| real(path));
        let projects = service.projects()?;
        let found: Vec<_> = (projects.iter())
            .filter(|project| match &absolute {
                Some(path) => Path::new(&project.path) == path,
                None => project.name == asked,
            })
            .collect();
        let id = match found.as_slice() {
            [one] => one.id.clone(),
            [] if let Some(path) = absolute => {
                // Validate the same resolved target OpenPath will use, including links named *.tex.
                let tex = path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("tex"));
                if path.to_str().is_none() || path.is_file() && !tex {
                    let refused = messages::not_opened_for_agents(asked);
                    return Err(CoreError::bad_request(refused).into());
                }
                let opening = service.call("OpenPath", json!({ "path": path })).await?;
                str_of(&opening["project"]["id"])
            }
            [] => return Err(text::not_in_library(asked).into()),
            many => return Err(text::named_often(asked, many.iter().map(|p| &p.path)).into()),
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
            open.into_iter().find(|p| p.root == root)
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
        let build = self.sessions.ask(session, "BuildAndWait", json!({}));
        tokio::pin!(build);
        let deadline = tokio::time::sleep(wait);
        tokio::pin!(deadline);
        let mut ticks = tokio::time::interval(Duration::from_secs(5));
        ticks.tick().await;
        let token = context.meta.get_progress_token();
        let mut ticked = 0;
        loop {
            tokio::select! {
                built = &mut build => return Ok(text::built(built?)),
                () = &mut deadline => {
                    let issues = self.sessions.ask(session, "Issues", json!({})).await?;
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

fn str_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// A move or trash returns null when the editor couldn't save its changes first.
fn saved(answer: Value) -> Result<Value, Refused> {
    match answer {
        Value::Null => Err(text::UNSAVED.to_owned().into()),
        answer => Ok(answer),
    }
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
        let params = Value::Object(request.arguments.unwrap_or_default());
        let request = Invocation::parse(&request.name, params)?;
        // The menu bar shows what the agent is doing until the call is answered.
        let _calling = self.agent.calling(match request {
            Invocation::Compile(_) => Compiling,
            _ => Working,
        });
        // A cancelled call, or one whose client went away, stops waiting, on the app's question or on a build.
        let answer = tokio::select! {
            answer = self.call(request, &context) => answer,
            () = context.ct.cancelled() => return Err(McpError::internal_error("The call was cancelled.", None)),
        };
        let result = match answer {
            Ok(result) => result,
            Err(Refused(reason)) => CallToolResult::error(vec![ContentBlock::text(reason)]),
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
