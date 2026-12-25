# How the backend works

This is the map of the Rust side: what lives where, which thread runs what, what a keystroke and a build go
through, and what each of those costs. It is here so that changing the backend doesn't start with reading all of
it. The code is the authority on details; this says where to look and why things are the way they are. When a
change makes a line here wrong, change the line in the same commit.

## The crates

| Crate | What it holds | What it may use |
| --- | --- | --- |
| `texlocal-latex` | Everything that is a rule about LaTeX: scanning and highlighting, typing and edits, completion, a file's facts (labels, citations, inputs, comment threads), comments written into the source as `%` lines (`syntax/comments.rs`: reading their threads and writing, replying, resolving and turning one into `todonotes`; `project::loading` says whether the document a file is part of loads a package, and else which file's preamble takes it), the grid for tables (`syntax/grid.rs`: a table's columns, rows and cells read from its source, and each edit written back in its style), project checks, search, log and SyncTeX reading, diffs, templates, where to look a reference up and how to read the answer (`cite`, `lookup`), tidying a bibliography (`tidy`), a copy for a journal (`submission`: inputs read in, those of the `import` package by its rules, comments taken out, the files it uses and what gives an anonymous submission away), a tagged PDF (`tagging`: the `\DocumentMetadata` switch as edits to a main file's text, and the loaded packages the LaTeX Project's tagging-status list says don't work with tagging, kept as data in `tagging_status.txt`, with the graphics that have no alternative text), and rich text as LaTeX (`rich`: a document model shaped after Pandoc's, readers of pasted HTML and of Pandoc's JSON tree, and a writer of LaTeX fragments and whole main files, each main file for the engine whose fonts have its characters: `rich/glyphs.rs` holds which ones pdfLaTeX and Latin Modern typeset, measured with TeX Live 2023) | No disk, no process, no clock. Builds for `wasm32-unknown-unknown` |
| `texlocal-core` | Everything that is a rule about a project: the library, sessions, documents and autosave, what agents change, compiling, Live Preview, history, looking references up (by DOI or arXiv identifier, by words through Crossref and PubMed, in the person's Zotero library through Zotero 7's local API and Better BibTeX on the loopback, and from a paper's PDF: `citations.rs`), tidying a bibliography and importing another reference manager's library (`session/bibliography.rs`), an agent's comments, replies and resolutions in the source, and a thread turned into `todonotes` with the package added to the preamble (`session/comments.rs`), import and export, a newer zip of the open project compared with it and brought in file by file (`zipchanges.rs`), a copy for a journal (`zipexport.rs`), a PDF of what changed since a version (`changes.rs`, with `latexdiff`), a project's word and page limits (`settings.rs`) and the tagged-PDF switch and report (`session/tagging.rs`), documents made into projects and projects into Word files through Pandoc (`convert.rs`), Git through the system's `git` (`git.rs`), finding TeX, finding and installing Pandoc (`pandoc.rs`, downloads in `release.rs`), and checking for a newer TeXLocal (`update.rs`) | Disk, processes, threads, tokio. System calls only through `src/sys.rs` |
| `texlocal-mcp` | The MCP server agents reach an open project through: its tools, the socket the app listens on, and the `texlocal-mcp` helper clients start (`docs/mcp.md`) | `texlocal-core`, `rmcp`; the helper only `std` and `serde_json` |
| `texlocal-ffi` | The C ABI in `include/texlocal.h`, and nothing else | The crates above |
| `texlocal-wire` | Writes an app's wire types from the core's JSON schemas: `apps/macos/TeXLocal/Models/Wire.swift` today | The schemas |

Where a new thing goes:

- A rule about LaTeX text goes in `texlocal-latex`, even when only the Mac app asks for it today. An app draws
  and forwards; it doesn't scan text, fold case, match brackets or decide what a keystroke does.
- A rule about files, a project or a process goes in `texlocal-core`.
- A call only one system has goes in `sys/<system>.rs`, behind a function `sys.rs` names.
- What is only how one app looks (which rows are expanded, where a split sits) stays in that app. The Mac app's
  `FoldSet` is this kind: the folds come from `Folds`, and which of them are closed is the view's.

## The boundary

An app talks to the core two ways, and both carry JSON.

**Requests and events.** `tl_send` and `tl_session_send` take a command name and its arguments and return at
once. The answer comes later through the listener given to `tl_open`, as a reply with the caller's id; events
and state sections come the same way. Requests are declared once, in a `requests!` block (`service.rs` for the
library, `session/actor.rs` for a session): the block makes the argument struct, the parser, the dispatch and
the schema. State is published as *sections* (`SessionSection`, `LibrarySection`): a section is the whole of
one piece of state, and `Sent::changed` in `events.rs` drops one that reads the same as the last sent, so a
handler publishes freely and an app never diffs.

**Sources.** A `TlSource` is an open file's text. The app's editor edits it synchronously from its UI thread
(`tl_source_edit`), and asks about it synchronously (`tl_source_call`, `tl_source_highlights`): what a typed
character becomes, the styles at the caret, completions. These are the per-keystroke calls, declared in
`texlocal-latex/src/syntax/call.rs` with `calls!`. A mutex guards the text; the session reads it under the same
mutex and is told of each edit by a message.

Across the boundary:

- Offsets and lengths are UTF-16 code units. Text is UTF-8 bytes with a length.
- Text inside the core has LF line endings; a file's own endings are put back when it's written.
- A path inside a project is relative to its root, with `/`.
- What the core returns is freed by the function `texlocal.h` pairs with it.

To add a request: add its line to the `requests!` or `calls!` block, run
`cargo run -p texlocal-wire -- --write`, and call the generated method. `Wire.swift` is never edited by hand,
and a test fails while it is stale.

## Threads

| Thread | Runs | May block on |
| --- | --- | --- |
| The app's UI thread | `TlSource` calls | The text's mutex, briefly |
| `texlocal-session-<id>`, one per open project | That session's actor: every handler, in order | Its own disk reads and writes, on purpose |
| `texlocal-history`, one per session | Snapshots and restores | Disk |
| `texlocal-events` | Writing each reply and event as JSON and calling the listener | The listener |
| tokio's workers and blocking pool | Process I/O, compile waits, searches, SyncTeX reading (`Pending::spawn`, `spawn_blocking`) | Disk |

The rules are at the top of `session/mod.rs`. The ones that matter most: an actor never waits on the events thread;
ordinary handlers send and move on, but shutdown drains the history worker; and a timer is a deadline in a map the actor's loop sleeps
until, not a task, so a closed session leaves nothing running.

A session's timers, in `session/actor.rs`:

| Timer | Wait | What fires |
| --- | --- | --- |
| Autosave | 700 ms after the last edit | Open documents are written |
| Symbols | 150 ms | The project is scanned again and checked |
| Fs | 250 ms | Changes on disk are read |
| Caret, Follow | 150, 120 ms | Live Preview is told where the caret settled; the PDF follows it |
| Restart, Disk | 180 ms | Live Preview restarts, or reads files changed outside the editor |
| Log | 200 ms | The live log is published |
| Halting, Issues | 1 s | A live run an error stopped is shown as halted; the live log's errors are put on their lines |

`after` starts a timer's wait again, so it fires once things have been quiet that long; `soon` leaves a running
timer alone, so it fires at most that often.

## What a keystroke goes through

1. The editor asks `TypeText` or `InsertNewline` what the key becomes (auto-pairing, closing an environment), on the UI thread.
2. It applies the edit with `tl_source_edit`. `SourceDocument` splices its UTF-16 text and line starts,
   and drops the tokenizer's states and the scan checkpoints from the edit on; nothing is scanned yet.
3. It asks for the highlights of what is on screen. The tokenizer's state is kept at each line's start, so it
   resumes at the first line asked for, or at the edited line when that is earlier, and runs to the last line
   asked for. A call that needs what encloses a place (its environment, its maths) resumes from a scan
   checkpoint, kept roughly every 4096 units (`syntax/scans.rs`).
4. The session gets `Msg::Edited`, marks the document dirty and arms Autosave. If Live Preview is
   running, the edit is sent to TeXpresso as a patch.
5. 700 ms after the last edit, the file is written; 150 ms after saving, all open sources' facts are read again,
   closed sources use the file cache, and the project is checked; the checks, the outline and every file's comment
   threads (`Comments`, gathered with each file's facts) are published as sections.

## What a build goes through

`compile.rs` runs `latexmk` with the project's engine, `-interaction=batchmode`, `-file-line-error`,
`-synctex=-1` and the build folder as `-outdir` and `-auxdir`. A project that hasn't been granted shell escape
runs with `-norc` and the user's own `latexmkrc`, so the project's isn't read. When the run ends, the last
16 MB of the log is read and parsed (`logparse.rs`), the result is published, and the SyncTeX is parsed ahead
of the first click. The same log gives the PDF's page count ("Output written on … (N pages") and the LaTeX release
(`LaTeX2e <2025-06-01>`), so nothing opens the PDF to count its pages; for a PDF an earlier run of the app left, the
log beside it is read when the project opens.

SyncTeX is written plain (`-synctex=-1`): gzipping it took pdfLaTeX a sixth as long again on the 400-page book
(1.85 s a pass against 1.55 s), and a plain file parses in 50 ms where the gzipped one took 71 ms. It is four
times the size on disk, 16 MB for that book. A gzipped file from an older build or another tool is still read,
and of the two the one written last is used (`synctex_file`).

A PDF of what changed since a version (`changes.rs`) sets out the version's files and the project's, as an export
chooses them, in a temporary folder, runs `latexdiff --flatten` on the two main files, and builds the marked-up copy
as above (`compile::start_in`, shell escape only if the project has it) into a temporary build folder.

**Live Preview** runs a patched TeXpresso (`tools/texpresso`) as a child process speaking JSON lines
(`texpresso.rs`, `session/live.rs`). Each revision of the document is written to the run's own temporary
folder as `live.pdf.N.pdf` with `live.pdf.N.synctex` beside it, and TeXpresso removes the one before last.

## Limits and a tagged PDF

A project's `.texlocal.json` holds an optional `wordLimit` and `pageLimit`. `SetSettings` sets one with a number and
takes it off with 0, since a field left out of its patch changes nothing; a change of only the limits starts no
build. The counts are published with their limits, each as the limit and how far the count is over it: the `outline`
section's `words` with `wordLimit`, and the `build` section's `pages` with `pageLimit`. A change to the limits, in
the app or in the file on disk, republishes both.

There is one word count, `Prose::words` in `texlocal-latex/src/syntax/prose.rs`, behind the count of a selection and
of the project. The project's is the sum over the files the main file reads, each up to its `\end{document}`. It
counts the text a reader sees: running text, headings, captions, footnotes, the abstract, table cells and `\text{}`
in maths, with a hyphenated or apostrophed word as one and a URL as one. It leaves out commands and their labels,
keys and file names, maths, comments, verbatim, numbers standing alone and the bibliography.
`the_word_count_takes_the_text_a_reader_sees_and_leaves_out_what_only_latex_reads` pins this.

Tagging is LaTeX's own. `tagging::switch` gives the edits that write `\DocumentMetadata{tagging=on}` on a line above
`\documentclass`, or add the key to the `\DocumentMetadata` the file has, and that take the key out again, with its
line when the key was all the line held; a person's other keys stay, and a file whose own `testphase` or
`tagging-setup` keys decide is left as it is. `SetTagging` applies them as any project edit, with a "Before Changing
Tagging" version first. The key and the release that takes it (2025-06-01) are from the LaTeX Project's usage
guidelines and LaTeX News 41, as `tagging.rs` says with the day they were read.

`TaggingReport` reads the files as the editor has them and lists what the main file's document loads from
`tagging_status.txt`: the packages the LaTeX Project's tagging-status list
(`https://latex3.github.io/tagging-project/tagging-status/`) marks `currently-incompatible` or `no-support`. The file
is a copy, with the day it was read, and the list changes as packages are updated, so the copy ages and is renewed by
hand; `LIST_THROUGH` names how far a copy that isn't whole reaches. The report also lists each `\includegraphics`,
`\tikz`, `tikzpicture` and `picture` with none of `alt`, `artifact` and `actualtext`, and says when the last build's
log names a LaTeX older than the key or the project's engine is XeLaTeX, which the tagging code doesn't run on.

## What an import goes through

`convert.rs` runs Pandoc in its sandbox twice, once for the document's JSON tree with its media extracted and once
for its references as BibTeX, and never with a filter. `rich::pandoc` reads the tree into the rich model, counting by
name what it leaves out, and `rich::write::document` writes the main file with only the packages its content needs.
The figures, `references.bib` and the main file become a new library project, and what Pandoc passes over without a
word in a Word or OpenDocument file (tracked changes, comments, text boxes) is counted from its XML.

Reference edits and Word export scan the current sources for bibliography paths even while the outline is catching
up. Pandoc reads the saved main file and what it inputs for Word export, resolves the citations from the
bibliographies the main file names, and lists its warnings and the commands it skipped as what didn't convert. It
runs outside the sandbox, which would keep it from those files and from its own data files.

Another reference manager's library is read by `convert::library`: a `.bib` as it is, and RIS, EndNote XML and CSL
JSON through Pandoc in its sandbox, written as BibTeX and as biblatex at once, since its BibTeX leaves out the DOI.
`cite::library` leaves out the entries the bibliography has (`cite::Work`: the same DOI, else the same title and
year, else the same fields), gives a key that clashes in any case a letter, and keys converted RIS and EndNote entries
as a fetched reference is keyed. The entries are added where `AddReference` would add one.

## How Git is run

`git.rs` runs the system's `git`, found on the tools' `PATH`; on a Mac `/usr/bin/git` counts only once Xcode's command
line tools are installed, as until then it only offers to install them. Every run goes through `Git::run`:

- Nothing asks: no terminal prompt, an empty `GIT_ASKPASS` (which also silences a config's `core.askPass`), no
  `SSH_ASKPASS`, `true` as the editor, no input, output capped, a minute's limit and five for the network. Credentials
  come from the helper the person's git uses (on a Mac, the Keychain's); a run that wanted a sign-in says so.
- The environment's `GIT_` variables are dropped, as a hook's `GIT_DIR` would turn the run on another repository. The
  locale is C. Paths come after `--` with `GIT_LITERAL_PATHSPECS=1` so a filename such as `*.tex` selects only itself.
  Git's answers use its `-z` and porcelain forms.
- The repository is the `.git` in the project's folder, else in the nearest folder above it, named to git with
  `--git-dir` and `--work-tree`, so a config's `core.worktree` can't move the work tree. A project inside a larger
  repository lists only its own files. A commit from it starts with the previous commit in a temporary index
  (`GIT_INDEX_FILE`). Git copies the staged project folder into that index with `write-tree` and `restore --staged`,
  including deletions. This leaves unrelated changes staged in the repository's own index. `commit-tree` signs
  when `commit.gpgSign` is set, and `update-ref` checks the branch hasn't moved. A pull and the commit that ends
  a merge act on the whole repository.
- A project folder can arrive with someone else's `.git`, whose config and hooks name programs. Every run turns hooks
  and the file system monitor off (`core.hooksPath=/dev/null`, `core.fsmonitor=false`), does nothing in a submodule,
  whose own config it hasn't read, guesses no identity, and allows only https, ssh and local transports (`ext::` runs
  a command). A setting that names a program and can't be turned off for good that way (a filter, merge or diff
  driver, a credential helper, a signing program, a hook, `core.sshCommand`, `core.alternateRefsCommand`,
  `gc.recentObjectsHook`) is refused when the repository's own config sets it, naming it. So is one that says which
  transports git may use, sets a proxy or how a server's certificate is checked, or saves cookies to a file. A push
  to a folder on this computer runs no hook of the repository there and is refused for the branch checked out in it
  (`RECEIVE_HERE`), as git gives what receives it none of the run's settings. The
  person's global config and the system's are theirs, and used as they are. Pulls, pushes and clones name
  `git-upload-pack` and `git-receive-pack`, which a remote's config could replace; diffs are made by
  `texlocal_latex::diff::compare` from what `cat-file` reads, and no command that runs a diff driver is used. A URL
  that begins with `-` is refused. Opening or importing a zip, and importing a folder, leave `.git` out.
