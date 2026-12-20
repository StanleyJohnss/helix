import SwiftUI

/// The window owns the draft. Switching panes or retrying a failed write
/// must not replace unsaved instructions with the last service response.
@MainActor
final class InstructionsSession: ObservableObject {
    @Published var draft = ""
    @Published private(set) var saved: String?
    @Published private(set) var pending = false
    @Published private(set) var error: String?
    private let transport: Transport

    init(_ transport: Transport) {
        self.transport = transport
    }

    var changed: Bool { saved != nil && draft != saved }

    func load() {
        guard !changed else { return }
        request(update: false)
    }

    func save() {
        guard changed else { return }
        request(update: true)
    }

    func revert() {
        guard let saved, !pending else { return }
        draft = saved
        error = nil
    }

    private func request(update: Bool) {
        guard !pending else { return }
        let original = draft
        error = nil
        pending = true
        Task {
            defer { pending = false }
            do {
                let response = try await transport.send(update ? "instructions.set" : "instructions.get",
                                                        update ? ["text": original] : [:])
                guard let reply = response as? [String: Any], let text = reply["text"] as? String else {
                    throw CocoaError(.coderReadCorrupt)
                }
                saved = text
                if draft == original { draft = text }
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
            Text("Helix sends these instructions with requests from every chat, scheduled task and subagent.")
                .foregroundStyle(.secondary).lineSpacing(2)
                .fixedSize(horizontal: false, vertical: true)
            if session.saved != nil {
                editor
                HStack(spacing: 12) {
                    if session.pending {
                        ProgressView().controlSize(.small)
                    } else {
                        Text(session.changed ? "Unsaved changes" : session.draft.isEmpty ? "No instructions saved" : "Saved on this Mac")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if session.changed {
                        Button("Revert") { session.revert() }
                            .disabled(session.pending)
                    }
                    Button("Save") { session.save() }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut("s", modifiers: .command)
                        .disabled(session.pending || !session.changed)
                }
            } else if session.pending {
                ProgressView("Loading instructions…").controlSize(.small)
            }
            if let error = session.error {
                SettingsWarning(message: error)
                if session.saved == nil {
                    Button("Try again") { session.load() }
                }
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
            .containerRelativeFrame(.vertical) { height, _ in max(240, height - 205) }
            .background(Color.helixPanel, in: RoundedRectangle(cornerRadius: 12))
            .overlay {
                RoundedRectangle(cornerRadius: 12)
                    .strokeBorder(editing ? Color.accentColor : .helixPanelLine, lineWidth: editing ? 2 : 1)
                    .allowsHitTesting(false)
            }
    }
}
