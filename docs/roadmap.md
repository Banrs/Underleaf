# Roadmap

What TeXLocal plans to add next, in order. Nothing here is built yet. For what exists today, see the README.

TeXLocal is for its author first, so what they need comes first, then what a wider audience needs:

- **Light users:** students writing a first report or thesis, often taught LaTeX on Overleaf.
- **Medium users:** PhD students and academics writing papers, usually with co-authors or a supervisor on Overleaf.

What keeps these users on Overleaf is that nothing has to be installed and that their co-authors are there. What
pushes them away is the free plan: since September 2025 it stops a compile after 10 seconds (240 on paid plans), keeps
24 hours of history and allows one collaborator. Git, Dropbox and GitHub sync, Zotero and track changes are all on
paid plans.

TeXLocal runs no AI service, carries no token costs and sends nothing anywhere by itself.

## 1. AI through MCP

TeXLocal will run a local MCP server, so an agent the user already has can work on a project on their Mac. The server
is in `texlocal-mcp`, over requests `texlocal-core` answers; `docs/mcp.md` has the design.

- Claude Desktop, Claude Code and Codex connect to a local server. ChatGPT and Claude on the web only reach servers on
  the public internet, so they are left out rather than given a tunnel to the Mac.
- A project's files stay on the Mac unless the user's agent sends them elsewhere.
- Tools: compile, read diagnostics and checks, search, look up labels and citations, SyncTeX in both directions,
  rename a label or citation, and read and write files.
- A version is saved before an agent edits through MCP, and when files change from outside the editor, so an agent
  that edits files directly can be undone from History too. Today a change on disk is read without a version.
- An agent adds a reference by looking it up, never from memory: by DOI or arXiv identifier as the editor does now, and
  by title once step 3 is done. That lookup moves from the app to `texlocal-core`, which can already download.
- To decide: starting the user's own Claude Code or Codex from inside TeXLocal, already pointed at the project.

OpenAI is retiring Prism, its AI LaTeX editor, and moving its features into Codex, an agent working on local files.

## 2. Importing

Opening a folder, a `.tex` file or a `.zip` works today. Next is bringing in writing that isn't LaTeX yet.

- Documents: Word (`.docx`), OpenDocument (`.odt`), RTF, HTML, Markdown, Jupyter notebooks and Typst, each opened as a
  new project. An old `.doc` is turned into `.docx` first by macOS's `textutil`. Google Docs and Pages come in through
  their Word export.
- What carries over: headings, lists, emphasis, tables, footnotes, links, images (into a figures folder) and equations.
  Citations go to a `.bib` where the citation tool that made them left them recoverable.
- What doesn't: tracked changes, comments, text boxes and page layout. Each import ends with a list of what was left
  out, and the project as converted is saved as a version.
- Pasting rich text from Word or a web page as LaTeX, with emphasis, lists and links kept, the way a spreadsheet
  already pastes as a table.
- Equations in an image, a scan or a PDF are for an agent through MCP, not for TeXLocal itself.
- To decide: converting with Pandoc, which reads every format above, but which the user would install and which is
  GPL-licensed, so TeXLocal would run it rather than bundle it; or converting `.docx`, the format most people bring,
  in the crates, unzipped in `texlocal-core` and mapped in `texlocal-latex`, with Pandoc for the rest.

## 3. References

- Finding a reference by title or author, not only by DOI or arXiv identifier. Crossref needs no key and gives BibTeX
  for a DOI; DBLP (computer science) and PubMed (biomedicine) fill gaps. OpenAlex has needed a key since February
  2026, so it's optional.
- Zotero: read the user's library through Zotero 7's local API (`localhost:23119`, once the user allows it in Zotero)
  and, when Better BibTeX is installed, use its citation picker.
- Tidying a bibliography: duplicates, missing fields and inconsistent keys, shown as a change to accept, never written
  silently.

## 4. Templates and a formatting bar

- More templates: thesis, CV, letter, poster, IEEE, ACM, Springer, Elsevier and APA articles, and a few Beamer themes.
  Publisher classes are in TeX Live or installed on demand, so a template is a short starting file and TeXLocal
  bundles nothing under another licence. University thesis classes vary, so a template can also be opened from a zip
  or a Git URL.
- A formatting bar and ⌘B, ⌘I, lists, and inserting a figure or table, for people who don't know the commands yet.
  - To decide: whether a visual mode that hides markup, like Overleaf's or LyX's, is worth what it would cost.

## 5. Git, with Overleaf as a remote

- A Git panel: status, diff, stage, commit, push and pull, with conflicts shown in the editor. It also shows what an
  agent changed as a diff.
- Overleaf as a Git remote, with the token kept in the Keychain. Overleaf's Git integration follows the project
  owner's plan: a free collaborator can use it on a project whose owner pays. It has no branches, tags or LFS, and a
  rename arrives as a delete and an add.
- Overleaf's comments and tracked changes don't travel through Git, and Overleaf warns that pushes can disturb them.
  TeXLocal can edit an Overleaf project, but it can't take part in Overleaf's review.

## 6. Revising and submitting

- A PDF of what changed since a named version or a commit, made with `latexdiff`, installed like any missing package.
  Journals often ask for a marked-up copy with a revision. `latexdiff` needs both versions to compile and struggles
  with complex tables and some macros, so the files are flattened first and a failure says which part didn't compile.
- Submitting to a journal: a flattened copy without comments, with the `.bbl` included, and a check for names left in
  an anonymous submission. This extends the arXiv export.

## 7. Built-in AI, with no setup

MCP only reaches people who already use an agent. Light users need something that works out of the box, using Apple's
on-device model (Foundation Models), which costs nothing and works offline.

- The model is small, and a session holds 4096 tokens, so jobs stay small: explain an error the built-in explanations
  don't cover, turn a description into a table or an equation, rephrase a selected sentence.
- It never edits the bibliography.
- To decide: whether a person can also choose a larger model with their own key.

## 8. Comments

Comments on a project, kept with its sources so they reach co-authors through Git or a shared folder.

- To decide: comments written into the source (`%` lines, or `todonotes` so they show in the PDF), or a file beside
  the sources that the editor draws in the margin.

## When someone else is to use it

A signed, notarized download that updates itself. `tools/release.sh` already makes the zip, but today TeXLocal can
only be built from source. TeX itself is already handled: TeXLocal offers TinyTeX and installs missing packages when
asked.

## Later

### Other languages

The app's text already goes through `String(localized:)`, so it starts with a string catalog. The core's messages,
such as error explanations, template names and the reasons a version was saved, are English and need translating by
their ids.

### Several people on one project

Sharing a project through iCloud or a cloud service with co-authors who use TeXLocal too. Each person compiles on
their own Mac.

- The remembered place and the shell-escape choice stay on each Mac, as now, so a shared project can't turn shell
  escape on for someone else.
- To decide: whether a shared project is a synced folder with safe merging, or live editing with each person's
  changes appearing as they type.

### An online version

A version that runs in the browser. `texlocal-latex` already builds for the browser, which is where the editing
intelligence would run. It is also how a co-author on Windows or Linux would join.

- To decide: whether a browser version compiles in the browser or on a paired Mac.

## Not planned

- Hosting AI, or compiling on our own servers.
- Features for other people's power-user setups, such as Vim key bindings or custom build pipelines beyond
  `latexmkrc`.
