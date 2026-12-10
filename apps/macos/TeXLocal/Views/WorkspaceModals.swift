import SwiftUI
import UniformTypeIdentifiers

struct WorkspaceModals: ViewModifier {
    @Environment(WindowModel.self) private var window
    @Environment(WorkspaceViews.self) private var views
    @Bindable var project: ProjectModel

    /// An agent asking to use this window's project.
    private var asking: AgentInfo? { window.app.agents?.connected.first { $0.asks(about: project.session.id) } }

    func body(content: Content) -> some View {
        @Bindable var window = window
        content
            .background {
                Color.clear
                    .fileImporter(isPresented: Binding(get: { window.addingFiles && !project.closed }, set: { window.addingFiles = $0 }),
                                  allowedContentTypes: [.item, .folder],
                                  allowsMultipleSelection: true) { result in
                        switch result {
                        case .success(let urls): Task { await project.importFiles(urls) }
                        case .failure(let error): window.report("Couldn’t Add the Files", error)
                        }
                    }
                    .fileDialogConfirmationLabel("Add")
            }
            .background {
                Color.clear
                    .fileExporter(isPresented: Binding(get: { window.exporting != nil }, set: { if !$0 { window.exporting = nil } }),
                                  item: window.exporting,
                                  contentTypes: window.exporting.map { [$0.type] } ?? [],
                                  defaultFilename: window.exporting?.name) { [name = window.exporting?.name ?? ""] result in
                        if case .failure(let error) = result { window.report("Couldn’t Save “\(name)”", error) }
                    }
                    .fileExporterFilenameLabel("Export As:")
                    .fileDialogConfirmationLabel("Export")
            }
            .alert(project.importClash?.title ?? "", item: $project.importClash) { clash in
                Button("Keep Both") { Task { await project.importFiles(clash.urls, into: clash.dir, conflict: .keepBoth) } }
                Button("Replace", role: .destructive) { Task { await project.importFiles(clash.urls, into: clash.dir, conflict: .replace) } }
                Button("Cancel", role: .cancel) {}
            } message: { clash in
                Text(clash.message)
            }
            .alert(project.conflicts.first.map { $0.conflict == .gone ? "“\($0.path.fileName)” Was Moved or Deleted"
                                                                       : "“\($0.path.fileName)” Changed on Disk" } ?? "",
                   item: Binding(get: { project.conflicts.first }, set: { _ in })) { asked in
                switch asked.conflict {
                case .gone?:
                    Button("Save Again") { project.answer(asked.path, .save) }
                    Button("Discard Changes", role: .destructive) { project.answer(asked.path, .close) }
                default:
                    Button("Save Anyway") { project.answer(asked.path, .save) }
                    Button("Revert", role: .destructive) { project.answer(asked.path, .revert) }
                }
                Button("Cancel", role: .cancel) { project.answer(asked.path, .cancel) }
            } message: { asked in
                Text(asked.conflict == .gone ? "Another app moved or deleted “\(asked.path)”, which has unsaved changes here."
                     : "Another app changed “\(asked.path)” while it has unsaved changes here.")
            }
            .alert("Allow “\(asking?.program ?? "")” to Use “\(project.name)”?", item: Binding(get: { asking }, set: { _ in })) { agent in
                Button("Always Allow") { window.app.answerAgent(agent.id, .alwaysAllow) }
                Button("Allow for 24 Hours") { window.app.answerAgent(agent.id, .allowForADay) }
                Button("Don’t Allow", role: .cancel) { window.app.answerAgent(agent.id, .dontAllow) }
            } message: { agent in
                Text("“\(agent.program)” is asking to read, edit and compile this project. History keeps a version before its edits. You can change who may use TeXLocal in Settings › Agents.")
            }
            .alert("Close “\(project.name)” Without Saving?", item: Binding(get: { project.askingToDiscard }, set: { _ in })) { _ in
                Button("Close Without Saving", role: .destructive) { project.answerDiscard(true) }
                Button("Cancel", role: .cancel) { project.answerDiscard(false) }
            } message: { lost in
                let files = lost.map { "“\($0.fileName)”" }.formatted(.list(type: .and))
                if project.store.lifecycle?.stopped != nil {
                    Text("TeXLocal stopped after an internal error and couldn’t save \(files). Copy out what you need first.")
                } else {
                    Text("TeXLocal couldn’t save \(files). \(project.saveFailure ?? "") Copy out what you need first.")
                }
            }
            .sheet(item: $window.prompt) { prompt in
                switch prompt {
                case .gotoPage:
                    GoToSheet(noun: "Page", limit: { views.pdf.pageCount > 0 ? views.pdf.pageCount : nil }) {
                        window.requestPDF(.goToPage($0))
                    }
                case .gotoLine:
                    GoToSheet(noun: "Line", limit: { views.lineCount }) { line in
                        if let path = project.openPath { Task { await project.open(path, line: line, jump: true) } }
                    }
                case .rename(let symbol):
                    RenameSheet(name: symbol.name) { try await project.renameSymbol(symbol, to: $0) }
                case .saveVersion:
                    SaveVersionSheet(project: project)
                case .versionHistory:
                    VersionHistorySheet(project: project)
                case .addCitation:
                    CitationSheet(project: project)
                }
            }
    }
}

private struct GoToSheet: View {
    let noun: String
    let limit: () -> Int?
    let go: (Int) -> Void
    @State private var text = ""

    private var number: Int? {
        guard let number = try? Int(text.trimmingCharacters(in: .whitespaces), format: .number.grouping(.never)),
              number >= 1 else { return nil }
        return limit().map { min(number, $0) } ?? number
    }

    var body: some View {
        DialogSheet(title: "Go to \(noun)", action: "Go", enabled: number != nil) {
            if let number { go(number) }
        } fields: {
            DialogField(label: noun, text: $text, prompt: limit().map { "1–\($0)" } ?? "\(noun) number")
        }
    }
}

private struct CitationSheet: View {
    let project: ProjectModel
    @State private var text = CitationSheet.copied ?? ""

    /// A DOI or arXiv ID that was copied, read only where the person lets TeXLocal read the pasteboard without asking.
    private static var copied: String? {
        let board = NSPasteboard.general
        guard board.accessBehavior == .alwaysAllow, let text = board.string(forType: .string) else { return nil }
        return (Syntax.call(LocateCitation(text: text)) ?? nil)?.id
    }

    var body: some View {
        let source = Syntax.call(LocateCitation(text: text)) ?? nil
        DialogSheet(title: "Add Citation",
                    message: "TeXLocal fetches the BibTeX from doi.org or arxiv.org, adds it to the project’s bibliography and cites it where the cursor is.",
                    action: "Add", enabled: source != nil) {
            if source != nil { try await project.addCitation(text) }
        } fields: {
            DialogField(label: "DOI or arXiv ID", text: $text, prompt: "10.1103/PhysRevLett.116.061102")
        }
    }
}

private struct RenameSheet: View {
    let name: String
    let rename: (String) async throws -> Void
    @State private var text: String

    init(name: String, rename: @escaping (String) async throws -> Void) {
        (self.name, self.rename) = (name, rename)
        _text = State(initialValue: name)
    }

    var body: some View {
        DialogSheet(title: "Rename “\(name)”", action: "Rename", enabled: !text.isEmpty && text != name) {
            try await rename(text)
        } fields: {
            DialogField(label: "New Name", text: $text)
        }
    }
}
