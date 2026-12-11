# The Mac round

What still needs a Mac with a screen: nothing from roadmap step 1 (PR 204) has been seen running. CI builds the app and
runs the core's tests on macOS, but no session in the cloud container can open the app, Xcode or a window capture. Do
this in a session on the user's Mac, or leave it to the user. Delete this file once its list is done.

Follow AGENTS.md's UI rules: see it on screen, agree the picture with the user, one change per round, `open -g`, no
keystrokes while the user may be at the Mac, a fresh derived-data dir per run.

- Settings › Agents: the pane, its text, the access picker, the setup commands, the allowed agents list.
- The question in the project's window ("Allow “claude” to Use “P”?") and the Dock bounce when TeXLocal is behind.
- The menu bar extra while an agent is connected, beside Xcode's: the sigma's size and centring as a template in light,
  dark and tinted menu bars; the badge while an agent holds a project, in light and dark, with blue and another accent
  colour; the bold TeXLocal header (if the menu ignores `.bold()`, use `Section("TeXLocal")`); Connected Projects; the
  two-line agent rows (Compiling during `compile`, Working during other calls, Asking for Access, none when idle);
  Agent Settings…. VoiceOver reads the icon's state.
- With `claude mcp add texlocal -- '/Applications/TeXLocal Dev.app/Contents/Helpers/texlocal-mcp'` and a project open:
  read, compile, `edit_file` on the shown file (the edit lands as one undo step named Agent Edit), `write_file`, `move`,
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
- Edit › Paste as LaTeX (roadmap step 2) from Word, Safari, Chrome, Google Docs, Pages and TextEdit: which of HTML, RTF
  and plain text each puts on the pasteboard, and that the emphasis, lists, links and tables come in. The item is
  enabled with anything on the pasteboard in an editable LaTeX file and not otherwise, and a paste is one undo step,
  Paste as LaTeX.
- Import (roadmap step 2, core built): Open takes the formats Pandoc reads as well as folders, `.tex` and `.zip`, and
  sends `ImportDocument`; `.tex` still opens where it is. When it answers that Pandoc is missing, offer
  `InstallPandoc` (as TinyTeX is offered) and try again; `CheckPandoc` says whether one is found. After an import,
  show the left-out list (`leftOut`: what and how many) with the new project, and under it the answer's `notes`: the
  engine the project compiles with when it isn't pdfLaTeX, and where a font is still to name. An old `.doc` goes
  through textutil in the core: check it on a real `.doc`. Acceptance: a real Word file with equations, footnotes,
  images and Zotero citations imports, compiles, and lists what it left out. Import a Word file with Greek, Cyrillic,
  Hebrew, Arabic and Chinese text on a Mac and look at the PDF: the main file takes FreeSerif only where it is
  installed, so see which of the Mac's own fonts XeLaTeX and LuaLaTeX find by name (Times New Roman, PingFang SC) and
  whether the main file should try one.
- File › Export as Word…: a save panel for a `.docx` beside Export as Zip…, sending `ExportDocx`; offer
  `InstallPandoc` when Pandoc is missing, and show the answer's `warnings` (what didn't convert) when there are any.
  Open the result in Word or Pages: headings, citations and the bibliography, footnotes, equations and figures.
- References (roadmap step 3, core built): the Citation from DOI or arXiv… field also takes a title or authors' names.
  When it isn't a DOI or arXiv identifier, send `FindReferences` and list the matches (title, authors, year, venue),
  marking with its key one the bibliography has already (`inBibliography`); choosing a match sends `AddReference` with
  its `id`, a DOI. A PDF dropped on the editor or the bibliography sends `ReferenceInPdf`, then `AddReference` with the
  `id` it gives, else `FindReferences` with its `title`, else says nothing was found. Agree the pictures first.
- `ReferenceInPdf` with PDFKit (`sys/macos.rs`), which no session has run; the Mac CI runs only the hand-written PDF.
  Check its text and title on real papers: a two-column paper, an arXiv preprint (whose sideways stamp must come out
  as `arXiv:…` on one line), a journal PDF with its DOI on the first page, and a scanned PDF with no text, which should
  answer with only its title, or nothing. `objc2-pdf-kit`, and `dispatch2`, which came with it, are Zlib, Apache-2.0
  or MIT, all of which `deny.toml` allows; run `cargo deny check` on the Mac, which the container didn't have.
