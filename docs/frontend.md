# How the frontend works

This maps the Mac app in `apps/macos/TeXLocal`, beside `docs/architecture.md`'s backend map. File names below are in
`Models/` or `Views/` unless qualified. The app uses Swift 6, default main-actor isolation and macOS 27.

## The shell

`TeXLocalApp.swift` is a SwiftUI `App` with Settings, commands and a menu bar extra shown while agents are connected
(`AgentViews.swift`, which draws its sigma icon and badge); `AppDelegate` owns `AppModel` and its window factory. A
SwiftUI shell was tried on 6 October 2026 (`138cdc5a`) and reverted that day (`138cdc5a`): its toolbar could not follow
the source/PDF divider. The windows are AppKit; `NSToolbar`'s tracking separator follows it.

`AppWindowController` in `MainWindow.swift` builds the window, reports when it is main and retains its controller while
open. `MainWindowController` adds project restoration, title and file state, closing and the workspace.
`HomeWindowController` in `HomeView.swift` hosts Projects, bridging its SwiftUI title and toolbar into AppKit.

`WorkspaceController.swift` builds sidebar | area | inspector, with source | PDF above Logs inside the area. The status
bar is the columns' bottom split accessory with a hard edge. AppKit layers the source scroll view, `QLPreviewView` for
non-text files and `SourceEmptyState`, and the PDF view and empty state. Watches select them, apply preferences,
refresh Quick Look and follow pane visibility.

SwiftUI draws navigators, bars, inspector, sheets, Settings, Projects and popover content. `pane` supplies app, window
and views environments; `host` uses `NSHostingController` for split items, `hosted` uses `NSHostingView` for empty
states. `Pane` disables closing projects and mounts the inspector lazily; hosted `WindowModals` presents dialogs.

`track` in `Concurrency.swift` follows `Observations`; controllers cancel its tasks. `WorkspaceToolbar.swift` watches
one equatable `State`, updating changed values. Separators follow pane dividers; Compile has a spinner and compact
form.

## The three models

| Model | Owns |
| --- | --- |
| `AppModel.swift` | The core client, readings of the library and TeX status, windows and their front order, recent projects, folder bookmarks and app preferences in injected `UserDefaults` |
| `WindowModel.swift` | One window's project, sheets, alerts, prompts, import/export presentation, source/PDF layout and open/close lifecycle; a weak `AppWindow` for window actions |
| `ProjectModel.swift` | One project's `SessionClient` and generated `SessionStore`, the app's reactions to session events, navigation, selection and saved view state; a weak `ProjectViews` for view actions |

The project model has no AppKit. `ProjectViews` is its seam for text edits, reveals, PDF state, commands and attention.
Tests record those effects; `WorkspaceViews.swift` owns the real `SourceEditor` and `PDFController`, wires their
callbacks to the model and carries out events after the model handles them.

Most properties read the store. `project.files` holds Finder-sorted files; the array's `ordered` and `node(at:)` live
in `Models.swift`. Kept outline and styles avoid word-count redraws. The model holds caret/scroll headings, expanded
folders and folded outline headings. `SetUiState` saves the sets; `savePlace` saves file, line, PDF zoom and place.
`load` restores before allowing UI patches. The `renamed` event remaps the window's current sets, selection, recent
files and navigation trail for moves by the user or an agent. Folders opened while a rename is pending stay open.

`NavigatorModel.swift` holds `Navigator` and `NavigatorModel`: navigator choice, filters and recents;
`BuildPanelModel.swift` holds log state. `ProjectSearch.swift` rejects stale replies; `ProjectNotices.swift` holds
passing status. `Trail` in `Models.swift` holds Back and Forward places, beside outline and LaTeX extensions. The
observable models update their own readers.

`WindowModel+Files.swift` handles what a window opens, imports and exports. One file dialog serves every choice: a
`FileChoice` says its types and words. What needs Pandoc goes through `withPandoc`, which offers to install it and
then carries on.

`ProjectModel+Build.swift` handles builds and issues, `+Files.swift` handles file operations and `+Live.swift` handles
Live Preview and SyncTeX. `Undo.swift` pairs asynchronous undo and redo actions and skips queued reversals of a
failed operation. `+Edits.swift` handles project-wide edits. `ProjectEdits` carries versioned edits, written files and
a preceding snapshot. If the editor refuses stale edits, the model restores other written files. Both Replace actions
wait for results that match the search field and options. Single-hit replacement also checks current text.

## What a command goes through

