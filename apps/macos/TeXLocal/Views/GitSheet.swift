import SwiftUI

/// The project's Git repository: what changed, staged to commit or not, what a file's change is, and its remote.
struct GitSheet: View {
    let project: ProjectModel
    @Environment(\.dismiss) private var dismiss
    @State private var git: GitState?
    /// Counts the readings of the repository. A file's entry can stay the same while its change doesn't.
    @State private var revision = 0
    @State private var selection: Entry?
    @State private var message = ""
    @State private var working: LocalizedStringKey?
    @State private var failure: String?
    @State private var discarding: Entry?

    /// A file's change on one side: what is staged, or what isn't yet. A file can have both.
    private struct Entry: Hashable, Identifiable {
        let path: String
        let change: GitChange
        let staged: Bool

        var id: Self { self }
    }

    private func entries(staged: Bool) -> [Entry] {
        (git?.files ?? []).compactMap { file in
            (staged ? file.staged : file.unstaged).map { Entry(path: file.path, change: $0, staged: staged) }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            Group {
                if let git, git.repository { repository(git) } else { unavailable }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            Divider()
            footer.scenePadding()
        }
        .frame(minWidth: 760, idealWidth: 920, minHeight: 440, idealHeight: 600)
        .task { await update { try await project.session.call(GitStatus()) } }
        // The person may have run Git elsewhere meanwhile.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if working == nil { run { try await project.session.call(GitStatus()) } }
        }
        .alert("Discard the Changes to “\(discarding?.path.fileName ?? "")”?", item: $discarding) { entry in
            Button("Discard Changes", role: .destructive) { run { try await project.session.call(GitDiscard(paths: [entry.path])) } }
            Button("Cancel", role: .cancel) {}
        } message: { entry in
            Text(entry.change == .untracked || entry.change == .added
                 ? "Git has no earlier copy, so the file goes to the Trash. The version history keeps the project as it is now."
                 : "The file goes back to the last commit. The version history keeps the project as it is now.")
        }
    }

