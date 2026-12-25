import SwiftUI
import UniformTypeIdentifiers

struct PandocSheet: View {
    @Environment(WindowModel.self) private var window

    var body: some View {
        DialogSheet(title: "Install Pandoc?",
                    message: "TeXLocal converts Word and other documents with Pandoc 3.1.6 or later, which it didn’t find on this Mac. It can download the official release from GitHub, about 36 MB, for its own use.",
                    action: "Install", enabled: true, working: "Downloading Pandoc…") {
            try await window.app.core.call(InstallPandoc())
            // Read now, as another document can have joined the offer while Pandoc downloaded.
            if case .pandoc(let offer) = window.sheet { window.afterPandoc = offer.resume }
        } fields: {}
    }
}

/// Exports a copy for a journal, then lists what to check in it before it is sent.
struct SubmissionSheet: View {
    let project: ProjectModel
    @Environment(\.dismiss) private var dismiss
    @State private var anonymous = false
    @State private var file: ExportFile?
    @State private var exported: ExportedSubmission?
    @State private var failure: String?

    var body: some View {
        Group {
            if let exported, !exported.isClean { report(exported) } else { options }
        }
        .fileExporter(isPresented: $file.isPresent(), item: file, contentTypes: [.zip], defaultFilename: file?.name) { result in
            switch result {
            case .success: if exported?.isClean == true { dismiss() }
            // No copy was saved, so what to check in it isn't shown.
            case .failure(let error): (exported, failure) = (nil, error.localizedDescription)
            }
        }
        .fileExporterFilenameLabel("Export As:")
        .fileDialogConfirmationLabel("Export")
    }

    private var options: some View {
        DialogSheet(title: "Export for Submission",
                    message: "Makes a ZIP for a journal: the main file with its inputs read in and comments taken out, the bibliography as last built, and only the files the project uses.",
                    action: "Export…", enabled: true, closes: false) {
            failure = nil
            file = ExportFile(name: "\(project.name) Submission.zip", type: .zip) {
                let (url, answer) = try await project.export("zip") { ExportSubmission(dest: $0, anonymous: anonymous) }
                exported = answer
                return url
            }
        } fields: {
            Toggle(isOn: $anonymous) {
                Text("Anonymous Submission")
                Text("Lists what would give the authors away. Nothing is removed for you.")
            }
            if let failure { FailureText(text: failure) }
        }
    }

    private func report(_ exported: ExportedSubmission) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Check Before You Submit").font(.headline).accessibilityAddTraits(.isHeader).scenePadding([.horizontal, .top])
            List {
                if !exported.warnings.isEmpty {
                    Section("About the Copy") { ForEach(exported.warnings, id: \.self) { Text($0.text).fixedSize(horizontal: false, vertical: true) } }
                }
                if !exported.findings.isEmpty {
                    Section("What Names the Authors") {
                        ForEach(exported.findings, id: \.self) { finding in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(finding.message.text).fixedSize(horizontal: false, vertical: true)
                                place(finding).font(.subheadline)
                            }
                        }
                    }
                }
            }
            .listStyle(.inset)
            Divider()
            HStack {
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
            .scenePadding()
        }
        .frame(minWidth: 480, idealWidth: 560, minHeight: 320, idealHeight: 420)
    }

    /// The .bbl is the ZIP's file and not the project's, so only the project's files open at their line.
    @ViewBuilder private func place(_ finding: AnonymityFinding) -> some View {
        let name = "\(finding.file), line \(finding.line)"
        if project.files.node(at: finding.file) != nil {
            Button(name) {
                dismiss()
                Task { await project.open(finding.file, line: finding.line, jump: true) }
            }
            .buttonStyle(.link)
        } else {
            Text(name).foregroundStyle(.secondary)
        }
    }
}

private extension ExportedSubmission {
    var isClean: Bool { warnings.isEmpty && findings.isEmpty }
}