- TeXLocal's own files go in the repository's `info/exclude` when it is first seen or made, which changes no file of
  the project: the settings, the build folder when it is in the project, and `.texlocal-*` (the history, files being
  written). The settings name the main file and the engine, but TeXLocal writes them into every project, a clone of
  an Overleaf project too, where they'd be a stray file; a clone finds its main file as a zip does, and a repository
  that tracks them keeps them.
- A pull, a discard and an abort save a version first, then the session takes what changed as it takes a change on
  disk: open documents reload, the tree follows, and History keeps the result as a change from outside. A pull is
  refused while conflicts from before are left, since git merges nothing then.

## How a newer zip comes in

`zipchanges.rs` compares a zip with the open project and brings in the files chosen of it, for a project whose
co-authors work on Overleaf without Git. The zip is read as an import reads one (`import::zip_files`): without litter
or `.git`, without a path that leaves the folder, and refused when it holds more than an import takes.

- Both sides hold what History keeps and an export holds: no file or folder whose name begins with `.`, nothing in the
  build folder, none of TeXLocal's own files. A folder that wraps the whole zip is dropped, unless the zip holds the
  project's main file with that folder in its path. A zip's file whose path differs from a project file's only in case
  is compared with that file.
- Two files are the same when their bytes are, or when both are text and differ only in line endings. An open document
  counts as the editor has it, and a comparison saves and writes nothing. Each file is read once into SHA-256 and
  never held whole.
