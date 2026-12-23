import SwiftUI

struct DialogSheet<Fields: View>: View {
    let title: String
    var message: String?
    let action: String
    let enabled: Bool
    /// What it says it is doing while it works, for work that takes more than a moment.
    var working: LocalizedStringKey?
    /// Whether it closes once its work is done.
    var closes = true
    let submit: () async throws -> Void
    @ViewBuilder var fields: Fields
    @Environment(\.dismiss) private var dismiss
    @State private var submitting = false
    @State private var failure: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 4) {
                Text(title)
                    .font(.headline)
                    .accessibilityAddTraits(.isHeader)
                if let message {
                    Text(message)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .scenePadding([.horizontal, .top])
            Form {
                Section {
                    fields
                } footer: {
                    if let failure {
                        FailureText(text: failure)
                    } else if submitting, let working {
                        HStack { ProgressView().controlSize(.small); Text(working) }
                    }
                }
            }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
                .scrollDisabled(true)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(width: 390)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() }.disabled(submitting) }
            ToolbarItem(placement: .confirmationAction) {
                Button(action) {
                    (submitting, failure) = (true, nil)
                    Task {
                        do { try await submit(); if closes { dismiss() } } catch { failure = error.localizedDescription }
                        submitting = false
                    }
                }
                .disabled(!enabled || submitting)
            }
        }
    }
}

/// A dialog's one field, which has the focus as the dialog opens.
struct DialogField: View {
    let label: String
    @Binding var text: String
    var prompt = ""
    @FocusState private var focused: Bool

    var body: some View {
        TextField(label, text: $text, prompt: Text(prompt))
            .multilineTextAlignment(.trailing)
            .focused($focused)
            .defaultFocus($focused, true)
    }
}

struct FailureText: View {
    let text: String

    var body: some View {
        Label {
            Text(text).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor)
        }
        .onChange(of: text, initial: true) { AccessibilityNotification.Announcement(text).post() }
    }
}

extension Binding {
    /// Whether there is a value. Setting it false takes the value away.
    func isPresent<Wrapped: Sendable>() -> Binding<Bool> where Value == Wrapped? {
        Binding<Bool>(get: { wrappedValue != nil }, set: { if !$0 { wrappedValue = nil } })
    }
}
