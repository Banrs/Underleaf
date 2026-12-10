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
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use texlocal_core::agents::Agent;
use texlocal_core::session::{ProjectOpen, Sessions};

use crate::text;

const INSTRUCTIONS: &str = "These tools read the LaTeX projects open in TeXLocal as its editor has them, unsaved \
edits included. Paths are relative to the project's folder, and lines and pages count from 1. A tool works on the \
project whose folder the agent runs in, or on the only project open; otherwise name one with `project`. TeXLocal may \
ask its user to let this agent in the first time it works on a project. Apart from `compile`, which saves the open \
documents and builds the PDF, the tools only read: edit the files as usual, and TeXLocal sees the change. \
`diagnostics` gives the last build's errors and warnings and TeXLocal's own checks, which follow the sources as they \
change.";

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

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OnProject {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReadFile {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// The file, relative to the project's folder, such as `chapters/intro.tex`.
    path: String,
    /// The first line to read, from 1. Defaults to 1.
    from: Option<u32>,
    /// The last line to read. Defaults to 400 lines on from `from`.
    to: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Compile {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// How many seconds to wait for the build, from 1 to 600; 50 if left out. A build still going then carries on,
    /// and `diagnostics` shows how it ended.
    wait_seconds: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Page {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// Which of the results to start from, counting from 0.
    offset: Option<usize>,
    /// How many results to give, up to 500; 100 if left out.
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Search {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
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

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Labels {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// One label to look up. Leave it out for every label.
    name: Option<String>,
    /// Which of the labels to start from, counting from 0.
    offset: Option<usize>,
    /// How many labels to give, up to 500; 100 if left out.
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Citations {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// One citation key to look up. Leave it out for every key.
    key: Option<String>,
    /// Which of the keys to start from, counting from 0.
    offset: Option<usize>,
    /// How many keys to give, up to 500; 100 if left out.
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PdfLocation {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// The source file, relative to the project's folder.
    file: String,
    /// The line in it, from 1.
    line: u32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SourceLocation {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// The PDF page, from 1.
    page: u32,
    /// Points from the page's left edge.
    x: f64,
    /// Points from the page's top edge.
    y: f64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PageLines {
    /// The open project to use, by name or folder. Leave it out for the project the agent runs in.
    project: Option<String>,
    /// The PDF page, from 1.
    page: u32,
}

fn tool<T: JsonSchema + 'static>(
    name: &'static str,
    title: &str,
    description: &'static str,
) -> Tool {
    // A build saves the open documents and runs the project's TeX, which can run programs with shell escape.
    let mut annotations = ToolAnnotations::with_title(title).read_only(name != "compile");
    if name == "compile" {
        annotations.destructive_hint = Some(false);
    }
    annotations.open_world_hint = Some(false);
    let tool = Tool::new(name, description, Arc::new(JsonObject::new())).with_input_schema::<T>();
    tool.with_annotations(annotations)
}

/// Every tool, in the order an agent reads them.
pub(crate) fn list() -> Vec<Tool> {
    vec![
        tool::<NoArgs>(
            "projects",
            "Open projects",
            "Lists the projects open in TeXLocal, with their folders, and which one the tools use when no project is \
             named.",
        ),
        tool::<OnProject>(
            "project",
            "Project",
            "Describes a project: its main file, engine and settings, its files, its PDF, how its last build went, \
             and which files are open in the editor with unsaved edits.",
        ),
        tool::<ReadFile>(
            "read_file",
            "Read a file",
            "Reads a text file of a project as TeXLocal's editor has it, with edits not yet saved, numbering its \
             lines. Gives 400 lines unless asked for more, and at most 2000.",
        ),
        tool::<Compile>(
            "compile",
            "Compile",
            "Saves the project's open documents, builds its PDF as TeXLocal does, waits for the build, and gives \
             its errors, warnings and bad boxes. If a build is going already, builds again once it ends.",
        ),
        tool::<Page>(
            "diagnostics",
            "Diagnostics",
            "Gives the errors, warnings and bad boxes of the project's last build, with TeXLocal's own checks, such \
             as undefined references and citations, which follow the sources as they change.",
        ),
        tool::<Search>(
            "search",
            "Search",
            "Finds text in the project's text files, unsaved edits included, as TeXLocal's Find in Project does.",
        ),
        tool::<Labels>(
            "labels",
            "Labels",
            "Lists the project's labels with where each is defined and where it is referred to, including \
             references to labels never defined.",
        ),
        tool::<Citations>(
            "citations",
            "Citations",
            "Lists the project's bibliography keys with each entry's authors, year and title, where it is defined \
             and where it is cited, including citations of keys no bibliography defines.",
        ),
        tool::<OnProject>(
            "outline",
            "Outline",
            "Gives the document's parts, chapters and sections in order, with where each is, and its word count.",
        ),
        tool::<PdfLocation>(
            "pdf_location",
            "Find in PDF",
            "Finds where a source line is typeset in the PDF, through SyncTeX: its page and its place there in \
             points from the page's top-left corner. Needs a build.",
        ),
        tool::<SourceLocation>(
            "source_location",
            "Find in source",
            "Finds the source line typeset at a place on a PDF page, through SyncTeX, in points from the page's \
             top-left corner. Needs a build.",
        ),
        tool::<PageLines>(
            "page_lines",
            "Lines on a page",
            "Gives the source lines a PDF page is typeset from, by file, through SyncTeX. Needs a build.",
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

/// An open project a call is about, once the agent is let in to it.
struct On<'a> {
    tools: &'a Tools,
    project: ProjectOpen,
    // Said first when the project is the only one open rather than the agent's own.
    note: Option<String>,
}

impl On<'_> {
    async fn ask(&self, command: &str, args: Value) -> Result<Value, Failed> {
        Ok(self
            .tools
            .sessions
            .ask(self.project.session, command, args)
            .await?)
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

    /// Finds the project and waits until the agent is let in to it.
    async fn on(&self, named: Option<String>) -> Result<On<'_>, Failed> {
        while self.sessions.open_projects().is_empty() && self.started.elapsed() < RESTORING {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (project, note) = self.project(named.as_deref())?;
        self.agent
            .allowed(project.session, &project.name, &real(&project.root))
            .await?;
        Ok(On {
            tools: self,
            project,
            note,
        })
    }

    fn projects(&self) -> (String, Value) {
        let open = self.sessions.open_projects();
        let chosen = self.project(None).ok().map(|(project, _)| project.session);
        let listed: Vec<Value> = (open.iter())
            .map(|p| json!({ "name": p.name, "folder": p.root, "default": Some(p.session) == chosen }))
            .collect();
        (text::projects(&listed), json!({ "projects": listed }))
    }

    async fn call(
        &self,
        request: &CallToolRequestParams,
        context: &RequestContext<RoleServer>,
    ) -> Answer {
        let (on, (text, value)) = match request.name.as_ref() {
            "projects" => {
                args::<NoArgs>(request)?;
                return Ok(self.projects());
            }
            "project" => {
                let OnProject { project } = args(request)?;
                let on = self.on(project).await?;
                let summary = on.ask("ProjectSummary", json!({})).await?;
                (on, (text::summary(&summary), summary))
            }
            "read_file" => {
                let ReadFile {
                    project,
                    path,
                    from,
                    to,
                } = args(request)?;
                let on = self.on(project).await?;
                let from = from.unwrap_or(1).max(1);
                let to = to
                    .unwrap_or(from.saturating_add(399))
                    .min(from.saturating_add(1999));
                let read = on
                    .ask("ReadText", json!({ "path": path, "from": from, "to": to }))
                    .await?;
                (on, (text::file(&read), read))
            }
            "compile" => {
                let Compile {
                    project,
                    wait_seconds,
                } = args(request)?;
                let on = self.on(project).await?;
                let wait = Duration::from_secs(wait_seconds.unwrap_or(50).clamp(1, 600).into());
                let built = compile(&on, wait, context).await?;
                (on, built)
            }
            "diagnostics" => {
                let Page {
                    project,
                    offset,
                    limit,
                } = args(request)?;
                let on = self.on(project).await?;
                let issues = on.ask("Issues", json!({})).await?;
                (on, text::issues(issues, page(offset, limit)))
            }
            "search" => {
                let Search {
                    project,
                    query,
                    match_case,
                    whole_word,
                    offset,
                    limit,
                } = args(request)?;
                let on = self.on(project).await?;
                let args = json!({
                    "query": query,
                    "matchCase": match_case.unwrap_or(false),
                    "wholeWord": whole_word.unwrap_or(false),
                });
                let found = on.ask("Search", args).await?;
                (on, text::search(&query, found, page(offset, limit)))
            }
            "labels" => {
                let Labels {
                    project,
                    name,
                    offset,
                    limit,
                } = args(request)?;
                let on = self.on(project).await?;
                let labels = on.ask("LabelIndex", json!({ "name": name })).await?;
                (
                    on,
                    text::indexed(text::Kind::Label, labels, page(offset, limit)),
                )
            }
            "citations" => {
                let Citations {
                    project,
                    key,
                    offset,
                    limit,
                } = args(request)?;
                let on = self.on(project).await?;
                let keys = on.ask("CitationIndex", json!({ "key": key })).await?;
                (
                    on,
                    text::indexed(text::Kind::Citation, keys, page(offset, limit)),
                )
            }
            "outline" => {
                let OnProject { project } = args(request)?;
                let on = self.on(project).await?;
                let headings = on.ask("Headings", json!({})).await?;
                (on, (text::outline(&headings), headings))
            }
            "pdf_location" => {
                let PdfLocation {
                    project,
                    file,
                    line,
                } = args(request)?;
                let on = self.on(project).await?;
                let found = on
                    .ask("SynctexForward", json!({ "file": file, "line": line }))
                    .await?;
                (on, (text::pdf_location(&file, line, &found), found))
            }
            "source_location" => {
                let SourceLocation {
                    project,
                    page,
                    x,
                    y,
                } = args(request)?;
                let on = self.on(project).await?;
                let at = json!({ "page": page, "x": x, "y": y, "click": null });
                let found = on.ask("SynctexInverse", at).await?;
                (on, (text::source_location(&found), found))
            }
            "page_lines" => {
                let PageLines { project, page } = args(request)?;
                let on = self.on(project).await?;
                let lines = on.ask("PageLines", json!({ "page": page })).await?;
                let text = text::page_lines(page, &lines);
                (on, (text, json!({ "page": page, "files": lines })))
            }
            name => {
                return Err(
                    McpError::invalid_params(format!("There's no tool “{name}”."), None).into(),
                );
            }
        };
        Ok(match on.note {
            Some(note) => (format!("{note}\n\n{text}"), value),
            None => (text, value),
        })
    }
}

/// Builds and waits, telling the client every few seconds that the build is still going, so that a client that gives
/// up on a quiet call waits on.
async fn compile(on: &On<'_>, wait: Duration, context: &RequestContext<RoleServer>) -> Answer {
    let build = on.ask("BuildAndWait", json!({}));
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
                let issues = on.ask("Issues", json!({})).await?;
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
        // A cancelled call, or one whose client went away, stops waiting, on the app's question or on a build.
        let answer = tokio::select! {
            answer = self.call(&request, &context) => answer,
            () = context.ct.cancelled() => return Err(McpError::internal_error("The call was cancelled.", None)),
        };
        let result = match answer {
            Ok((text, value)) => {
                let mut result = CallToolResult::structured(value);
                result.content = vec![ContentBlock::text(text)];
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
