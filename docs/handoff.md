# Handoff

Where the work stands, for the next session to pick up. Delete this file once its list is done.

## State (2026-12-10)

- Roadmap step 1, AI through MCP, is finished: merged in PR 204, with its follow-ups since. 36 tools, agents' edits
  written to disk and taken by the editor as an undoable "Agent Edit", versions before an agent's edits and of changes
  from outside TeXLocal, and the DOI/arXiv lookup in the core. `docs/mcp.md` is the design as built.
- CI passes on Linux and on the Mac, including the Mac app build, so the Swift compiles.
- Nothing from step 1 has been seen on screen. Everything that needs the Mac is in `docs/mac-round.md`; leave it there.

## Where the next session runs

The same restricted Linux cloud container: Rust builds and tests, no Mac, no Swift toolchain, no screen. Swift changes
are checked only by CI's Mac app job (typecheck and build), so keep app changes small and look-free; anything that
needs seeing goes on `docs/mac-round.md` instead. TeX and Poppler can be installed with apt for local tests.

## Next: the rest of the roadmap

`docs/roadmap.md`, in order, starting with step 2. Each needs the user's decision or a picture agreed with them before
it is built:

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
