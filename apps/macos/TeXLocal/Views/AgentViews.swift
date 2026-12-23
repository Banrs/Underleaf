import AppKit
import SwiftUI

/// What the menu bar shows while agents are connected through TeXLocal's MCP server, as Xcode shows its own.
struct AgentMenu: View {
    @Environment(AppModel.self) private var app
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        let connected = app.agents?.connected ?? []
        let projects = Set(connected.compactMap(\.holding)).sorted()
        Text("TeXLocal").bold()
        if !projects.isEmpty {
            Section("Connected Projects") {
                ForEach(projects, id: \.self) { Text($0) }
            }
        }
        Section("Agent Activity") {
            ForEach(connected) { agent in
                // Two Texts make the item's title and its subtitle.
                Button {} label: {
                    Text(agent.program)
                    if let doing = agent.doing { Text(doing) }
                }
                .disabled(true)
            }
        }
        Divider()
        Button("Agent Settings…") {
            app.settingsPane = .agents
            NSApp.activate()
            openSettings()
        }
    }
}

/// The menu bar extra's icon: the sigma of TeXLocal's app icon, as a template while no agent holds a project, and in
/// white on a badge of the accent colour while one does, as Xcode badges its hammer.
struct AgentMenuIcon: View {
    let holding: Bool

    var body: some View {
        Image(nsImage: holding ? Self.badged : Self.plain)
    }

    // The menu bar's text is 13 points; the sigma stands as tall as a symbol beside it.
    private static let plain: NSImage = {
        let image = NSImage(size: NSSize(width: 16, height: 18), flipped: true) { @Sendable rect in
            NSColor.black.setFill()
            sigma(height: 13, centredIn: rect).fill()
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = "TeXLocal Agents"
        return image
    }()

    // AppKit runs the handler when it draws the image, so the badge has the accent colour of that time.
    private static let badged: NSImage = {
        let image = NSImage(size: NSSize(width: 24, height: 18), flipped: true) { @Sendable rect in
            NSColor.controlAccentColor.setFill()
            NSBezierPath(roundedRect: rect, xRadius: 5, yRadius: 5).fill()
            NSColor.white.setFill()
            sigma(height: 12, centredIn: rect).fill()
            return true
        }
        image.isTemplate = false
        image.accessibilityDescription = "TeXLocal Agents, Working on a Project"
        return image
    }()

    /// The sigma of the app icon, without its caret, `height` points tall and centred in `rect`, y down. The icon's
    /// path is in a 1024-point space.
    private nonisolated static func sigma(height: CGFloat, centredIn rect: NSRect) -> NSBezierPath {
        let path = NSBezierPath()
        func p(_ x: CGFloat, _ y: CGFloat) -> NSPoint { NSPoint(x: x, y: y) }
        path.move(to: p(293.19, 238))
        path.line(to: p(617.47, 238))
        path.curve(to: p(662.18, 282.72), controlPoint1: p(652.35, 238), controlPoint2: p(662.18, 247.83))
        path.line(to: p(662.18, 286.44))
        path.curve(to: p(617.47, 331.16), controlPoint1: p(662.18, 321.33), controlPoint2: p(652.35, 331.16))
        path.line(to: p(439.19, 331.16))
        path.curve(to: p(422.1, 364), controlPoint1: p(408.6, 331.16), controlPoint2: p(404.55, 338.93))
        path.line(to: p(501.78, 477.8))
        path.curve(to: p(501.78, 546.2), controlPoint1: p(522.74, 507.73), controlPoint2: p(522.74, 516.27))
        path.line(to: p(422.1, 660))
        path.curve(to: p(439.19, 692.84), controlPoint1: p(404.55, 685.07), controlPoint2: p(408.6, 692.84))
        path.line(to: p(620.75, 692.84))
        path.curve(to: p(665.47, 737.56), controlPoint1: p(655.64, 692.84), controlPoint2: p(665.47, 702.67))
        path.line(to: p(665.47, 741.28))
        path.curve(to: p(620.75, 786), controlPoint1: p(665.47, 776.17), controlPoint2: p(655.64, 786))
        path.line(to: p(280.26, 786))
        path.curve(to: p(251.73, 757.47), controlPoint1: p(264.51, 786), controlPoint2: p(251.73, 773.22))
        path.line(to: p(251.73, 740.66))
        path.curve(to: p(259.82, 715.01), controlPoint1: p(251.73, 727.88), controlPoint2: p(252.48, 725.49))
        path.line(to: p(390, 529.1))
        path.curve(to: p(390, 494.9), controlPoint1: p(400.47, 514.13), controlPoint2: p(400.47, 509.87))
        path.line(to: p(267.49, 319.94))
        path.curve(to: p(259.4, 294.3), controlPoint1: p(260.16, 309.47), controlPoint2: p(259.4, 307.08))
        path.line(to: p(259.4, 271.79))
        path.curve(to: p(293.19, 238), controlPoint1: p(259.4, 251.48), controlPoint2: p(272.88, 238))
        path.close()
        let bounds = path.bounds
        let scale = height / bounds.height
        var transform = AffineTransform(translationByX: -bounds.midX, byY: -bounds.midY)
        transform.append(AffineTransform(scaleByX: scale, byY: scale))
        transform.append(AffineTransform(translationByX: rect.midX, byY: rect.midY))
        path.transform(using: transform)
        return path
    }
}

struct AgentSettings: View {
    @Environment(AppModel.self) private var app
    @State private var failure: String?
    @State private var saving = false

    var body: some View {
        let grants = app.agents?.grants ?? []
        Form {
            Section {
                Picker("Allow Agents to Use TeXLocal", selection: Binding(get: { app.agents?.access ?? .never },
                    set: { save(SetAgentAccess(access: $0)) })) {
                    Text("Always").tag(AgentAccess.always)
                    Text("While TeXLocal Is Open").tag(AgentAccess.whileOpen)
                    Text("Never").tag(AgentAccess.never)
                }
                .disabled(app.agents == nil || saving)
            } footer: {
                Text("Agents can read, edit and compile open projects, and use their Git. TeXLocal asks before an agent first uses a project and saves a version before edits. Always lets agents launch TeXLocal.")
            }
            Section {
                AgentCommand(name: "Claude Code", command: "claude mcp add texlocal -- \(AppModel.agentHelperShell)")
                AgentCommand(name: "Codex", command: "codex mcp add texlocal -- \(AppModel.agentHelperShell)")
            } header: {
                Text("Set Up an Agent")
            } footer: {
                Text("Run the command for your agent in Terminal. For other MCP clients, use the quoted path as the server executable.")
            }
            Section("Allowed Agents") {
                if grants.isEmpty {
                    Text("None yet").foregroundStyle(.secondary)
                }
                ForEach(grants, id: \.self) { grant in
                    LabeledContent(grant.program) { Text(grant.detail) }
                }
                Button("Forget All") { save(ForgetAgentGrants()) }
                    .disabled(grants.isEmpty || saving)
            }
        }
        .alert("Couldn’t Save Agent Access", item: $failure) { _ in } message: { Text($0) }
    }

    private func save(_ request: some LibraryRequest) {
        saving = true
        failure = nil
        Task {
            defer { saving = false }
            do { _ = try await app.core.call(request) }
            catch { failure = error.localizedDescription }
        }
    }
}

private struct AgentCommand: View {
    let name: String
    let command: String

    var body: some View {
        LabeledContent {
            Button("Copy") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(command, forType: .string)
            }
            .accessibilityLabel("Copy \(name) Command")
        } label: {
            Text(name)
            Text(command)
                .font(.caption.monospaced())
                .textSelection(.enabled)
        }
    }
}