`MenuCommand` in `Commands.swift` supplies titles and shortcuts. Menus in `AppCommands.swift`, toolbar and context
menus reach `WindowModel.perform(_:on:)`, which routes each command once to its handler. `AppModel.isEnabled` is their
shared rule. `CommandItem` menu items and Inline Math also require the source to have the keyboard.

Bold goes through `ProjectViews` to `SourceEditor.swift`, which asks `SourceDocument` for core edits and uses
`SourceTextView.apply(_:named:)`. What carries a value, such as a heading or a table's size, goes as an `EditorCommand`
to `insert`. Add Citation sends a DOI, an arXiv ID or a match chosen from a search to the core's `AddReference`
request, then inserts the returned key if the same file is still open. Compile saves before building. Sections and the
finished event return through `ProjectModel.handle`. PDF actions reveal the pane before `WorkspaceViews.perform`.
Standard editing, undo and find use the responder chain. `MainWindowController` routes find by the shown panes.

## The editor

`SourceEditor.swift` owns the scroll view and `SourceTextView`, and is its delegate. The view is a plain-text TextKit 2
`NSTextView` with native undo/find and substitutions off. Spelling and Writing Tools exclude core-given code ranges.
`SourceEditor.swift` also restores undo, selection, top and folds only for matching text. The shown column counts
graphemes; core offsets and columns use UTF-16. `SourceTextView+Editing.swift`, `+Figures.swift`, `+Pointer.swift` and
`+QuickHelp.swift` hold edits, figures, pointer handling and Quick Help.

`NSTextStorage` and the core's `TlSource` hold the same text; `SourceDocument.swift` owns the core handle. Typing asks
`TypeText`, `DeleteBackward` or `InsertNewline` first. Storage changes pass through `EditSync.swift` to
`tl_source_edit`; mirrors such as the other environment name follow the change, outside composition. Selections and
composition state reach the source too. Multiple edits and undo take one TextKit pass; `PasteTable` and `PasteRich`
place a pasted spreadsheet table or rich text as LaTeX in the core.

`SourceTextView+Colours.swift` sets rendering attributes from core highlights and `Colors.swift`'s inks, compares shown
fragments' runs and redraws changed ones; offscreen fragments are validated when shown. `+Viewport.swift` copies
fragments through public layout callbacks, then places issues, follows completions and redraws the line and gutter.

`EditorGutter.swift` and `SourceTextView+Gutter.swift` draw numbers inside the text view with its container shifted.
`drawBackground` draws bands, issue underlines, bracket partner and folds. Rows use 1.1× spacing, 18 pt at 13 pt, with
line and caret centred in their band. The content-storage delegate supplies indents and blank-row carets.

`SourceTextView+Folding.swift` asks `Folds` what can fold, each fold carrying its hidden range; `FoldSet.swift` holds
closed ranges and moves them on edits and selection. `shouldEnumerate` skips hidden paragraphs; badges are drawn over
layout. The core also answers completion, snippets, styles, words, definitions, references, bracket partners and maths
at the caret.

`CompletionList.swift` hosts SwiftUI `ChoiceList` rows in a non-activating child `FloatingPanel`; `ChoiceList.swift`
holds the list and panel shared with Open Quickly. The editor keeps keys; acceptance inserts the displayed item and
snippet fields. Maths uses `MathView` in `MathPopover.swift`; Quick Help uses separate hover and requested popovers.
`IssueOverlay` measures and places hosted `IssueBox` variants for text space and click targets. VoiceOver reads issues
through a source rotor, not boxes; there is also a heading rotor, completion announcements and accessible maths preview
content.

## The PDF

`PDFController.swift` owns `SyncPDFView`, a `PDFView` subclass, mirroring page, count, scale and zoom through PDFKit
notifications and scroll-view magnification. Generated `Zoom` is fit width, fit page or a saved scale; PDF menu
commands send `PDFAction.zoom(Zoom)`.

A build's PDF is read off the main thread, every page touched and visible-page covers drawn. `show` swaps it at the
previous place and lays out immediately. `PageOverlay` covers tiles for 400 ms; whole-page images share the window's
colour space, capped at 24 megapixels. First load restores zoom and place once the view is sized.

`PDFController+Live.swift` merges `liveDocument` paths and changed ranges with `livePage` bytes. `LiveFeed` reads one
batch at a time. Documents changing at most eight pages of the shown live feed replace those pages; others swap whole.
`liveFollow` scrolls only for an offscreen place and can wait for a page. Visible pages tell the core what to render.

