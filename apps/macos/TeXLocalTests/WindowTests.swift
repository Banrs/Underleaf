import AppKit
import SwiftUI
import Testing
@testable import TeXLocal

@Suite(.serialized)
struct WindowTests {
    private let defaults = TestDefaults()

    @Test func preferencesAreKeptInTheInjectedStore() {
        let app = defaults.app()
        (app.fontName, app.fontSize, app.lineNumbers, app.autoPair, app.autoComplete) = ("Menlo", 15, false, false, false)
        (app.spellCheck, app.syncAfterCompile, app.newProjectEngine, app.paper, app.settingsPane) = (false, true, .xelatex, .dark, .pdf)
        let again = defaults.app()
        #expect((again.fontName, again.fontSize, again.lineNumbers, again.autoPair, again.autoComplete) == ("Menlo", 15, false, false, false))
        #expect((again.spellCheck, again.syncAfterCompile, again.newProjectEngine, again.paper, again.settingsPane) == (false, true, .xelatex, .dark, .pdf))
    }

    @Test(arguments: [(false, true), (true, false)])
    func thePDFsPaperAndTheEditorsSpellCheckFollowTheStore(dark: Bool, spellCheck: Bool) async throws {
        let window = defaults.window(), app = window.app
        (app.paper, app.spellCheck) = (dark ? .dark : .white, spellCheck)
        let views = WorkspaceViews(project: ProjectModel(id: "P", window: window))
        let text = views.editor.textView
        #expect(text.isContinuousSpellCheckingEnabled == spellCheck)
        try await waitUntil { views.pdf.view.darkPaper == dark }
        app.paper = dark ? .white : .dark
        try await waitUntil { views.pdf.view.darkPaper == !dark }
        text.toggleContinuousSpellChecking(nil)
        #expect(app.spellCheck == !spellCheck)
    }