- `compared` is a hash over the path and content hash of every file compared in the zip. Accepting reads the whole zip
  again, keeping the chosen files' bytes as it hashes them, and is refused unless that reading gives `compared` again.
  So what is written is what was compared, whatever became of the file on disk meanwhile, and a zip packed again with
  the same files still passes.
- An accept goes as a restore does: edits are saved, a "Before Changes from a Zip" version is taken, the shown document
  gets its change as an edit for the editor, and the other files are written all or none. A text file the project has
  keeps its own line endings. A chosen file the zip lacks goes to the Trash, and is put back if a write then fails.
  The main file is never one of those. Nothing is written through a link that leads out of the project, over a file
  too large for History to put back, or where a folder stands.
- All three requests are refused to agents in `refused_to_agents`, as opening a zip is.

## What the core sends by itself

One thing, and only once the person has turned it on: the check for a newer TeXLocal (`update.rs`). Everything else
that reaches the network runs because the person, or an agent they let in, asked for it then: looking a reference
up, installing TinyTeX, Pandoc or a TeX package, and Git's clone, pull and push.

- The app's settings, `.texlocal-app.json` in the state folder, hold `updateChecks`: absent until the person has been
  asked, then `on` or `off`. The library publishes it as its `updates` section (`checks`: `notAsked`, `on` or `off`)
  and `SetUpdateChecks` sets it.
