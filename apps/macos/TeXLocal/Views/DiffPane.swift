import SwiftUI

/// What changed in a file, read when the pane appears and at each `revision`. Give each file its own `id`, so another's
/// lines never show under its name.
struct DiffPane: View {
    let name: String
    /// What an unchanged file is the same as, in a sentence.
    let same: LocalizedStringKey
    var differs: Binding<Bool> = .constant(false)
    /// Changed to read it again, as when either side may have changed.
    var revision = 0
    let read: () async throws -> [DiffLine]
    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var colorScheme
    @State private var result: Result<[DiffLine], any Error>?

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .task(id: revision) {
                differs.wrappedValue = false
                let read: Result<[DiffLine], any Error>
                do { read = .success(try await self.read()) } catch { read = .failure(error) }
                guard !Task.isCancelled else { return }
                result = read
                differs.wrappedValue = (try? read.get())?.isEmpty == false
            }
    }

    @ViewBuilder private var content: some View {
        switch result {
        case nil: Color.clear
        case .success(let rows) where rows.isEmpty:
            ContentUnavailableView("No Differences", systemImage: "equal", description: Text(same))
        case .success(let rows):
            DiffView(rows: rows, font: Font(SourceTextView.font(named: app.fontName, size: CGFloat(app.fontSize), dark: colorScheme == .dark)))
        case .failure(let error):
            ContentUnavailableView("Can’t Compare “\(name)”", systemImage: "exclamationmark.triangle", description: Text(error.localizedDescription))
        }
    }
}

/// A changed file's name over its folder, and the letter of its change.
struct ChangedFileLabel: View {
    let path: String
    let letter: String
    let spoken: LocalizedStringKey

    var body: some View {
        HStack {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(path.fileName)
                    if !path.parentFolder.isEmpty {
                        Text(path.parentFolder).font(.subheadline).foregroundStyle(.secondary)
                    }
                }
            } icon: {
                Image(systemName: "document")
            }
            Spacer()
            Text(verbatim: letter)
                .foregroundStyle(.secondary)
                .accessibilityLabel(spoken)
        }
        .help(path)
    }
}

private struct DiffView: View {
    let rows: [DiffLine]
    let font: Font

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(rows.indices, id: \.self) { row(rows[$0]) }
            }
            .font(font)
            .textSelection(.enabled)
            .padding(.vertical, 6)
        }
    }

    @ViewBuilder private func row(_ row: DiffLine) -> some View {
        switch row {
        case .removed(let text): line("−", text, tint: .red).accessibilityLabel("Removed: \(text)")
        case .added(let text): line("+", text, tint: .green).accessibilityLabel("Added: \(text)")
        case .skipped(let count):
            Text("^[\(count) unchanged line](inflect: true)")
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 2)
                .background(.quinary)
        case .same(let text): line(" ", text, tint: .clear)
        }
    }

    private func line(_ marker: String, _ text: String, tint: Color) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(verbatim: marker).foregroundStyle(.secondary).accessibilityHidden(true)
            Text(verbatim: text.isEmpty ? " " : text)
        }
        .padding(.horizontal, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(tint.opacity(0.15))
    }
}
