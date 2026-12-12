# Handoff

Where the work stands, for the next session to pick up. Delete this file once its list is done.

## State (2026-12-11)

- Roadmap step 1, AI through MCP, is finished (PR 204).
- PR 205 built the core and MCP parts of much of steps 2 to 8, with tests, on Linux; `docs/roadmap.md` marks each
  bullet "(built)" or "(core built; the app's part is in `docs/mac-round.md`)". In short:
  - Step 2: Paste as LaTeX (built, with its menu item); importing any document Pandoc reads as a new project, with
    Pandoc found or downloaded on request; export to Word.
  - Step 3: finding a reference by title or author (Crossref, PubMed), from a paper's PDF, from a `.ris`, EndNote,
    CSL or `.bib` file, from Zotero 7's local API, and tidying a bibliography.
  - Step 4: the grid for tables (reading a `tabular` into cells and editing it in its own style); thirteen more
    templates, the first-project tour among them, chosen in the New Project sheet's Template picker or by
    `new_project`. Their sources are `crates/texlocal-latex/src/templates/`.
  - Step 5: Git through the system's `git` (status, diff, stage, commit, pull, push, clone), refused to agents.
  - Step 5, without Git: a newer zip of the open project compared with it and brought in file by file (`CompareZip`,
    `ZipDiff`, `AcceptZip`), with a version before, refused to agents and without an MCP tool.
  - Step 6: a PDF of what changed since a version (`latexdiff`) and a copy for a journal with anonymity findings; a
    word limit and a page limit, each published beside its count with what is over; and the tagged-PDF switch
    (`SetTagging`) with its report of unsupported packages and figures without alternative text (`TaggingReport`).
  - Step 8: comments written in the source, for the editor and for agents.
  - The download: the check for a newer TeXLocal (`CheckForUpdate`, `CheckForUpdateByItself`, `SetUpdateChecks` and
    the library's `updates` section, in `update.rs`). By itself it sends nothing until the person has turned it on,
    then at most one request a day. It has no MCP tool, and the app doesn't call it yet.
- MCP has 51 tools. `docs/mcp.md` and `docs/architecture.md` are the design as built.
- CI passes on Linux and on the Mac for all of it, the Mac app build and the real-TeX job included (PR 214): on the
  Mac each template builds as it is made and a tagged PDF comes out. That job updates all of TinyTeX's packages when
  it installs them, since a `latex-lab` newer than LaTeX itself doesn't load, and puts FreeSerif among the Mac's own
  fonts, since XeLaTeX finds a font by name only there. A package a test's build misses fails that job and is added
  to its `TEX_PACKAGES`.
- Almost none of it has an app part yet, and nothing since step 1 has been seen on screen. Everything that needs the
  Mac is in `docs/mac-round.md`; leave it there.

## Not built

- Step 4: the formatting bar (the core has the calls for its two inserts, `InsertTable` and `IncludeGraphics`; the
  bar itself is the app's), and a gallery for the templates the Home window doesn't draw.
- Step 5: signing in to a remote with a token (Overleaf's above all), a clone's URL that carries one, and a template
  from a Git URL; Git's state published as a section; a PDF of what changed since a Git commit.
- Step 7: all of it (the on-device model is the app's; its prompts and checks are worth writing only with it).
- Step 8: a reviewer's PDF annotations (they are read with PDFKit, which only a Mac runs).
- The session that built the list above ended while these were being written, with none of them finished or
  checked. Nothing of them is in this branch. Start each from the roadmap's own sentence.
- That session was also to say the same in fewer lines across what changed since commit `0ef13c98`, the last such
  pass. It didn't start, so that pass is still to do, over PRs 204, 205 and 211 and this branch.
- The signed, notarized download: signing and notarizing need the author's Apple Developer ID and a Mac, and no
  release is published. Of checking for an update the core's part is built; the first-launch notice, the switch in
  Settings and Check for Updates are the app's, and installing an update waits for a signed download and a decision
  on how (Sparkle, or the app's own).

## Known gaps in what is built

- Zotero's requests are written from Zotero's and Better BibTeX's source and have never met a real Zotero; the curl
  lines to check them are in `docs/mac-round.md`. DBLP isn't searched: its bot check refused the container.
- Pandoc's download is checked against the digest GitHub's API gives, as TinyTeX's is, and that API answers a
  network 60 times an hour: past that an install is refused until later, and the Mac job's download test checks nothing.
- A template's class and packages are offered one at a time as a build misses each `.sty` or `.cls`. The APA
  template also needs `biber` and `biblatex-apa`, which no offer covers: on TinyTeX they are installed with `tlmgr`.
- An imported document with characters pdfLaTeX lacks compiles with XeLaTeX or LuaLaTeX, and its letters come out
  where FreeSerif is installed (seen here for Greek, Cyrillic, Hebrew and Arabic). On a Mac that means among the
  Mac's own fonts for XeLaTeX: the real-TeX job showed it doesn't find TeX Live's copy by name. No font of the Mac's
  own is tried, as none could be seen here, and a font for Chinese, Japanese or Korean is the person's to name. The
  import's test through Pandoc ran nowhere here: the container's Pandoc is 3.1.3.
- A submission copy reads in what the `import` package's commands bring in, and names a graphic or a package of an
  imported file from the project's folder. Inside an imported file it leaves as written a path a command builds, a
  file named to any other command (`\lstinputlisting`, `\includepdf`), and a `\graphicspath` set there; a
  `\subfile` in a folder of its own is read in as `\input` is, though `subfiles` reads it as `\subimport` does.
- The table grid leaves as source a `longtable` with a row ended by `\kill`, or by a head or foot mark without a
  `\\` before it. It doesn't re-pad a table whose rows are indented with different tabs, or have a tab between cells.
- Git: nothing publishes Git's state; the app asks. For a project inside a larger repository a pull, and the commit
  that concludes a merge, are the whole repository's. The token for Overleaf isn't handled: the core
  uses the person's own credential helper.
- A pull or discard also leaves a "Changed Outside TeXLocal" version beside its own, as it arrives by the watch path.
- The kept copy of the LaTeX Project's tagging-status list (`texlocal-latex/src/tagging_status.txt`) holds its
  unsupported packages from the list's start to `esint`, 110 of the 585 the page counted on 2026-12-10: the page is
  longer than the 120,000 characters the container's fetch reads. A package named after `esint` isn't checked, and
  the report says so in `listThrough`. To finish it, add the rest from
  `https://latex3.github.io/tagging-project/tagging-status/full` and set `LIST_THROUGH` in `tagging.rs` to `None`.
  The list changes as packages are updated, so the copy ages either way; `LIST_READ` is the day it was read.
- A tagged build is seen only in the real-TeX job on the Mac: the container's TeX Live 2023 has the LaTeX of
  2023-11-01, and `tagging=on` needs 2025-06-01. The real-TeX test
  (`a_document_with_tagging_switched_on_builds_a_tagged_pdf`) skips there, printing why, and looks for
  `/StructTreeRoot` in the PDF on a newer LaTeX. The LaTeX release is read from a build's log, so the report names an
  old LaTeX only once the project has been built. Where `latex-lab` is newer than LaTeX itself the tagged build fails
  inside latex-lab's files, and the report doesn't say that updating TeX is the fix.
- The page count is the one LaTeX writes in the log ("Output written on … (N pages"), so it is known only after a
  build and is dropped by Clean. A page limit counts every page of the PDF, front matter and references included.
- The word count splits a word at an accent command (`na\"ive` counts as two), counts a `tabular`'s column spec as a
  word, and counts `\title`'s words though it is above `\begin{document}`. A limit is compared with that count; a
  journal's own counter may differ by a few words.
- Turning tagging on writes only `tagging=on`. `lang` and `pdfstandard`, which the LaTeX Project's guidelines set
  beside it, are the author's to add, and the report doesn't ask for them.
- The check for an update has never asked GitHub: its tests ask a server of their own on the loopback, and the
  repository has no release, so today's real answer is 404, "no release yet". The line to try on a Mac is in
  `docs/mac-round.md`. A request that got no answer counts as the day's check, so a Mac that was offline when it
  asked asks again a day later.
- A newer zip: files and folders whose names begin with `.` aren't compared, as History doesn't keep them. A file
  renamed on Overleaf arrives as one added and one missing. A folder whose files all went to the Trash stays, empty.
  A file reached through a link that leads out of the project is listed, and refused when accepted. Restoring the
  "Before Changes from a Zip" version puts back what was changed or trashed and leaves the files the zip added.

## Where the next session runs

The work above was done in the restricted Linux cloud container: Rust builds and tests, no Mac, no Swift toolchain, no
screen. Swift changes are checked only by CI's Mac app job (typecheck and build), so app changes there stay small and
look-free. A new session section needs its case in `ProjectModel.apply`'s switch, or the app doesn't compile. The
next useful session is on the Mac, working down `docs/mac-round.md` one picture at a time.

## Working notes

- Two core tests fail in a Linux container running as root, on `main` too: `a_close_or_a_failed_open…` and
  `a_library_that_cant_be_listed…`. With TeX installed in the container, two MCP bridge tests that expect no TeX
  fail too (`an_agent_reads_the_open_project_through_the_helper`, `an_agent_on_the_stateless_protocol_reads_it_too`).
- `cargo test -p texlocal-core --no-fail-fast`, or a unit-test failure hides every later test binary.
- `a_project_made_from_each_template_builds_as_it_is_made` builds all seventeen templates with real TeX, so the TeX
  it runs on needs each template's class and what the class loads.
- After a change to a request, run `cargo run -p texlocal-wire -- --write`; after a change to a tool,
  `TEXLOCAL_WRITE_OFFLINE=1 cargo test -p texlocal-mcp`.
- Every `#[ignore]`d core test runs in the real-TeX job on a Mac with TinyTeX; a TeX Live package one needs goes in
  `TEX_PACKAGES` in `.github/workflows/tex-check.yml`.
- Poppler, TeX Live and `latexdiff` install with apt in the container for local runs. So does Pandoc, but apt's there
  is 3.1.3, older than TeXLocal runs, so the tests that run Pandoc check nothing with it.