Overlays carry dark-paper inversion with hue rotation, sync marks and bad-box controls. `BadBoxMarks.swift` uses core
areas and PDFKit geometry; `WorkspaceViews` asks for areas after loading or changed build bad boxes.

Forward sync saves, asks `SynctexForward` and reveals the pane. `PDFController+Sync.swift` supplies page text to
`SynctexMatch`, selecting the matching word or flashing the box; double-clicks require a word match. PDF double-clicks
and menu actions send page, point and clicked text to `SynctexInverse`, opening its source place. The app owns PDFKit
geometry; the core owns source matching and SyncTeX reading. `PDFController+Sync.swift` cuts reference pictures from
the shown PDF; `QuickHelpView.swift` draws them.

`PDFFind.swift` uses `NSTextFinder`'s bar. `PageTexts` reads page strings off the main thread; `PDFText` swaps them
under a lock for background finding. Match selections are cached. Resizing keeps the place; Logs height changes pin the
top edge. Collapsed panes retain their last place for saving.

## Navigators, bars and panels

`NavigatorArea` pins `NavigatorPane` below the toolbar. Four navigators stay mounted in a `ZStack`; hidden lists are at
opacity 0 and disabled, keeping them out of VoiceOver; `focusable(false)` takes them out of the key loop. The `.tabs`
chooser and filter sit in safe-area bars with soft edges. Files in `FilesList.swift`, Outline in `OutlineList.swift`,
Search in `SearchResults.swift` and Issues in `Navigators.swift` use system sidebar rows. Search and issues group by
file; chosen issues offer fixes. `TreeRows.swift` supplies recursive disclosure with expansion bindings and
Option-click.

`FilterField` in `SearchField.swift` is the SwiftUI glass capsule for navigator and log filters. `SearchField` wraps
`NSSearchField` for Find, Replace With, Open Quickly and Symbols, with recents, menus, keys and focus.
`StatusBar.swift` splits readings into separate views and three `ViewThatFits` detail levels. `BuildPanel.swift` insets
its picker, Copy and filter over the log; `LogPane.swift` filters off the main thread and holds native TextKit 2
`LogTextView`, which follows the tail unless selection, find or scrolling away stops it.

`Dialogs.swift` shares sheet fields, failures and actions; modals bind item alerts and file dialogs on clear
backgrounds. `VersionHistory.swift` and `GitSheet.swift` share `DiffPane.swift`; `ReferenceSheets.swift`,
`ExportSheets.swift` and `InsertTableSheet.swift` hold the rest. A window's `sheet` is one at a time: a new project, a
clone or the offer of Pandoc. Projects has a searchable list, templates and Quick Look
thumbnails. Dialog fields use SwiftUI’s trailing text alignment for the prompt, caret and value. Settings and Inspector
use grouped forms. The Agents pane keeps the form's scrolling for long lists of permissions. Symbols is a utility
glass panel. `Colors.swift` supplies untinted text paper.

## The core boundary

`Core.swift` opens `TeXLocalCore`'s C ABI. Requests encode JSON for `tl_send` and `tl_session_send`; numbered
continuations await replies. The callback copies bytes and decodes events and library sections, but only a reply's id.
`AsyncStream` delivers them to the main actor in order; callers decode reply bodies there.

`SessionClient` scopes ids, observation and tasks; closing forgets its observer and cancels tasks.
`ProjectModel.handle` applies sections to `SessionStore`, reacts, then forwards to `WorkspaceViews`. Sections cover
lifecycle, project, tree, documents, open file, outline, build/log, shown PDF and live state/log. The core sends whole
changed sections.

Per-keystroke source calls are synchronous on the UI thread; stateless `Syntax.call` uses `tl_syntax_call`. Ranges use
UTF-16, core text LF and project paths relative names. `Wire.swift`'s requests, replies, events and stores come from
Rust schemas: change those and run `cargo run -p texlocal-wire -- --write`, never hand-edit `Wire.swift` or the
generated test `WireFixtures.swift`.

## Things that look removable and are not

The reviews kept these workarounds and measured choices; the commits record their reasons.

