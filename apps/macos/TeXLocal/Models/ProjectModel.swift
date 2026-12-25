import Foundation
import Observation
import os

protocol ProjectViews: AnyObject {
    var hasPDF: Bool { get }
    var zoom: Zoom { get }
    var pdfPlace: PdfPlace? { get }
    var shownPDF: AnyObject? { get }
    var pdfLoading: Task<Void, Never>? { get }
    func heard(_ event: Event)
    func opened(_ ui: UiState)
    func reveal(_ path: String, line: Int?, column: Int?, length: Int?, atTop: Bool, focus: Bool)
    func apply(_ edits: DocumentEdits, named name: String) -> Bool
    func replace(_ hit: SearchHit, with text: String) -> Bool
    func trashed(_ path: String)
    func beep()
    func requestAttention()
    func perform(_ command: EditorCommand)
    func perform(_ command: MenuCommand)
    func validates(_ command: MenuCommand) -> Bool
    var inspectorShown: Bool { get }
}

@Observable
final class ProjectModel {
    let id: String
    let store = SessionStore()
    let session: SessionClient
    private let listedName: String
    var name: String { store.project?.name ?? listedName }
    var settings: ProjectSettings? { store.project?.settings }
    var mainFile: String? {
        get { settings?.mainFile }
        set { if let newValue { setSettings(SettingsPatch(mainFile: newValue)) } }
    }
    var engine: Engine? {
        get { settings?.engine }
        set { if let newValue { setSettings(SettingsPatch(engine: newValue)) } }
    }
    var shellEscape: Bool {
        get { settings?.shellEscape ?? false }
        set { setSettings(SettingsPatch(shellEscape: newValue)) }
    }
    var stopOnFirstError: Bool {
        get { settings?.stopOnFirstError ?? false }
        set { setSettings(SettingsPatch(stopOnFirstError: newValue)) }
    }
    /// None when there is no limit, which the core keeps as 0.
    var wordLimit: Int? {
        get { settings?.wordLimit }
        set { setSettings(SettingsPatch(wordLimit: Self.limit(newValue))) }
    }
    var pageLimit: Int? {
        get { settings?.pageLimit }
        set { setSettings(SettingsPatch(pageLimit: Self.limit(newValue))) }
    }
    /// What the core takes: 0 for no limit.
    private static func limit(_ typed: Int?) -> Int { Int(UInt32(clamping: typed ?? 0)) }
    private(set) var files: [TreeNode] = []
    private(set) var initialLoadComplete = false
    var openPath: String? { store.openFile?.path }
    var openKind: FileKind? { store.openFile?.kind }
    private var analysis: Analysis? { isLaTeX ? store.outline : nil }
    private(set) var outline: [Heading] = []
    private(set) var outlineTree: [OutlineNode] = []
    private(set) var headingStyles = HeadingStyle.standard
    var words: Int? { analysis?.words }
    var wordsOver: Int { analysis?.wordLimit?.over ?? 0 }
    var pages: Int? { store.build?.pages }
    var pagesOver: Int { store.build?.pageLimit?.over ?? 0 }
    var loadsBooktabs: Bool { store.outline?.packages.contains("booktabs") == true }
    private(set) var cursorLine = 1
    private(set) var cursorColumn = 0
    private(set) var shownColumn = 1
    @ObservationIgnored private var topLine = 1
    @ObservationIgnored private(set) var topHeading: Int?
    private(set) var currentHeading: Int?
    @ObservationIgnored private var currentLine = 1
    @ObservationIgnored private var caretMoved = false
    var trail = Trail()

    var root: URL? { store.project.map { URL(filePath: $0.root, directoryHint: .isDirectory) } }

    var compiling: Bool { store.build?.compiling == true }
    var outdated: Bool { store.build?.outdated == true }
    var result: CompileResult? { store.build?.result }
    var buildLog: String { store.buildLog ?? "" }
    var issues: [LogItem] { store.build?.issues ?? [] }
    var listed: [LogItem] { store.build?.listed ?? [] }
    var fixing: Fix?
    var chosenIssue: Int?
    var hasPDF: Bool { views?.hasPDF == true }
    var livePDF: Bool { store.shownPdf?.live == true }
    var buildPDF: URL? { store.shownPdf?.path.map { URL(filePath: $0) } }
    let panel = BuildPanelModel()
    let navigator: NavigatorModel
    private(set) var livePreviewUsed = false

