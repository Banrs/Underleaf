import SwiftUI

/// Adds a reference by its DOI or arXiv ID, or by choosing among what a title or authors' names find.
struct CitationSheet: View {
    let project: ProjectModel
    @State private var text: String
    @State private var found: [FoundReference]?
    @State private var searched = ""
    @State private var chosen: FoundReference.ID?
    @State private var searching = false
    @State private var failure: String?

    init(project: ProjectModel, text: String?) {
        self.project = project
        _text = State(initialValue: text ?? Self.copied ?? "")
    }

    /// A DOI or arXiv ID that was copied, read only where the person lets TeXLocal read the pasteboard without asking.
    private static var copied: String? {
        let board = NSPasteboard.general
        guard board.accessBehavior == .alwaysAllow, let text = board.string(forType: .string) else { return nil }
        return located(text)
    }

    private static func located(_ text: String) -> String? { (Syntax.call(LocateCitation(text: text)) ?? nil)?.id }

    private var trimmed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let id = Self.located(text)
        DialogSheet(title: "Add Citation",
                    message: "Enter a DOI or arXiv ID, or search Crossref and PubMed by title or author. TeXLocal adds the reference to the project’s bibliography and cites it where the cursor is.",
                    action: "Add", enabled: id != nil || chosen != nil, working: "Fetching the reference…") {
            if let reference = id == nil ? chosen : text { try await project.addCitation(reference) }
        } fields: {
            DialogField(label: "Reference", text: $text, prompt: "DOI, arXiv ID, title or author")
                .onSubmit { if id == nil { search() } }
            if id == nil {
                LabeledContent {
                    Button("Search", action: search).disabled(trimmed.isEmpty || searching)
                } label: {
                    if searching {
                        ProgressView().controlSize(.small).accessibilityLabel("Searching")
                    } else if let failure {
                        FailureText(text: failure)
                    }
                }
                if let found { matches(found) }
            }
        }
    }

    private func matches(_ found: [FoundReference]) -> some View {
        List(found, selection: $chosen) { match in
            VStack(alignment: .leading, spacing: 2) {
                Text(match.title).lineLimit(2)
                Text(match.detail).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                if let key = match.inBibliography {
                    Label("In the bibliography as “\(key)”", systemImage: "checkmark").font(.subheadline).foregroundStyle(.secondary)
                }
            }
        }
        .listStyle(.plain)
        .accessibilityLabel("Matches")
        .overlay { if found.isEmpty { ContentUnavailableView.search(text: searched) } }
        .frame(height: 220)
    }

    private func search() {
        guard !trimmed.isEmpty, !searching else { return }
        (searching, failure, chosen, searched) = (true, nil, nil, trimmed)
        Task {
            do { found = try await project.session.call(FindReferences(query: searched)) } catch { failure = error.localizedDescription }
            searching = false
        }
    }
}

private extension FoundReference {
    /// Its authors, year and where it was published, as many as are known.
    var detail: String {
        let names = authors.count > 3 ? "\(authors[0]) et al." : authors.joined(separator: ", ")
        return [names, year.map(String.init) ?? "", venue ?? ""].filter { !$0.isEmpty }.joined(separator: " · ")
    }
}

/// What could be tidied in the bibliography. Nothing changes until the person asks for one of the fixes.
struct TidySheet: View {
    let project: ProjectModel
    @Environment(\.dismiss) private var dismiss
    @State private var findings: [Finding]?
    @State private var fixing: TidyFix?
    @State private var failure: String?

    var body: some View {
        VStack(spacing: 0) {
            List {
                ForEach(files, id: \.self) { file in
                    Section(file) { ForEach(findings?.filter { $0.file == file } ?? [], id: \.self, content: row) }
                }
            }
            .listStyle(.inset)
            .overlay {
                if findings?.isEmpty == true {
                    ContentUnavailableView("Nothing to Tidy", systemImage: "checkmark.circle",
                                           description: Text("No duplicates, missing fields, unusual keys or uncited entries."))
                } else if findings == nil, failure == nil {
                    ProgressView()
                }
            }
            Divider()
            HStack {
                if let failure { FailureText(text: failure) }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
            .scenePadding()
        }
        .frame(minWidth: 520, idealWidth: 600, minHeight: 360, idealHeight: 460)
        .task { await list() }
    }

    private var files: [String] {
        var seen = Set<String>()
        return (findings ?? []).map(\.file).filter { seen.insert($0).inserted }
    }

    private func row(_ finding: Finding) -> some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                Text(finding.message.text).fixedSize(horizontal: false, vertical: true)
                Button("Line \(String(finding.line))") {
                    dismiss()
                    Task { await project.open(finding.file, line: finding.line, jump: true) }
                }
                .buttonStyle(.link)
                .font(.subheadline)
            }
            Spacer()
            if let fix = finding.fix {
                if fixing == fix {
                    ProgressView().controlSize(.small).accessibilityLabel(fix.title)
                } else {
                    Button(fix.title) { apply(fix) }.disabled(fixing != nil)
                }
            }
        }
    }

    private func list() async {
        do { findings = try await project.session.call(TidyBibliography()) } catch { failure = error.localizedDescription }
    }

    private func apply(_ fix: TidyFix) {
        (fixing, failure) = (fix, nil)
        Task {
            do { try await project.tidy(fix) } catch { failure = error.localizedDescription }
            await list()
            fixing = nil
        }
    }
}

private extension TidyFix {
    var title: String {
        switch self {
        case .merge(let merge): String(localized: "Merge into “\(merge.keep)”")
        case .rename(let rename): String(localized: "Rename to “\(rename.to)”")
        }
    }
}