| What stays | Why; commit |
| --- | --- |
| AppKit shell and tracking separators | The SwiftUI toolbar cannot follow the column divider; `138cdc5a`, `138cdc5a` |
| Compile's custom button, spinner and compact form | Keeps its width through builds and fits overflow; `a8899b51` |
| Quiet overlay scrollers and the even-split snap with haptic | Removed and restored at the owner's request; `b2111b74`, `3d02036c` |
| Prior collapse KVO | Moves focus before its pane disappears; `8e1e0261` |
| Inspector's lazy mount in `WorkspaceController.swift` | A form built in the hidden column opens with the wrong insets; `317d69b7` |
| Toolbar `State`, `configure` and equal-value updates | Avoids resetting controls and flicker; `c7d9897b`, `758171a5` |
| `Core.heard` and `Replying` | Unreadable replies fail callers instead of leaving them waiting; `31172801` |
| `hideExtraSeparators` | Removes empty `ToolbarCommands` groups; `3dd29e87` |
| Gutter inside the text view | The current-line band crosses gutter and text; `e06c985d` |
| Rendering colours, run diff and fragment redraw | TextKit does not redraw changed rendering attributes; 41% less typing CPU; `e197bffa`, `52bfbe2d` |
| Layout's fragment copy | Reads measured 61 µs by enumeration, 2.7 µs from the copy; `fc7d5d1f` |
| Batched `apply` and `replace` | Per-edit TextKit passes made 2,000-line undo take 6 s and edits 15 s; `ea73cfaa`, `894e44da` |
| Row band, blank paragraph and four-column tabs | Keep Xcode's caret geometry without enlarging the caret; `7c59e798`, `83192619`, `b3511211` |
| Copied paragraph style after measuring | Mutating the measured style doubled large indents' time; `cf487a3d` |
| Issue underline cuts | Native underline weights and cuts differ from the measured Xcode ink; `4104f90e`, `4104f90e` |
| Width tracking, grow-layout and prepared content | TextKit can defer width or leave newly exposed lines undrawn; `15ac4664`, `c7f80926` |
| `settle` scrolling twice | TextKit estimates heights until intervening layout settles; `15ac4664` |
| Static partner mark under Reduce Motion | The native find indicator bounces on arrow keys; `8880d409` |
| Completion's child panel and drawn selection | Needs details and typed-prefix weight while source keeps keys and selection stays emphasised; `a8b5b2e5`, `472d3006` |
| Hosted issue boxes and their sizer | Stock spacing and multicolour symbols; width also controls indentation and hit testing; `fc7d5d1f` |
| Drawn fold badge, not a text attachment | Paragraphs must preserve their source range length; badge geometry in `8efb70de` |
| `Kept.text` comparison | Hidden sources can close and restart their version; only equal text permits restoring undo; `ae7655ad` |
| Separate command and hover help popovers | Transient and application-defined dismissal are different; `84b287da`, `a083766b` |
| Display-options observer | Still redraws on accessibility changes; redundancy with appearance changes was not established; `d08e8954` |
| Mouse cursor overrides and `release(of:)` | NSTextView resets the I-beam; controls and modifier-clicks must distinguish clicks from drags; `c7f80926`, `84b287da` |
| Contrast maths and untinted paper | System inks need contrast and dynamic text backgrounds pick up wallpaper tint; `fb3f9388`, `fc7d5d1f`, `30e097c3` |
| Mounted navigators and `NavigatorArea` | Switching rebuilt lists cost 45–70 ms; the host must stop below the toolbar; `f2e70845`, `edc88a10` |
| Inactive navigators in `NavigatorPane` | Opacity 0 and disabled alone keep them out of VoiceOver. Do not add `accessibilityHidden`: it made the Replace checkbox report the whole navigator as its frame whenever Search was shown again |
| Measured filter capsule and explicit menu glass | Menus do not take the glass button style; insets and colours match Xcode; `b5e509ec`, `0a395d47`, `8981ee65` |
| `SearchField` wrapper | Search menus, recents, stepping and AppKit focus share one control; `b536af6b`, `f2e70845` |
| Separate status item views and hover state | Observation and hover invalidate their own views; `83192619` |
| `BarLabelStyle` in `StatusBar.swift` | Stock `titleAndIcon` with `labelIconToTitleSpacing(4)` draws Not Saved and PDF Out of Date dimmer in the busy status bar; the `status-busy` renders differ |
| `TreeRows` expansion bindings | `OutlineGroup` does not expose the needed expansion bindings and subtree action; `693e9026` |
| Version History's `DateFormatter` | Relative day names with time are kept together; `ae15ad53` |
| Projects' delayed progress and concentric card radius | Avoids flashes on short operations and keeps corners concentric; `6670ef67`, `fb9bf3de` |
| Settings' `Double` stepper binding | The formatted Stepper requires a floating-point value; `55446b77` |
| Kept outline and Finder-sorted tree | Word counts should not redraw the outline; Foundation supplies Finder ordering; `aa20b2e0`, `555928b2` |
| `answered` and the discard continuation | A sent conflict answer must not reappear; a discard belongs to its Close or Quit; `823f4319`, `84e89236`, `2544477f` |
| Caret and scroll heading state | The heading follows whichever moved last; present in `6171d02c`, whose message does not explain this choice |
| `initialLoadComplete`, `livePreviewUsed`, `previewVersion` | Holds initial UI writes, remembers live use, refreshes non-text previews; `4363b5d6`, `debb84a0`, `5f5ae1b7` |
| PDF covers, deadline, cap and colour space | Hides blank tiles without main-thread drawing or colour conversion; `597541f9`, `2b639d10`, `2aeaa68f` |
| `LiveFeed` loop and eight-page threshold | Coalesces updates; a cancelled read must leave its replacement alone; `038e92b5`, `a441adb8` |
| Native PDF find, `PDFText` lock and `lit` cache | Finder reads in the background; rebuilding thousands of selections costs up to 250 ms; `33a99844`, `894e44da` |
| `placeBeneathToolbar` | Find starts at visible text even when the top corner is in a margin; `9288da25` |
| PDF resize pinning, `lastPlace` and `pendingReveal` | Keeps the viewport stable and defers reveals until sized, including collapsed panes; `83192619`, `123f7bc7`, `2474a01f` |
| `wordOnly` and `hideLinkBorders` | Quiet double-clicks need a matched word; hyperref boxes should not show; `cbfbb071`, `df039828` |
| `markedBadBoxes` beside the view's marks | Build sections repeat; asking for areas again costs a core call; `b75203a0` |
| Log's native text view inside the SwiftUI build panel | Keeps selection, copy, find and tail following; `3cd21d5a` |
| Status bar's secondary resting ink | Hover and press promote it to primary; `83192619` |
| Filter placeholder, symbol and off-toggle inks | Measured active/inactive glass treatment; `7d049148` |
| Standard sidebar rows and Outline's extra 6 pt | Preserve native row sizing and align iconless headings; `a083766b`, `b5e509ec` |
| Native two-line Settings and Inspector labels | Replaced forwarding initialisers with SwiftUI's own labels; `fc7d5d1f` |
| Live rename remapping beside saved UI remapping | Keeps folder/fold changes made while the request waits; `e47188c9` |
| Source restoration after a failed editor call | Recovers the core's copy from the shown text; `2b041a6e` |
| SessionClient's owned tasks and late-reply checks | Closing cancels work and refuses late results; `0b23c1e9` |
| Replace All's displayed query and options | Must wait for the field and displayed search to agree before changing files. See `96d27a1e` |
| Announcement-only failures while an alert is up | Deliberate per-window presentation policy; `762f5d20`, `a9ebd24b` |
| Completion's longest-detail measurement | Details truncate before commands and remain whole in help and VoiceOver; `a0d7ad89` |
| Zoom's font-sized measurement and padding calculation | Keeps native sizing without label-driven movement; `5e97d6aa`, `a8899b51` |
| File-drop URL validation before dropping | Filters files and chooses copy or move before accepting them; `6238052d` |