- Tidy Bibliography (roadmap step 3, core built): a command that sends `TidyBibliography` and lists its findings by
  file and line, each finding's message with its fix, if any, as a change to accept (`ApplyTidyFix`, with a version
  before it). Nothing is written until one is accepted; a refused fix means the bibliography changed, so tidy again.
- Importing references (roadmap step 3, core built): a `.ris`, EndNote `.xml`, CSL `.json` or `.bib` chosen by Open or
  dropped on the bibliography sends `ImportReferences` with its full path, then says which keys were added, which were
  renamed (`renamed`) and which were there already (`skipped`, with `inBibliography`). Offer `InstallPandoc` when it
  answers that Pandoc is missing. Try it on exports from Zotero, Mendeley and EndNote.
- Zotero (roadmap step 3, core built, never run against a real Zotero): the request shapes come from Zotero's
  `server_localAPI.js` and `server.js` and Better BibTeX's `json-rpc.ts`, and the tests answer with JSON written from
  them. Check each against Zotero 7, with Better BibTeX and without, and save the real answers as the fixtures:
  - `curl -H 'Zotero-API-Version: 3' 'http://127.0.0.1:23119/api/users/0/items?q=attention&qmode=titleCreatorYear&itemType=-attachment&itemType=-note&limit=12&format=json'`
    (`FindInZotero`): an array of items, each with `key` and `data` (`title`, `creators`, `date`,
    `publicationTitle`, `proceedingsTitle`, `bookTitle`, `publisher`).
  - `curl -H 'Zotero-API-Version: 3' 'http://127.0.0.1:23119/api/users/0/items/<itemKey>?format=bibtex'` (Zotero's own
    BibTeX, when Better BibTeX doesn't answer or doesn't key the item).
  - `curl -H 'Zotero-API-Version: 3' -H 'Content-Type: application/json' --data-binary '{"jsonrpc":"2.0","method":"item.citationkey","params":[["<itemKey>"]],"id":1}' http://127.0.0.1:23119/better-bibtex/json-rpc`,
    then `--data-binary '{"jsonrpc":"2.0","method":"item.export","params":[["<citekey>"],"bibtex"],"id":1}'` to the
    same URL: the result is the entry under Better BibTeX's key, which `AddReference` keeps. That a bare item key
    means My Library, and that `"bibtex"` names Better BibTeX's translator, are read from its source.
  - The three errors: Zotero closed (`zotero_not_running`); "Allow other applications on this computer to communicate
    with Zotero" off (403, `zotero_not_allowed`); Zotero 6, which has no `/api/` (404, `zotero_too_old`).
  - The app: a citation picker that sends `FindInZotero` as the person types and lists the matches as
    `FindReferences`' are, marking those in the bibliography; choosing one sends `AddReference` with its `zotero:` id.
    Better BibTeX's own picker (CAYW) would be the app's to call. Agree the pictures first.
  - Open: how a `.bib` that Zotero or Better BibTeX exports automatically is marked, so TeXLocal never writes to it.
    Better BibTeX's JSON-RPC has an `autoexport` namespace that may list them; check what it gives, then make
    `AddReference` and `ImportReferences` refuse such a file or choose another.
- DBLP isn't asked yet: from the container, dblp.org's search, its mirrors and its `.bib` records all answered with
  its bot check (HTTP 202 and a page asking for JavaScript), whatever the user agent. Try
  `curl 'https://dblp.org/search/publ/api?q=attention&format=json&h=8'` from a Mac; if it answers JSON, save it as a
  fixture and add DBLP to the search.
