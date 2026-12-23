import SwiftUI
import UniformTypeIdentifiers

enum MenuCommand {
    case projectNew, projectOpen, openQuickly, projectClose, projectExport, projectExportArxiv, projectExportWord, projectSubmit
    case projectSearch, projectReplace
    case fileNew, fileNewFolder, fileUpload, fileSave, fileSaveVersion, fileBrowseVersions, pdfSave, pdfOpen, filePrint
    case editBold, editItalic, editUnderline, editMath, editComment, editShiftRight, editShiftLeft, editMoveLineUp, editMoveLineDown
    case editDuplicateLine, editDeleteLine, editGotoLine, goBack, goForward, jumpToDefinition, findUsages, quickHelp, editRename
    case editFold, editUnfold, editFoldAll, editUnfoldAll, editPasteTable, editPasteLaTeX, symbolLibrary, insertCitation
    case insertFigure, insertTable, importReferences, tidyBibliography, gitCommit, gitPull, gitPush, gitClone
    case pdfFind, pdfGotoPage
    case viewToggleSource, viewTogglePDF, viewToggleInspector, viewToggleLogs, viewToggleWordCount
    case viewZoomIn, viewZoomOut, viewActualSize, viewFitWidth, viewFitPage
    case compileRun, compileStop, compileClean, syncForward, syncInverse, issueNext, issuePrevious

    var title: String { spec.title }
    var shortcut: KeyboardShortcut? { spec.shortcut }