## Checking a change

`apps/macos/TeXLocalTests` uses Swift Testing: editor integration, undo, mirroring, composition, folds, scrolling and
issue geometry; model effects through recording `ProjectViews`; FFI and sessions; commands, focus, preferences,
contrast, PDF loading, resizing, live updates, find and sync.

Run `zsh tools/xctest.sh "$PWD" /tmp/texlocal-tests-<fresh-name>`: locked runs, Debug without signing, fresh test
data/state and a printed log path. The scheme isolates data/state under derived data; use a fresh folder per run.

The six pixel suites are `ChromePixelTests`, `BarsPixelTests`, `FieldPixelTests`, `ListsPixelTests`, `SheetsPixelTests`
and `EditorPDFPixelTests`. Set `TEST_RUNNER_TEXLOCAL_PIXELS=/tmp/texlocal-pixels` before `zsh tools/xctest.sh …`; Xcode
strips the prefix and they gate on `TEXLOCAL_PIXELS`. They write native or 2× and 4× PNGs for comparison. Headless
captures omit glass and some native layers, symbols, list rows and scroll edges; check focused windows too. The log
bar's Filter placeholder draws half a point higher in some runs, so the `logs-bar` and `panel-log` renders differing
alone is not a change. `PDFPerformanceTests.swift` is separately gated by `TEST_RUNNER_TEXLOCAL_PERFORMANCE`, with a
long PDF fixture. `tools/typecheck.sh` checks app and test sources; `tools/check.sh` includes it with the Rust checks.
