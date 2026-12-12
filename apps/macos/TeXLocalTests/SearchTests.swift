import AppKit
import Testing
@testable import TeXLocal

struct SearchTests {
    @Test(arguments: [false, true])
    func anOlderReplyCannotReplaceNewerResultsOrTheirSelection(fails: Bool) async throws {
        let (search, old, reply) = try pending()
        let current = groups("new.tex")
        await search.run { _ in current }
        search.chosen = current[0].hits[0].id
        if fails { reply.resume(throwing: AppFailure("Old failure")) } else { reply.resume(returning: groups("old.tex")) }
        #expect(await old.value == false)
        #expect(search.groups == current && search.chosen == current[0].hits[0].id && search.failure == nil)
    }

    @Test(arguments: [false, true])
    func cancellationAndUsagesPreventAPendingSearchFromPublishing(showUsages: Bool) async throws {
        let (search, old, reply) = try pending()
        if showUsages { search.show(Usages(name: "needle", groups: groups("usages.tex"))) } else { old.cancel() }
        reply.resume(returning: groups("old.tex"))
        #expect(await old.value == false)
        #expect(search.groups == (showUsages ? groups("usages.tex") : nil))
    }

    @Test func clearingAQueryInvalidatesItsPendingReply() async throws {
        let (search, old, reply) = try pending()
        search.query = ""
        reply.resume(returning: groups("old.tex"))
        #expect(await old.value == false && search.groups == nil)
        await search.run { _ in Issue.record("An empty query must not reach the core"); return [] }
        #expect(search.groups == nil && search.chosen == nil)
    }

    @Test func replacementAtTheEndSkipsMatchesOverlappingTheInsertedText() throws {
        let search = ProjectSearch()
        let current = groups("b.tex")
        let hit = try #require(current.first?.hits.first)
        search.choose(after: hit, replacingWith: "needle!", in: current)
        #expect(search.chosen == nil)

        search.choose(after: hit, replacingWith: "needle!", in: groups("a.tex") + current)
        #expect(search.chosen == "a.tex:1:0")

        let middle = SearchHit(file: "b.tex", line: 1, column: 3, length: 6, before: "nee", match: "needle", after: "")
        search.choose(after: middle, replacingWith: "dle!", in: current)
        #expect(search.chosen == nil)
    }

    private func groups(_ file: String) -> [SearchGroup] {
        [SearchGroup(file: file, hits: [SearchHit(file: file, line: 1, column: 0, length: 6, before: "", match: "needle", after: "")])]
    }

    // `run` reaches its search before it first suspends, so an immediate task has handed over the reply when it returns.
    private func pending() throws -> (ProjectSearch, Task<Bool, Never>, CheckedContinuation<[SearchGroup], any Error>) {
        let search = ProjectSearch()
        search.query = "needle"
        var reply: CheckedContinuation<[SearchGroup], any Error>?
        let old = Task.immediate { await search.run { _ in try await withCheckedThrowingContinuation { reply = $0 } } }
        return (search, old, try #require(reply))
    }
}

struct SearchIntegrationTests {
    @Test func replacingWaitsForTheResultsToMatchTheFieldAndOptions() async throws {
        let info = try await newProject(template: .blank)
        let original = "cat dog"
        try original.write(toFile: info.path + "/main.tex", atomically: true, encoding: .utf8)
        let defaults = TestDefaults(), window = defaults.window()
        let project = ProjectModel(id: info.id, window: window), views = WorkspaceViews(project: project)
        try await project.load()
        let search = project.search
        search.query = "cat"
        search.replacement = "fox"
        await search.run { try await project.session.call($0) }
        search.chosen = try #require(search.groups?.first?.hits.first?.id)
        for asked in [ProjectSearch.Asked(query: "dog"), .init(query: "cat", matchCase: true), .init(query: "cat", wholeWords: true)] {
            search.asked = asked
            #expect(!search.canReplace)
            await project.replaceChosen()
            await project.replaceAll()
            #expect(views.editor.textView.string == original)
        }
        search.query = "dog"
        await search.run { try await project.session.call($0) }
        #expect(search.canReplace)
        project.navigator.searchFilter = "other.tex"
        await project.replaceAll()
        #expect(views.editor.textView.string == original)
        project.navigator.searchFilter = ""
        await project.replaceAll()
        #expect(views.editor.textView.string == "cat fox")
        #expect(await project.close().value)
    }

