# Agents through MCP

How an agent the user already has (Claude Code, Codex, Claude Desktop) works on a project open in TeXLocal. This is
roadmap step 1, built: agents read, edit and compile, and use a project's Git.

The model is Xcode 27's (`xcrun mcpbridge`): the editor that has the project open answers, a small program the agent
launches carries the conversation to it, the user decides in Settings whether agents may use it, the editor asks
before an agent first works on a project, and the menu bar shows the agents connected.

## How a client reaches the open project

- The app listens on `agents/mcp.sock` in its state folder. The folder is `0700`, the socket `0600`, and each
  connection's user is checked against the app's (tokio's `peer_cred`: `getpeereid` on a Mac, `SO_PEERCRED` on
  Linux). A socket an app left behind when it crashed is replaced; one an app is listening on is left alone.
- `texlocal-mcp`, bundled at `Contents/Helpers/texlocal-mcp`, is what a client launches. It speaks stdio to the client
  and carries each JSON line to and from the socket. It finds the socket from its own bundle's identifier, so a dev
  build's helper reaches the dev app; `TEXLOCAL_STATE` overrides that for tests.
- It first sends one line, `{"texlocal":1,"cwd":…,"projectDir":…,"program":…}`: its working folder,
  `CLAUDE_PROJECT_DIR` when set, and the name of the program that started it (from `ps`; the client's own name from
  MCP's `clientInfo` when that program is only a runtime such as `node`). MCP 2026-07-28 deprecates roots, and Claude
  Code and Codex both give a server the project's folder this way.
- While the app can't be reached the helper answers for it from `offline.json`: `initialize` and `server/discover`,
  `tools/list`, and every tool call with "TeXLocal isn't open, or it doesn't let agents in…". So the client starts,
  within Codex's 10-second startup limit, and lists the tools. At each request it tries the socket again; on reaching
  the app it repeats the client's `initialize` and drops the answer. If the app quits mid-call, the call is answered
  with an error.
- An explicit `project` must match one open project by name or exact folder. For repeated names, pass the full folder
  path. Without `project`, TeXLocal tries the project containing the agent's working folder, then the only open project.
  `projects` lists every project TeXLocal knows and marks the open ones.
- No client dials a Unix socket, so the helper is needed. HTTP on localhost was not chosen: any local process and any
  web page (DNS rebinding) can reach it, so it would need a token and `Origin` checks, and MCP's security guidance
  prefers stdio or a restricted socket for a local server.
- A server that ran its own core without the app was not chosen: it would not see unsaved edits, and two processes
  would race on autosave, history and `build/`.

## Whether agents may use TeXLocal

- Settings › Agents has "Allow Agents to Use TeXLocal": **Always**, **While TeXLocal Is Open** or **Never**, Never by
  default. The socket exists only while it isn't Never; turning it to Never closes the connections and refuses any
  question still open.
- With Always the app keeps an `always` file beside the socket, and a helper that can't reach the app opens it
  (`open -g`, so it stays behind) at the first tool call and waits for it up to 20 seconds. The app reopens the
  projects that were open when it quit, and for 15 seconds after it starts a call waits for one to open.
- The first time an agent's program works on a project, the project's window asks "Allow “claude” to Use
  “Thesis”?", and says "“claude” is asking to read, edit and compile this project, and to use its Git, pushes
  included. History keeps a version before its edits." It offers **Always Allow**, **Allow for 24 Hours** and **Don't
  Allow**, as Xcode 27 does, and the Dock icon bounces if TeXLocal is behind. The question comes at the first tool call,
  not on connecting, so a client's startup doesn't wait for it. A connection is asked about one folder at a time, and a
  refusal holds for the connection. Lasting answers are kept in the app's settings by program and folder, listed in
  Settings and forgotten there; forgetting one, or its 24 hours ending, applies at the next call.
- These answers are consent, not security: any process of the same user can claim any program name. The socket's
  user check is the boundary.
- While an agent is connected the menu bar shows an extra modelled on Xcode 27's: TeXLocal's sigma as a template
  image, drawn in white on a badge of the accent colour while an agent holds a project. Its menu has TeXLocal as a
  header, Connected Projects, Agent Activity (each agent with what it is doing as a subtitle: Compiling while a
  `compile` it called runs, Working during any other call, Asking for Access) and Agent Settings…. The core keeps
  each agent's `activity` from its calls in flight, and publishes the agents only when it changes. A refused agent
  holds no project. The extra goes when the last agent disconnects.
- A project that isn't open is refused, naming the open ones. An agent can open and create projects, not close or
  remove one: `open_project`, `new_project`, `import_document` and `clone_project` send the app an `agentOpen`
  message, and the app
  opens the project's window behind the one the person is using, without making TeXLocal active. The first call about
  that project asks, as above. The core refuses `OpenProject` and `CloseProject` from an agent, so only the app opens a
  session.
  `open_project` takes a project of the library, by name or folder, or a folder or `.tex` file on disk, and refuses a
  zip, which only the person imports.
  A newer zip's changes are the person's to choose file by file too: the core refuses an agent `CompareZip`, `ZipDiff`
  and `AcceptZip`, and no tool sends them.
- `projects`, `open_project`, `new_project`, `import_document` and `clone_project` don't wait for the question: listing
  names reads no project, opening one asks at the first call about it, and a new project is a fresh one the person can
  trash.
- Settings also shows the commands that add the helper to Claude Code (`claude mcp add texlocal -- …`) and Codex.

## Where it lives

- `texlocal-core` answers: `Sessions::ask` sends a session request and returns its answer to the caller rather than the
  app's listener, and the session has the requests that read and change what an agent needs (below). `agents.rs` keeps
  the access setting, the connected agents, the questions and the grants, publishing them as the library's `agents`
  section. None of it depends on MCP; the app may use it too.
- `agent_edits.rs` makes an agent's changes. They go to disk and reach an open document as a reload, which is an
  undoable edit in the app. A version is saved before the first of a burst of an agent's edits; a burst ends after 2
  minutes without one. It also refuses what is out of an agent's reach (below).
- `citations.rs` fetches the BibTeX for a DOI or arXiv identifier, with `/usr/bin/curl`, over HTTPS only, skipping the
  person's `~/.curlrc` and fetching at most 4 MB. It moved from the app to the core: the app's Citation from DOI or
  arXiv… now makes the `AddReference` request, as an agent does. It also finds references by words
  (`FindReferences`) and reads what identifies a paper from its PDF (`ReferenceInPdf`).
- `texlocal-mcp` holds the MCP surface: the tools and their text, the socket listener and the helper as a `[[bin]]`.
  It uses `rmcp`, pinned exactly and with only its `server` feature, and registers tools by hand, so a breaking `rmcp`
  release changes one file. `rmcp` had three major releases between March and July 2026, which is why it is kept out
  of the core. The helper uses only `std` and `serde_json`.
- `texlocal-ffi` starts the listener in `tl_open`. `tools/build-core.sh` builds the helper, and the "Bundle
  texlocal-mcp" phase (`tools/bundle-mcp.sh`) copies and signs it after "Bundle TeXpresso", which can empty Helpers.

## Tools

Every answer is complete as text and also carries `structuredContent`; there is no `outputSchema`, which some clients
refuse. Paths are relative to the project root and lines count from 1. Lists come 100 at a time by default, up to 500,
with `offset` to read on; a file comes 400 lines at a time.

| Tool | Answers or does |
| --- | --- |
| `projects` | Every project TeXLocal knows, where it is, which are open and which is used by default |
| `open_project` | Opens a project of the library, or a folder or `.tex` file, in its window; never a zip |
| `new_project` | Makes a project from one of the app's templates, each described in `template`, and opens it |
| `import_document` | Makes a project of a document Pandoc reads, such as Word's, and opens it, with what was left out |
| `clone_project` | Makes a project of a Git repository at a URL and opens it |
| `project` | Main file, settings, files, PDF, last build, open documents, and the words and pages against their limits |
| `read_file` | A file's numbered lines, 400 at a time, up to 2000 |
| `compile` | Builds, waits up to `wait_seconds` (50), and gives the issues |
| `diagnostics` | The last build's issues and TeXLocal's own checks |
| `search` | Matches as `file:line:column: text`, at most 100 |
| `labels` | Labels, where each is defined and referred to |
| `citations` | Citation keys with their entries, where defined and cited |
| `outline` | Headings with their level and place, and the word count against the word limit |
| `comments` | The comment threads in the sources: where each is, the line it is about, and its entries |
| `add_comment` | Writes a comment above a line, or a reply under the thread at a line |
| `resolve_comment` | Takes a thread's lines out of its file |
| `comment_as_todo` | Turns a thread into `todonotes` notes the PDF shows, adding the package when the document lacks it |
| `pdf_location` | Where a source line is typeset (SyncTeX forward) |
| `source_location` | The source line typeset at a point (SyncTeX inverse) |
| `page_lines` | The source lines a page is typeset from |
| `write_file` | Makes a text file or replaces all its text |
| `edit_file` | Replaces `old_text`, found once unless `replace_all`, with `new_text` |
| `rename_symbol` | Renames a label or citation key everywhere |
| `replace_all` | Replaces every match in the project's text files |
| `add_reference` | Adds the BibTeX entry for a DOI or arXiv identifier |
| `find_reference` | Finds references by words of their title or authors, marking those the bibliography has |
| `reference_in_pdf` | The DOI or arXiv identifier and the title a paper's PDF gives |
| `tidy_bibliography` | Duplicates, missing fields, keys unlike most and entries never cited, each with its fix if any |
| `apply_bibliography_fix` | Applies one fix `tidy_bibliography` proposed: a merge or a new key |
| `import_references` | Adds another reference manager's library to the bibliography, leaving out what it has |
| `move` | Moves or renames a file or folder; sources naming it aren't changed |
| `create_folder` | Makes a folder, numbered if the name is taken |
| `trash` | Moves a file or folder to the Trash, never the main file |
| `versions` | History's versions, newest first, with why and what changed |
| `compare_version` | A file as a version has it against now, line by line |
| `save_version` | Saves a named version |
| `restore_version` | Puts back all or some of a version's files |
| `settings` | Changes the main file, engine, stop-at-first-error, or the word and page limits (0 takes one off); never shell escape |
| `tagging` | Whether the main file asks for a tagged PDF, and what tagging doesn't cover: packages and figures by file and line |
| `set_tagging` | Turns LaTeX's tagging on or off in the main file (`\DocumentMetadata{tagging=on}`) |
| `stop_compile` | Stops the build |
| `clean` | Removes the build output and the PDF |
| `show` | Shows a file in TeXLocal's editor or viewer |
| `page_image` | A page of the PDF, or a region of it, as a PNG |
| `look_up` | What the command, environment, label or key at a place means |
| `apply_fix` | Applies an issue's fix: installs a package, adds `\usepackage`, or switches to XeLaTeX |
| `import_files` | Copies files or folders from outside into the project |
| `put_back` | Puts a trashed file or folder back where it was |
| `export_zip` | Writes the project, or its arXiv sources, to a new zip file |
| `export_docx` | Converts the project to a new Word file through Pandoc, listing what didn't convert |
| `export_submission` | Writes a copy for a journal to a new zip file, listing what gives an anonymous one away |
| `changes_pdf` | Writes a new PDF of what changed since a version, marked up by latexdiff |
| `git_status` | The branch, its remote, the commits to push and pull, a merge under way, and the files changed, staged or not |
| `git_diff` | A file as staged against now, or as committed against what is staged |
| `git_stage` | Stages files, or takes them back out with `unstage` |
| `git_commit` | Commits what is staged, or concludes a merge |
| `git_discard` | Puts files back as the last commit has them; a new one goes to the Trash |
| `git_pull` | Fetches and merges the remote's commits, listing any conflicts |
| `git_push` | Sends the branch's commits to its remote, never by force |
| `git_abort_merge` | Puts the files back as before the merge |
| `git_init` | Makes the project's folder a repository |

In `crates/texlocal-mcp/src/tools.rs`, each tool's declaration supplies its description, annotations and input type.
The same type generates the schema and parses the call. The helper serves the same descriptions from `offline.json`.

Changes are written to disk. An open document without edits takes an agent's change as an undoable reload, named "Agent
Edit" in the undo. One with edits typed meanwhile asks the person, as a change from outside does. If the editor's text
changes while a call is being made, the call is refused and nothing is changed. A change to several files edits every
one on disk and rolls them all back together if one fails, so a refused edit leaves nothing changed. Before the first
change of a burst of an agent's edits, a version named "Before an Agent’s Edits" is saved, and the answer to that change
names it. A burst is a run of changes less than two minutes apart. Once the person saves or the disk changes from
outside, the burst ends, so the agent's next change takes a version again, with the person's own changes in it.

Hidden files and folders (any part of the path starting with `.`), the build folder, and paths through a link that
leads out of the project are out of an agent's reach: reading a file, comparing it with a version, writes, edits,
both ends of a move, trashing and new folders there are refused, and a search leaves out what a link out leads to. The same goes for the folder `import_files` copies into and every path it would write there (a
hidden file inside an imported folder refuses the import), the place `put_back` returns a file to, and an
`export_zip` destination inside the project. `put_back` takes only a path in the Trash, and `export_zip` only a full
path ending in `.zip` where no file is yet. An import that would replace files answers with the clashes and changes
nothing, until the agent passes `conflict` (`replace`, with a version before it, or `keep_both`).

`import_document` takes a full path, and makes a new project in the library as the app's Open does: Pandoc reads the
document in its sandbox, never with a filter, so the document can't run code or reach other files. Its answer's
`notes` say when the project compiles with XeLaTeX or LuaLaTeX, for characters pdfLaTeX's fonts lack, and where a font
is still to name in `main.tex`. `export_docx`
follows `export_zip`'s rules for its destination, ending in `.docx`, and saves the open documents first. Both need
Pandoc 3.1.6 or later; when it is missing or older they say so, and installing it is for the person, from the app.
`export_submission` and `changes_pdf` follow the same rules, ending in `.zip` and `.pdf`. `changes_pdf` builds the
marked-up copy as the project is built, with shell escape only if the person turned it on; when latexdiff is missing
its answer offers the install fix for `apply_fix`.

The `git_` tools are the app's Git (`git.rs`), not a shell: hooks are off, a repository whose own config names a program
is refused, and a push is never forced. They act as the person: a commit is in their name and takes what they staged
themselves, and a remote signs in as Git does for them in Terminal. An agent names files, not folders, and only those
within its reach, so it can't stage, compare or discard a hidden one. A version is saved before `git_discard`,
`git_pull` and `git_abort_merge`. Git was refused to agents at first, as one with a shell has its own; one without a
shell, such as Claude Desktop, doesn't.

`settings` takes `word_limit` and `page_limit`; a number sets one and 0 takes it off. `project` then says the words
and the last build's pages against them ("5240 words, 240 over the limit of 5000"), and `outline` the words. The count
is of the text a reader sees in the document the main file makes: headings, captions and footnotes count; commands,
maths, comments and the bibliography don't. The pages are known once the project has been built.

`set_tagging` edits the main file as `edit_file` would, with a version before it, and changes nothing, saying so, when
the file is that way already. It is refused for a main file without `\documentclass` or one whose own `testphase` or
`tagging-setup` keys set tagging. `tagging` lists what the switch doesn't cover and repairs none of it: a LaTeX older
than the release of 2025-06-01 (known from the last build's log), XeLaTeX as the engine, the loaded packages that
TeXLocal's copy of the LaTeX Project's tagging-status list marks as not working with tagging, and each graphic with no
`alt`, `artifact` or `actualtext`. It gives the day that copy was read and, while the copy isn't whole, the last
package name it reaches.

If the person has turned shell escape on for a project, an agent's `compile` can run programs, as any build of it can.
An agent can't turn it on: `Sessions::ask` refuses `SetSettings` naming shell escape, `ApplyFix` (the app's own fix
request) and the shell-escape fix of `AgentApplyFix`, in the core, whatever the MCP layer sends. An issue lists its fix
with `forAgents` false when it is shell escape.

`find_reference` asks Crossref and PubMed at once, with curl's own user agent, and sends them the words given and
nothing else: no project, file or person's name. It gives at most 12 matches, Crossref's first, each DOI once; one
service failing leaves the other's. `reference_in_pdf` takes a full path, as `import_files` does, and sends nothing:
it reads the first two pages' text and the title from the PDF's metadata, with PDFKit on a Mac and Poppler's
`pdftotext` and `pdfinfo` on Linux, and refuses a file over 200 MB or one that isn't a PDF.

A session's request takes whether an agent asked it: `Sessions::ask` is an agent's only way into a session, and a reply
made there says so (`Reply::asked_by_agent`), which nothing in the request's JSON can set. The eighteen requests an
agent shares with the person (`GitDiff`, `GitStage`, `GitUnstage`, `GitDiscard`, `Replace`, `RenameSymbol`,
`RestoreVersion`, `AddReference`, `ApplyTidyFix`, `ImportReferences`, `SetTagging`, `CommentAsTodo`, `Trash`, `PutBack`,
the three exports and `ChangesPdf`) keep the agent's rules themselves: the path checks, a new file only, every file
changed on disk, and a version before a burst. `Search` and `CompareVersion` take it too, to stay inside the project. A
request with other arguments for an agent has its own name (`WriteText`, `EditText`, `AgentMove`, `AgentCreateFolder`,
`AgentApplyFix`, `AgentImportFiles`, `AgentLookUp` and the comment requests), and `refused_to_agents` refuses its
person's form.

No tool reaches the person's Zotero library: the person allowed the agent into a project, not into their library, so
`Sessions::ask` refuses `FindInZotero` and an `AddReference` of a `zotero:` id, in the core.

No tool checks for an update of TeXLocal, or changes whether TeXLocal checks by itself. `CheckForUpdate`,
`CheckForUpdateByItself` and `SetUpdateChecks` are the library's requests, which `Sessions::ask` doesn't take, and no
tool sends them.

Comments are written into the source as `%` lines (`syntax/comments.rs` in `texlocal-latex`), so co-authors see them on
Overleaf and Git merges them as text: `% NOTE(Ada, 2026-12-10): text` starts a thread and the `% REPLY(Ben, 2026-12-11):
text` lines directly under it answer it. A thread is about the first line under it that isn't a thread's. The
`% TODO: text`, `% TODO text` and `% FIXME: text` lines people write already are read as threads with no author or date;
a reply to one goes under it as a `REPLY` line and the line itself stays as written. `add_comment` signs with the
agent's program's name as the core knows it (`Agent::program`, such as `claude`) and the computer's local date, and
each change is an agent's edit of one file, with a version before a burst like `edit_file`. Resolving takes the
thread's lines out; History keeps them. `comment_as_todo` writes a `\todo{…}` for each entry in the thread's place and,
when neither the main file nor a file it reads loads `todonotes`, adds `\usepackage{todonotes}` where `apply_fix` adds a
package, both in one change. An arXiv export leaves every thread out of its `.tex` files.

`tidy_bibliography` only reads: each finding is a proposal, and nothing changes until its fix is passed to
`apply_bibliography_fix`, a call of its own with a version before it like any edit. A merge takes the duplicate out of
the bibliography and cites the kept entry in its place, in every file at once; a fix the bibliography no longer calls
for is refused. `import_references` takes a full path, as `import_files` does: a `.bib` is read as it is, and a `.ris`,
EndNote `.xml` or CSL `.json` is converted by Pandoc in its sandbox.

`page_image` renders in the core, behind `sys.rs`: with CoreGraphics on a Mac and with Poppler's `pdftoppm` on Linux,
refusing clearly when Poppler isn't installed. Both draw the page's crop box. A page is about 1200 pixels wide unless `scale` says otherwise, and an
image is at most 2000 pixels on its long side; a region is in points from the page's top-left corner and is cut to the
page. The client gets the PNG as MCP image content with a line of text saying what it shows.

## Testing

All of it builds and runs on Linux, and the Linux CI job runs it with `cargo test --workspace`.

- End to end (`tests/bridge.rs`): a test opens a project, starts the listener on a socket in a temporary folder,
  launches the real helper (`CARGO_BIN_EXE_texlocal-mcp`) and drives it with `rmcp`'s client over stdio, as Claude Code
  does, under both MCP 2025-11-25 and 2026-07-28. It answers the app's question as a person would, and covers the app
  being closed, then letting agents in, then turning them off. It also drives the edit tools: `write_file` and
  `edit_file` with a version before them, and an `edit_file` whose text is found more than once is refused; a move or
  new folder through a link out of the project, a write to `.git/config` and a `settings` call naming shell escape are
  refused. `projects`, `open_project` and `new_project` list, open and make projects, refusing a zip, with the test's
  app answering `agentOpen` by opening the project. Where Pandoc 3.1.6 or later is installed, `import_document` makes a
  project of an HTML file and lists the image it left out, and `export_docx` writes a Word file once. An agent adds a
  comment, lists it, replies to it and resolves it, with a version before, leaving the file as it was, and turns one
  into a `todonotes` note, which adds the package to the main file.
  `tidy_bibliography` finds a duplicate entry and `apply_bibliography_fix` merges it, with a version before, leaving the
  citation naming the entry kept. An agent sets a word and a page limit, reads the words against the limit in
  `project` and `outline`, and takes a limit off with 0. `set_tagging` writes the line above `\documentclass`,
  `tagging` then lists a package and a figure by file and line, a second `set_tagging` changes nothing, and turning it
  off takes the line out. An agent makes a repository, commits, pushes to a bare one beside it, clones that, pulls
  through a conflict and back, and discards a change. Other tests apply fixes, look up a place, import with a clash,
  trash and put back, and see a page as an image (with CoreGraphics on a Mac, with Poppler elsewhere when it is
  installed).
- `offline.json` holds what the helper answers for a closed app, and a test fails while it differs from the server's
  own answers (`TEXLOCAL_WRITE_OFFLINE=1` rewrites it). Tool descriptions are prompts, so a change to one shows in
  review.
- The socket: its folder's and its own modes, a folder that is a link refused, a socket left by a crashed app
  replaced, a live one not taken over, a peer of another user refused.
- `texlocal-core/tests/agent.rs` covers the requests and the questions and grants without MCP, and an agent's edits: a
  version before the first of them, and an edit of an open document reaching the editor as an undoable reload. It also
  covers the fixes (never shell escape), imports, putting back, exporting, looking up, rendering a page or a region,
  reading a paper's DOI and title from a PDF, tidying and importing references, an agent's comments, and asking the
  app to open a project. A search's requests and the reading of each service's answer are tested in `texlocal-latex`
  against answers Crossref and PubMed gave, so no test reaches the network.
- `texlocal-core/tests/sessions.rs` covers the versions of changes from outside: the files before and after a change,
  and a change made while the project was closed, kept as a version on opening.
- Builds and SyncTeX against real TeX are ignored by default and run where TeX is installed.

## Versions when files change outside TeXLocal

History keeps an unlisted working record, `working.json`: the project's files as TeXLocal last wrote or read them. The
session notes each of its own writes (saves, edits, renames, imports, restores, new folders, moves and trashing), so
they aren't taken for changes from outside. The objects a record names are kept until no version or record needs them.

On a change on disk the files are compared with the record by the hash of their content, only where files changed;
the whole project is compared on a change to the tree, when the changes settle, and on opening. The session's own
writes update the record only at the paths it wrote. The first change of a burst
keeps the record as the version "Before Changes from Outside TeXLocal", unless the latest version holds those files
already. Three seconds after the changes go quiet, the files as they are now are kept as "Changed Outside TeXLocal",
again unless the latest version holds them, and the record moves on to them.

On opening a project, a disk that differs from the record keeps the record as "Before Changes from Outside TeXLocal"
and the files on disk as "Changed While TeXLocal Was Closed".

An open document with unsaved edits still asks about the change on disk, as it did before.
