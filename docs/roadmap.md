# Roadmap

What TeXLocal plans to add next, in order. Step 1 is built, and each later step says which of its parts are. For what
exists today, see the README.

TeXLocal is for its author first, so what they need comes first, then what a wider audience needs:

- **Light users:** students writing a first report or thesis, often taught LaTeX on Overleaf.
- **Medium users:** PhD students and academics writing papers, usually with co-authors or a supervisor on Overleaf.

What keeps these users on Overleaf is that nothing has to be installed and that their co-authors are there. What
pushes them away is the free plan: since September 2025 it stops a compile after 10 seconds (240 on paid plans), keeps
24 hours of history and allows one collaborator. Git, Dropbox and GitHub sync, Zotero and track changes are all on
paid plans.

TeXLocal runs no AI service, carries no token costs and sends nothing anywhere by itself, except to check for an
update once there is a download (below).

## How a step is built

- A rule about LaTeX or a project goes in a crate, and the app draws and forwards. So each step has a core part, built
  and tested on Linux and the Mac by CI, and an app part, built on a Mac from a picture agreed first.
- Each step ships its request in the core, an MCP tool over it, so an agent can do what the window can, and its docs.
- A change TeXLocal proposes is shown before it is written, never written silently: a tidied bibliography, a model's
  suggestion, a newer zip, a pull with conflicts. History keeps a version before each.
- What a session without a Mac leaves unseen is listed in `docs/mac-round.md`.

## 1. AI through MCP

Built. TeXLocal runs a local MCP server, so an agent the user already has can work on a project on their Mac. The server
is in `texlocal-mcp`, over requests `texlocal-core` answers; `docs/mcp.md` has the design.

- Claude Desktop, Claude Code and Codex connect to a local server. ChatGPT and Claude on the web only reach servers on
  the public internet, so they are left out rather than given a tunnel to the Mac.
- A project's files stay on the Mac unless the user's agent sends them elsewhere.
- Tools: compile, read diagnostics and checks, search, look up labels and citations, SyncTeX in both directions,
  rename a label or citation, and read and write files.
- A version is saved before an agent edits through MCP, and when files change from outside the editor, so an agent
  that edits files directly can be undone from History too.
- An agent adds a reference by looking it up, never from memory.

OpenAI is retiring Prism, its AI LaTeX editor, and moving its features into Codex, an agent working on local files.

## 2. Importing, pasting and exporting

Opening a folder, a `.tex` file or a `.zip` works today. Next is bringing in writing that isn't LaTeX yet. One small
document model in `texlocal-latex` (`rich`) sits between every source of rich text and one LaTeX writer, so paste,
import and any later reader give the same LaTeX.

- **Paste as LaTeX** (built). Rich text from Word, a web page or Google Docs pastes as LaTeX, with emphasis, lists, links,
  tables and headings kept, the way a spreadsheet already pastes as a table. Plain ⌘V stays plain text.
