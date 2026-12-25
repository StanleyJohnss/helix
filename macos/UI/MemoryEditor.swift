import SwiftUI

/// Notes being written for a chat. They stay while the user looks at another
/// tab or chat, and until the service has saved them.
@MainActor final class HelixNoteDraft: ObservableObject {
    @Published var text: String
    /// The version the text was written from.
    @Published private(set) var base: Int64
    @Published private(set) var conflict = false
    @Published private(set) var saving = false
    @Published private(set) var failure: String?
    /// The version it became. The panel closes the editor once it can show it.
    private(set) var saved: Int64?
    private let original: String

    var changed: Bool { text != original }

    init(_ text: String, base: Int64) {
        self.text = text
        self.base = base
        original = text
    }

    func save(_ session: HelixSession, thread: String, run: String) async {
        guard !saving else { return }
        saving = true
        failure = nil
        do {
            let result = try await session.transport.send("memory.edit", [
                "thread": thread, "run": run, "base": base, "note": text
            ]) as? HelixObject ?? [:]
            guard let version = (result["revision"] as? NSNumber)?.int64Value else { throw CocoaError(.coderReadCorrupt) }
            if result.flag("conflict") {
                // The next save replaces the notes shown under the editor.
                conflict = true
                base = version
                saving = false
            } else {
                saved = version
            }
            session.reload()
        } catch {
            failure = error.localizedDescription
            saving = false
        }
    }
}

@MainActor final class HelixNoteDrafts: ObservableObject {
    static let shared = HelixNoteDrafts()
    @Published var open: [String: HelixNoteDraft] = [:]
}

@MainActor struct HelixNoteEditor: View {
    @ObservedObject var draft: HelixNoteDraft
    let save: () -> Void
    let close: () -> Void
    @State private var discarding = false
    @FocusState private var editing: Bool
    @Environment(\.helixType) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Text("Edit notes").font(.system(size: 12, weight: .semibold)).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 4)
                Button("Cancel") { if draft.changed { discarding = true } else { close() } }
                    .buttonStyle(.helixSoft)
                Button("Save", action: save)
                    .buttonStyle(.helixPrimary).controlSize(.small)
                    .disabled(!draft.changed)
            }
            .frame(minHeight: 24)
            if draft.conflict {
                Text("Helix changed these notes while you were editing. Its version \(draft.base) is below. Saving replaces it.")
                    .font(.system(size: 12)).foregroundStyle(Color.helixAmber)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let failure = draft.failure {
                Text(failure).font(.system(size: 12)).foregroundStyle(Color.helixAmber)
                    .fixedSize(horizontal: false, vertical: true)
            }
            TextEditor(text: $draft.text)
                .font(.system(size: type.monoSize, design: .monospaced))
                .lineSpacing(3)
                .autocorrectionDisabled()
                .scrollContentBackground(.hidden)
                .focused($editing)
                .focusEffectDisabled()
                .accessibilityLabel("Working notes")
                .padding(.vertical, 10).padding(.horizontal, 6)
                .containerRelativeFrame(.vertical) { height, _ in max(180, height * (draft.conflict ? 0.4 : 0.6)) }
                .background(Color.helixPanel, in: HelixShape(12))
            Text("Helix reads these notes with every request in this chat.")
                .font(.system(size: 11.5)).foregroundStyle(Color.helixMuted)
        }
        .disabled(draft.saving)
        .onAppear { editing = true }
        .confirmationDialog("Discard your changes to the notes?", isPresented: $discarding) {
            Button("Discard Changes", role: .destructive, action: close)
        }
    }
}
