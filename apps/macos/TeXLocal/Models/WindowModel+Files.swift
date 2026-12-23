import Foundation

/// Bringing files in and exporting them, from any window.
extension WindowModel {
    func clone(_ url: String) async throws {
        let info = try await app.core.call(CloneProject(url: url))
        Task { await open(info.id) }
    }

    func choose(_ choice: FileChoice) { (self.choice, choosing) = (choice, true) }

    func chose(_ result: Result<[URL], any Error>) {
        switch (result, choice) {
        case (.failure(let error), _): report("Couldn’t Open the Files", error)
        case (.success(let urls), .project): Task { await open(urls) }
        case (.success(let urls), .files): Task { await project?.importFiles(urls) }
        case (.success(let urls), .figure): if let url = urls.first { project?.views?.perform(.figure(url)) }
        case (.success(let urls), .references): if let url = urls.first { Task { await importReferences(from: url) } }
        }
    }

    /// A .bib is read as it is, and Pandoc converts the libraries other reference managers export.
    private func importReferences(from url: URL) async {
        guard let project else { return }
        let convert = { await project.importReferences(from: url) }
        if ["bib", "pdf"].contains(url.pathExtension.lowercased()) { await convert() } else { await withPandoc(convert) }
    }

    /// Goes on once Pandoc is found, or once the person has let TeXLocal install it.
    func withPandoc(_ work: @escaping () async -> Void) async {
        if ((try? await app.core.call(CheckPandoc())) ?? nil) != nil { return await work() }
        var waiting: (() async -> Void)?
        if case .pandoc(let offer) = sheet { waiting = offer.resume }
        sheet = .pandoc(PandocOffer {
            await waiting?()
            await work()
        })
    }

    func sheetClosed() {
        guard let work = afterPandoc.take() else { return }
        Task { await work() }
    }

    func exportWord(_ project: ProjectModel) async {
        await withPandoc { [weak self] in
            self?.leftOut = []
            self?.exporting = ExportFile(name: "\(project.name).docx", type: .docx) {
                let (url, exported) = try await project.export("docx") { ExportDocx(to: $0) }
                self?.leftOut = exported.warnings
                return url
            }
        }
    }

    func exported(_ name: String, _ result: Result<URL, any Error>) {
        let leftOut = leftOut
        self.leftOut = []
        switch result {
        case .failure(let error): report("Couldn’t Save “\(name)”", error)
        case .success where !leftOut.isEmpty: report("Some of the Project Isn’t in “\(name)”", listing(leftOut))
        case .success: break
        }
    }

    /// The first few, for an alert, which can't scroll.
    private func listing(_ lines: [String]) -> String {
        let more = lines.count > 8 ? [String(localized: "and \(lines.count - 8) more")] : []
        return (lines.prefix(8) + more).joined(separator: "\n")
    }

    func importDocument(_ url: URL, alone: Bool) async {
        guard let made = await bringIn(url, { try await app.core.call(ImportDocument(path: url.path(percentEncoded: false))) }) else { return }
        if alone { await open(made.project.id) }
        let leftOut = made.leftOut.map { "\($0.what.text): \($0.count)" }
        guard !leftOut.isEmpty || !made.notes.isEmpty else { return }
        (app.window(showing: made.project.id) ?? self).report(
            leftOut.isEmpty ? "“\(url.lastPathComponent)” Was Converted" : "Some of “\(url.lastPathComponent)” Wasn’t Converted",
            listing(leftOut + made.notes.map(\.text)))
    }

    /// Opens or converts a file, listed as opening meanwhile.
    func bringIn<T>(_ url: URL, _ work: () async throws -> T) async -> T? {
        guard !importing.contains(url) else { return nil }
        importing.append(url)
        defer { importing.removeAll { $0 == url } }
        return await alerting("Couldn’t Open “\(url.lastPathComponent)”", work)
    }
}
