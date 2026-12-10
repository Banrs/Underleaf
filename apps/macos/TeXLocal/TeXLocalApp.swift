import SwiftUI
import UniformTypeIdentifiers

@main
struct TeXLocalApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        Settings { SettingsView().environment(delegate.app) }
        .commands {
            AppCommands(app: delegate.app)
            ToolbarCommands()
            SidebarCommands()
        }
        MenuBarExtra("TeXLocal Agents", systemImage: "point.3.connected.trianglepath.dotted", isInserted: agentsConnected) {
            AgentMenu().environment(delegate.app)
        }
    }

    /// Whether an agent is connected, when the menu bar shows them.
    private var agentsConnected: Binding<Bool> {
        Binding(get: { [app = delegate.app] in !(app.agents?.connected.isEmpty ?? true) }, set: { _ in })
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private(set) static weak var shared: AppDelegate?
    let app = AppModel(core: .shared)
    private var menuTracking: NotificationCenter.ObservationToken?
    private var agentAsking: Task<Void, Never>?

    override init() {
        super.init()
        Self.shared = self
        NSWindow.allowsAutomaticWindowTabbing = false
        app.recentLimit = { NSDocumentController.shared.maximumRecentDocumentCount }
        app.newWindow = { [app] id in id.map { MainWindowController(app: app, project: $0).model } ?? HomeWindowController(app: app).model }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // ToolbarCommands wraps its items in a section, leaving extra separators in View.
        menuTracking = NotificationCenter.default.addObserver(of: NSMenu.self, for: .didBeginTracking) { message in
            guard message.menu === NSApp.mainMenu else { return }
            let toggleToolbar = #selector(NSWindow.toggleToolbarShown(_:))
            message.menu.items.lazy.compactMap(\.submenu)
                .first { $0.items.contains { $0.action == toggleToolbar } }?.hideExtraSeparators()
        }
        NSApp.registerServicesMenuSendTypes([], returnTypes: SourceTextView.imported)
        // An agent can ask to use a project while TeXLocal is behind other apps, or was opened by the agent.
        agentAsking = track({ [app] in app.agents?.connected.contains(where: \.asking) ?? false }) { asking in
            if asking { NSApp.requestUserAttention(.informationalRequest) }
        }
        guard app.core.isOpen else {
            for window in app.windows { window.controller?.close() }
            app.showHome()
            return
        }
        if app.windows.isEmpty { app.showHome() }
        Task { [app] in
            await app.restoreProjects()
            await app.reloadProjects()
        }
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    func applicationDidBecomeActive(_ notification: Notification) {
        let pdfApp = NSWorkspace.shared.urlForApplication(toOpen: .pdf)
        let name = pdfApp.flatMap { try? $0.resourceValues(forKeys: [.localizedNameKey]).localizedName }
        if name != app.pdfAppName { app.pdfAppName = name }
        if app.tex?.available == false { Task { await app.refreshTeXStatus() } }
    }

    /// Launching to open a project shows just its window, as the Projects window comes up only if nothing else does.
    func application(_ application: NSApplication, open urls: [URL]) {
        let window = app.main ?? app.windows.first ?? app.openWindow(nil)
        Task { [app] in
            await window.open(urls.filter(AppModel.canOpen))
            if !app.windows.contains(where: { $0.shownProject != nil }) { window.controller?.show() }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { app.front.controller?.show() }
        return true
    }

    private lazy var dockMenu = DockMenu(app: app)

    func applicationDockMenu(_ sender: NSApplication) -> NSMenu? { dockMenu.menu }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Task { sender.reply(toApplicationShouldTerminate: await app.quit()) }
        return .terminateLater
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

final class DockMenu: NSObject {
    private let app: AppModel

    init(app: AppModel) { self.app = app }

    var menu: NSMenu {
        let menu = NSMenu()
        for project in app.recents {
            let item = menu.addItem(withTitle: project.name, action: #selector(open(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = project.id
        }
        if !menu.items.isEmpty { menu.addItem(.separator()) }
        menu.addItem(withTitle: "New Project…", action: #selector(newProject), keyEquivalent: "").target = self
        return menu
    }

    @objc private func newProject() {
        NSApp.activate()
        let window = app.front
        window.controller?.show()
        window.newProject()
    }

    @objc private func open(_ item: NSMenuItem) {
        NSApp.activate()
        let (window, id) = (app.front, item.representedObject as! String)
        Task { await window.open(id) }
    }
}
