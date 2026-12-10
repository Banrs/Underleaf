import AppKit
import SwiftUI

/// What the menu bar shows while agents are connected through TeXLocal's MCP server, as Xcode shows its own.
struct AgentMenu: View {
    @Environment(AppModel.self) private var app
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        let connected = app.agents?.connected ?? []
        Section(connected.count == 1 ? "1 Agent Connected" : "\(connected.count) Agents Connected") {
            ForEach(connected, id: \.id) { agent in
                Text(agent.title)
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

struct AgentSettings: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        let grants = app.agents?.grants ?? []
        Form {
            Section {
                Picker(selection: Binding(get: { app.agents?.access ?? .never }, set: { app.setAgentAccess($0) })) {
                    Text("Always").tag(AgentAccess.always)
                    Text("While TeXLocal Is Open").tag(AgentAccess.whileOpen)
                    Text("Never").tag(AgentAccess.never)
                } label: {
                    Text("Allow Agents to Use TeXLocal")
                    Text("Agents such as Claude Code and Codex can read, edit and compile your open projects. TeXLocal asks before an agent first uses a project, and keeps a version before an agent’s edits. With Always, an agent can open TeXLocal.")
                }
            }
            Section {
                AgentCommand(name: "Claude Code", command: "claude mcp add texlocal -- \(AppModel.agentHelperShell)")
                AgentCommand(name: "Codex", command: "codex mcp add texlocal -- \(AppModel.agentHelperShell)")
            } header: {
                Text("Set Up an Agent")
            } footer: {
                Text("Run one of these in Terminal, or give another agent this program as an MCP server that runs on your Mac.")
            }
            Section("Allowed Agents") {
                if grants.isEmpty {
                    Text("None yet").foregroundStyle(.secondary)
                }
                ForEach(grants, id: \.self) { grant in
                    LabeledContent(grant.program) { Text(grant.detail) }
                }
                Button("Forget All") { app.forgetAgentGrants() }
                    .disabled(grants.isEmpty)
            }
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
        } label: {
            Text(name)
            Text(command)
                .font(.caption.monospaced())
                .textSelection(.enabled)
        }
    }
}