    var openURL: URL? { openPath.flatMap(url) }
    /// What the session asks about, less the answers sent and not yet heard back, so an answered alert isn't shown again.
    var conflicts: [DocumentState] { store.documents.filter { $0.asking && !answered.contains($0.path) } }
    private var answered: Set<String> = []
    private(set) var askingToDiscard: [String]?
    @ObservationIgnored private var discardAnswer: CheckedContinuation<Bool, Never>?
    private(set) var previewVersion = 0

    var importClash: ImportClash?

    var expandedFolders: Set<String> = [] {
        didSet { if expandedFolders != oldValue { saveUIState(UiPatch(expandedFolders: expandedFolders.sorted())) } }
    }
    var foldedHeadings: Set<String> = [] {
        didSet { if foldedHeadings != oldValue { saveUIState(UiPatch(foldedHeadings: foldedHeadings.sorted())) } }
    }

    let search = ProjectSearch()

    var sourceHasKeyboard = false
    @ObservationIgnored weak var window: WindowModel?
    @ObservationIgnored weak var views: (any ProjectViews)?
    @ObservationIgnored var syncTask: Task<Void, Never>?
    private var closing = false
    var isOpen: Bool { !closed && !closing }
    @ObservationIgnored private var liveLogWatch: Task<Void, Never>?
    @ObservationIgnored var trashed: [UndoableTrash] = []
    @ObservationIgnored var exportFolder: URL?
    var closed: Bool { session.closed }

    init(id: String, window: WindowModel) {
        self.id = id
        session = SessionClient(core: window.app.core)
        listedName = window.app.projects.first { $0.id == id }?.name ?? id
        navigator = NavigatorModel(project: id, defaults: window.app.defaults)
        self.window = window
        liveLogWatch = track({ [panel] in panel.showsLiveLog }, initial: false) { [weak self] shown in
            self?.session.send(LiveLog(shown: shown))
        }
        session.heard = { [weak self] in self?.handle($0) }
    }

    isolated deinit { liveLogWatch?.cancel() }

    var isLaTeX: Bool { openKind == .tex }

    func showNavigator(_ shown: Navigator) {
        navigator.shown = shown
        window?.controller?.revealSidebar()
    }
    var sourceToolsEnabled: Bool { isOpen && isLaTeX && window?.showSource == true }

    var headingCommand: String { outline.first { $0.line == cursorLine && isOpenFile($0.file) }?.command ?? "" }

    func isOpenFile(_ path: String) -> Bool { openPath.map { path.caseInsensitiveCompare($0) == .orderedSame } ?? false }
    var editsText: Bool { store.openFile?.text == true }

    var saveFailure: String? {
        for document in store.documents {
            let name = document.path.fileName
            switch (document.error, document.conflict) {
            case (let error?, _): return error.text
            case (nil, .changed): return String(localized: "Another app changed “\(name)”.")
            case (nil, .gone): return String(localized: "Another app moved or deleted “\(name)”.")
            case (nil, nil): continue
            }
        }
        return nil
    }

    func notSavedTitle(_ path: String? = nil) -> String { String(localized: "“\((path ?? openPath)?.fileName ?? name)” Wasn’t Saved") }

    var errorCount: Int { issues.count(where: \.isError) }
    var warningCount: Int { issues.count - errorCount }

    var showsLastSuccessfulBuild: Bool { hasPDF && result?.failed == true && result?.pdf == nil }

    @discardableResult
    func alerting<T>(_ title: @autoclosure () -> String, _ work: () async throws -> T) async -> T? {
        await window?.alerting(title(), work) ?? nil
    }

    let notices = ProjectNotices()