- `CheckForUpdateByItself` is what an app calls at launch without knowing the rule. It asks only while `updateChecks`
  is `on` and a day has passed since `lastUpdateCheck`, the time of the last request, kept beside the setting.
  Otherwise it sends nothing and answers nothing. `CheckForUpdate` is the person's own Check for Updates: it asks
  whatever the setting says. Both note the time before the request is made, so a request that learns nothing counts
  as the day's too.
- A check is one run of `/usr/bin/curl` for `https://api.github.com/repos/Banrs/Underleaf/releases/latest`, the
  constant `RELEASE` in `update.rs`, made by `release.rs` as it asks about a program to install: over HTTPS only,
  redirects too, without the person's `~/.curlrc`, keeping at most 1,000,000 bytes of the answer. The request has
  curl's own headers and nothing added: no project, no file name, no version of TeXLocal, nothing of the person or
  the Mac.
- The answer is read for the release's tag, name and notes and whether it is a draft or a pre-release, and for
  nothing else. A tag is a version when it is numbers between dots, after a `v` it may begin with. Versions compare
  number by number, so 0.10.0 is newer than 0.9.2 and 0.3 is 0.3.0, against the workspace's version, which a test
  holds `MARKETING_VERSION` to. A draft, a pre-release and a tag that isn't a version are no update.
