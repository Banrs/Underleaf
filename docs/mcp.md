# Agents through MCP

How an agent the user already has (Claude Code, Codex, Claude Desktop) works on a project open in TeXLocal. This is
roadmap step 1. The read-only half is described here; writing files and renaming come after it.

The model is Xcode 27's (`xcrun mcpbridge`): the editor that has the project open answers, a small program the agent
launches carries the conversation to it, the user decides in Settings whether agents may use it, the editor asks
before an agent first works on a project, and the menu bar shows the agents connected.

## How a client reaches the open project

- The app listens on `agents/mcp.sock` in its state folder. The folder is `0700`, the socket `0600`, and each
  connection's user is checked against the app's (tokio's `peer_cred`: `getpeereid` on a Mac, `SO_PEERCRED` on
  Linux). A socket an app left behind when it crashed is replaced; one an app is listening on is left alone.
- `texlocal-mcp`, bundled at `Contents/Helpers/texlocal-mcp`, is what a client launches. It speaks stdio to the client
  and carries each JSON line to and from the socket. It finds the socket from its own bundle's identifier, so a dev
  build's helper reaches the dev app; `TEXLOCAL_STATE` and `TEXLOCAL_MCP_SOCKET` override that for tests.
- It first sends one line, `{"texlocal":1,"cwd":…,"projectDir":…,"program":…}`: its working folder,
  `CLAUDE_PROJECT_DIR` when set, and the name of the program that started it (from `ps`; the client's own name from
  MCP's `clientInfo` when that program is only a runtime such as `node`). MCP 2026-07-28 deprecates roots, and Claude
  Code and Codex both give a server the project's folder this way.
- While the app can't be reached the helper answers for it from `offline.json`: `initialize` and `server/discover`,
  `tools/list`, and every tool call with "TeXLocal isn't open, or it doesn't let agents in…". So the client starts,
  within Codex's 10-second startup limit, and lists the tools. At each request it tries the socket again; on reaching
  the app it repeats the client's `initialize` and drops the answer. If the app quits mid-call, the call is answered
  with an error.
- A call uses the open project named by its `project`, else the one whose folder holds the agent's folder, else the
  only one open, saying so. `projects` lists the open ones.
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
  “Thesis”?" with **Always Allow**, **Allow for 24 Hours** and **Don't Allow**, as Xcode 27 does, and the Dock icon
  bounces if TeXLocal is behind. The question comes at the first tool call, not on connecting, so a client's startup
  doesn't wait for it. A connection is asked about one folder at a time, and a refusal holds for the connection.
  Lasting answers are kept in the app's settings by program and folder, listed in Settings and forgotten there;
  forgetting one, or its 24 hours ending, applies at the next call.
- These answers are consent, not security: any process of the same user can claim any program name. The socket's
  user check is the boundary.
- While an agent is connected the menu bar shows an icon whose menu lists the agents, the project each works on, and
  Agent Settings…; it goes when the last one disconnects.
- A project that isn't open is refused, naming the open ones. An agent can't open or close a project in this step.
- Settings also shows the commands that add the helper to Claude Code (`claude mcp add texlocal -- …`) and Codex.

## Where it lives

- `texlocal-core` answers: `Sessions::ask` sends a session request and returns its answer to the caller rather than the
  app's listener, and the session has requests that read what an agent needs (below). `agents.rs` keeps the access
  setting, the connected agents, the questions and the grants, publishing them as the library's `agents` section.
  None of it depends on MCP; the app may use it too.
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

| Tool | Answers |
| --- | --- |
| `projects` | The projects open in TeXLocal, and which one is used when none is named |
| `project` | Main file, engine, settings, files, PDF, the last build, open documents and which have unsaved edits, the file and line shown in the editor |
| `read_file` | A file's numbered lines as the editor has them, unsaved edits included, up to 2000 at a time. A path leading out of the project, through `..` or a link, is refused. |
| `compile` | The one tool that changes anything. Builds as the Build button does, saving open documents first, and answers when the build ends, with its issues. It waits `wait_seconds` (50 by default, for Codex's 60-second tool limit), reporting progress every 5 seconds; a build still going then carries on. A cancelled call stops waiting but not the build. |
| `diagnostics` | The last build's errors, warnings and bad boxes and the project's checks, by file and line |
| `search` | Matches as `file:line:column: text`, unsaved edits included; a search stops at 100 |
| `labels` | Labels with where each is defined and referred to, including undefined and unused ones |
| `citations` | Citation keys with authors, year and title from the bibliography, where each is defined and cited |
| `outline` | Headings with their level, file and line, and the word count |
| `pdf_location` | Where a source line is typeset: page and box, in points from the page's top-left corner (SyncTeX forward) |
| `source_location` | The source line typeset at a point on a page (SyncTeX inverse) |
| `page_lines` | The source lines a page is typeset from, by file |

## Testing

All of it builds and runs on Linux, and the Linux CI job runs it with `cargo test --workspace`.

- End to end (`tests/bridge.rs`): a test opens a project, starts the listener on a socket in a temporary folder,
  launches the real helper (`CARGO_BIN_EXE_texlocal-mcp`) and drives it with `rmcp`'s client over stdio, as Claude Code
  does, under both MCP 2025-11-25 and 2026-07-28. It answers the app's question as a person would, and covers the app
  being closed, then letting agents in, then turning them off.
- `offline.json` holds what the helper answers for a closed app, and a test fails while it differs from the server's
  own answers (`TEXLOCAL_WRITE_OFFLINE=1` rewrites it). Tool descriptions are prompts, so a change to one shows in
  review.
- The socket: its folder's and its own modes, a folder that is a link refused, a socket left by a crashed app
  replaced, a live one not taken over, a peer of another user refused.
- `texlocal-core/tests/agent.rs` covers the requests and the questions and grants without MCP.
- Builds and SyncTeX against real TeX are ignored by default and run where TeX is installed.

## Later: a version when files change on disk

Today a version is read from disk only, an automatic one is taken after a save at most every 10 minutes, a closed
file's earlier text is only in the last version, and the session's own writes to closed files look like anyone else's.

1. Each save and each write by the core also stores the file's object in history (about 0.5 ms with an ordered flush)
   and updates an unlisted working record of the state the session last wrote or read. Pruning keeps what it names.
2. The session keeps the stamp each of its writes leaves, as it does for open documents, so a change on disk with that
   stamp is its own.
3. At the first change from outside in a burst, the working record is saved as the version "Before changes from
   outside TeXLocal": the disk has moved on, but the objects are already stored. When changes have been quiet for a
   few seconds, "Changed outside TeXLocal" is saved, naming the files. Neither waits for the 10-minute limit, and a
   checkout of 200 files makes one pair.
4. The working record is written when the project closes; on opening, a disk that differs from it gives "Changed while
   TeXLocal was closed".
5. An open document with unsaved edits keeps today's question about the change on disk.
