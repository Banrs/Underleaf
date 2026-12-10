# Handoff

Where the work stands, for the next session to pick up. Delete this file once its list is done.

## State (2026-12-10)

- Roadmap step 1, AI through MCP, is built and merged (PR 204): 37 tools, agents' edits written to disk and taken by
  the editor as an undoable reload, versions before an agent's edits and of changes from outside TeXLocal, and the
  DOI/arXiv lookup in the core. `docs/mcp.md` is the design as built.
- CI passes on Linux and on the Mac, including the Mac app build, so the Swift compiles.
- Nothing from step 1 has been seen on screen.

## 1. The Mac round (do first)

Follow AGENTS.md's UI rules: see it on screen, agree the picture with the user, one change per round, `open -g`, no
keystrokes while the user may be at the Mac, a fresh derived-data dir per run.

- Settings › Agents: the pane, its text, the access picker, the setup commands, the allowed agents list.
- The question in the project's window ("Allow “claude” to Use “P”?") and the Dock bounce when TeXLocal is behind.
- The menu bar extra while an agent is connected, beside Xcode's: the sigma's size and centring as a template in light,
  dark and tinted menu bars; the badge while an agent holds a project, in light and dark, with blue and another accent
  colour; the bold TeXLocal header (if the menu ignores `.bold()`, use `Section("TeXLocal")`); Connected Projects; the two-line agent rows (Compiling during `compile`, Working
  during other calls, Asking for Access, none when idle); Agent Settings…. VoiceOver reads the icon's state.
- With `claude mcp add texlocal -- '/Applications/TeXLocal Dev.app/Contents/Helpers/texlocal-mcp'` and a project open:
  read, compile, `edit_file` on the shown file (the edit lands as one undo step named Reload), `write_file`, `move`,
  `restore_version`. History lists "Before an Agent’s Edits".
- With the app quit and access set to Always: the first tool call opens TeXLocal behind and answers.
- Edit a file in another editor: History gets "Before Changes from Outside TeXLocal" and "Changed Outside TeXLocal";
  quit, edit, reopen: "Changed While TeXLocal Was Closed".
- Citation from DOI or arXiv…: still adds and cites, now fetched by the core.
- `page_image` on the Mac: the Mac CI checks only the sizes of what the CoreGraphics renderer in `sys/macos.rs` draws.
  Check a whole page, a region near each corner, a rotated page and a page with a CropBox smaller than its MediaBox
  against the PDF view: right way up, right region, white behind, about 1200 px wide.
- `open_project` and `new_project`: the window opens just behind the app's front window (`order(.below)`), which stays
  key, TeXLocal doesn't become active, the Projects window stays, and the first call about the project asks. Try it
  with TeXLocal in front and behind, and with the project's window already open.
- Measure an autosave's history work on the 400-page book (`tools/perf-book.py`) and on a large project; the working
  record is compared only where files changed, but `files_now` still walks the tree on a change to it.

## 2. Step 1 follow-ups (small)

- The undo name for an agent's edit is "Reload". An `Event::Reload` field naming it ("Agent Edit") would read better.
- `texlocal-mcp/src/text.rs` `why_saved` repeats the reason titles the core gives in its schema; the core could
  serialise a version's title instead.
- `replace_all` with nothing to replace still saves a version.
- The `json!` blocks in `tools.rs` could be argument structs that serialise to the core's requests.
- `library`, `open_project` and `new_project` run without the project question, so an agent the person never allowed
  can list the library, add a folder to it or make a project. The question is shown in a project's window, so asking
  first needs an app-level question; decide whether these should wait for one.
- `open_project` takes any absolute path, as `OpenPath` does: a `.tex` file opens its folder, a zip is imported. Its
  description says "folder".
- `library` and `projects` overlap; one tool could list both.
- `export_zip` checks the destination doesn't exist, then writes it: a file made in between is overwritten.
- To decide (roadmap): starting the user's own Claude Code or Codex from inside TeXLocal, pointed at the project.

## 3. The rest of the roadmap

`docs/roadmap.md`, in order. Each needs a decision or a picture agreed with the user before it is built:

1. Importing (step 2): decide Pandoc (run, not bundled; GPL) against `.docx` in the crates. Rich-text paste as LaTeX
   needs no decision and can go first, in `texlocal-latex`.
2. References (step 3): Crossref search by title and author in `citations.rs` beside the DOI lookup; Zotero 7's local
   API; a bibliography tidy shown as a change to accept.
3. Templates and a formatting bar (step 4), Git with Overleaf as a remote (step 5), latexdiff and submission (step 6),
   on-device AI (step 7), comments (step 8).

## Working notes

- Two core tests fail in a Linux container running as root, on `main` too: `a_close_or_a_failed_open…` and
  `a_library_that_cant_be_listed…`.
- `cargo test -p texlocal-core --no-fail-fast`, or a unit-test failure hides every later test binary.
- After a change to a request, run `cargo run -p texlocal-wire -- --write`; after a change to a tool,
  `TEXLOCAL_WRITE_OFFLINE=1 cargo test -p texlocal-mcp`.