- The name and notes are text to show: cut to 100 and 2000 characters, without control characters, and never read
  for anything to do. The page to open is built from the tag,
  `https://github.com/Banrs/Underleaf/releases/tag/<tag>`; a URL in the answer isn't read.
- The core downloads nothing and runs nothing for an update. Installing one is the app's, once a signed download
  exists.
- No release yet (GitHub answers 404), no network, and GitHub's limit for a network without an account (403 or 429)
  are answered with nothing by `CheckForUpdateByItself` and with a message by `CheckForUpdate`.
- The three requests are the library's. `Sessions::ask`, an agent's way into a session, takes only a session's,
  and of the library's requests the MCP crate sends only `CreateProject`, `ImportDocument` and `OpenPath`.
- Tests point the check at a server of their own on the loopback (`Service::ask_for_updates_at`), which is asked over
  plain HTTP and sees each request whole. Nothing in an app calls it.

## What is kept on disk, and how hard it is flushed

- A library project is a folder under the data folder, with `.texlocal.json` (settings), `build/` and
  `.texlocal-history/` beside its sources. A folder opened where it is keeps its build and history in the
  state folder, and its settings too unless it already has a `.texlocal.json` (`projects/opened.rs`).
- The build folder and the history hold no links: those there are removed before a build and when a project opens.
- History's unlisted `working.json` holds the files as TeXLocal last wrote or read them, so a change from outside can
  be told from the session's own writes and kept as a version (`projects/history.rs`).