    private var spec: (title: String, shortcut: KeyboardShortcut?) {
        switch self {
        case .projectNew: ("New Project…", KeyboardShortcut("n", modifiers: [.command, .shift]))
        case .projectOpen: ("Open…", KeyboardShortcut("o"))
        case .openQuickly: ("Open Quickly…", KeyboardShortcut("o", modifiers: [.command, .shift]))
        case .projectClose: ("Close Project", KeyboardShortcut("w", modifiers: [.command, .shift]))
        case .projectExport: ("ZIP…", nil)
        case .projectExportArxiv: ("arXiv ZIP…", nil)
        case .projectExportWord: ("Word…", nil)
        case .projectSubmit: ("Journal Submission…", nil)
        case .projectSearch: ("Find in Project…", KeyboardShortcut("f", modifiers: [.command, .shift]))
        case .projectReplace: ("Find and Replace in Project…", KeyboardShortcut("f", modifiers: [.command, .shift, .option]))
        case .fileNew: ("New File", KeyboardShortcut("n"))
        case .fileNewFolder: ("New Folder", KeyboardShortcut("n", modifiers: [.command, .shift, .option]))
        case .fileUpload: ("Add Files…", nil)
        case .fileSave: ("Save", KeyboardShortcut("s"))
        case .fileSaveVersion: ("Save Version…", nil)
        case .fileBrowseVersions: ("Browse Version History…", KeyboardShortcut("h", modifiers: [.command, .option, .control]))
        case .pdfSave: ("PDF…", nil)
        case .pdfOpen: ("Open PDF in Default App", KeyboardShortcut("o", modifiers: [.command, .option]))
        case .filePrint: ("Print…", KeyboardShortcut("p"))
        case .editPasteTable: ("Paste as Table", nil)
        case .editPasteLaTeX: ("Paste as LaTeX", nil)
        case .editBold: ("Bold", KeyboardShortcut("b"))
        case .editItalic: ("Italic", KeyboardShortcut("i"))
        case .editUnderline: ("Underline", KeyboardShortcut("u"))
        case .editMath: ("Inline Math", KeyboardShortcut("e", modifiers: [.command, .option]))
        case .editComment: ("Comment Selection", KeyboardShortcut("/"))
        case .editShiftRight: ("Shift Right", KeyboardShortcut("]"))
        case .editShiftLeft: ("Shift Left", KeyboardShortcut("["))
        case .editMoveLineUp: ("Move Line Up", KeyboardShortcut(.upArrow, modifiers: [.command, .control]))
        case .editMoveLineDown: ("Move Line Down", KeyboardShortcut(.downArrow, modifiers: [.command, .control]))
        case .editDuplicateLine: ("Duplicate Line", KeyboardShortcut("d"))
        case .editDeleteLine: ("Delete Line", KeyboardShortcut("k", modifiers: [.control, .shift]))
        case .editGotoLine: ("Go to Line…", KeyboardShortcut("l"))
        case .editFold: ("Fold", KeyboardShortcut(.leftArrow, modifiers: [.command, .option]))
        case .editUnfold: ("Unfold", KeyboardShortcut(.rightArrow, modifiers: [.command, .option]))
        case .editFoldAll: ("Fold All", KeyboardShortcut(.leftArrow, modifiers: [.command, .option, .shift]))
        case .editUnfoldAll: ("Unfold All", KeyboardShortcut(.rightArrow, modifiers: [.command, .option, .shift]))
        case .goBack: ("Go Back", KeyboardShortcut(.leftArrow, modifiers: [.command, .control]))
        case .goForward: ("Go Forward", KeyboardShortcut(.rightArrow, modifiers: [.command, .control]))
        case .jumpToDefinition: ("Jump to Definition", KeyboardShortcut("j", modifiers: [.command, .control]))
        case .findUsages: ("Find Usages", KeyboardShortcut("f", modifiers: [.command, .control, .shift]))
        case .quickHelp: ("Quick Help for Selected Item", KeyboardShortcut("?", modifiers: [.command, .control]))
        case .editRename: ("Rename…", nil)
        case .symbolLibrary: ("Symbol Library…", KeyboardShortcut("l", modifiers: [.command, .shift]))
        case .insertCitation: ("Add Citation…", nil)
        case .insertFigure: ("Figure from File…", nil)
        case .insertTable: ("Empty Table…", nil)
        case .importReferences: ("Import References…", nil)
        case .tidyBibliography: ("Tidy Bibliography…", nil)
        case .gitCommit: ("Commit…", KeyboardShortcut("c", modifiers: [.command, .option]))
        case .gitPull: ("Pull", nil)
        case .gitPush: ("Push", nil)
        case .gitClone: ("Clone…", nil)
        case .pdfFind: ("Find in PDF…", nil)
        case .pdfGotoPage: ("Go to Page…", KeyboardShortcut("g", modifiers: [.command, .option]))
        case .viewToggleSource: ("Source", KeyboardShortcut("s", modifiers: [.command, .option]))
        case .viewTogglePDF: ("PDF", KeyboardShortcut("p", modifiers: [.command, .option]))
        case .viewToggleInspector: ("Inspector", KeyboardShortcut("i", modifiers: [.command, .option]))
        case .viewToggleLogs: ("Logs", KeyboardShortcut("y", modifiers: [.command, .shift]))
        case .viewToggleWordCount: ("Word Count", nil)
        case .viewZoomIn: ("Zoom In", KeyboardShortcut("="))
        case .viewZoomOut: ("Zoom Out", KeyboardShortcut("-"))
        case .viewActualSize: ("Actual Size", KeyboardShortcut("0"))
        case .viewFitWidth: ("Fit Width", KeyboardShortcut("9"))
        case .viewFitPage: ("Fit Page", KeyboardShortcut("9", modifiers: [.command, .option]))
        case .compileRun: ("Compile", KeyboardShortcut(.return))
        case .compileStop: ("Stop", KeyboardShortcut("."))
        case .compileClean: ("Clean Build Folder", KeyboardShortcut("k", modifiers: [.command, .shift]))
        case .syncForward: ("Go to PDF Position", KeyboardShortcut("j", modifiers: [.command, .option]))
        case .syncInverse: ("Go to Source Position", nil)
        case .issueNext: ("Go to Next Issue", KeyboardShortcut("'"))
        case .issuePrevious: ("Go to Previous Issue", KeyboardShortcut("\""))
        }
    }

    var editsSelection: Bool {
        switch self {
        case .editBold, .editItalic, .editUnderline, .editMath, .editComment, .editShiftRight, .editShiftLeft, .editMoveLineUp,
             .editMoveLineDown, .editDuplicateLine, .editDeleteLine, .jumpToDefinition, .findUsages, .quickHelp, .editRename,
             .editFold, .editUnfold, .editFoldAll, .editUnfoldAll, .editPasteTable, .editPasteLaTeX, .insertCitation, .insertFigure, .insertTable: true
        default: false
        }
    }