    private func repository(_ git: GitState) -> some View {
        VStack(spacing: 0) {
            remote(git).padding(.horizontal, 16).padding(.vertical, 10)
            Divider()
            HSplitView {
                list(git).frame(minWidth: 220, idealWidth: 280, maxWidth: 400)
                comparison(git).frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private func remote(_ git: GitState) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Label(git.branch ?? String(localized: "No Branch"), systemImage: "arrow.triangle.branch").font(.headline)
                if let folder = git.inside {
                    Text("Part of the repository in \((folder as NSString).abbreviatingWithTildeInPath). Pull and Push cover all of it.")
                        .font(.subheadline).foregroundStyle(.secondary)
                } else if let remote = git.remote {
                    Text(verbatim: remote).font(.subheadline).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
            }
            Spacer()
            if git.merging {
                Button("Abort Merge") { run { try await project.session.call(GitAbortMerge()) } }
            }
            if git.remote != nil {
                Button(git.behind > 0 ? "Pull (\(git.behind))" : "Pull") {
                    run("Pulling…") { try await project.session.call(GitPull()) }
                }
                Button(git.ahead > 0 ? "Push (\(git.ahead))" : "Push") {
                    run("Pushing…") {
                        try await project.session.call(GitPush())
                        return try await project.session.call(GitStatus())
                    }
                }
                .disabled(git.merging)
            }
        }
        .disabled(working != nil)
    }

    private func list(_ git: GitState) -> some View {
        List(selection: $selection) {
            section("Staged", entries(staged: true), all: "Unstage All")
            section("Changes", entries(staged: false), all: "Stage All")
        }
        .listStyle(.sidebar)
        .accessibilityLabel("Changed Files")
        .contextMenu(forSelectionType: Entry.self) { chosen in
            if let entry = chosen.first {
                Button(Self.moving(entry)) { move([entry]) }
                Button("Open File") { open(entry) }.disabled(entry.change == .deleted)
                if !entry.staged {
                    Divider()
                    Button("Discard Changes…") { discarding = entry }
                }
            }
        } primaryAction: { chosen in if let entry = chosen.first { move([entry]) } }
        .disabled(working != nil)
        .overlay {
            if git.files.isEmpty {
                ContentUnavailableView("No Changes", systemImage: "checkmark.circle", description: Text("Everything is committed."))
            }
        }
    }

    @ViewBuilder private func section(_ title: LocalizedStringKey, _ entries: [Entry], all: LocalizedStringKey) -> some View {
        if !entries.isEmpty {
            Section {
                ForEach(entries) { entry in
                    ChangedFileLabel(path: entry.path, letter: entry.change.letter, spoken: entry.change.spoken)
                }
            } header: {
                HStack {
                    Text(title)
                    Spacer()
                    Button(all) { move(entries) }.buttonStyle(.borderless).font(.subheadline)
                }
                // Ends in line with the rows' letters.
                .padding(.trailing, 14)
            }
        }
    }

    @ViewBuilder private func comparison(_ git: GitState) -> some View {
        if let entry = selection {
            DiffPane(name: entry.path.fileName, same: "“\(entry.path.fileName)” has the same text on both sides.", revision: revision) {
                try await project.session.call(GitDiff(path: entry.path, staged: entry.staged))
            }
            .id(entry)
        } else if !git.files.isEmpty {
            ContentUnavailableView("No File Selected", systemImage: "document", description: Text("Choose a file to see what changed."))
        }
    }

    @ViewBuilder private var unavailable: some View {
        if let git, !git.repository {
            ContentUnavailableView {
                Label("Not a Git Repository", systemImage: "arrow.triangle.branch")
            } description: {
                Text("A repository keeps every commit you make and can be shared with co-authors.")
            } actions: {
                Button("Create Repository") { run { try await project.session.call(GitInit()) } }.disabled(working != nil)
            }
        } else if let failure {
            ContentUnavailableView("Couldn’t Read the Repository", systemImage: "exclamationmark.triangle", description: Text(failure))
        }
    }

    private var footer: some View {
        VStack(alignment: .leading) {
            if git != nil, let failure { FailureText(text: failure) }
            HStack {
                if let git, git.repository {
                    TextField("Commit Message", text: $message, prompt: Text(mergeMessage ?? String(localized: "Describe the changes")))
                        .textFieldStyle(.roundedBorder)
                        .onSubmit(commit)
                    Button("Commit", action: commit).disabled(!canCommit)
                } else {
                    Spacer()
                }
                if let working {
                    ProgressView().controlSize(.small).accessibilityLabel(Text(working)).help(Text(working))
                }
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
    }

    /// What concluding a merge is called when the person gives it no message.
    private var mergeMessage: String? {
        guard let git, git.merging else { return nil }
        return String(localized: "Merge \(git.upstream ?? git.branch ?? "")")
    }

    private var commitMessage: String {
        let typed = message.trimmingCharacters(in: .whitespacesAndNewlines)
        return typed.isEmpty ? mergeMessage ?? "" : typed
    }

    private var canCommit: Bool {
        guard let git, working == nil, !commitMessage.isEmpty else { return false }
        return git.merging ? !git.files.contains { $0.unstaged == .conflicted } : git.files.contains { $0.staged != nil }
    }

    private func commit() {
        guard canCommit else { return }
        run {
            let id = try await project.session.call(GitCommit(message: commitMessage))
            message = ""
            project.notices.note(String(localized: "Committed \(id)"))
            return try await project.session.call(GitStatus())
        }
    }

    private static func moving(_ entry: Entry) -> LocalizedStringKey {
        entry.staged ? "Unstage" : entry.change == .conflicted ? "Mark as Resolved" : "Stage"
    }

    private func move(_ entries: [Entry]) {
        let paths = entries.map(\.path)
        run {
            entries.first?.staged == true ? try await project.session.call(GitUnstage(paths: paths))
                : try await project.session.call(GitStage(paths: paths))
        }
    }

    private func open(_ entry: Entry) {
        dismiss()
        Task { await project.open(entry.path) }
    }

    private func run(_ title: LocalizedStringKey = "Working…", _ work: @escaping () async throws -> GitState) {
        guard working == nil else { return }
        working = title
        Task {
            await update(work)
            working = nil
        }
    }

    private func update(_ work: () async throws -> GitState) async {
        do {
            let now = try await work()
            (git, failure, revision) = (now, nil, revision + 1)
            if let chosen = selection, !(entries(staged: true) + entries(staged: false)).contains(chosen) {
                // A file staged or unstaged stays selected on its other side.
                selection = entries(staged: !chosen.staged).first { $0.path == chosen.path }
            }
        } catch {
            failure = error.localizedDescription
        }
    }
}

private extension GitChange {
    var letter: String {
        switch self {
        case .added: "A"
        case .modified: "M"
        case .deleted: "D"
        case .renamed: "R"
        case .untracked: "?"
        case .conflicted: "C"
        }
    }

    var spoken: LocalizedStringKey {
        switch self {
        case .added: "Added"
        case .modified: "Changed"
        case .deleted: "Deleted"
        case .renamed: "Renamed"
        case .untracked: "New"
        case .conflicted: "In Conflict"
        }
    }
}
