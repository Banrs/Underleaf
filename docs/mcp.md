# Agents through MCP

How an agent the user already has (Claude Code, Codex, Claude Desktop) works on a project open in TeXLocal. This is
roadmap step 1. The read-only half is described here; writing files and renaming come after it.

The model is Xcode's (`xcrun mcpbridge`, Xcode 26.3): the editor that has the project open answers, a small program
the agent launches carries the conversation to it, and the user decides in Settings whether agents may connect.

## How a client reaches the open project

- The app listens on a Unix socket in its state folder. The folder is `0700`, the socket `0600`, and each connection's
  user is checked against the app's (`getpeereid` on a Mac, `SO_PEERCRED` on Linux, through `sys.rs`).
- `texlocal-mcp`, bundled in the app at `Contents/Helpers/texlocal-mcp`, is what a client launches. It speaks stdio to
  the client and copies bytes to and from the socket; it knows nothing of MCP. It finds the socket from its own bundle,
  so a dev build's helper reaches the dev app; `TEXLOCAL_MCP_SOCKET` overrides that for tests.
- Before any MCP message the helper sends one line, `{"texlocal":1,"cwd":…,"projectDir":…}`, with its working folder
  and `CLAUDE_PROJECT_DIR` when set. MCP 2026-07-28 deprecates roots, and Claude Code and Codex both give a server the
  project's folder this way.
- The connection uses the open project whose folder holds that path; if none does and one project is open, that one.
  Every tool also takes an optional `project`, and `projects` lists the open ones.
- No client dials a Unix socket, so the helper is needed. HTTP on localhost was not chosen: any local process and any
  web page (DNS rebinding) can reach it, so it would need a token and `Origin` checks, and MCP's security guidance
  prefers stdio or a restricted socket for a local server.
- A server that ran its own core without the app was not chosen: it would not see unsaved edits, and two processes
  would race on autosave, history and `build/`.

## Whether agents may connect

- Settings has "Allow agents to use TeXLocal": **While TeXLocal is open** or **Never**, Never by default. Xcode also has
  Always; what it adds isn't documented, and TeXLocal answers only while it runs.
  - To decide: whether to offer Always as well, and what it would do.
- The first time an agent connects in a run of the app, TeXLocal asks, naming the client from MCP's `clientInfo` and
  the program that launched the helper. The answer lasts until the app quits.
- While an agent is connected the window shows it.
- With TeXLocal not running, the helper answers every request with an error that says to open TeXLocal. A project
  that isn't open is refused with "Open it in TeXLocal". Neither is opened for the agent in this step.

## Where it lives

- `texlocal-core` answers: `Sessions::ask` sends a session request and returns its answer to the caller rather than the
  app's listener, and the session has requests that read what an agent needs (below). These are rules about a project
  and don't depend on MCP; the app may use them too.
- `texlocal-mcp` holds the MCP surface and nothing else: the tools and their descriptions, the socket listener, the
  connection gate, and the helper as a `[[bin]]`. It uses `rmcp`, pinned exactly and with only its `server` feature,
  and registers tools by hand from the core's schemas, so a breaking `rmcp` release changes one file. `rmcp` had three
  major releases between March and July 2026, which is why it is kept out of the core.
- `texlocal-ffi` starts and stops the listener and carries the gate's questions to the app as events.

## Tools

Every answer is complete as text and also carries `structuredContent`. Paths are relative to the project root, lines
count from 1, columns count characters. Long answers come in pages.

| Tool | Answers |
| --- | --- |
| `projects` | The projects open in TeXLocal |
| `project` | Main file, engine, files, PDF, the last build, open documents and which have unsaved edits, the file and line shown in the editor |
| `read_file` | A file's text as the editor has it, unsaved edits included, by line range |
| `compile` | Builds as the Build button does, saving open documents first, and answers when the build ends, with its issues |
| `diagnostics` | The last build's errors and warnings and the project's checks, by file and line |
| `search` | Matches as `file:line: text` |
| `labels` | Labels with where each is defined and referenced; undefined and unused ones |
| `citations` | Citation keys with title, author and year from the bibliography, where each is cited; undefined and unused ones |
| `outline` | Headings with their file and line, and the word count |
| `pdf_location` | Where a source line is typeset: page and box (SyncTeX forward) |
| `source_location` | The source line typeset at a point on a page, or the lines on a page (SyncTeX inverse) |

## Testing

All of it builds and runs on Linux, and the Linux CI job runs it with `cargo test --workspace`.

- End to end: a test opens a project with the fake compiler, starts the listener on a socket in a temporary folder,
  launches the real helper (`CARGO_BIN_EXE_texlocal-mcp`) and drives it with `rmcp`'s client over stdio, as Claude Code
  does, under both MCP 2025-11-25 and 2026-07-28.
- `tools.json` holds what `tools/list` answers, and a test fails while it is stale, as for `Wire.swift`. Tool
  descriptions are prompts, so a change to one shows in review.
- The socket: its modes, a socket left by a crashed app replaced, a live one not taken over, a peer of another user
  refused (with an injected user id).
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