    func savePlace() { saveUIState(UiPatch(place: UiPlace(file: openPath, line: cursorLine, zoom: views?.zoom, pdfPlace: views?.pdfPlace))) }

    func load() async throws {
        let interval = signposts.beginInterval("project.open")
        defer { signposts.endInterval("project.open", interval) }
        let ui: UiState
        do {
            ui = try await session.call(OpenProject(id: id, autoCompile: window?.app.autoCompile ?? false))
        } catch {
            session.discard()
            throw error
        }
        (expandedFolders, foldedHeadings) = (Set(ui.expandedFolders), Set(ui.foldedHeadings))
        views?.opened(ui)
        if let openPath { views?.reveal(openPath, line: openPath == ui.file ? ui.line : nil, column: nil, length: nil, atTop: false, focus: true) }
        initialLoadComplete = true
    }

    func cursorMoved(to line: Int, column: Int, shownColumn: Int) {
        if shownColumn != self.shownColumn { self.shownColumn = shownColumn }
        guard line != cursorLine || column != cursorColumn else { return }
        (cursorLine, cursorColumn, currentLine) = (line, column, line)
        if !caretMoved {
            caretMoved = true
            Task { [weak self] in self?.caretMoved = false }
        }
        findHeadings()
    }

    func scrolled(to line: Int) {
        guard line != topLine else { return }
        topLine = line
        findHeadings()
    }

    func autoCompileChanged() { session.send(SetOptions(autoCompile: window?.app.autoCompile ?? false)) }

    private func saveUIState(_ patch: UiPatch) { if initialLoadComplete { session.send(SetUiState(patch: patch)) } }

    func handle(_ event: Event) {
        switch event {
        case .section(let section): apply(section)
        case .renamed(let move): renamed(move)
        case .reload, .livePage, .liveDocument, .liveFollow: break
        case .buildFinished(let finished): buildFinished(finished)
        case .filesChanged(let paths):
            if let openPath, !editsText, paths.contains(openPath) { previewVersion += 1 }
        case .liveAlert: panel.show(.texpresso)
        }
        views?.heard(event)
    }

    private func apply(_ section: SessionSection) {
        let (before, build, live, problem) = (store.documents, store.build, livePDF, store.project?.problem)
        store.apply(section)
        switch section {
        case .project(let now):
            if let error = now.problem, error != problem { window?.report(String(localized: "Couldn’t Read the Project’s Settings"), error.text) }
        case .lifecycle, .buildLog, .liveLog, .comments: break
        case .tree(let nodes): files = nodes.ordered
        case .openFile, .outline:
            if case .openFile(let file?) = section { navigator.opened(file.path) }
            // An analysis comes back after each edit. An observable property ignores a value equal to the one it holds, so the
            // views reading these update when the outline or the heading styles change, not with each word count.
            outline = analysis?.outline ?? []
            outlineTree = analysis?.tree ?? []
            headingStyles = store.outline?.headingStyles ?? HeadingStyle.standard
            findHeadings()
        case .documents(let documents):
            answered = answered.filter { path in documents.contains { $0.path == path && $0.asking } }
            for document in documents {
                guard let error = document.error, before.first(where: { $0.path == document.path })?.error == nil else { continue }
                window?.report(notSavedTitle(document.path), error.text)
            }
        case .build(let now): buildChanged(now, was: build)
        case .shownPdf(let shown):
            if shown.live, !live, window?.showPDF == false { window?.revealPDF() }
        case .live(let state):
            if state.phase != .stopped { livePreviewUsed = true }
        }
    }

    func open(_ path: String, line: Int? = nil, column: Int? = nil, length: Int? = nil, atTop: Bool = false, focus: Bool = true,
              jump: Bool = false) async {
        window?.revealSource()
        if jump, let from = caretPlace { trail.jumped(from: from) }
        guard let opened = await alerting("Couldn’t Open “\(path.fileName)”", { try await session.call(Open(path: path)) }) ?? nil,
              opened == openPath, editsText else { return }
        views?.reveal(opened, line: line, column: column, length: length, atTop: atTop, focus: focus)
    }