- What only this machine should know (where you were, the shell-escape grant) is in the state folder.
- The app's own settings are `.texlocal-app.json` in the state folder: the TeX and TeXpresso folders chosen, whether
  agents may use TeXLocal and the grants given them, whether TeXLocal checks for updates and when it last asked.
- The Pandoc that TeXLocal downloads goes in the state folder's `pandoc`. An install unpacks beside its target, in a
  folder whose name starts `.texlocal-pandoc-` or `.texlocal-tinytex-`; one left unfinished is removed by the next.
- Writes go through `atomic.rs`: a temporary file beside the target, flushed, then renamed over it.
  `Flush::Full` (`F_FULLFSYNC` on a Mac) is for documents, settings and a snapshot's record, where losing
  the write loses work. `Flush::Ordered` (`F_BARRIERFSYNC`) is for a snapshot's objects, one for each file
  that changed, written before the record that names them. On the Mac measured below a full flush is 4.5 ms
  and an ordered one 0.5 ms, so a first snapshot of a hundred files is 50 ms and not half a second.

## Caches

All are `Kept<T>` (`stamp.rs`): a value per path, valid while the file's identity, size and modification time
are unchanged and the timestamp is not a whole second, with the least recently used dropped past a capacity.

| Cache | Holds | Bound |
| --- | --- | --- |
| A session's `projects::Files` | Each source file's `Facts` | Every file of the project; gone with the session |
| A session's `synctex::Parsed` | Parsed SyncTeX trees: the build's and the live revision's, each kept apart | One of each, gone with the session. A tree is dropped once its build is cleaned, its Live Preview ends or its live revision is superseded, and a job that started before that doesn't keep what it reads after. A tree is large: 38 MB for the 400-page book |
| `HASHES` in `projects/history.rs` | A file's content hash, so an unchanged file isn't hashed for each snapshot | The files of two of the largest projects |
| `READ` in `tex.rs` | What the TeX distribution has installed, from its `ls-R` | Four |

Inside a `SourceDocument`, the tokenizer's state is kept for each line and a scan checkpoint every 4096 units;
both are cut back from an edit on and rebuilt when asked for.

## What it costs

Measured on an M4 Pro in November 2026, release build, on the book `tools/perf-book.py` writes: 400 pages, 40
chapters of 28 KB each, 1.2 MB of source, 200 references. Run them again before and after a change that
claims to be faster:

```sh
python3 tools/perf-book.py /tmp/book
(cd /tmp/book && latexmk -pdf -synctex=-1 -outdir=build main.tex)
cargo run --release -p texlocal-latex --example backend_cost -- /tmp/book
cargo run --release -p texlocal-latex --example synctex_cost -- /tmp/book
```

| Path | Time |
| --- | --- |
| An edit in the middle of a 28 KB chapter (splice, line starts) | 0.3 µs |
| The highlights of 4000 units after an edit | 10 µs |
| `TypeText`, answered as JSON | 1 µs |
| `StylesAt`, `MathAt`, `SymbolAt` | 9 to 14 µs |
| `Folds`, `Words` for a whole chapter | 120 to 170 µs |
| `Complete` with every command (10 KB reply) or 200 citations (18 KB) | 80 to 90 µs |
| `StylesAt` near the end of the whole book as one 1.2 MB document | 5 µs |
| A chapter's facts read again | 0.2 ms |
| Every file's facts read (opening the project) | 9 ms, and they keep 1.6 MB |
| The project checked, and analysed for the outline | 0.15 ms each |
| The whole book searched for a word | 3 ms |
| SyncTeX parsed for the whole book | 50 ms, keeping 38 MB |
| A line looked up in it | 75 µs |
| pdfLaTeX, one pass over the book | 1.55 s |

On the Swift side, with the generated types: encoding a `TypeText` request is 2.5 µs and decoding its answer
2.7 µs; decoding a 27 KB completions reply is 560 µs, and a 390 KB live page event 240 µs.

What follows from the numbers:

- A keystroke costs the backend tens of microseconds, against an 8 ms frame. The scanner, the text model and
  the per-keystroke calls are not where time goes; don't trade their clarity for speed.