    var style: (symbol: String, help: String)? {
        switch self {
        case .editBold: ("bold", String(localized: "Make text bold"))
        case .editItalic: ("italic", String(localized: "Make text italic"))
        case .editUnderline: ("underline", String(localized: "Underline text"))
        default: nil
        }
    }
}

enum Prompt: Identifiable, Hashable {
    case gotoLine, gotoPage, rename(SymbolName), saveVersion, versionHistory, addCitation(String? = nil), insertTable, tidyBibliography, submission, git

    var id: Self { self }
}

struct NewEntry: Equatable {
    var directory: Bool
    var folder: String?
}

struct ItemActions {
    let rename: (() -> Void)?
    let showInFinder: () -> Void
    let moveToTrash: (() -> Void)?
}

/// What a menu inserts at the caret. Commands with a menu item of their own reach the editor as `MenuCommand`s.
enum EditorCommand: Equatable {
    case displayMath
    case heading(String)
    case symbol(String)
    case block(id: String, title: String? = nil)
    case inline(template: String, title: String? = nil)
    case cite(String)
    case table(rows: Int, columns: Int, booktabs: Bool)
    case figure(URL)
}

enum PDFAction {
    case zoomIn, zoomOut, zoom(Zoom), goToPage(Int), find, inverseFromView
    case reveal(ForwardLoc, SyncSource?)
}

extension AppModel {
    func isEnabled(_ command: MenuCommand, on project: ProjectModel?) -> Bool {
        guard project?.isOpen != false else { return false }
        return switch command {
        case .projectNew, .projectOpen, .gitClone: libraryProblem == nil
        case .fileSave, .editComment, .editShiftRight, .editShiftLeft, .editMoveLineUp, .editMoveLineDown, .editDuplicateLine, .editDeleteLine,
             .editGotoLine, .jumpToDefinition, .findUsages, .quickHelp, .editFold, .editUnfold, .editFoldAll, .editUnfoldAll:
            project?.editsText == true
        case .goBack, .goForward: project?.canRetrace(back: command == .goBack) ?? false
        case .editBold, .editItalic, .editUnderline, .editMath, .insertCitation, .insertFigure, .insertTable: project?.isLaTeX == true
        case .editRename: project.map { $0.editsText && $0.views?.validates(command) == true } ?? false
        case .editPasteTable, .editPasteLaTeX: project.map { $0.isLaTeX && $0.views?.validates(command) == true } ?? false
        case .compileRun: tex?.available == true && project?.compiling == false
        case .compileStop: project?.compiling == true
        case .viewZoomIn, .viewZoomOut: project.map { $0.hasPDF && $0.views?.validates(command) == true } ?? false
        case .pdfSave, .pdfOpen, .filePrint: project?.buildPDF != nil
        case .pdfFind, .pdfGotoPage, .viewActualSize, .viewFitWidth, .viewFitPage, .syncInverse:
            project?.hasPDF == true
        case .syncForward: project?.canSyncForward() == true
        case .issueNext, .issuePrevious: project?.issuePlaces.isEmpty == false
        case .symbolLibrary: true
        default: project != nil
        }
    }

    func isEnabledInMenuBar(_ command: MenuCommand, on project: ProjectModel?) -> Bool {
        isEnabled(command, on: project) && (!command.editsSelection || project?.sourceHasKeyboard == true)
    }

    func shortcut(_ command: MenuCommand, on project: ProjectModel?) -> KeyboardShortcut? {
        switch (command, project) {
        case (.projectNew, nil): MenuCommand.fileNew.shortcut
        case (.fileNew, nil): nil
        default: command.shortcut
        }
    }

    var canPreviewLive: Bool { tex?.texpresso != nil }
}

