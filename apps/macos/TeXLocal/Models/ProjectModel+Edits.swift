import Foundation

extension ProjectModel {
    func replaceAll() async {
        guard search.canReplace, navigator.searchFilter.isEmpty else { return }
        let asked = search.searched
        let replace = Replace(query: asked.query, replacement: search.replacement, matchCase: asked.matchCase, wholeWord: asked.wholeWords)
        guard let answer = await alerting("Couldn’t Replace “\(asked.query)”", {
            try await editProject(replace, named: String(localized: "Replace"))
        }) else { return }
        let count = (answer.edits?.edits.count ?? 0) + answer.written.reduce(0) { $0 + $1.count }
        let files = answer.written.count + (answer.edits == nil ? 0 : 1)
        notices.note(String(AttributedString(localized: "Replaced ^[\(count) match](inflect: true) in ^[\(files) file](inflect: true)")
            .characters))
        await search.run { try await session.call($0) }
    }

    var shownGroups: [SearchGroup] { navigator.filtered(search.groups ?? []) }

    func replaceChosen() async {
        guard search.canReplace, let hit = shownGroups.lazy.flatMap(\.hits).first(where: { $0.id == search.chosen }) else { return }
        let replacement = search.replacement
        guard views?.replace(hit, with: replacement) == true else {
            // The hit's text changed since the search, so it isn't replaced unseen.
            views?.beep()
            return
        }
        guard await search.run({ try await session.call($0) }) else { return }
        search.choose(after: hit, replacingWith: replacement, in: shownGroups)
    }

    func findUsages(in path: String, at offset: Int) async {
        search.generation += 1
        let started = search.generation
        guard let found = await alerting("Couldn’t Find Usages", {
            try await session.call(FindUsages(path: path, offset: offset))
        }) else { return }
        guard search.generation == started else { return }
        guard let found else {
            views?.beep()
            return
        }
        search.show(found)
        showNavigator(.search)
    }

    /// Finding nothing, or failing, is said only of help that was asked for, not of what the pointer happens to rest on.
    func quickHelp(in path: String, at offset: Int, asked: Bool = true) async -> QuickHelp? {
        guard asked else { return try? await session.call(LookUp(path: path, offset: offset)) }
        guard let answer = await alerting("Couldn’t Show Quick Help", {
            try await session.call(LookUp(path: path, offset: offset))
        }) else { return nil }
        if answer == nil { views?.beep() }
        return answer
    }

    func renameSymbol(_ symbol: SymbolName, to name: String) async throws {
        try await editProject(RenameSymbol(kind: symbol.kind, from: symbol.name, to: name), named: String(localized: "Rename"))
    }

    /// Adds the reference a DOI or arXiv ID names: the core fetches its BibTeX and adds it to the bibliography.
    func addCitation(_ id: String) async throws {
        let citing = openPath
        let added = try await session.call(AddReference(id: id))
        let name = String(localized: "Add Citation")
        if let edits = added.edits { try await applying(edits, named: name) }
        // Only where it was asked for, as the person may have moved to another file while it was fetched, and only in LaTeX,
        // as a paper's PDF can be imported with the bibliography itself open.
        if openPath == citing, isLaTeX { views?.perform(.cite(added.key)) }
        notices.note(added.edits == nil ? String(localized: "Cited “\(added.key)” from “\(added.file)”")
                     : String(localized: "Added “\(added.key)” to “\(added.file)”"))
    }

    /// Adds what another reference manager exported. A paper's PDF is looked up instead, from what it says it is.
    func importReferences(from url: URL) async {
        let path = url.path(percentEncoded: false), name = url.lastPathComponent
        guard url.pathExtension.lowercased() != "pdf" else {
            guard let paper = await alerting("Couldn’t Read “\(name)”", { try await session.call(ReferenceInPdf(path: path)) }) else { return }
            guard let reference = paper.id ?? paper.title else {
                window?.report("No Reference Found in “\(name)”", String(localized: "It gives no DOI, arXiv ID or title. Search for it with Add Citation."))
                return
            }
            window?.prompt = .addCitation(reference)
            return
        }
        guard let imported = await alerting("Couldn’t Import “\(name)”", {
            let imported = try await session.call(ImportReferences(path: path))
            if let edits = imported.edits { try await applying(edits, named: String(localized: "Import References")) }
            return imported
        }) else { return }
        notices.note(imported.summary)
    }

    func tidy(_ fix: TidyFix) async throws {
        try await editProject(ApplyTidyFix(fix: fix), named: String(localized: "Tidy Bibliography"))
    }

    func pull() async {
        guard let git = await alerting("Couldn’t Pull", { try await session.call(GitPull()) }) else { return }
        if git.merging { window?.prompt = .git } else { notices.note(String(localized: "Pulled")) }
    }

    func push() async {
        if await alerting("Couldn’t Push", { try await session.call(GitPush()) }) != nil { notices.note(String(localized: "Pushed")) }
    }

    func saveVersion(named name: String) async throws {
        if let saved = try await session.call(SaveVersion(name: name)) { notices.note(String(localized: "Saved Version “\(saved.title)”")) }
    }

    func restoreVersion(_ snapshot: Snapshot, paths: [String]?) async throws {
        try await editProject(RestoreVersion(id: snapshot.id, paths: paths), named: String(localized: "Restore"))
    }

    @discardableResult
    private func editProject<R: SessionRequest>(_ request: R, named name: String) async throws -> ProjectEdits
        where R.Reply == ProjectEdits {
        let answer = try await session.call(request)
        try await applying(answer, named: name)
        return answer
    }

    private func applying(_ edits: ProjectEdits, named name: String) async throws {
        if apply(edits.edits, named: name) { return }
        if let snapshot = edits.snapshot, !edits.written.isEmpty {
            let restored = try await session.call(RestoreVersion(id: snapshot, paths: edits.written.map(\.file)))
            if let refused = restored.edits, !apply(refused, named: name) {
                throw AppFailure(String(localized: "“\(refused.path)” couldn’t be restored; changes remain. Recover from version \(snapshot)."))
            }
        }
        throw Self.unchanged
    }

    private static let unchanged = AppFailure(String(localized: "The file shown changed meanwhile, so nothing was changed. Try again."))

    private func apply(_ edits: DocumentEdits?, named name: String) -> Bool {
        guard let edits else { return true }
        return views?.apply(edits, named: name) ?? false
    }

    func run(_ fix: Fix) async {
        if await alerting("Couldn’t \(fix.title.text)", { try await apply(fix) }) == true { await compile() }
    }

    /// False when the person cancelled an install.
    func apply(_ fix: Fix) async throws -> Bool {
        fixing = fix
        defer { fixing = nil }
        guard let fixed = try await session.call(ApplyFix(id: fix.id)) else { return false }
        guard apply(fixed.edits, named: fix.title.text) else { throw Self.unchanged }
        return true
    }

    func insert(_ template: Template) {
        views?.perform(template.inline ? .inline(template: template.body, title: template.title)
                                       : .block(id: template.body, title: template.title))
    }
}

private extension ImportedReferences {
    var summary: String {
        if added.isEmpty { return String(localized: "“\(file)” already has every reference") }
        let count = AttributedString(localized: "^[\(added.count) reference](inflect: true)")
        let new = String(localized: "Added \(String(count.characters)) to “\(file)”")
        return skipped.isEmpty ? new : new + String(localized: ", \(skipped.count) already there")
    }
}