    @Test(arguments: [false, true])
    func aPendingUsagesReplyCannotReplaceANewerSearchOrUsages(showUsages: Bool) async throws {
        let info = try await newProject(template: .blank)
        try #"\label{alpha}\ref{alpha}\label{beta}\ref{beta}"#.write(toFile: info.path + "/main.tex", atomically: true, encoding: .utf8)
        let defaults = TestDefaults(), window = defaults.window()
        let project = ProjectModel(id: info.id, window: window)
        try await project.load()
        let current = try await project.session.call(Search(query: "beta", matchCase: false, wholeWord: false))
        let chosen = try #require(current.first?.hits.first?.id)
        let old = Task.immediate { await project.findUsages(in: "main.tex", at: 8) }
        if showUsages {
            project.search.show(Usages(name: "beta", groups: current))
        } else {
            project.search.query = "beta"
            _ = Task.immediate { await project.search.run { _ in current } }
        }
        project.search.chosen = chosen
        project.navigator.shown = .files
        await old.value
        #expect(project.search.query == "beta" && project.search.groups == current && project.search.chosen == chosen)
        #expect(project.navigator.shown == .files && window.alert == nil)
        #expect(await project.close().value)
    }

    @Test func replacingAResultFromARemovedLineLeavesEarlierMatchesAlone() async throws {
        let info = try await newProject(template: .blank)
        try "needle\nneedle".write(toFile: info.path + "/main.tex", atomically: true, encoding: .utf8)
        let defaults = TestDefaults(), window = defaults.window()
        let project = ProjectModel(id: info.id, window: window), views = WorkspaceViews(project: project)
        try await project.load()
        project.search.query = "needle"
        project.search.replacement = "changed"
        await project.search.run { try await project.session.call($0) }
        project.search.chosen = try #require(project.search.groups?.first?.hits.first(where: { $0.line == 2 })?.id)

        let text = views.editor.textView
        try #require(text.apply([TextEdit(NSRange(location: 6, length: 7), "")], named: "Delete"))
        await project.replaceChosen()
        #expect(text.string == "needle" && text.document.text == "needle")
        #expect(await project.close().value)
    }

    @Test(arguments: [
        ("needle", "done", "b.tex", 0),
        ("needleneedle", "", "a.tex", 0),
        ("needle needle", "🔎", "a.tex", 3),
        ("needle", "needle!", "b.tex", 0),
        ("needle", "needle\n🔎needle", "b.tex", 0),
    ])
    func replacementContinuesAfterTheInsertedText(initial: String, replacement: String, file: String, column: Int) async throws {
        let info = try await newProject(template: .blank)
        for (path, text) in [("a.tex", initial), ("b.tex", "needle"), ("c.tex", "needle")] {
            try text.write(toFile: info.path + "/" + path, atomically: true, encoding: .utf8)
        }
        let defaults = TestDefaults(), window = defaults.window()
        let project = ProjectModel(id: info.id, window: window), views = WorkspaceViews(project: project)
        try await project.load()
        await project.open("a.tex", focus: false)
        project.search.query = "needle"
        project.search.replacement = replacement
        await project.search.run { try await project.session.call($0) }
        project.search.chosen = try #require(project.search.groups?.first?.hits.first?.id)
        await project.replaceChosen()
        #expect(project.search.chosen == "\(file):1:\(column)")
        #expect(views.editor.textView.string == replacement + initial.dropFirst(6))
        #expect(await project.close().value)
    }
}