- JSON at the boundary is not a cost worth a binary format. The largest reply an editor waits on is the
  completion list, and decoding one in Swift takes several times what producing it in Rust does.
- Replies are built as a `serde_json::Value` and then written. Writing them directly would save some 40 µs on
  the largest, and would change every handler's return type.
- What a person waits on is TeX. A change that saves an engine pass, or a tenth of one, is worth more than
  anything in the list above it.

## Checking a change

`zsh tools/check.sh` runs `cargo fmt --check`, clippy with warnings as errors, the tests,
`cargo shear` when installed and a typecheck of the Swift. CI builds and tests Swift instead of typechecking it,
and also checks the crates on Linux and `texlocal-latex` for a browser.

Tests that need TeX are ignored by default. With a TeX distribution on the `PATH`:

```sh
cargo test --locked -p texlocal-core -- --ignored
```

and with `TEXLOCAL_TEXPRESSO` set to a built `texpresso` (`tools/texpresso/build.sh` leaves one in
`tools/texpresso/source/build`), the same command runs the Live Preview tests too.

House rules the checks don't catch: a commit message is one sentence saying what now happens and what it
replaces; a comment says why (a workaround, a measured number), never what the next line does; and a number in
a comment or in this file is one somebody measured.

## Things that look removable and are not

- `sys/linux.rs`: Linux support was deliberately restored and has its own CI checks; `ed2e7aaa`.
- Wire message id and named arguments: an intentional contract beside English text, with generated ids; `244a64a5`, `1f306694`.
- Shared `SymbolKind` for rename: unsupported kinds are rejected without a separate enum and conversion; `6b5d401f`.
- SyncTeX's synthetic boundaries and weighted geometry: preserve TeX Live's selection rules; `952f9c37`.
- Raw BibTeX expressions beside normalized metadata: writing must preserve macros, braces and concatenation; `9efa050a`.
- Persistent syntax stacks, iterative drop and checkpoint reach: cheap copies, bounded stack use and valid lookahead; `65caff4f`, `54e13512`.
- Retaining history objects after an unreadable record: its references are unknown, so collection could lose them; `966b1e75`.
- A nested commit built by hand (`commit_folder`: `write-tree`, `commit-tree`, `update-ref`) where `git commit` on the scratch index would be shorter: `update-ref`'s old value refuses a branch that moved meanwhile; `e9d186fa`.
- The agent grants held in memory beside the app's settings file: a file that becomes unreadable while the app runs doesn't lock agents out, and no call reads it; `961a955f`.
- The four connection keys checked through real git in `tests/git.rs` beside the unit test's list: they prove git itself refuses them.
- `refused_to_agents` beside the `agent` flag each request takes: it refuses what an agent may never ask (a zip's changes, Zotero, shell escape, opening and closing) and the five requests whose agent form has other arguments; `ea719cde`.

## Known gaps, left on purpose

Found by the review of 14 Nov 2026 and not fixed, each because the fix costs more than the gap does.

- A version saved straight after a project-wide replace can miss that replace in the file shown: the editor applies its edits after the history queue has moved on. The next version holds it. Closing it needs an acknowledgement from the editor that history waits on, about 200 lines and a new way to stall history.
- A file that could not be read at its first snapshot stays out of history until it changes or the app restarts: `HASHES` keeps the skip, and a permission change doesn't move the file's stamp.
- History fails quietly: a snapshot that can't be written and a record that can't be read are skipped without a warning; `90157eef`, `966b1e75`.
- A project folder moved or deleted while open keeps its old tree in the window with no alert.
- A selected file that can't be reopened with its project shows No File Open without the reason; opening it by hand gives the reason.
- A SyncTeX file is read whole with no size ceiling. Nesting is capped at 512 open boxes.

Found by the review of 12 Dec 2026 and not fixed:

- An agent's `labels`, `citations` and `outline` answer from the last finished scan, so for 150 ms or more after its own edit they don't show it. A model's round trip is longer than that.
- The MCP listener says only on its errors that it couldn't start: a state folder that is a link, or a socket path over the 104 bytes a Unix socket's takes, leaves agents unable to connect with nothing in Settings.
- Whether a client gives its model a tool's text or only its `structuredContent` wasn't checked for Codex. If only the latter, it never reads the paging hints and notes in `text.rs`.