- Comments in the source (roadmap step 8, core built). The core reads threads (`Threads` for the open document, the
  `comments` section for the project) and makes each change as one edit (`AddComment`, `ReplyComment`,
  `ResolveComment`); the app still needs, each from a picture agreed first:
  - Threads drawn in the margin beside their anchor line, each entry with its author and date, following the text as
    it scrolls and wraps.
  - The comment lines themselves: hidden, dimmed or left as they are, which is a picture to agree.
  - Adding, replying and resolving from the margin and from the menu, signed with the person's name: the system's full
    user name, changeable in Settings, with today's local date.
  - A list of the project's comments, by file, from the `comments` section; choosing one shows its line.
  - Switching a thread to `todonotes`: the session's `CommentAsTodo` (`path`, `line`) answers as `RenameSymbol` does,
    with `edits` for the shown document to apply as one undo step and `written` for the files changed on disk. It adds
    `\usepackage{todonotes}` where a build's fix adds a package when the document doesn't load it, and `addedTo` names
    that file. A version is saved before it unless all of it is the shown document's edit. `needsPackage` is true
    only when no file of the document has a preamble: then say that it needs `\usepackage{todonotes}`.
- A PDF of what changed (roadmap step 6, core built): File › Export › Changes Since a Version…, choosing the version
  from History's list, then a save panel for a `.pdf`, sending `ChangesPdf` (`from`, the version's id, and `to`). When
  `written` is false, show the `issues`: the first says in words why, and one with a fix (`latexdiff` missing offers
  `install:latexdiff.pl`) gets an Install button that sends `ApplyFix` and then tries again. Try it on a real revision,
  with a changed table and equation.
- A copy for a journal (roadmap step 6, core built): File › Export › Export for Submission…, a save panel for a `.zip`
  with an Anonymous checkbox, sending `ExportSubmission` (`dest`, `anonymous`). Show the answer's `warnings` (no
  `.bbl`: compile first; an input left as it is) and, for an anonymous one, its `findings` by file and line, each
  opening its line, but for one in the `.bbl`, which is the zip's file and not the project's. The zip is written
  either way. Agree the picture first.
- The formatting bar (roadmap step 4, not built; its calls are). What the menus do today the bar does by the same
  calls (`ToggleStyle`, `SetHeading`, `InsertBlock`, `InsertSymbol`, `Cite`), and `StylesAt` gives the style at the
  caret. A table by rows and columns is `InsertTable` (`selection`, `rows`, `columns`, and `booktabs` as `PasteTable`
  takes it): make its change and open the grid at its selection, which is the table's first cell. It answers nothing
  for no rows or columns, or more than 100 of either, so keep the picker within that. A figure from a file is what a
  dropped picture gets: the file copied into the project, then `IncludeGraphics` (`path`, `into`) for the text to
  insert, which is nothing for a file that isn't a png, jpg, jpeg or pdf. Where the bar sits and how it looks are
  pictures to agree first.
- Limits (roadmap step 6, core built): two number fields in the inspector, a word limit and a page limit, each empty
  for none. A change sends `SetSettings` with `wordLimit` or `pageLimit`; 0 takes the limit off, and a field left out
  of the patch changes nothing. The `project` section's settings carry `wordLimit` and `pageLimit` to fill the fields,
  absent when there is none. The counts come ready, so the app computes nothing: the `outline` section's `words` with
  `wordLimit`, and the `build` section's `pages` with `pageLimit`, each limit as `limit` and `over`, with `over` 0
  when the count is within it. `pages` is the last build's and absent until a build's log has given one; `wordLimit`
  is absent while the outline shown is of a file the main file doesn't read. Each of these is a picture to agree:
  - The two fields, and what an empty one and a cleared one look like.
  - The count beside its limit, where the word count is shown today and for the pages, and how a count over its limit
    looks ("5,240 of 5,000 words, 240 over").
