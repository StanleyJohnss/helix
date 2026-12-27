import SwiftUI

/// Notes being written for a chat. They stay while the user looks at another
/// tab or chat, and through a restart for an update.
@MainActor final class HelixNoteDraft: ObservableObject {
    struct Saved: Codable { let text, base: String }

    @Published var text: String
    /// The notes the text replaces.
    @Published private(set) var base: String
    /// Helix wrote the base after the user began.
    @Published private(set) var conflict = false
    @Published private(set) var saving = false
    @Published private(set) var failure: String?
    /// The version it became. The panel closes the editor once it can show it.
    private(set) var saved: Int64?

    var changed: Bool { text != base }

    init(_ base: String, text: String? = nil) {
        self.base = base
        self.text = text ?? base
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
            session.reload()
            if let other = result["conflict"] as? String {
                base = other
                conflict = true
                // A double click must not accept notes that just appeared.
                try? await Task.sleep(for: .seconds(1))
                saving = false
            } else {
                saved = version
            }
        } catch {
            failure = error.localizedDescription
            saving = false
        }
    }
}

@MainActor final class HelixNoteDrafts: ObservableObject {
    static let shared = HelixNoteDrafts()
    @Published var open: [String: HelixNoteDraft] = [:]

    var unsaved: [String: HelixNoteDraft.Saved] {
        open.filter { $0.value.changed && $0.value.saved == nil }.mapValues { .init(text: $0.text, base: $0.base) }
    }

    /// Close the editor once its version is the one on screen.
    func settle(_ thread: String, _ session: HelixSession) {
        guard session.current, session.threadID == thread, let saved = open[thread]?.saved else { return }
        if session.snapshot.object("context_state").number("revision") >= saved { open[thread] = nil }
    }
}

@MainActor struct HelixNoteEditor: View {
    @ObservedObject var draft: HelixNoteDraft
    let save: () -> Void
    let close: () -> Void
    @State private var discarding = false
    @FocusState private var editing: Bool
    @Environment(\.helixType) private var type

    private func cancel() {
        if draft.changed { discarding = true } else { close() }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Text("Edit notes").font(.system(size: 12, weight: .semibold)).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 4)
                Button("Cancel", action: cancel)
                    .accessibilityIdentifier("helix.memory.cancel")
                    .accessibilityHint("Asks before discarding unsaved notes.")
                    .buttonStyle(.helixSoft)
                Button("Save", action: save)
                    .accessibilityIdentifier("helix.memory.save")
                    .accessibilityHint(draft.conflict ? "Replaces Helix’s version with your notes." : "Updates working notes for this chat.")
                    .buttonStyle(.helixPrimary).controlSize(.small)
                    .disabled(!draft.changed)
            }
            .frame(minHeight: 24)
            if draft.conflict {
                Text("Helix changed these notes while you were editing. Its version is below. Saving replaces it.")
                    .font(.system(size: 12)).foregroundStyle(Color.helixAmber)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let failure = draft.failure {
                Text(failure).font(.system(size: 12)).foregroundStyle(Color.helixAmber)
                    .fixedSize(horizontal: false, vertical: true)
            }
            TextEditor(text: $draft.text)
                .font(type.code(type.monoSize))
                .lineSpacing(3)
                .autocorrectionDisabled()
                .scrollContentBackground(.hidden)
                .focused($editing)
                .accessibilityLabel("Working notes")
                .accessibilityIdentifier("helix.memory.text")
                .accessibilityHint("Escape cancels editing. Unsaved changes require confirmation.")
                .onExitCommand {
                    if (NSApp.keyWindow?.firstResponder as? NSTextView)?.hasMarkedText() != true { cancel() }
                }
                .padding(.vertical, 10).padding(.horizontal, 6)
                .containerRelativeFrame(.vertical) { height, _ in max(180, height * (draft.conflict ? 0.4 : 0.6)) }
                .background(Color.helixPanel, in: HelixShape(12))
            Text("Helix reads these notes with every request in this chat.")
                .font(.system(size: 11.5)).foregroundStyle(Color.helixMuted)
            if draft.conflict {
                Text("Helix’s version").font(.system(size: 12, weight: .semibold)).accessibilityAddTraits(.isHeader)
                    .padding(.top, 10)
                if draft.base.isEmpty {
                    Text("This version has no notes.").foregroundStyle(.secondary)
                } else {
                    Text(verbatim: draft.base).font(type.code(type.monoSize))
                        .lineSpacing(3).textSelection(.enabled)
                }
            }
        }
        .disabled(draft.saving)
        .onAppear { editing = true }
        .confirmationDialog("Discard your changes to the notes?", isPresented: $discarding) {
            Button("Discard Changes", role: .destructive, action: close)
        }
    }
}