extension WindowModel {
    func title(_ command: MenuCommand, on project: ProjectModel?) -> String {
        if command == .pdfOpen, let name = app.pdfAppName { return "Open PDF in \(name)" }
        let shown: Bool? = switch command {
        case .viewToggleSource: showSource
        case .viewTogglePDF: showPDF
        case .viewToggleInspector: project?.views?.inspectorShown ?? false
        case .viewToggleLogs: project?.panel.shown == true
        case .viewToggleWordCount: app.showWordCount
        default: nil
        }
        return shown.map { "\($0 ? "Hide" : "Show") \(command.title)" } ?? command.title
    }

    func perform(_ command: MenuCommand, on project: ProjectModel?) {
        guard app.isEnabled(command, on: project) else { return }
        switch command {
        case .projectNew: newProject()
        case .projectOpen: choose(.project)
        case .projectClose: Task { if await close() { app.showHome() } }
        case .projectExport, .projectExportArxiv:
            let arxiv = command == .projectExportArxiv
            if let project {
                exporting = ExportFile(name: arxiv ? "\(project.name) arXiv.zip" : "\(project.name).zip", type: .zip) {
                    try await project.export("zip") { ExportZip(dest: $0, forArxiv: arxiv) }.url
                }
            }
        case .projectExportWord: if let project { Task { await exportWord(project) } }
        case .projectSubmit: prompt = .submission
        case .projectSearch, .projectReplace:
            project?.search.replacing = command == .projectReplace
            controller?.focusSearch()
        case .fileNew, .fileNewFolder:
            project?.showNavigator(.files)
            newEntry = NewEntry(directory: command == .fileNewFolder)
        case .fileUpload: choose(.files)
        case .fileSave: Task { await project?.save() }
        case .fileSaveVersion: prompt = .saveVersion
        case .pdfSave: if let project, let url = project.buildPDF { exporting = ExportFile(name: "\(project.name).pdf", type: .pdf) { url } }
        case .fileBrowseVersions: prompt = .versionHistory
        case .editGotoLine: prompt = .gotoLine
        case .goBack, .goForward: Task { await project?.retrace(back: command == .goBack) }
        case .pdfFind: requestPDF(.find)
        case .pdfGotoPage: prompt = .gotoPage
        case .viewZoomIn: requestPDF(.zoomIn)
        case .viewZoomOut: requestPDF(.zoomOut)
        case .viewActualSize: requestPDF(.zoom(.scale(1)))
        case .viewFitWidth: requestPDF(.zoom(.fitWidth))
        case .viewFitPage: requestPDF(.zoom(.fitPage))
        case .viewToggleSource: toggleSource()
        case .viewTogglePDF: togglePDF()
        case .viewToggleLogs: project?.panel.shown.toggle()
        case .viewToggleWordCount: app.showWordCount.toggle()
        case .compileRun: Task { await project?.compile() }
        case .compileStop: project?.stopCompile()
        case .compileClean: Task { await project?.cleanBuildFolder() }
        case .syncForward: Task { await project?.forwardSync() }
        case .syncInverse: requestPDF(.inverseFromView)
        case .issueNext: project?.goToIssue(next: true)
        case .issuePrevious: project?.goToIssue(next: false)
        case .symbolLibrary: SymbolLibrary.toggle(app: app)
        case .insertCitation: prompt = .addCitation()
        case .insertFigure: choose(.figure)
        case .insertTable: prompt = .insertTable
        case .importReferences: choose(.references)
        case .tidyBibliography: prompt = .tidyBibliography
        case .gitCommit: prompt = .git
        case .gitPull: Task { await project?.pull() }
        case .gitPush: Task { await project?.push() }
        case .gitClone: sheet = .clone
        case .editBold, .editItalic, .editUnderline, .editMath, .editComment, .editMoveLineUp, .editMoveLineDown, .editDuplicateLine,
             .editDeleteLine, .editFold, .editUnfold, .editFoldAll, .editUnfoldAll,
             .openQuickly, .filePrint, .pdfOpen, .editShiftRight, .editShiftLeft, .jumpToDefinition, .findUsages, .quickHelp,
             .editRename, .editPasteTable, .editPasteLaTeX, .viewToggleInspector:
            project?.views?.perform(command)
        }
    }
}
