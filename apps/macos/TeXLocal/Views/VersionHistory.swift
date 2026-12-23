import SwiftUI
import UniformTypeIdentifiers

struct SaveVersionSheet: View {
    let project: ProjectModel
    @State private var name = ""

    var body: some View {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        DialogSheet(title: "Save Version", message: "Named versions stay in the version history however old they get.",
                    action: "Save", enabled: !trimmed.isEmpty) {
            try await project.saveVersion(named: trimmed)
        } fields: {
            DialogField(label: "Name", text: $name, prompt: "Required")
        }
    }
}

struct VersionHistorySheet: View {
    let project: ProjectModel
    @Environment(\.dismiss) private var dismiss
    @State private var snapshots: [Snapshot]?
    @State private var selected = Selection()
    @State private var differs = false
    @State private var restoring = false
    @State private var exporting = false
    @State private var confirmingRestoreAll: Snapshot?
    @State private var listFailure: String?
    @State private var failure: String?
    @State private var unmade: LogItem?
    @State private var changes: ExportFile?

    private struct Selection: Hashable {
        var version: Snapshot.ID?
        var file: String?
    }

    private static let listDates = {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        formatter.doesRelativeDateFormatting = true
        return formatter
    }()

    private var snapshot: Snapshot? { snapshots?.first { $0.id == selected.version } }
    private var file: String? { selected.file }
    private var busy: Bool { restoring || exporting }
    private var restorable: Bool { differs && snapshot?.changed.contains { $0.path == file && $0.change != .deleted } == true }

    var body: some View {
        VStack(spacing: 0) {
            HSplitView {
                VSplitView {
                    snapshotList
                    fileList
                }
                .frame(minWidth: 220, idealWidth: 260, maxWidth: 360)
                comparison
                    .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
            }
            Divider()
            HStack {
                Button("Restore File") { if let snapshot, let file { restore(snapshot, paths: [file]) } }
                    .disabled(!restorable || busy)
                Button("Restore All") { confirmingRestoreAll = snapshot }
                    .disabled(snapshot == nil || busy)
                Button("Export Changes as PDF…") { if let snapshot { exportChanges(since: snapshot) } }
                    .disabled(snapshot == nil || busy)
                    .help("Typeset the project with what was added and deleted since this version marked")
                if exporting {
                    ProgressView().controlSize(.small).accessibilityLabel("Typesetting the Changes")
                } else if let failure {
                    FailureText(text: failure)
                }
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .scenePadding()
        }
        .frame(minWidth: 760, idealWidth: 920, minHeight: 440, idealHeight: 600)
        .task { await list() }
        .alert("Restore All Files to “\(confirmingRestoreAll?.title ?? "")”?", item: $confirmingRestoreAll) { snapshot in
            Button("Restore All") { restore(snapshot, paths: nil) }
            Button("Cancel", role: .cancel) {}
        } message: { snapshot in
            let time = snapshot.date.formatted(date: .long, time: .shortened)
            Text("Every file goes back to how it was on \(time). Files added since stay as they are, and the version history keeps the project as it is now.")
        }
        .alert("Couldn’t Typeset the Changes", isPresented: $unmade.isPresent(), presenting: unmade) { issue in
            // A fix that asks first is left to the build that offers it.
            if let fix = issue.fix, fix.confirm == nil, let snapshot {
                Button(fix.title.text) { exportChanges(since: snapshot, after: fix) }
                Button("Cancel", role: .cancel) {}
            }
        } message: { issue in
            Text(issue.message.text)
        }
        .fileExporter(isPresented: $changes.isPresent(), item: changes, contentTypes: [.pdf], defaultFilename: changes?.name) { result in
            if case .failure(let error) = result { failure = error.localizedDescription }
        }
        .fileExporterFilenameLabel("Export As:")
        .fileDialogConfirmationLabel("Export")
    }

    private var snapshotList: some View {
        List(snapshots ?? [], selection: Binding(get: { selected.version }, set: selectVersion)) { snapshot in
            VStack(alignment: .leading, spacing: 2) {
                Text(snapshot.title).fontWeight(snapshot.name == nil ? .regular : .bold)
                Text(snapshot.date, formatter: Self.listDates)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }
        }
        .listStyle(.sidebar)
        .accessibilityLabel("Versions")
        .overlay {
            if let listFailure {
                ContentUnavailableView("Couldn’t Read the Version History", systemImage: "exclamationmark.triangle",
                                       description: Text(listFailure))
            } else if snapshots?.isEmpty == true {
                ContentUnavailableView("No Versions", systemImage: "clock.arrow.trianglehead.counterclockwise.rotate.90",
                                       description: Text("A version is kept as you save, at most every 10 minutes."))
            }
        }
    }

    private var fileList: some View {
        List(snapshot?.changed ?? [], id: \.path, selection: $selected.file) { change in
            let (letter, spoken): (String, LocalizedStringKey) = switch change.change {
            case .added: ("A", "Added")
            case .deleted: ("D", "Deleted")
            case .changed: ("M", "Changed")
            }
            ChangedFileLabel(path: change.path, letter: letter, spoken: spoken)
        }
        .listStyle(.sidebar)
        .accessibilityLabel("Changed Files")
    }

    @ViewBuilder private var comparison: some View {
        if let version = selected.version, let file {
            DiffPane(name: file.fileName, same: "“\(file.fileName)” is the same now as in this version.", differs: $differs) {
                try await project.session.call(CompareVersion(id: version, path: file))
            }
            .id(selected)
        } else if snapshot != nil {
            ContentUnavailableView("No Changes", systemImage: "equal", description: Text("The files are as in the version before this one."))
        } else {
            Color.clear
        }
    }

    private func list() async {
        do {
            let listed = try await project.session.call(ListVersions())
            snapshots = listed
            selectVersion(listed.first?.id)
        } catch {
            listFailure = error.localizedDescription
        }
    }

    private func selectVersion(_ version: Snapshot.ID?) {
        guard version != selected.version else { return }
        let file = snapshots?.first { $0.id == version }?.changed.first?.path
        selected = Selection(version: version, file: file)
    }

    private func restore(_ snapshot: Snapshot, paths: [String]?) {
        (restoring, failure) = (true, nil)
        Task {
            do {
                try await project.restoreVersion(snapshot, paths: paths)
                dismiss()
            } catch {
                failure = error.localizedDescription
            }
            restoring = false
        }
    }

    /// Typesets the changes before asking where to save them, since that can fail.
    private func exportChanges(since snapshot: Snapshot, after fix: Fix? = nil) {
        (exporting, failure) = (true, nil)
        Task {
            defer { exporting = false }
            do {
                if let fix, try await !project.apply(fix) { return }
                let (url, made) = try await project.export("pdf") { ChangesPdf(from: snapshot.id, to: $0) }
                if made.written {
                    changes = ExportFile(name: "\(project.name) Changes.pdf", type: .pdf) { url }
                } else {
                    unmade = made.issues.first
                }
            } catch {
                failure = error.localizedDescription
            }
        }
    }
}
