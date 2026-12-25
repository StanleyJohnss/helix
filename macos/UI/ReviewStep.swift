import SwiftUI

extension HelixSession {
    /// Opens the built-in review in a chat of this project, whatever saved
    /// prompts there are. `folder` is nil for the project's main folder.
    func startReview(project id: String, folder: String?) {
        if threadID == nil || project?.recordID != id { newChat(in: id) }
        guard let threadID, project?.recordID == id else { return }
        // In a narrow window the panel covers the composer.
        if narrow { inspector = nil }
        let draft = draft(threadID)
        guard !draft.sending else { return }
        draft.stepValues = [:]
        draft.step = .review(folder: folder, at: draft.text.utf16.count, text: draft.text)
    }
}

/// What to review, asked above the composer.
struct HelixReviewFields: View {
    @ObservedObject var draft: HelixDraft
    let insert: (String) -> Void
    let folder: String?
    @FocusState private var focused: String?
    @Environment(\.helixType) private var type

    private var scope: HelixReviewScope { draft.stepValues["scope"].flatMap(HelixReviewScope.init) ?? .uncommitted }
    private var revision: String { value("revision").wrappedValue.trimmingCharacters(in: .whitespaces) }
    private var valid: Bool { scope == .uncommitted || HelixReview.validRevision(revision) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HelixSegments(items: HelixReviewScope.allCases.map { ($0, $0.title, nil) }, selection: Binding(
                get: { scope }, set: { draft.stepValues["scope"] = $0.rawValue; draft.stepValues["revision"] = nil }
            ), fill: true)
            if scope != .uncommitted {
                field("revision", scope == .branch ? "Compare with (the default branch if empty)" : "Commit (the last one if empty)")
            }
            field("focus", "What to look at closely (optional)")
            HStack {
                Text(verbatim: hint).font(type.regular(11.5)).foregroundStyle(valid ? Color.helixMuted : .helixBad)
                    .lineLimit(2).truncationMode(.middle)
                Spacer()
                Button(draft.hasMessage ? "Insert" : "Start Review") { start() }
                    .buttonStyle(.helixPrimary).disabled(!valid || draft.pendingPaste > 0)
            }
        }
        .task {
            await Task.yield()
            focused = "focus"
        }
    }

    private var hint: String {
        if !valid { return "Enter one branch, tag or commit." }
        if draft.hasMessage { return "Goes after what you wrote. The text is not sent." }
        let agent = "A new agent reviews without seeing this chat."
        return folder.map { agent + " Folder: " + ($0 as NSString).abbreviatingWithTildeInPath } ?? agent
    }

    private func value(_ id: String) -> Binding<String> {
        Binding(get: { draft.stepValues[id] ?? "" }, set: { draft.stepValues[id] = $0 })
    }

    private func field(_ id: String, _ label: String) -> some View {
        TextField(label, text: value(id))
            .textFieldStyle(.plain).font(type.regular(13))
            .focused($focused, equals: id)
            .accessibilityLabel(label)
            .padding(.horizontal, 10).frame(height: 30)
            .background(Color.helixTint, in: HelixShape(8, .continuous))
            .onSubmit { start() }
    }

    private func start() {
        guard valid, draft.pendingPaste == 0 else { return }
        insert(HelixReview.text(scope, revision: revision, folder: folder, focus: value("focus").wrappedValue))
    }
}