- **Import** (core built; the app's part is in `docs/mac-round.md`). Any document Pandoc reads opens as a new project:
  Word (`.docx`), OpenDocument (`.odt`), RTF, HTML, Markdown, Jupyter notebooks, Typst, EPUB and some forty formats in
  all. An old `.doc` is turned into `.docx` first by macOS's `textutil`. Google Docs and Pages come in through their
  Word export.
  - TeXLocal runs Pandoc for its document tree and writes the LaTeX itself, so it has no code per format. Pandoc is
    GPL-licensed, so TeXLocal runs it and never ships it: it uses one already installed, and otherwise offers to
    download the official release (about 36 MB), as it offers TinyTeX.
  - What carries over: headings, lists, emphasis, tables, footnotes, links, images (into a figures folder) and
    equations. Citations go to a `.bib` where the citation tool that made them left them recoverable.
  - A document with characters pdfLaTeX's fonts lack becomes a project that compiles with XeLaTeX, or with LuaLaTeX
    when it has Hebrew or Arabic letters, which babel orders there. Its main file loads `fontspec`, breaks lines of
    Chinese, Japanese and Korean, and takes FreeSerif where that font is installed, since Latin Modern has no Greek,
    Cyrillic, Hebrew or Arabic letters. The import says which engine it chose and where a font is still to name.
  - What doesn't: tracked changes, comments, text boxes and page layout. Each import ends with a list of what was left
    out, and the project as converted is saved as a version.
  - Our own `.docx` reader is built only if the download proves a barrier. It would replace one reader and nothing
    else.
- **Export to Word** (core built; the app's part is in `docs/mac-round.md`), for a supervisor or co-author who wants a
  `.docx`: the project flattened, then converted by Pandoc with the bibliography resolved. It isn't for round trips:
  custom macros, TikZ and fine layout don't survive.
- Equations in an image, a scan or a PDF are for an agent through MCP, not for TeXLocal itself.

## 3. References

A reference is looked up, never typed from memory, by a person or an agent.

- **Finding a reference by title or author** (core built; the app's part is in `docs/mac-round.md`), not only by DOI
  or arXiv identifier. Crossref needs no key and gives BibTeX for a DOI; PubMed (biomedicine) fills gaps. DBLP
  (computer science) is left until its API answers outside a browser, and OpenAlex has needed a key since February
  2026, so it's optional. A search sends the words typed and nothing about the project, and a match already in the
  `.bib` is marked.
- **From a paper's PDF** (core built; the app's part is in `docs/mac-round.md`): dropping it reads its DOI or arXiv
  identifier from its first pages or its file's name, and its title from its metadata, and looks the entry up.
- **From another reference manager** (core built; the app's part is in `docs/mac-round.md`): a `.ris` file or an
  EndNote XML library becomes entries to add, through Pandoc.
- **Zotero** (core built, unverified against a real Zotero; the app's part is in `docs/mac-round.md`): read the user's library through Zotero 7's local API (`localhost:23119`, once the user allows it in
  Zotero) and, when Better BibTeX is installed, use its keys and its citation picker. Entries cited are copied into
  the project's `.bib`, so it compiles without Zotero. A `.bib` Zotero exports automatically is never written to.
- **Tidying a bibliography** (core built; the app's part is in `docs/mac-round.md`): duplicates, missing fields,
  inconsistent keys and entries never cited, shown as a change to accept, never written silently.

## A download, once step 3 is done

A signed, notarized download that updates itself, so the people steps 4 to 8 are for can try them as they are built.
`tools/release.sh` already makes the zip, but today TeXLocal can only be built from source. TeX is already handled:
TeXLocal offers TinyTeX and installs missing packages when asked.

- Checking for an update (core built; the app's part is in `docs/mac-round.md`) is the one thing TeXLocal sends by
  itself. It says so at first launch and has a switch, and until the person has answered that notice nothing is sent.
  With the switch on it asks at most once a day; Check for Updates asks whenever the person chooses it. There is no
  other telemetry and no crash reporting to a server.
  - What is sent is one request to GitHub's API for this repository's latest release,
    `https://api.github.com/repos/Banrs/Underleaf/releases/latest`, made by the Mac's own `curl` with nothing added:
    no project, no file name, no version of TeXLocal, and no identifier of the person or the Mac. GitHub sees what
    any HTTPS request carries: the network address it comes from, and curl's name and version.
  - The answer is read for the release's version, name and notes. A version is compared by its numbers, so 0.10.0 is
    newer than 0.9.2, and a draft, a pre-release or a tag that isn't a version is never offered. The name and notes
    are shown as text, cut short, and the page to open is always the tag's page among this repository's releases.
  - No release yet, no network, or GitHub's hourly limit: a check TeXLocal makes by itself then says nothing, and one
    the person asked for says which.
- Not built: signing and notarizing a release, which need the author's Apple Developer ID and a Mac; publishing one;
  the first-launch notice and the switch, which are the app's; and installing an update. The check answers with a
  page to open: TeXLocal downloads nothing and runs nothing for an update until a signed download exists.

## 4. Templates and a formatting bar

- More templates (built; a gallery for them is in `docs/mac-round.md`): thesis, CV, letter, poster, IEEE, ACM,
  Springer LNCS, Elsevier and APA articles, and three more Beamer themes, each chosen in the New Project sheet's
  Template picker or by an agent's `new_project`.
  Publisher classes are in TeX Live or installed on demand, so a template is a short starting file and TeXLocal
  bundles nothing under another licence. University thesis classes vary, so a template can also be opened from a zip
  or a Git URL.
- A first-project tour (built; where a newcomer meets it is in `docs/mac-round.md`): a template that teaches by being
  edited, for someone arriving from Word or Overleaf. Each short section says what to try and names the menu item for
  it.
- A formatting bar for people who don't know the commands yet. Bold, italic, underline, headings, blocks, symbols and
  citations are menu commands today; the bar puts them where a newcomer looks, shows the style at the caret, and adds
  inserting a figure from a file and a table by rows and columns. The core has both inserts' calls (the bar is the
  app's part, in `docs/mac-round.md`): `IncludeGraphics` gives the `\includegraphics` for a picture of the project, as
  a dropped one gets today, and `InsertTable` writes an empty table of the rows and columns asked, in the style a
  pasted table gets, with the caret in its first cell, where the grid takes over.
- A grid for tables (core built; the app's part is in `docs/mac-round.md`): with the caret in a `tabular`,
  `tabular*`, `tabularx`, `array` or `longtable`, type in cells, add and remove rows and columns, set a column's
  alignment, and move by cell, Tab in the last cell adding a row. It is written back in the table's own style (indent,
  tabs included, spacing around `&`, padding of the changed column, row ends, `\\` or `\tabularnewline`) with each
  cell's LaTeX untouched, rules and spacing between rows kept, and `\multicolumn` spans and `\cline`/`\cmidrule`
  ranges counted. In a `longtable` a caption's row and the marks that end a head or foot (`\endfirsthead`,
  `\endhead`, `\endfoot`, `\endlastfoot`) stay where they are between the rows, and a row put beside one in a head
  or foot is in it too. A table the grid can't fully read stays as source and says why: too many cells in a row,
  `\multirow`, a column spec it can't read, a brace or environment left open, rows made by a command (`\input`,
  `\csvreader`, `\foreach`), or a `longtable` row ended by `\kill` or by a mark alone.
- Not planned: a visual mode that hides markup, like Overleaf's or LyX's. It would be a second editor kept in step
  with the source, and the bar, the grid and the maths preview give a newcomer most of it.

## 5. Git, with Overleaf as a remote

- A Git panel (core built; the app's part is in `docs/mac-round.md`): status, diff, stage, commit, push and pull, with
  conflicts shown in the editor. It also shows what an agent changed as a diff. TeXLocal runs the system's `git`; a
  token is kept in the Keychain and never written into the remote's URL. A project inside a larger repository lists
  its own files, and a commit from it takes what is staged under its folder and leaves the rest staged.
- Cloning from a URL (core built; the app's part is in `docs/mac-round.md`). A version is saved before every pull,
  discard and aborted merge, so a bad one can be undone from History.
- Overleaf as a Git remote. Overleaf's Git integration follows the project owner's plan: a free collaborator can use
  it on a project whose owner pays. It has no branches, tags or LFS, and a rename arrives as a delete and an add.
- Overleaf's comments and tracked changes don't travel through Git, and Overleaf warns that pushes can disturb them.
  TeXLocal can edit an Overleaf project, but it can't take part in Overleaf's review.
- Without Git, for a project on Overleaf's free plan (core built; the app's part is in `docs/mac-round.md`): a newer
  zip of the same project comes in as a change to accept, file by file. A version is saved before any file is taken,
  and a file the zip no longer has goes to the Trash only when it is chosen.

## 6. Revising and submitting

- A PDF of what changed since a version of History (core built; the app's part is in `docs/mac-round.md`), made with
  `latexdiff`, installed like any missing package. Journals often ask for a marked-up copy with a revision. The files
  are flattened by `latexdiff`, and the marked-up copy is built as the project is. It struggles with changes inside
  tables, equations and some macros' arguments: when it doesn't compile, TeX's errors come with that likely cause,
  and no PDF is written. Starting from a Git commit waits for the Git panel.
- Submitting to a journal (core built; the app's part is in `docs/mac-round.md`): a zip with the main file flattened
  and without comments, the last build's `.bbl` beside it, and only the files it uses, the figures keeping their
  paths. What `\import`, `\subimport` and the `import` package's other commands bring in is read in by that
  package's rules, and a graphic or a package that an imported file names from its own folder is named from the
  project's. For an anonymous submission it lists, by file and line, what gives the authors away: names, `\thanks`,
  affiliations and addresses, acknowledgements, the PDF's author field and a home folder's name, the last two also in
  the `.bbl` and in the text files that go as they are.
- Limits (core built; the app's part is in `docs/mac-round.md`): a word limit and a page limit set per project, each
  shown beside its count with what is over. The words are those of the document the main file makes, as a reader sees
  them: headings, captions, footnotes and the abstract count; commands, maths, comments and the bibliography don't.
  The pages are those of the last build.
- A tagged, accessible PDF (core built; the app's part is in `docs/mac-round.md`): a switch that turns on LaTeX's own
  tagging by writing `\DocumentMetadata{tagging=on}` above `\documentclass`, shown as a change like any other, with
  a list of the loaded packages that don't support it and of figures without alternative text. Tagging needs the
  LaTeX release of 2025-06-01 or later, with pdfLaTeX or LuaLaTeX, and the list says when the installed LaTeX is
  older. TeXLocal turns tagging on and reports; it doesn't repair what LaTeX can't tag.

## 7. Built-in AI, with no setup

MCP only reaches people who already use an agent. Light users need something that works out of the box, using Apple's
on-device model (Foundation Models), which costs nothing and works offline.

- The model is small, and a session holds 4096 tokens, so jobs stay small: explain an error the built-in explanations
  don't cover, turn a description into a table or an equation, rephrase a selected sentence.
- Every result is a change to accept, and is checked before it is offered: braces and environments closed, and only
  commands the project can compile.
- It never edits the bibliography.
- The model is called from the app; the prompts and the checks are in `texlocal-latex`.
- Not planned: a larger model with the user's own key. Someone with a key has an agent, and step 1 serves them.

## 8. Comments and feedback

- Comments (core built; the app's part is in `docs/mac-round.md`) are written into the source, as `%` lines in one
  fixed form carrying who wrote them and when, above what they are about. TeXLocal draws them in the margin. They are visible on Overleaf, travel through Git or a shared
  folder, merge as text and move with their paragraph. Resolving one removes its lines, which History and Git keep.
  One can be switched to `todonotes` to show in the PDF, which adds `\usepackage{todonotes}` to the preamble when the
  document doesn't load it, and a submission copy strips them all.
- A reviewer's PDF annotations: opening an annotated PDF lists its highlights and notes at the source lines they point
  to, through SyncTeX, each to turn into a comment or dismiss.
- Agents list, add, answer and resolve comments through MCP, and turn one into a `todonotes` note (core built; the
  app's part is in `docs/mac-round.md`).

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

### A timeline of agent actions (quality of life)

Today an agent's edit to an open file is one undo step, "Agent Edit", and History keeps a version before each burst
of an agent's edits. Moves, trashes, new folders and edits to files that aren't open have no undo step of their own,
and History can't go back to between two actions of one burst.

- A timeline in the project's window, like Fusion's: one entry per tool call that changes something (the agent, the
  tool, what it touched), each able to roll back to just before it, whatever the agent's session remembers.
- The core keeps a version per change, tagged with the agent and the tool. Versions store files once by content, so
  this is cheap, and rolling back reuses restoring a version, from the window or through MCP.
- Model the window on how Xcode 27.2 shows an agent's changes and checkpoints, and agree the picture before building.

## Not planned

- Hosting AI, or compiling on our own servers.
- A visual mode that hides markup, and a larger model with the user's own key.
- Taking part in Overleaf's review: its comments and tracked changes.
- Features for other people's power-user setups, such as Vim key bindings or custom build pipelines beyond
  `latexmkrc`.
