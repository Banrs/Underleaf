import Accessibility
import Foundation
import Observation

/// A sheet any window can show. A project's own are its `Prompt`s.
enum WindowSheet: Identifiable {
    case newProject(NewProjectDraft), clone, pandoc(PandocOffer)

    var id: Int {
        switch self {
        case .newProject: 0
        case .clone: 1
        case .pandoc: 2
        }
    }
}

/// Offers to download Pandoc for what the person asked for, which then goes on.
struct PandocOffer {
    let resume: () async -> Void
}

@Observable
final class WindowModel {
    let app: AppModel
    var project: ProjectModel?
    var alert: AppAlert?
    var sheet: WindowSheet?
    var prompt: Prompt?
    var newEntry: NewEntry?
    var choosing = false
    var choice = FileChoice.project
    var exporting: ExportFile?
    /// What the export under way couldn't carry over, told once it is saved.
    @ObservationIgnored var leftOut: [String] = []
    /// What waited for Pandoc, once it is installed and its sheet is gone.
    @ObservationIgnored var afterPandoc: (() async -> Void)?
    var chosenItem: ItemActions?
    var isMain = false { didSet { if isMain { app.cameForward(self) } } }
    var isKey = false
    @ObservationIgnored weak var controller: (any AppWindow)?

    var layout: WorkspaceLayout { didSet { keepLayout() } }
    var showSource: Bool { layout != .pdf }
    var showPDF: Bool { layout != .source }
    @ObservationIgnored private let layoutKey: String?

    init(app: AppModel, project id: String? = nil) {
        self.app = app
        let defaults = app.defaults
        layoutKey = id.map { "Layout \($0)" }
        layout = !defaults.bool(forKey: DefaultsKey.showPDF) ? .source : defaults.bool(forKey: DefaultsKey.showSource) ? .split : .pdf
        // Set again rather than at first, which saves it as the last layout used.
        if let kept = layoutKey.flatMap({ defaults.string(forKey: $0) }).flatMap(WorkspaceLayout.init) { layout = kept }
        app.opened(self)
    }

    private func keepLayout() {
        app.defaults.set(showSource, forKey: DefaultsKey.showSource)
        app.defaults.set(showPDF, forKey: DefaultsKey.showPDF)
        if let layoutKey { app.defaults.set(layout.rawValue, forKey: layoutKey) }
    }

    var shownProject: ProjectModel? { project?.closed == false ? project : nil }

    func newProject(_ template: ProjectTemplate = .article) {
        guard app.libraryProblem == nil else { return }
        Task {
            let free = try? await app.core.call(FreeProjectName())
            sheet = .newProject(NewProjectDraft(template: template, name: free ?? "Untitled"))
        }
    }

    func create(name: String, template: ProjectTemplate) async throws {
        let info = try await app.core.call(CreateProject(name: name, template: template, engine: app.newProjectEngine))
        Task { await open(info.id) }
    }

    /// Hiding the only pane shown shows the other.
    func toggleSource() { layout = showSource ? .pdf : .split }
    func togglePDF() { layout = showPDF ? .source : .split }
    func revealSource() { layout = showPDF ? .split : .source }
    func revealPDF() { layout = showSource ? .split : .pdf }

    func requestPDF(_ action: PDFAction) {
        revealPDF()
        controller?.performPDF(action)
    }

    var undoManager: UndoManager? { controller?.undoManager }

    func open(_ urls: [URL]) async {
        for url in urls { await open(url, alone: urls.count == 1) }
    }

    func open(_ url: URL, alone: Bool = true) async {
        if AppModel.converts(url) { return await withPandoc { [weak self] in await self?.importDocument(url, alone: alone) } }
        guard let opening = await bringIn(url, { try await app.openPath(url) }), alone else { return }
        let id = opening.project.id
        await open(id)
        if let file = opening.file, let project = app.window(showing: id)?.project { await project.open(file) }
    }

    func forget(_ project: ProjectInfo) async {
        await alerting("Couldn’t Remove “\(project.name)” from the List") { try await app.forget(project) }
    }

