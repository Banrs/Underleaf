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
  show the left-out list (`leftOut`: what and how many) with the new project. An old `.doc` goes through textutil in
  the core: check it on a real `.doc`. Acceptance: a real Word file with equations, footnotes, images and Zotero
  citations imports, compiles, and lists what it left out.
- File › Export as Word…: a save panel for a `.docx` beside Export as Zip…, sending `ExportDocx`; offer
  `InstallPandoc` when Pandoc is missing, and show the answer's `warnings` (what didn't convert) when there are any.
  Open the result in Word or Pages: headings, citations and the bibliography, footnotes, equations and figures.