- A tagged PDF (roadmap step 6, core built). `TaggingReport` answers with `tagging` (`on`, `off`, or `ownKeys` when
  the main file's own `testphase` or `tagging-setup` keys decide), `problems` (messages: the installed LaTeX is older
  than the release of 2025-06-01, known once a build's log names it, or the engine is XeLaTeX), `packages` (each
  `name`, `status` of `currentlyIncompatible` or `noSupport`, and the `file` and `line` it is first loaded at) and
  `figures` (each `kind` of `image`, `tikz` or `picture`, with its `file` and `line`). `listRead` is the day the kept
  copy of the LaTeX Project's list was read, and `listThrough`, while present, the last package name that copy
  reaches. Nothing publishes the report: ask when its picture shows and after a save. Each of these is a picture to
  agree:
  - The switch, in the inspector or the Export menu. It sends `SetTagging` (`on`) and applies the `ProjectEdits` it
    answers with as a rename's are; an answer with nothing in it means the file was that way already. History then
    has a "Before Changing Tagging" version. A main file with no `\documentclass`, an unclosed
    `\DocumentMetadata` or its own tagging keys is refused with a message to show; for `ownKeys` the switch can't be
    changed, and says the file's own keys decide.
  - The report: the problems first, then the packages and the figures by file and line, each opening its line, with
    the list's date and, while `listThrough` is present, a word that packages named after it weren't checked. A
    figure is fixed by its author with `alt={…}`, or `artifact` for decoration; the app doesn't write either.
  - On a Mac with a TeX whose LaTeX is 2025-06-01 or later, turn the switch on in a small document, build, and check
    the PDF is tagged (Acrobat's Tags pane, or `/StructTreeRoot` in its bytes); the real-TeX test does the second
    and skips, printing why, on an older LaTeX.
- A grid for tables (roadmap step 4, core built). With the caret in a table, `TableAt` gives its columns (alignment,
  any width, the spec as written), rules between them, rows with their cells (text and range, `\multicolumn` span) and
  what lies between rows; `refused` says why a table stays as source, and the app then shows the source as it is.
  Each edit is one change: `SetTableCell`, `InsertTableRow`, `DeleteTableRow`, `InsertTableColumn`,
  `DeleteTableColumn`, `AlignTableColumn` (a `p{}` column loses its width) and `NextTableCell` for Tab and ⇧Tab.
  `SetTableCell` escapes a `&` or `%` that would end the cell, and refuses text that would end the row or leaves a
  group or environment open, saying why: show that beside the cell. A row's `end` is as written, `\\`, `\\[2pt]` or
  `\tabularnewline`. In a `longtable`, a row's `before` and `after` also hold a caption's row and the marks
  `\endfirsthead`, `\endhead`, `\endfoot` and `\endlastfoot` as written: the rows above a mark are that head or
  foot, so show where each ends, and a row put beside one of them is in it too. The grid's look over the source, and
  how it opens and closes, are pictures to agree on screen first. Try it on tables from real papers: booktabs, ruled,
  spanned, `tabularx`, `longtable` with a repeated head, and one written by LyX (`\tabularnewline`, tabs).
- Templates (roadmap step 4, built). The Home window's grid shows the four templates `PagePreview` draws
  (`ProjectTemplate.previewed`); the other thirteen are only in the New Project sheet's Template picker, a flat list
  of seventeen, and `PagePreview` draws nothing for them. A gallery for them is a picture to agree: where it opens
  from, what stands for a template (a drawing like the four, or the first page of its PDF), how the kinds are grouped
  (documents, presentations, the poster, the CV and letter, publishers' papers, the tour), and whether the picker
  stays. Then try each template on the Mac, with MacTeX and with the TinyTeX TeXLocal installs: create it, compile,
  read the PDF. An offer to install covers a missing `.sty` or `.cls`, so on TinyTeX expect one offer for a
  publisher's class and one for each package it loads (ACM's loads the most), and none for the APA template's `biber`
  and `biblatex-apa`. Each template built with pdfLaTeX, XeLaTeX and LuaLaTeX on TeX Live 2023 in the container, so
  try Settings' engine for new projects on each; with the last two, IEEE warned four times that Times has no shape
  in that encoding and still set Times. ACM warned that `\balance` was called in the second column, and named each
  of libertine, inconsolata and newtx that wasn't installed.
- The first-project tour (roadmap step 4, built) is the picker's last entry, First Project Tour. Where a newcomer
  meets it is a picture to agree: the Home window while the library is empty, the first launch, or a Help menu item.
  Work through it on the Mac, doing each "Try it": every menu item and shortcut it names is in the app's menus as
  written, the broken brace is reported on its line, and the PDF follows each edit with Compile Automatically on.
- Git (roadmap step 5, core built). The core answers `GitStatus` with a `GitState`: whether the project is in a
  repository (`inside` names a larger one it is in), the branch, upstream, `ahead` and `behind`, each changed file's
  staged and unstaged change (`from` for a rename), `merging`, and the remote's URL without credentials. `GitDiff`
  gives History's `DiffLine`s and refuses a binary file or one over 1 MB with a message. `GitStage`, `GitUnstage`,
  `GitDiscard`, `GitInit`, `GitPull` and `GitAbortMerge` answer with the new state, `GitCommit` with the commit's
  short id, and the library's `CloneProject` (`url`, optional `name`) with the new project. Nothing publishes the
  state: ask again when the panel shows, after a save and after each request. Each of these is a picture to agree:
  - The panel: the files by staged and not, stage and unstage, discard (it says History keeps a version), a message
    and Commit, Pull and Push with ahead and behind, the branch and the remote, and Initialize for a project that isn't
    a repository. Errors come with their message: `nothing_staged`, `git_no_identity` (naming `git config --global`),
    `push_rejected` (pull first), `no_upstream`, `git_runs_a_program` (the repository's own config names a program).
    Where `inside` names a larger repository, Commit takes what is staged under the project and leaves staged what
    is staged elsewhere in it, while Pull and the commit that ends a merge are the whole repository's: say so there.
  - Conflicts in the editor: after a pull answers with `merging` and `conflicted` files, the markers in each file
    drawn as the two sides to choose between; `GitStage` marks a file resolved, `GitCommit` concludes the merge and
    `GitAbortMerge` restores the files.
  - The Keychain token and Overleaf's sign-in. Overleaf's Git URLs are plain https, its user `git` and its password a
    token from Overleaf's account settings. The core runs git with the person's own credential helper and answers
    `git_sign_in` when git had nothing to sign in with. On a Mac that helper is `git-credential-osxkeychain`, which
    reads internet passwords from the login Keychain, so the app could save the token there (server
    `git.overleaf.com`, protocol https, account `git`) and the core would need nothing more; check that on a Mac. If
    not, a request that runs `git credential approve` with the token on its input, or a helper of TeXLocal's own given
    with `-c credential.helper=`, keeps it out of the URL and the repository's config.
  - Cloning from the Home window: a URL field beside New Project and Open, sending `CloneProject`, then opening the
    project as any other.
  - What an agent changed shown as a diff: `CompareVersion` from its "Before an Agent’s Edits" version, or `GitDiff`
    in a repository.
  - On a Mac without the command line tools, `GitStatus` answers `no_git` and no install dialog appears; with them,
    `/usr/bin/git` is used.
- A newer zip of the open project (roadmap step 5, core built; the app has none of it yet). For co-authors on
  Overleaf's free plan, where Menu › Download › Source gives a zip. `CompareZip` (`zip`, a full path) reads it beside
  the open project, unsaved edits and all, and writes nothing. It answers `sameProject` (the zip holds the project's
  main file where the project has it), `files` (each `path` with its `change`: `added` for a file only the zip has,
  `changed`, or `missing` for one only the project has; `binary` and `tooLarge` say that its lines can't be shown),
  `same` (how many files are alike; line endings alone are no change) and `compared`, to hand back when accepting.
  `ZipDiff` (`zip`, `path`) gives History's `DiffLine`s for one file, the zip's lines as added and the project's as
  removed, and refuses a binary file or one over 1 MB with a message, as `GitDiff` does. `AcceptZip` (`zip`, `paths`,
  `compared`) writes the chosen files the zip has, moves the chosen `missing` ones to the Trash, and answers
  `ProjectEdits` as Replace All does: `edits` for the shown document, `written` for every other file it changed (those
  moved to the Trash among them) and `snapshot`, the "Before Changes from a Zip" version saved first. Files and
  folders whose names begin with `.`, the build folder and TeXLocal's own files are never listed, and the main file is
  never listed as `missing`. When it refuses, nothing is changed: `zip_changed` once the zip no longer holds what was
  compared (compare again and show the sheet anew), `no_zip_change` for a path the comparison didn't list,
  `zip_leads_out`, `too_large_to_keep` and `exists_already` for a file that can't be written. Each of these is a
  picture to agree:
  - Where it starts: File › Open, or a drop of a `.zip` onto an open project's window. Send `CompareZip` first; when
    `sameProject` is true, offer "bring in changes" beside "open as a new project", and otherwise open it as a new
    project as now. With several projects open, which one an Open from the menu compares with.
  - The sheet: the files by new, changed and missing, each with a checkbox and its diff from `ZipDiff` (a binary or
    large file says so in its place), the count of files that are the same, and one button that brings in the checked
    ones. Whether `missing` files start unchecked: the zip lacks every file made only on this Mac, so checking them
    all would send the person's own new files to the Trash.
  - After it: the shown document's edit applied as other `ProjectEdits` are, and what undoing offers. History's
    "Before Changes from a Zip" version puts back changed and trashed files; a file the zip added stays until it is
    trashed.
  - "Before Changes from a Zip" in History's list: the wording has not been seen on screen. No Swift `switch` over
    `Reason` needed a case, as the only one is generated in `Wire.swift`.
  - With a real Overleaf zip: import a project's zip, edit one file here and another on Overleaf, add a file on each
    side, rename one on Overleaf (it arrives as one `added` and one `missing`), download the zip again and bring it
    in. Then the same with a zip from TeXLocal's own Export as Zip, with a folder compressed in Finder (a wrapping
    folder and `__MACOSX`), with a project whose files have CRLF line endings, and with a file whose name has an
    accent, which the zip and the Mac's disk may spell with different bytes.
- Checking for an update (the roadmap's download, core built; the app has none of it yet). The library's `updates`
  section has `checks`: `notAsked`, `on` or `off`. Until it is `on`, TeXLocal sends nothing by itself. A check is one
  request for this repository's latest release, with nothing of the project, the person or the Mac in it, and the
  core downloads nothing and runs nothing for an update. Each of these is a picture to agree:
  - The first-launch notice, shown while `checks` is `notAsked`, with two buttons sending `SetUpdateChecks` (`on`
    true or false). Whether it is a sheet over the Home window or a line in it, and what closing it without choosing
    does: `checks` stays `notAsked`, so nothing is sent and the notice shows at the next launch. Proposed wording:
    "Check for updates automatically? Once a day TeXLocal can ask GitHub whether a newer version has been released.
    This is the only thing TeXLocal sends by itself. The request is for TeXLocal's public release page and says
    nothing about you, your Mac or your projects. You can change this in Settings." with "Check Automatically" and
    "Don't Check".
  - The switch in Settings, "Check for updates automatically", on when `checks` is `on`, sending `SetUpdateChecks`.
    Which pane it is in, and the line under it that says what is sent.
  - At launch, `CheckForUpdateByItself` with no arguments, whatever `checks` is: the core keeps the rule. It answers
    nothing when checks aren't on, when it asked within the day, when there is no release yet, and when GitHub can't
    be reached or has turned the request away. An error from it goes to the log and never to an alert.
  - "Check for Updates…" in the app menu, sending `CheckForUpdate`, which asks whatever the switch says. It refuses
    with a message to show: `no_release_yet`, `github_unreachable`, `github_turned_away`, `update_check_failed` and
    `answer_unread`.
  - What an answer shows. Both requests answer `current` (the running version), `newer` and `latest`, which is absent
    when the latest release is a draft, a pre-release or has a tag that isn't a version. `latest` has `version`,
    `name`, `notes` and `page`. With `newer` true: the two versions, the name, the notes as plain text (Markdown is
    not rendered and a link in them is not made clickable) and one button that opens `page` in the browser. With
    `newer` false, to a person who asked: "TeXLocal 0.2.0 is the latest version." Whether an update found at launch
    is a sheet or a quiet line in the Home window, and whether it can be skipped until the next version.
  - Replacing the running app is not built and waits for two things: a signed, notarized download, and a decision on
    how it is installed, with Sparkle or with the app's own code. Until then the button opens the release's page.
  - The real request has never been made: the core's tests ask a server of their own. On a Mac, see what GitHub
    answers with `curl --disable --fail --location --silent --show-error --proto =https --proto-redir =https
    https://api.github.com/repos/Banrs/Underleaf/releases/latest`. It is 404 until a release is published, which
    Check for Updates reports as "TeXLocal has no release yet". Then, once a release exists: the notice at a first
    launch, a check at launch with the switch on and none at the next launch the same day, and none with it off.