    func rename(_ project: ProjectInfo, to name: String) async {
        guard let renamed = await renameProject(project, to: name) else { return }
        undoManager?.registerAsyncUndo(withTarget: self, actionName: String(localized: "Rename"), undo: {
            await self.renameProject(renamed, to: project.name) != nil
        }, redo: {
            await self.renameProject(project, to: renamed.name) != nil
        })
    }

    private func renameProject(_ project: ProjectInfo, to name: String) async -> ProjectInfo? {
        await alerting("Couldn’t Rename “\(project.name)”") { try await app.rename(project.id, to: name) }
    }

    func duplicate(_ project: ProjectInfo) async -> String? {
        let copy = await alerting("Couldn’t Duplicate “\(project.name)”") {
            try await app.core.call(DuplicateProject(id: project.id, name: String(localized: "\(project.name) copy")))
        }
        return copy?.id
    }

    func delete(_ project: ProjectInfo) async {
        let item = UndoableTrash(undoManager: undoManager, trash: { [weak self] in
            guard let self, let trashed = await alerting("Couldn’t Move “\(project.name)” to the Trash", {
                try await app.core.call(TrashProject(id: project.id))
            }) else { return nil }
            app.recentProjects.removeAll { $0 == project.id }
            return trashed
        }, putBack: { [weak self] trashed in
            guard let self else { return false }
            return await alerting("Couldn’t Put “\(project.name)” Back") {
                try await app.core.call(PutBackProject(id: project.id, trashed: trashed))
            } != nil
        })
        await item.moveToTrash()
    }

    @discardableResult
    func alerting<T>(_ title: @autoclosure () -> String, _ work: () async throws -> T) async -> T? {
        do {
            return try await work()
        } catch {
            report(title(), error)
            return nil
        }
    }

    func report(_ title: String, _ message: String) {
        guard alert == nil else { return AccessibilityNotification.Announcement(title).post() }
        alert = AppAlert(title, message)
    }

    func report(_ title: String, _ error: any Error) {
        if !(error is CancellationError) { report(title, error.localizedDescription) }
    }

    func answerAgent(_ id: UInt64, _ answer: AgentAnswer) {
        Task {
            await alerting("Couldn’t Change Agent Access") { try await app.core.call(AnswerAgent(id: id, answer: answer)) }
        }
    }

    @ObservationIgnored private var loading: Task<Bool, Never>?
    @ObservationIgnored private var ending: Task<Bool, Never>?
    var importing: [URL] = []

    func open(_ id: String) async {
        let window = app.window(showing: id) ?? app.openWindow(id)
        guard await window.load() else { return }
        window.controller?.show()
        app.home?.controller?.close()
    }

    func load(name: String? = nil) async -> Bool {
        guard let project else { return false }
        let loading = self.loading ?? Task { [self] in
            app.visited(project.id)
            do {
                try await project.load()
                return true
            } catch {
                controller?.close()
                app.front.report("Couldn’t Open “\(name ?? project.name)”", error)
                return false
            }
        }
        self.loading = loading
        return await loading.value && project.isOpen
    }

    func reopen() async {
        guard let project else { return }
        guard let target = try? await app.core.call(FindRestorationProject(id: project.id)) else {
            await close()
            return
        }
        let moved = target.missing ? await app.follow(project.id, deferRelist: true) : nil
        _ = await load(name: moved?.name ?? target.name)
    }

    @discardableResult
    func close() async -> Bool {
        guard await end() else { return false }
        controller?.close()
        return true
    }

    /// Joins a leave already under way, so a second Close waits for the first's questions instead of cancelling them.
    func end(discarding: Bool = false) async -> Bool {
        if let ending { return await ending.value }
        let task = Task { [self] in
            defer { ending = nil }
            return await leave(discarding: discarding)
        }
        ending = task
        return await task.value
    }

    func windowClosed() { app.closed(self) }

    /// Discarding when Quit has already been told to close without what can't be saved, and otherwise asking here.
    private func leave(discarding: Bool) async -> Bool {
        guard let project else { return true }
        var discarding = discarding
        if project.isOpen {
            if !discarding {
                guard let answer = await project.saveBeforeLeaving() else { return false }
                discarding = answer
            }
            project.savePlace()
        }
        return await project.close(discarding: discarding)
    }
}