    @discardableResult
    func save(reporting: Bool = true) async -> Bool {
        do {
            return try await saved(reporting: reporting)
        } catch {
            if reporting { window?.report(notSavedTitle(), error) }
            return error is CancellationError
        }
    }

    /// A stopped core can't save, so then it's whether there's nothing to lose.
    private func saved(reporting: Bool) async throws -> Bool {
        do {
            return try await session.call(Save(reporting: reporting))
        } catch _ where store.lifecycle?.stopped != nil || !initialLoadComplete {
            return lostEdits.isEmpty
        }
    }

    /// The files whose edits closing would lose: all of them once the core has stopped, else those it couldn't write.
    private var lostEdits: [String] {
        store.lifecycle?.stopped?.unsaved ?? store.documents.filter { $0.error != nil }.map(\.path)
    }

    /// Saves, or when a file can't be saved asks whether to close without it: nil stays open, true closes without it.
    /// The answer goes to `close` from the Close or Quit that asked, so the next one asks again.
    func saveBeforeLeaving() async -> Bool? {
        do {
            if try await saved(reporting: true) { return false }
        } catch where lostEdits.isEmpty {
            window?.report(notSavedTitle(), error)
            return error is CancellationError ? false : nil
        } catch {}
        let lost = lostEdits
        guard !lost.isEmpty, conflicts.isEmpty, discardAnswer == nil else { return nil }
        window?.controller?.show()
        askingToDiscard = lost
        let discarding = await withCheckedContinuation { discardAnswer = $0 }
        return discarding ? true : nil
    }

    func answerDiscard(_ discard: Bool) {
        askingToDiscard = nil
        discardAnswer.take()?.resume(returning: discard)
    }

    private func findHeadings() {
        let atTop = heading(at: topLine)
        if atTop != topHeading {
            topHeading = atTop
            if !caretMoved { currentLine = topLine }
        }
        let current = currentLine == topLine ? atTop : heading(at: currentLine)
        if current != currentHeading { currentHeading = current }
    }

    private func heading(at line: Int) -> Int? {
        outline.lastIndex { $0.line <= line && isOpenFile($0.file) }
    }

    private var caretPlace: Place? { openPath.map { Place(path: $0, line: editsText ? cursorLine : 1) } }

    func canRetrace(back: Bool) -> Bool {
        guard let at = caretPlace else { return false }
        return (back ? trail.back : trail.forward).contains { $0 != at && exists($0) }
    }

    private func exists(_ place: Place) -> Bool { files.node(at: place.path) != nil }

    func retrace(back: Bool) async {
        guard let at = caretPlace, let to = trail.step(back: back, from: at, exists: exists) else { return }
        await open(to.path, line: to.line)
    }

    func answer(_ path: String, _ answer: Resolution) {
        answered.insert(path)
        let report = reporting(notSavedTitle(path))
        session.send(Resolve(path: path, answer: answer)) { [weak self] error in
            // The core still asks, so the question shows again.
            self?.answered.remove(path)
            report(error)
        }
    }

    /// The window joins a close already under way, so this runs once at a time.
    func close(discarding: Bool = false) async -> Bool {
        closing = true
        defer { closing = false }
        do {
            guard try await session.close(discarding: discarding) else { return false }
        } catch {
            window?.report(notSavedTitle(), error)
            return false
        }
        let undo = window?.undoManager
        undo?.removeAllActions(withTarget: self)
        for item in trashed { undo?.removeAllActions(withTarget: item) }
        trashed = []
        removeExport()
        notices.cancel()
        return true
    }

    private func setSettings(_ patch: SettingsPatch) {
        session.send(SetSettings(patch: patch), else: reporting("Couldn’t Change the Project’s Settings"))
    }

    private func reporting(_ title: String) -> (any Error) -> Void { { [weak self] in self?.window?.report(title, $0) } }

    func reveal(_ heading: Heading) {
        guard heading.file != openPath || cursorLine != heading.line || topLine != heading.line else { return }
        session.task { [self] in await open(heading.file, line: heading.line, atTop: true, focus: false, jump: true) }
    }
}
