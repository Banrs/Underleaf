import SwiftUI

struct InspectorView: View {
    let project: ProjectModel
    @Environment(AppModel.self) private var app

    var body: some View {
        Form {
            Section("Project") {
                let texFiles = project.files.flattened.filter { $0.kind == .tex }.map(\.path)
                let main = project.mainFile
                Picker("Main File", selection: Bindable(project).mainFile) {
                    ForEach(texFiles, id: \.self) { Text($0).tag(Optional($0)) }
                    if !texFiles.contains(where: { $0 == main }) { Text(main ?? "").tag(main) }
                }
                EnginePicker(project: project)
                Toggle(isOn: Bindable(project).shellEscape) {
                    Text("Shell Escape"); Text("Lets packages such as minted run programs. Only for projects you trust.")
                }
                Toggle(isOn: Bindable(project).stopOnFirstError) {
                    Text("Stop on First Error"); Text("Ends the build at its first error, rather than showing them all.")
                }
                Button("Clean Build Folder") { Task { await project.cleanBuildFolder() } }
            }
            .disabled(project.settings == nil)
            Section {
                Toggle(isOn: Bindable(project).livePreview) {
                    Text("Live Preview")
                    Text(app.canPreviewLive ? "Experimental. Updates the preview as you type, without compiling." : Self.livePreviewMissing)
                }
                .disabled(!project.canSwitchLivePreview)
                if !app.canPreviewLive {
                    SettingsLink { Text("Open Settings…") }
                        .frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
            Section("Limits") {
                LimitField(title: "Words", count: project.words, over: project.wordsOver, limit: Bindable(project).wordLimit)
                LimitField(title: "Pages", count: project.pages, over: project.pagesOver, limit: Bindable(project).pageLimit)
            }
            .disabled(project.settings == nil)
        }
        .formStyle(.grouped)
    }

    private static let livePreviewMissing: LocalizedStringKey = "Live Preview needs TeXpresso. Install it, or choose its folder in Settings."
}

/// Keeps what is typed until editing ends. The core answers a change a moment later, and a field bound to that answer
/// has its older value put back over what was typed since.
struct LimitField: View {
    let title: LocalizedStringKey
    let count: Int?
    let over: Int
    @Binding var limit: Int?
    @State private var typed: Int?
    @FocusState private var focused: Bool

    var body: some View {
        TextField(value: $typed, format: .number, prompt: Text("None")) {
            Text(title)
            if let count { Text(over > 0 ? "\(count) now, \(over) over" : "\(count) now") }
        }
        .focused($focused)
        .onSubmit(keep)
        .onChange(of: focused) { if !focused { keep() } }
        .onChange(of: limit, initial: true) { old, new in if !focused || typed == old { typed = new } }
    }

    private func keep() {
        if let number = typed, number <= 0 { typed = nil }
        if typed != limit { limit = typed }
    }
}

struct EnginePicker: View {
    let project: ProjectModel?

    var body: some View {
        Picker("Engine", selection: project.map { Bindable($0).engine } ?? .constant(nil)) {
            ForEach(Engine.allCases, id: \.self) { Text($0.title).tag(Optional($0)) }
        }
        .disabled(project?.engine == nil)
    }
}