    @Test func anErrorShowsOnItsWindowAndOneThatComesWhileItIsUpIsOnlyAnnounced() async throws {
        let controller = HomeWindowController(app: defaults.app())
        let (model, window) = (controller.model, try #require(controller.window))
        window.orderFront(nil)
        defer { window.close() }
        model.report("Couldn’t Open “a.tex”", "It’s gone.")
        model.report("Couldn’t Open “b.tex”", CocoaError(.fileNoSuchFile))
        #expect(model.alert?.title == "Couldn’t Open “a.tex”" && model.alert?.message == "It’s gone.")
        try await waitUntil { window.attachedSheet != nil }
        model.alert = nil
        try await waitUntil { window.attachedSheet == nil }
        model.report("Couldn’t Open “b.tex”", CocoaError(.fileNoSuchFile))
        #expect(model.alert?.title == "Couldn’t Open “b.tex”")
        model.alert = nil
    }

    @Test func sheetsArePresentedFromTheProjectsWindowAndAProjectWindow() async throws {
        let info = try await newProject()
        let app = windowedApp()
        let home = app.showHome()
        let homeWindow = try #require(window(of: home))
        home.newProjectDraft = NewProjectDraft(template: .article, name: "Draft")
        try await waitUntil { homeWindow.attachedSheet != nil }
        home.newProjectDraft = nil
        try await waitUntil { homeWindow.attachedSheet == nil }

        await home.open(info.id)
        let model = try #require(app.window(showing: info.id)), window = try #require(window(of: model))
        model.prompt = .gotoLine
        try await waitUntil { window.attachedSheet != nil }
        model.prompt = nil
        try await waitUntil { window.attachedSheet == nil }
        await close(app)
    }

    @Test func findFocusesTheSearchInTheProjectsWindowAndInAProject() async throws {
        let info = try await newProject()
        let app = windowedApp()
        let home = app.showHome()
        let homeWindow = try #require(window(of: home))
        try await waitUntil { homeWindow.toolbar?.items.contains { $0 is NSSearchToolbarItem } == true }
        home.controller?.focusSearch()
        try await waitUntil { homeWindow.firstResponder is NSTextView }

        await home.open(info.id)
        let model = try #require(app.window(showing: info.id)), window = try #require(window(of: model))
        let sidebar = try #require((model.controller as? MainWindowController)?.workspace?.splitViewItems.first)
        sidebar.isCollapsed = true
        model.perform(.projectSearch, on: model.project)
        try await waitUntil {
            ((window.firstResponder as? NSText)?.delegate as? NSSearchField)?.placeholderString == "Search Project" && !sidebar.isCollapsed
        }
        await close(app)
    }

    @Test func eachProjectOpensInAWindowOfItsOwnThatNeverTabsAndOpeningItAgainBringsItForward() async throws {
        let (first, second) = (try await newProject(), try await newProject())
        let app = windowedApp()
        let home = app.showHome()
        let homeWindow = try #require(window(of: home))
        #expect(homeWindow.isVisible && homeWindow.tabbingMode == .disallowed && homeWindow.isExcludedFromWindowsMenu && !homeWindow.isRestorable)
        await home.open(first.id)
        #expect(!homeWindow.isVisible && app.home == nil)
        let one = try #require(app.window(showing: first.id))
        let screen = try #require(window(of: one)?.screen?.visibleFrame)
        window(of: one)?.setFrame(NSRect(x: screen.minX, y: screen.maxY - 600, width: 800, height: 600), display: false)
        await one.open(second.id)
        let two = try #require(app.window(showing: second.id))
        let windows = try [one, two].map { try #require(window(of: $0)) }
        #expect(app.windows.count == 2 && windows.allSatisfy { $0.isVisible && $0.tabbingMode == .disallowed && $0.tabbedWindows == nil })
        #expect(windows.map(\.title) == [first.name, second.name] && windows.allSatisfy { $0.subtitle == "main.tex" })
        #expect(windows[1].frame.minX > windows[0].frame.minX && windows[1].frame.maxY < windows[0].frame.maxY)
        // Front to back across every Space: `orderedIndex` puts windows off the active Space last, ordered by window number,
        // as while a full-screen app holds it.
        let numbers = windows.map(\.windowNumber)
        func order() -> [Int] { NSWindow.windowNumbers(options: .allSpaces)?.map(\.intValue).filter(numbers.contains) ?? [] }
        #expect(order() == numbers.reversed())
        await two.open(first.id)
        #expect(app.windows.count == 2 && order() == numbers)

        let items = NSApp.mainMenu?.items.flatMap { $0.submenu.map(Self.items) ?? [] } ?? []
        let tabs = [#selector(NSWindow.mergeAllWindows(_:)), #selector(NSWindow.moveTabToNewWindow(_:)), #selector(NSWindow.toggleTabBar(_:)),
                    #selector(NSWindow.toggleTabOverview(_:)), #selector(NSWindow.selectNextTab(_:)), #selector(NSWindow.selectPreviousTab(_:)),
                    #selector(NSResponder.newWindowForTab(_:))]
        #expect(!NSWindow.allowsAutomaticWindowTabbing && !items.contains { $0.action.map(tabs.contains) == true || $0.title == "New Tab" })
        let projects = try #require(items.first { $0.title == "Projects" })
        #expect(projects.keyEquivalent == "1" && projects.keyEquivalentModifierMask == [.command, .shift])
        await close(app)
    }

    @Test func aProjectsWindowReopensWithTheFrameItWasLeftWith() async throws {
        let project = try await newProject()
        defer { UserDefaults.standard.removeObject(forKey: "NSWindow Frame Project \(project.id)") }
        let app = windowedApp()
        await app.showHome().open(project.id)
        let screen = try #require(window(of: app.window(showing: project.id))?.screen?.visibleFrame)
        let left = NSRect(x: screen.minX + 40, y: screen.minY + 40, width: 800, height: 560)
        window(of: app.window(showing: project.id))?.setFrame(left, display: false)
        await close(app)
        await app.showHome().open(project.id)
        #expect(window(of: app.window(showing: project.id))?.frame == left)
        await close(app)
    }

    @Test func theProjectsWindowIsSingleAndShowsWhenTheLastProjectWindowClosesOrAProjectCloses() async throws {
        let (first, second) = (try await newProject(), try await newProject())
        let app = windowedApp()
        let home = app.showHome()
        #expect(app.showHome() === home && app.windows.count == 1)
        await home.open(first.id)
        await app.front.open(second.id)
        let (one, two) = (try #require(app.window(showing: first.id)), try #require(app.window(showing: second.id)))
        #expect(app.home == nil)
        two.perform(.projectClose, on: two.project)
        try await waitUntil { app.home != nil }
        #expect(two.project?.closed == true && app.windows.count == 2 && window(of: app.home)?.isVisible == true)
        app.home?.controller?.close()
        #expect(app.home == nil)
        #expect(await one.close())
        let again = try #require(app.home)
        #expect(app.windows.count == 1 && window(of: again)?.isVisible == true)

        await again.open("No Such Project")
        #expect(app.windows.count == 1 && app.home === again && again.alert?.title == "Couldn’t Open “No Such Project”")
        await close(app)
    }

    @Test func closingAWindowSavesAndClosesItsProjectAndARestoredOneOpensItAgain() async throws {
        let info = try await newProject()
        let app = windowedApp()
        await app.showHome().open(info.id)
        let controller = try #require(app.window(showing: info.id)?.controller as? MainWindowController)
        let (window, project) = (try #require(controller.window), try #require(controller.model.project))
        let document = try #require(SourceDocument(session: project.session, path: "main.tex"))
        _ = document.edit(NSRange(location: 0, length: 0), with: "% kept\n", changing: nil, mirroring: false)
        let state = NSKeyedArchiver(requiringSecureCoding: true)
        controller.window(window, willEncodeRestorableState: state)
        window.performClose(nil)
        try await waitUntil { !window.isVisible }
        #expect(project.closed && app.windows.count == 1 && app.home != nil)
        #expect(try String(contentsOfFile: info.path + "/main.tex", encoding: .utf8).hasPrefix("% kept\n"))
        await close(app)

        func restore(_ data: Data) throws -> MainWindowController? {
            var restored: NSWindow?
            MainWindowController.restoreWindow(withIdentifier: MainWindowController.identifier,
                                               state: try NSKeyedUnarchiver(forReadingFrom: data)) { window, _ in restored = window }
            return restored?.windowController as? MainWindowController
        }
        #expect(try restore(NSKeyedArchiver(requiringSecureCoding: true).encodedData) == nil)
        let again = try #require(try restore(state.encodedData))
        await again.model.reopen()
        #expect(again.model.project?.id == info.id && again.model.project?.isOpen == true)
        try await waitUntil { again.workspace != nil }
        #expect(await again.model.close())

        let missing = NSKeyedArchiver(requiringSecureCoding: true)
        missing.encode("No Such Project" as NSString, forKey: "project")
        let gone = try #require(try restore(missing.encodedData)).model
        #expect(await gone.project?.saveBeforeLeaving() == false)
        await gone.reopen()
        #expect(gone.project?.closed == true && !gone.app.windows.contains { $0 === gone } && gone.alert == nil)
    }

    @Test func restoredWindowsCanEditBeforeTheLibraryIsReloadedIncludingAMovedFolder() async throws {
        let app = windowedApp()
        let first = try await newProject()
        let parent = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let folder = parent.appending(path: "Original")
        let moved = parent.appending(path: "Moved")
        let unavailable = parent.appending(path: "Unavailable")
        defer { try? FileManager.default.removeItem(at: parent) }
        for url in [folder, unavailable] {
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            try "Restored source".write(to: url.appending(path: "main.tex"), atomically: true, encoding: .utf8)
        }
        let second = try await app.openPath(folder).project
        let unrelated = try await app.openPath(unavailable).project
        try FileManager.default.moveItem(at: folder, to: moved)
        try FileManager.default.removeItem(at: unavailable)

        let restored = [app.openWindow(first.id), app.openWindow(second.id)]
        await app.restoreProjects()
        #expect(!app.projectsLoaded)
        for model in restored {
            let project = try #require(model.project)
            #expect(project.initialLoadComplete && project.editsText)
            #expect(SourceDocument(session: project.session, path: "main.tex") != nil)
        }
        #expect(restored[1].project?.url("")?.resolvingSymlinksInPath().path == moved.resolvingSymlinksInPath().path)

        await app.reloadProjects()
        #expect(app.projectsLoaded)
        #expect(app.projects.first { $0.id == unrelated.id }?.missing == true)
        await close(app)
        try await app.forget(second)
        try await app.forget(unrelated)
    }

    @Test func theToolbarFollowsTheLayoutAndCompileTurnsCompactBeforeAnythingOverflows() async throws {
        let model = defaults.window()
        let (window, workspace) = workspaceWindow(model, toolbar: true)
        defer { workspace.close(); window.close() }
        let items = workspace.toolbar.toolbar.items
        let navigation = try #require(items.first { $0.itemIdentifier == .navigation } as? NSToolbarItemGroup)
        #expect(navigation.isNavigational && navigation.subitems.count == 2 && navigation.subitems.allSatisfy { !$0.isEnabled })
        let format = try #require(items.first { $0.itemIdentifier == .format })
        model.layout = .pdf
        try await waitUntil { format.isHidden }
        model.layout = .split
        try await waitUntil { !format.isHidden }

        func resize(to width: CGFloat) async {
            window.setContentSize(NSSize(width: width, height: 800))
            window.layoutIfNeeded()
            window.displayIfNeeded()
            // The toolbar reads Compile's leaving for the overflow menu on the main actor's next turn.
            await Task.yield()
            window.layoutIfNeeded()
        }
        var width: CGFloat = 1400
        while !workspace.toolbar.compactCompile, width > 600 {
            width -= 10
            await resize(to: width)
        }
        let tools = items.filter { [.format, .math, .insert, .zoom, .compile].contains($0.itemIdentifier) }
        #expect(workspace.toolbar.compactCompile && tools.allSatisfy(\.isVisible))
        await resize(to: width + 20)
        #expect(workspace.toolbar.compactCompile)
        await resize(to: 1400)
        #expect(!workspace.toolbar.compactCompile && tools.allSatisfy(\.isVisible))

        let columns = try #require(workspace.columns.splitView as? DraggedSplitView)
        window.orderFront(nil)
        func mouse(_ type: NSEvent.EventType, at x: CGFloat) throws {
            let point = columns.convert(NSPoint(x: x, y: columns.bounds.midY), to: nil)
            window.sendEvent(try #require(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                             windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1,
                                                             pressure: type == .leftMouseUp ? 0 : 1)))
            window.layoutIfNeeded()
        }
        let divider = columns.arrangedSubviews[0].frame.maxX + columns.dividerThickness / 2
        try mouse(.leftMouseDown, at: divider)
        try mouse(.leftMouseDragged, at: divider + 20)
        try mouse(.leftMouseDragged, at: divider + 40)
        #expect(columns.dragging)
        try mouse(.leftMouseUp, at: divider + 40)
        try await waitUntil { !columns.dragging }
    }

    @Test func theSymbolLibraryListsRecentSymbolsFirstAndSearchesTheirNames() throws {
        let groups = Menus.shared.symbolGroups
        let alpha = try #require(groups.flatMap(\.symbols).first { $0.command == "\\alpha" })
        #expect(SymbolLibraryView.sections("", recents: []).map(\.title) == groups.map(\.title))
        let recent = SymbolLibraryView.sections("", recents: [alpha.command, "\\nonesuch"])
        #expect(recent.first?.symbols == [alpha] && recent.dropFirst().map(\.title) == groups.map(\.title))
        #expect(SymbolLibraryView.sections("ALPHA", recents: [alpha.command]).flatMap(\.symbols).contains(alpha))
        #expect(SymbolLibraryView.sections("arrow", recents: []).allSatisfy { !$0.symbols.isEmpty })
        #expect(SymbolLibraryView.sections("no such symbol", recents: []).isEmpty)
    }

    @Test func aSplitViewKeepsItsGestureRecognizers() {
        for split in [ColumnsSplitView(), DraggedSplitView()] { #expect(!split.gestureRecognizers.isEmpty) }
    }

    @Test func aNameClashKeepsTheOriginalFileSelectedUntilARenameSucceeds() async throws {
        let info = try await newProject(template: .blank)
        let window = defaults.window(), project = ProjectModel(id: info.id, window: window)
        try await project.load()
        let path = try #require(await project.createEntry(in: "", directory: false))
        project.navigator.fileSelection = path
        await project.renameEntry(path, to: "main.tex")
        #expect(window.alert != nil && project.openPath == path && project.navigator.fileSelection == path)
        window.alert = nil
        await project.renameEntry(path, to: "notes.tex")
        #expect(window.alert == nil && project.openPath == "notes.tex" && project.navigator.fileSelection == "notes.tex")
        #expect(await project.close().value)
    }

    @Test func openQuicklyReopensWhileTheClosedPanelIsStillRetained() throws {
        let model = defaults.window(), window = pixelWindow(NSSize(width: 800, height: 600), dark: false, key: false)
        defer { window.close() }
        let project = ProjectModel(id: "P", window: model)
        OpenQuickly.show(for: project, over: window)
        let first = try #require(window.childWindows?.first as? OpenQuickly)
        first.close()
        OpenQuickly.show(for: project, over: window)
        let second = try #require(window.childWindows?.first as? OpenQuickly)
        defer { second.close() }
        #expect(first !== second && first.parent == nil)
    }

    @Test func newRowsInAChoiceListRevealTheFirst() {
        let rows = ChoiceRows<Int> { _ in [] }
        rows.items = Array(0..<30)
        rows.move(20)
        let revealed = rows.revealed
        rows.items = [0, 1]
        #expect(rows.selection == 0 && rows.revealed == revealed + 1)
    }

    @Test func aSearchFieldHandsReturnArrowsAndEscapeToItsActions() {
        var heard: [String] = []
        let field = SearchField(text: .constant(""), prompt: "Open Quickly", step: { heard.append("step \($0)") },
                                move: { heard.append("move \($0)") }, close: { heard.append("close") })
        let coordinator = field.makeCoordinator()
        for selector in [#selector(NSResponder.moveDown(_:)), #selector(NSResponder.moveUp(_:)), #selector(NSResponder.insertNewline(_:)),
                         #selector(NSResponder.cancelOperation(_:))] {
            #expect(coordinator.control(NSSearchField(), textView: NSTextView(), doCommandBy: selector))
        }
        #expect(!coordinator.control(NSSearchField(), textView: NSTextView(), doCommandBy: #selector(NSResponder.moveLeft(_:))))
        #expect(heard == ["move 1", "move -1", "step 1", "close"])
    }

    private func windowedApp() -> AppModel {
        let app = defaults.app()
        app.newWindow = { [app] id in id.map { MainWindowController(app: app, project: $0).model } ?? HomeWindowController(app: app).model }
        return app
    }

    private func window(of model: WindowModel?) -> NSWindow? { (model?.controller as? NSWindowController)?.window }

    private func close(_ app: AppModel) async {
        for model in app.windows where model.project != nil { #expect(await model.close()) }
        app.home?.controller?.close()
    }

    private static func items(_ menu: NSMenu) -> [NSMenuItem] { menu.items.flatMap { [$0] + ($0.submenu.map(items) ?? []) } }
}
