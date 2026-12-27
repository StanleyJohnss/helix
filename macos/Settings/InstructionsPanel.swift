import SwiftUI

/// The window owns the draft. Switching panes or retrying a failed write
/// must not replace unsaved instructions with the last service response.
@MainActor
final class InstructionsSession: ObservableObject {
    @Published var draft = ""
    @Published private(set) var saved: String?
    @Published private(set) var file: String?
    @Published private(set) var pending = false
    @Published private(set) var error: String?
    private let transport: Transport

    init(_ transport: Transport) {
        self.transport = transport
    }

    var changed: Bool { saved != nil && draft != saved }

    func load() {
        guard !changed else { return }
        reload()
    }

    func reload() { request("instructions.get") }

    func save() {
        guard changed, let file, let saved else { return }
        request("instructions.set", ["file": file, "previous": saved, "text": draft])
    }

    func revert() {
        guard let saved, !pending else { return }
        draft = saved
        error = nil
    }

    private func request(_ command: String, _ args: [String: Any] = [:]) {
        guard !pending else { return }
        let original = draft
        error = nil
        pending = true
        Task {
            defer { pending = false }
            do {
                let response = try await transport.send(command, args)
                guard let reply = response as? [String: Any], let text = reply["text"] as? String,
                      let path = reply["file"] as? String else {
                    throw CocoaError(.coderReadCorrupt)
                }
                // If editing began during a refresh, keep the file and revision
                // the draft was based on. Save can then detect external edits.
                if command == "instructions.get", draft != original { return }
                file = path
                saved = text
                if draft == original { draft = text }
                if command == "instructions.set" {
                    AccessibilityNotification.Announcement("Instructions saved.").post()
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

@MainActor
struct InstructionsPanel: View {
    @ObservedObject var session: InstructionsSession
    @FocusState private var editing: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let file = session.file {
                HStack(spacing: 12) {
                    Text("Global instructions").font(.headline).accessibilityAddTraits(.isHeader)
                    Text(file).font(.callout.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                }
                editor
                HStack(spacing: 12) {
                    if session.pending {
                        ProgressView().controlSize(.small).helixStatus("settings.instructions.progress", "Updating instructions")
                    } else {
                        Text(session.changed ? "Unsaved changes" : session.draft.isEmpty ? "No instructions saved" : "Saved on this Mac")
                            .accessibilityIdentifier("helix.settings.instructions.state")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if session.changed {
                        Button("Revert") { session.revert() }
                            .accessibilityIdentifier("helix.settings.instructions.revert")
                            .accessibilityHint("Replaces the draft with the last saved instructions.")
                            .disabled(session.pending)
                    }
                    Button("Save") { session.save() }
                        .accessibilityIdentifier("helix.settings.instructions.save")
                        .accessibilityHint("Saves the instructions on this Mac. Command-S.")
                        .buttonStyle(.helixPrimary)
                        .keyboardShortcut("s", modifiers: .command)
                        .disabled(session.pending || !session.changed)
                }
            } else if session.pending {
                ProgressView("Loading instructions…").controlSize(.small)
            }
            if let error = session.error {
                SettingsWarning(message: error)
                Button(session.changed ? "Discard Draft and Reload" : "Try again") { session.reload() }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var editor: some View {
        TextEditor(text: $session.draft)
            .font(.system(size: 14))
            .lineSpacing(4)
            .autocorrectionDisabled()
            .scrollContentBackground(.hidden)
            .focused($editing)
            .focusEffectDisabled()
            .accessibilityLabel("Global instructions")
            .accessibilityIdentifier("helix.settings.instructions.text")
            .accessibilityHint("Edit instructions for all chats. Command-S saves your changes.")
            .overlay(alignment: .topLeading) {
                if session.draft.isEmpty {
                    Text("For example, always ask before deleting files or emails.")
                        .font(.system(size: 14)).foregroundStyle(.secondary)
                        .padding(.horizontal, 5)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .padding(12)
            .containerRelativeFrame(.vertical) { height, _ in max(136, height - 348) }
            .background(Color.helixPanel, in: HelixShape(12))
            .overlay {
                HelixShape(12)
                    .strokeBorder(editing ? Color.helixMint : .helixComposerLine, lineWidth: editing ? 2 : 1)
                    .allowsHitTesting(false)
            }
    }
}
